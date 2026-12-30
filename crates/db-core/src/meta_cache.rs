//! In-memory snapshots of the three metadata responses supported by db-core.

use crate::{Structure, Table};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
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
/// [invalidate_connection](Self::invalidate_connection) on reconfiguration or
/// disconnect. Existing readers can finish using their immutable snapshots.
///
/// TTL runs from insertion or replacement. Reads update recency only.
/// Capacity counts entries across all connections and metadata kinds.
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
    written: Instant,
    last_use: u64,
}

#[derive(Default)]
struct State {
    // Each entry has one write sequence number and one access sequence number.
    // A fixed TTL makes write order also expiry order. Sequence numbers break
    // clock ties without allocating a new history record on every hit.
    by_key: HashMap<Arc<Key<'static>>, u64>,
    by_write: BTreeMap<u64, Entry>,
    by_use: BTreeMap<u64, u64>,
    sequence: u64,
    hits: u64,
    misses: u64,
}

impl State {
    fn find(&self, key: &Key<'_>) -> Option<u64> {
        self.by_key.get(key).copied()
    }

    fn remove(&mut self, id: u64) {
        let entry = self.by_write.remove(&id).unwrap();
        self.by_key.remove(&entry.key);
        self.by_use.remove(&entry.last_use);
    }

    fn expire(&mut self, now: Instant, ttl: Duration) {
        while let Some((&id, entry)) = self.by_write.first_key_value() {
            if now.saturating_duration_since(entry.written) < ttl {
                break;
            }
            self.remove(id);
        }
    }

    // Check just this key on the read path, even after a long idle period.
    fn read(&mut self, id: u64, now: Instant, ttl: Duration) -> Option<Snapshot> {
        let entry = self.by_write.get_mut(&id).unwrap();
        if now.saturating_duration_since(entry.written) >= ttl {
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

    /// Supply a monotonic clock. It runs under the cache lock to preserve write
    /// order, so it must be fast and must not call back into the cache.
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
        self.insert(
            Key::new(connection, None, None),
            Snapshot::Databases(databases.into()),
        );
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
        self.insert(
            Key::new(connection, Some(database), None),
            Snapshot::Tables(tables.into()),
        );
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
        self.insert(
            Key::new(connection, Some(database), Some(table)),
            Snapshot::Structure(structure.into()),
        );
    }

    fn get(&self, key: Key<'_>) -> Option<Snapshot> {
        let mut state = self.state.lock().unwrap();
        let snapshot = state
            .find(&key)
            .and_then(|id| state.read(id, (self.now)(), self.ttl));
        let count = if snapshot.is_some() {
            &mut state.hits
        } else {
            &mut state.misses
        };
        *count = count.saturating_add(1);
        snapshot
    }

    fn insert(&self, key: Key<'_>, snapshot: Snapshot) {
        if self.capacity == 0 || self.ttl.is_zero() {
            return;
        }
        let key = Arc::new(key.into_owned());
        let mut state = self.state.lock().unwrap();
        let now = (self.now)();
        state.expire(now, self.ttl);
        if let Some(id) = state.find(&key) {
            state.remove(id);
        } else if state.by_write.len() == self.capacity {
            let oldest = *state.by_use.first_key_value().unwrap().1;
            state.remove(oldest);
        }

        state.sequence += 1;
        let id = state.sequence;
        state.by_key.insert(Arc::clone(&key), id);
        state.by_use.insert(id, id);
        state.by_write.insert(
            id,
            Entry {
                key,
                snapshot,
                written: now,
                last_use: id,
            },
        );
    }

    /// Remove all live metadata for one connection and return the number removed.
    /// This does not reset lookup counters or cancel in-flight driver requests.
    pub fn invalidate_connection(&self, connection: &str) -> usize {
        let mut state = self.state.lock().unwrap();
        state.expire((self.now)(), self.ttl);
        let ids: Vec<_> = state
            .by_key
            .iter()
            .filter(|(key, _)| key.connection == connection)
            .map(|(_, &id)| id)
            .collect();
        for &id in &ids {
            state.remove(id);
        }
        ids.len()
    }

    /// Count only public lookups. Expired reads count as misses.
    pub fn stats(&self) -> MetaCacheStats {
        let mut state = self.state.lock().unwrap();
        state.expire((self.now)(), self.ttl);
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
