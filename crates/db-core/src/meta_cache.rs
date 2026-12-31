//! In-memory snapshots of the three metadata responses supported by db-core.

use crate::{Structure, Table};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Lifetime lookup counters and the current number of unexpired entries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MetaCacheStats {
    /// Reads that returned an unexpired snapshot.
    pub hits: u64,
    /// Reads of absent or expired keys.
    pub misses: u64,
    /// Live entries across all three metadata kinds.
    pub entries: usize,
}

/// A shared, bounded LRU for database lists, table lists and table structures.
///
/// Use the opaque [profile ID](crate::Profile::id) and the effective database
/// name. Never pass a connection string or credentials. Call
/// [invalidate_connection](Self::invalidate_connection) on reconfiguration,
/// disconnect or deletion. Existing readers keep their immutable snapshots.
/// Direct inserts are unconditional. For loads that can race with a connection
/// change, [prepare the insert](Self::prepare_insert_databases) before I/O.
///
/// TTL runs from insertion or replacement. Age equal to TTL is expired.
/// Reads update recency only. Even [Duration::MAX] is a finite lifetime.
/// Capacity counts entries across all connections and metadata kinds. Key
/// fields compare exactly, including empty strings and Unicode spelling.
///
/// ```
/// use db_core::{MetaCache, Table};
/// use std::time::{Duration, Instant};
///
/// let now = Instant::now();
/// let cache = MetaCache::with_clock(32, Duration::from_secs(30), move || now);
/// let orders = Table { schema: "public".into(), name: "orders".into(), view: false };
/// cache.insert_tables("demo", "shop", vec![orders]);
/// let tables = cache.get_tables("demo", "shop").unwrap();
/// assert_eq!(cache.invalidate_connection("demo"), 1);
/// assert!(cache.get_tables("demo", "shop").is_none());
/// assert_eq!(tables[0].name, "orders");
/// ```
pub struct MetaCache {
    capacity: usize,
    ttl: Duration,
    now: Box<dyn Fn() -> Instant + Send + Sync>,
    state: Mutex<State>,
}

// Lookups borrow the caller's strings. Only stored keys own them. None is a
// distinct scope even when the driver accepts an empty database or schema.
#[derive(Hash, PartialEq, Eq)]
struct Key<'a> {
    connection: Cow<'a, str>,
    database: Option<Cow<'a, str>>,
    table: Option<(Cow<'a, str>, Cow<'a, str>, bool)>,
}

impl<'a> Key<'a> {
    fn new(connection: &'a str, database: Option<&'a str>, table: Option<&'a Table>) -> Self {
        Self {
            connection: connection.into(),
            database: database.map(Cow::Borrowed),
            table: table.map(|t| (t.schema.as_str().into(), t.name.as_str().into(), t.view)),
        }
    }

    fn into_owned(self) -> Key<'static> {
        Key {
            connection: Cow::Owned(self.connection.into_owned()),
            database: self.database.map(|db| Cow::Owned(db.into_owned())),
            table: self.table.map(|(schema, name, view)| {
                (
                    Cow::Owned(schema.into_owned()),
                    Cow::Owned(name.into_owned()),
                    view,
                )
            }),
        }
    }
}

#[derive(Clone)]
enum Snapshot {
    Databases(Arc<[String]>),
    Tables(Arc<[Table]>),
    Structure(Arc<Structure>),
}

struct Entry {
    key: Arc<Key<'static>>,
    snapshot: Snapshot,
    written: Duration,
    last_use: u64,
}

// The returned one-shot callback owns this reservation, never a lock.
struct PendingInsert<'a> {
    cache: &'a MetaCache,
    key: Option<Arc<Key<'static>>>,
}

impl PendingInsert<'_> {
    fn publish(mut self, snapshot: Snapshot) -> bool {
        let key = self.key.take().unwrap();
        let mut state = self.cache.state.lock().unwrap();
        if !state.take_pending(&key) {
            return false;
        }
        let key = self.cache.make_room(&mut state, &key).unwrap_or(key);
        state.store(key, snapshot);
        true
    }
}

impl Drop for PendingInsert<'_> {
    fn drop(&mut self) {
        // A failed or cancelled load must release its slot, even on unwind.
        if let Some(key) = &self.key {
            if let Ok(mut state) = self.cache.state.lock() {
                state.take_pending(key);
            }
        }
    }
}

#[derive(Default)]
struct State {
    // Each entry has one write sequence number and one access sequence number.
    // A fixed TTL makes write order also expiry order. Sequence numbers break
    // clock ties without allocating a new history record on every hit.
    by_key: HashMap<Arc<Key<'static>>, u64>,
    by_write: BTreeMap<u64, Entry>,
    by_use: BTreeMap<u64, u64>,
    pending: HashSet<Arc<Key<'static>>>,
    last_tick: Option<Instant>,
    elapsed: Duration,
    sequence: u64,
    hits: u64,
    misses: u64,
}

impl State {
    // Value equality locates the key. Allocation identity distinguishes two
    // requests for that key, even across deletion and reuse of a profile ID.
    fn take_pending(&mut self, key: &Arc<Key<'static>>) -> bool {
        self.pending.get(key).is_some_and(|p| Arc::ptr_eq(p, key))
            && self.pending.remove(key)
    }

    // A rollback must neither undo an observed expiry nor put a new write
    // before an older one. Resume timing immediately from the new reading.
    fn advance(&mut self, tick: Instant, ttl: Duration) {
        let previous = self.last_tick.replace(tick).unwrap_or(tick);
        let delta = tick.saturating_duration_since(previous);
        if let Some(elapsed) = self.elapsed.checked_add(delta) {
            self.elapsed = elapsed;
            return;
        }

        // Repeated forward jumps can overflow total time while recent writes
        // are still live. Compare ages before adding delta, then move the
        // origin to the oldest survivor. Its new age is strictly below TTL.
        self.remove_expired(ttl.saturating_sub(delta));
        let Some((_, oldest)) = self.by_write.first_key_value() else {
            self.elapsed = Duration::ZERO;
            return;
        };
        let origin = oldest.written;
        self.elapsed = (self.elapsed - origin) + delta;
        for entry in self.by_write.values_mut() {
            entry.written -= origin;
        }
    }

    fn find(&self, key: &Key<'_>) -> Option<u64> {
        self.by_key.get(key).copied()
    }

    fn remove(&mut self, id: u64) -> Entry {
        let entry = self.by_write.remove(&id).unwrap();
        self.by_key.remove(&entry.key);
        self.by_use.remove(&entry.last_use);
        entry
    }

    fn expire(&mut self, tick: Instant, ttl: Duration) {
        self.advance(tick, ttl);
        self.remove_expired(ttl);
    }

    fn remove_expired(&mut self, ttl: Duration) {
        while let Some((&id, entry)) = self.by_write.first_key_value() {
            if self.elapsed - entry.written < ttl {
                break;
            }
            self.remove(id);
        }
    }

    fn store(&mut self, key: Arc<Key<'static>>, snapshot: Snapshot) {
        self.sequence += 1;
        let id = self.sequence;
        self.by_key.insert(Arc::clone(&key), id);
        self.by_use.insert(id, id);
        self.by_write.insert(
            id,
            Entry {
                key,
                snapshot,
                written: self.elapsed,
                last_use: id,
            },
        );
    }

    fn invalidate(&mut self, connection: &str) -> usize {
        self.pending.retain(|key| key.connection != connection);
        let before = self.by_write.len();
        self.by_write.retain(|_, entry| {
            if entry.key.connection != connection {
                return true;
            }
            self.by_key.remove(&entry.key);
            self.by_use.remove(&entry.last_use);
            false
        });
        before - self.by_write.len()
    }

    // Check just this key on the read path, even after a long idle period.
    fn read(&mut self, id: u64, ttl: Duration) -> Option<Snapshot> {
        let entry = self.by_write.get_mut(&id).unwrap();
        if self.elapsed - entry.written >= ttl {
            self.remove(id);
            return None;
        }
        if entry.last_use != self.sequence {
            self.sequence += 1;
            self.by_use.remove(&entry.last_use);
            entry.last_use = self.sequence;
            self.by_use.insert(entry.last_use, id);
        }
        Some(entry.snapshot.clone())
    }
}

impl MetaCache {
    /// A zero capacity or zero TTL disables storage. Reads still count as misses.
    pub fn new(capacity: usize, ttl: Duration) -> Self {
        Self::with_clock(capacity, ttl, Instant::now)
    }

    /// Supply a clock, normally monotonic. It runs under the cache lock, so it
    /// must be fast and must not call back into the cache. A backwards step
    /// contributes zero elapsed time. Subsequent forward steps count from the
    /// new reading, even before the clock catches up. A zero capacity or
    /// zero TTL disables storage and skips the clock entirely.
    pub fn with_clock(
        capacity: usize,
        ttl: Duration,
        now: impl Fn() -> Instant + Send + Sync + 'static,
    ) -> Self {
        Self {
            capacity,
            ttl,
            now: Box::new(now),
            state: Mutex::default(),
        }
    }

    /// Read the database list for one profile ID.
    pub fn get_databases(&self, connection: &str) -> Option<Arc<[String]>> {
        match self.get(Key::new(connection, None, None))? {
            Snapshot::Databases(dbs) => Some(dbs),
            _ => unreachable!(),
        }
    }

    /// Store a successful database listing, including an empty list.
    pub fn insert_databases(&self, connection: &str, databases: impl Into<Arc<[String]>>) {
        self.insert(Key::new(connection, None, None), || {
            Snapshot::Databases(databases.into())
        });
    }

    /// Prepare a one-shot database list insert before starting a request.
    /// Coordinate preparation and profile resolution with connection changes.
    /// No cache lock is held during I/O. Drop the callback on error.
    ///
    /// All three prepare methods share a separate limit of `capacity` pending
    /// keys. `None` means storage is disabled or all slots belong to other keys.
    /// In that case skip caching this result. The callback returns `false` if
    /// invalidation, a later preparation or a direct write superseded it. Only
    /// successful publication affects TTL, LRU and the number of entries.
    ///
    /// ```
    /// use db_core::MetaCache;
    /// use std::time::Duration;
    ///
    /// let cache = MetaCache::new(4, Duration::from_secs(30));
    /// let publish = cache.prepare_insert_databases("demo").unwrap();
    /// // The profile changed while the driver was loading its list.
    /// assert_eq!(cache.invalidate_connection("demo"), 0);
    /// assert!(!publish(vec!["old".into()].into()));
    /// assert!(cache.get_databases("demo").is_none());
    /// ```
    pub fn prepare_insert_databases(
        &self,
        connection: &str,
    ) -> Option<impl FnOnce(Arc<[String]>) -> bool + '_> {
        let pending = self.prepare(Key::new(connection, None, None))?;
        Some(move |data| pending.publish(Snapshot::Databases(data)))
    }

    /// Read the table list for the selected database.
    pub fn get_tables(&self, connection: &str, database: &str) -> Option<Arc<[Table]>> {
        match self.get(Key::new(connection, Some(database), None))? {
            Snapshot::Tables(tables) => Some(tables),
            _ => unreachable!(),
        }
    }

    /// Store a successful table listing, preserving schema and view flags.
    pub fn insert_tables(&self, connection: &str, database: &str, tables: impl Into<Arc<[Table]>>) {
        self.insert(Key::new(connection, Some(database), None), || {
            Snapshot::Tables(tables.into())
        });
    }

    /// Prepare a table list insert. See [Self::prepare_insert_databases] for
    /// cancellation, capacity and invalidation semantics.
    pub fn prepare_insert_tables(
        &self,
        connection: &str,
        database: &str,
    ) -> Option<impl FnOnce(Arc<[Table]>) -> bool + '_> {
        let pending = self.prepare(Key::new(connection, Some(database), None))?;
        Some(move |data| pending.publish(Snapshot::Tables(data)))
    }

    /// Look up a structure by profile ID, database, schema, name and view flag.
    pub fn get_structure(
        &self,
        connection: &str,
        database: &str,
        table: &Table,
    ) -> Option<Arc<Structure>> {
        match self.get(Key::new(connection, Some(database), Some(table)))? {
            Snapshot::Structure(structure) => Some(structure),
            _ => unreachable!(),
        }
    }

    /// Store columns and indexes together as one snapshot.
    pub fn insert_structure(
        &self,
        connection: &str,
        database: &str,
        table: &Table,
        structure: impl Into<Arc<Structure>>,
    ) {
        self.insert(Key::new(connection, Some(database), Some(table)), || {
            Snapshot::Structure(structure.into())
        });
    }

    /// Prepare a structure insert. See [Self::prepare_insert_databases] for
    /// cancellation, capacity and invalidation semantics.
    pub fn prepare_insert_structure(
        &self,
        connection: &str,
        database: &str,
        table: &Table,
    ) -> Option<impl FnOnce(Arc<Structure>) -> bool + '_> {
        let pending = self.prepare(Key::new(connection, Some(database), Some(table)))?;
        Some(move |data| pending.publish(Snapshot::Structure(data)))
    }

    fn get(&self, key: Key<'_>) -> Option<Snapshot> {
        let mut state = self.state.lock().unwrap();
        if !state.by_write.is_empty() {
            state.advance((self.now)(), self.ttl);
        }
        let snapshot = state.find(&key).and_then(|id| state.read(id, self.ttl));
        let count = if snapshot.is_some() {
            &mut state.hits
        } else {
            &mut state.misses
        };
        *count = count.saturating_add(1);
        snapshot
    }

    fn prepare(&self, key: Key<'_>) -> Option<PendingInsert<'_>> {
        if self.capacity == 0 || self.ttl.is_zero() {
            return None;
        }
        let key = Arc::new(key.into_owned());
        let mut state = self.state.lock().unwrap();
        if state.pending.len() == self.capacity && !state.pending.contains(&key) {
            return None;
        }
        state.pending.replace(Arc::clone(&key));
        Some(PendingInsert {
            cache: self,
            key: Some(key),
        })
    }

    fn insert(&self, key: Key<'_>, snapshot: impl FnOnce() -> Snapshot) {
        if self.capacity == 0 || self.ttl.is_zero() {
            return;
        }
        let snapshot = snapshot();
        let mut state = self.state.lock().unwrap();
        let key = self
            .make_room(&mut state, &key)
            .unwrap_or_else(|| Arc::new(key.into_owned()));
        state.pending.remove(&key);
        state.store(key, snapshot);
    }

    // Reuse the stored key on replacement, including all its owned strings.
    fn make_room(&self, state: &mut State, key: &Key<'_>) -> Option<Arc<Key<'static>>> {
        state.expire((self.now)(), self.ttl);
        if let Some(id) = state.find(key) {
            return Some(state.remove(id).key);
        }
        if state.by_write.len() == self.capacity {
            let oldest = *state.by_use.first_key_value().unwrap().1;
            state.remove(oldest);
        }
        None
    }

    // Statistics and invalidation need an exact live set. Pending inserts
    // have no age and must still be invalidated when there are no snapshots.
    fn live_state(&self) -> MutexGuard<'_, State> {
        let mut state = self.state.lock().unwrap();
        if !state.by_write.is_empty() {
            state.expire((self.now)(), self.ttl);
        }
        state
    }

    /// Remove all live metadata for one connection and return the number removed.
    /// Also reject all earlier prepared inserts for this ID, even when the count
    /// is zero. Call on every successful edit (including password-only changes),
    /// disconnect or deletion, before reusing the ID. This does not reset lookup
    /// counters, stop driver I/O or prevent subsequent unconditional inserts.
    pub fn invalidate_connection(&self, connection: &str) -> usize {
        self.live_state().invalidate(connection)
    }

    /// Count only public lookups. Expired reads count as misses.
    pub fn stats(&self) -> MetaCacheStats {
        let state = self.live_state();
        MetaCacheStats {
            hits: state.hits,
            misses: state.misses,
            entries: state.by_write.len(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacing_a_live_entry_reuses_its_owned_key() {
        let now = Instant::now();
        let cache = MetaCache::with_clock(1, Duration::MAX, move || now);
        cache.insert_tables("a", "shop", vec![]);
        let stored_key = || {
            let state = cache.state.lock().unwrap();
            Arc::clone(state.by_key.keys().next().unwrap())
        };
        let original = stored_key();
        cache.insert_tables("a", "shop", vec![]);
        assert!(Arc::ptr_eq(&original, &stored_key()));
        let publish = cache.prepare_insert_tables("a", "shop").unwrap();
        assert!(publish(Arc::from([])));
        assert!(Arc::ptr_eq(&original, &stored_key()));
    }

    #[test]
    fn elapsed_overflow_with_no_survivors_resets_indexes_and_allows_new_writes() {
        let now = Instant::now();
        let cache = MetaCache::with_clock(1, Duration::MAX, move || now);
        cache.insert_databases("a", vec![]);
        assert!(cache.get_databases("a").is_some());
        {
            let mut state = cache.state.lock().unwrap();
            state.elapsed = Duration::MAX;
            state.advance(now + Duration::from_nanos(1), cache.ttl);
            assert_eq!(state.elapsed, Duration::ZERO);
            assert!(state.by_key.is_empty());
            assert!(state.by_write.is_empty());
            assert!(state.by_use.is_empty());
        }
        cache.insert_databases("b", vec![]);
        assert!(cache.get_databases("a").is_none());
        assert!(cache.get_databases("b").is_some());
        assert_eq!(cache.stats().hits, 2);
    }

    // Start near the limit even on platforms with a small Instant range.
    fn near_overflow(
        capacity: usize,
        ttl_secs: u64,
        remaining_secs: u64,
    ) -> (MetaCache, impl Fn(u64)) {
        let epoch = Instant::now();
        let tick = Arc::new(Mutex::new(epoch));
        let clock = Arc::clone(&tick);
        let cache = MetaCache::with_clock(capacity, Duration::from_secs(ttl_secs), move || {
            *clock.lock().unwrap()
        });
        cache.state.lock().unwrap().elapsed = Duration::MAX - Duration::from_secs(remaining_secs);
        (cache, move |secs| {
            *tick.lock().unwrap() = epoch + Duration::from_secs(secs)
        })
    }

    #[test]
    fn overflow_on_a_jump_longer_than_ttl_expires_even_a_just_written_entry() {
        let (cache, set) = near_overflow(1, 1, 0);
        cache.insert_databases("a", vec![]);
        let refresh = cache.prepare_insert_databases("a").unwrap();
        set(2);
        assert!(cache.get_databases("a").is_none());
        assert!(refresh(Arc::from([])));
        assert!(cache.get_databases("a").is_some());
    }

    #[test]
    fn rebasing_preserves_remaining_ttl_and_lru_order() {
        let (cache, set) = near_overflow(3, 10, 8);
        cache.insert_databases("a", vec![]);
        set(2);
        cache.insert_databases("b", vec![]);
        set(4);
        cache.insert_databases("c", vec![]);
        assert!(cache.get_databases("a").is_some());

        set(9);
        cache.insert_databases("d", vec![]);
        assert!(cache.get_databases("b").is_none());
        assert!(cache.get_databases("a").is_some());
        set(10);
        assert_eq!(cache.invalidate_connection("a"), 0);
        assert_eq!(cache.stats().entries, 2);
        set(14);
        assert!(cache.get_databases("c").is_none());
        assert!(cache.get_databases("d").is_some());
        set(19);
        assert_eq!(cache.stats().entries, 0);
    }

    #[test]
    fn access_and_write_indexes_stay_bounded_under_churn() {
        let now = Instant::now();
        let cache = MetaCache::with_clock(2, Duration::from_secs(1), move || now);
        cache.insert_databases("hot", vec![]);
        for id in ["a", "b", "b", "c", "a"] {
            cache.insert_databases(id, vec![]);
            assert!(cache.get_databases("hot").is_some());
            let sequence = cache.state.lock().unwrap().sequence;
            for _ in 0..16 {
                assert!(cache.get_databases("hot").is_some());
            }
            let state = cache.state.lock().unwrap();
            assert_eq!(state.sequence, sequence);
            assert_eq!(state.by_key.len(), 2);
            assert_eq!(state.by_write.len(), 2);
            assert_eq!(state.by_use.len(), 2);
            for (id, entry) in &state.by_write {
                assert_eq!(state.by_key.get(&entry.key), Some(id));
                assert_eq!(state.by_use.get(&entry.last_use), Some(id));
            }
        }
    }
}
