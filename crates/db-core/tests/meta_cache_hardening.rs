use db_core::{
    Column, Driver, Index, MetaCache, MetaCacheStats, Profile, Registry, SessionSecrets, Structure,
    Table,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

// Set absolute offsets so a test can move the clock in either direction.
fn timed_cache(capacity: usize, ttl_ns: u64) -> (MetaCache, impl Fn(u64)) {
    let epoch = Instant::now();
    let ticks = Arc::new(AtomicU64::new(0));
    let clock = Arc::clone(&ticks);
    let cache = MetaCache::with_clock(capacity, Duration::from_nanos(ttl_ns), move || {
        epoch + Duration::from_nanos(clock.load(Ordering::Relaxed))
    });
    (cache, move |ns| ticks.store(ns, Ordering::Relaxed))
}

fn table(schema: &str, name: &str) -> Table {
    Table {
        schema: schema.into(),
        name: name.into(),
        view: false,
    }
}

fn structure(label: &str) -> Structure {
    Structure {
        columns: vec![Column {
            name: label.into(),
            data_type: "text".into(),
            nullable: false,
            pk: 1,
            read_only: false,
        }],
        indexes: vec![Index {
            name: "pk".into(),
            unique: true,
            definition: label.into(),
        }],
    }
}

#[test]
fn rollback_after_exact_expiry_cannot_revive_unread_peers() {
    let (cache, set) = timed_cache(3, 10);
    let t = table("public", "orders");
    set(20);
    cache.insert_databases("a", vec!["shop".into()]);
    cache.insert_tables("a", "shop", vec![t.clone()]);
    cache.insert_structure("a", "shop", &t, structure("id"));
    set(29);
    let held = cache.get_structure("a", "shop", &t).unwrap();
    set(30);
    // The read path expires only its target. Its time applies to every key.
    assert!(cache.get_databases("a").is_none());
    set(5);
    assert!(cache.get_structure("a", "shop", &t).is_none());
    assert_eq!(cache.invalidate_connection("a"), 0);
    assert_eq!(held.columns[0].name, "id");
    assert_eq!(cache.stats(), MetaCacheStats { hits: 1, misses: 2, entries: 0 });
}

#[test]
fn rollback_preserves_elapsed_age_and_new_writes_get_a_full_ttl() {
    let (cache, set) = timed_cache(2, 10);
    set(100);
    cache.insert_databases("a", vec![]);
    set(109);
    assert!(cache.get_databases("a").is_some());
    set(2);
    cache.insert_databases("b", vec![]);
    assert!(cache.get_databases("a").is_some());
    set(3);
    assert_eq!(cache.stats().entries, 1);
    assert!(cache.get_databases("a").is_none());
    set(11);
    assert!(cache.get_databases("b").is_some());
    set(12);
    assert_eq!(cache.invalidate_connection("b"), 0);
    assert_eq!(cache.stats(), MetaCacheStats { hits: 3, misses: 1, entries: 0 });
}

#[test]
fn missing_key_lookup_observes_expiry_even_if_the_next_tick_goes_back() {
    let (cache, set) = timed_cache(1, 1);
    cache.insert_tables("a", "", vec![]);
    set(1);
    assert!(cache.get_databases("absent").is_none());
    set(0);
    assert!(cache.get_tables("a", "").is_none());
    assert_eq!(cache.stats(), MetaCacheStats { hits: 0, misses: 2, entries: 0 });
}

#[test]
fn expired_recent_writes_after_rollback_do_not_evict_a_live_lru() {
    let (cache, set) = timed_cache(3, 10);
    let t = table("public", "orders");
    set(100);
    cache.insert_databases("a", vec![]);
    set(1);
    cache.insert_tables("a", "shop", vec![t.clone()]);
    set(6);
    cache.insert_structure("b", "shop", &t, structure("keep"));
    // Both older entries are now more recently used than the live structure.
    assert!(cache.get_databases("a").is_some());
    assert!(cache.get_tables("a", "shop").is_some());
    set(11);
    cache.insert_databases("c", vec![]);
    assert!(cache.get_structure("b", "shop", &t).is_some());
    assert_eq!(cache.stats().entries, 2);
    assert_eq!(cache.invalidate_connection("a"), 0);
    assert_eq!(cache.invalidate_connection("b"), 1);
    assert_eq!(cache.invalidate_connection("c"), 1);
}

#[test]
fn replacements_at_capacity_refresh_ttl_and_recency_only_for_the_target() {
    let (cache, set) = timed_cache(2, 5);
    cache.insert_databases("a", vec!["old".into()]);
    let held = cache.get_databases("a").unwrap();
    set(1);
    cache.insert_tables("b", "", vec![]);
    set(4);
    for i in 0..64 {
        cache.insert_databases("a", vec![i.to_string()]);
    }
    assert_eq!(cache.stats().entries, 2);
    cache.insert_tables("c", "", vec![]);
    assert!(cache.get_tables("b", "").is_none());
    set(8);
    assert_eq!(cache.get_databases("a").unwrap()[0], "63");
    assert_eq!(held[0], "old");
    set(9);
    cache.insert_databases("a", vec![]);
    assert_eq!(cache.stats().entries, 1);
    assert!(cache.get_databases("a").unwrap().is_empty());
    assert!(cache.get_tables("c", "").is_none());
    assert_eq!(cache.stats(), MetaCacheStats { hits: 3, misses: 2, entries: 1 });
}

#[test]
fn removing_interleaved_entries_preserves_the_remaining_lru_order() {
    let (cache, _) = timed_cache(32, 1);
    let ids = ["remove", "keep"];
    for i in 0..32 {
        cache.insert_tables(ids[i % 2], &i.to_string(), vec![]);
    }
    assert!(cache.get_tables("keep", "1").is_some());
    assert_eq!(cache.invalidate_connection("remove"), 16);
    for i in 0..18 {
        cache.insert_tables("new", &i.to_string(), vec![]);
    }
    // At a fixed tick, the two oldest surviving keys were 3 and 5.
    assert_eq!(cache.stats().entries, 32);
    for i in 0..32 {
        let hit = cache.get_tables(ids[i % 2], &i.to_string()).is_some();
        assert_eq!(hit, i % 2 == 1 && i != 3 && i != 5, "key {i}");
    }
    assert_eq!(cache.invalidate_connection("keep"), 14);
    assert_eq!(cache.invalidate_connection("new"), 18);
    assert_eq!(cache.stats(), MetaCacheStats { hits: 15, misses: 18, entries: 0 });
}

#[test]
fn empty_snapshots_are_distinct_from_a_cold_cache_and_from_each_other() {
    let (cache, _) = timed_cache(3, 1);
    let t = table("", "same");
    assert_eq!(cache.stats(), MetaCacheStats::default());
    assert_eq!(cache.invalidate_connection("id"), 0);
    assert!(cache.get_databases("id").is_none());
    assert!(cache.get_tables("id", "").is_none());
    assert!(cache.get_structure("id", "", &t).is_none());
    cache.insert_databases("id", vec![]);
    cache.insert_tables("id", "", vec![]);
    cache.insert_structure("id", "", &t, Structure::default());
    assert!(cache.get_databases("id").unwrap().is_empty());
    assert!(cache.get_tables("id", "").unwrap().is_empty());
    let snapshot = cache.get_structure("id", "", &t).unwrap();
    assert!(snapshot.columns.is_empty() && snapshot.indexes.is_empty());
    assert_eq!(cache.invalidate_connection("id"), 3);
    assert_eq!(cache.invalidate_connection("id"), 0);
    assert_eq!(cache.stats(), MetaCacheStats { hits: 3, misses: 3, entries: 0 });
}

#[test]
fn prepared_structure_keys_isolate_namesakes_and_preserve_the_original_table() {
    let cases = [
        ("db", "shop", table("销售", "订单")),
        ("DB", "shop", table("销售", "订单")),
        ("db", "Shop", table("销售", "订单")),
        ("db", "shop", table("", "订单")),
        ("db", "shop", table("销售 ", "订单")),
        ("db", "shop", Table { view: true, ..table("销售", "订单") }),
        ("db", "shop", table("销售.旧", "订单")),
        ("db", "shop", table("销售", "旧.订单")),
        ("db:shop", "east", table("销售", "订单")),
        ("db", "shop:east", table("销售", "订单")),
    ];
    let (cache, _) = timed_cache(cases.len(), 1);
    let mut pending = Vec::new();
    for (id, database, original) in &cases {
        let mut request = original.clone();
        pending.push(cache.prepare_insert_structure(id, database, &request).unwrap());
        request.name.clear();
    }
    for (i, publish) in pending.into_iter().enumerate().rev() {
        assert!(publish(Arc::new(structure(&i.to_string()))));
    }
    for (i, (id, database, t)) in cases.iter().enumerate() {
        let snapshot = cache.get_structure(id, database, t).unwrap();
        assert_eq!(snapshot.columns[0].name, i.to_string());
        assert_eq!(snapshot.indexes[0].definition, i.to_string());
    }
    assert_eq!(cache.invalidate_connection("db"), cases.len() - 2);
    assert_eq!(cache.stats().entries, 2);
    assert!(cache.get_structure("DB", "shop", &cases[1].2).is_some());
    assert!(cache.get_structure("db:shop", "east", &cases[8].2).is_some());
}

#[test]
fn registry_edit_delete_and_id_reuse_with_explicit_invalidation() {
    let dir = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(dir.path().join("fake.json"), SessionSecrets::default())
        .unwrap();
    let mut profile = Profile {
        id: "demo".into(),
        name: "Demo".into(),
        driver: Driver::Postgres,
        host: "first.invalid".into(),
        port: 5432,
        user: "example".into(),
        database: "shop".into(),
        tls: true,
            auth_source: String::new(),
            db_index: 0,
            redis: Default::default(),
            timeout_ms: 0,
    };
    let id = "demo";
    registry.save(profile.clone(), None).unwrap();
    let (cache, _) = timed_cache(8, 1);
    let t = table("public", "orders");
    cache.insert_databases(id, vec!["shop".into(), "archive".into()]);
    for db in ["shop", "archive"] {
        cache.insert_tables(id, db, vec![t.clone()]);
        cache.insert_structure(id, db, &t, structure("old"));
    }
    let old = cache.get_structure(id, "shop", &t).unwrap();
    let before_edit = cache.prepare_insert_databases(id).unwrap();
    let neighbor = cache.prepare_insert_tables("demo2", "shop").unwrap();

    // The caller coordinates Registry updates with the cache explicitly.
    profile.host = "second.invalid".into();
    registry.update(profile.clone(), None).unwrap();
    assert_eq!(cache.invalidate_connection(id), 5);
    assert!(cache.get_databases(id).is_none());
    for db in ["shop", "archive"] {
        assert!(cache.get_tables(id, db).is_none());
        assert!(cache.get_structure(id, db, &t).is_none());
    }
    assert!(neighbor(vec![t.clone()].into()));
    cache.insert_tables(id, "shop", vec![t.clone()]);
    let before_delete = cache.prepare_insert_structure(id, "shop", &t).unwrap();
    registry.delete(id).unwrap();
    assert_eq!(cache.invalidate_connection(id), 1);
    assert_eq!(cache.invalidate_connection(id), 0);
    assert!(cache.get_tables(id, "shop").is_none());

    registry.save(profile, None).unwrap();
    let fresh = cache.prepare_insert_structure(id, "shop", &t).unwrap();
    assert!(!before_delete(Arc::new(structure("deleted"))));
    assert!(!before_edit(vec!["previous".into()].into()));
    assert!(fresh(Arc::new(structure("fresh"))));
    let current = cache.get_structure(id, "shop", &t).unwrap();
    assert_eq!(current.columns[0].name, "fresh");
    assert_eq!(old.columns[0].name, "old");
    assert_eq!(cache.get_tables("demo2", "shop").unwrap()[0].name, t.name);
    assert_eq!(cache.stats(), MetaCacheStats { hits: 3, misses: 6, entries: 2 });
}

#[test]
fn invalidation_with_no_live_entries_rejects_all_pending_kinds() {
    let (cache, set) = timed_cache(3, 1);
    let t = table("", "orders");
    cache.insert_databases("a", vec![]);
    let databases = cache.prepare_insert_databases("a").unwrap();
    let tables = cache.prepare_insert_tables("a", "").unwrap();
    let columns = cache.prepare_insert_structure("a", "", &t).unwrap();
    set(1);
    assert_eq!(cache.invalidate_connection("a"), 0);
    assert!(!databases(Arc::from([])));
    assert!(!tables(Arc::from([])));
    assert!(!columns(Arc::new(Structure::default())));
    assert_eq!(cache.stats(), MetaCacheStats::default());
}

#[test]
fn pending_limit_is_separate_and_cancellation_releases_only_its_own_slot() {
    let (cache, _) = timed_cache(1, 1);
    cache.insert_databases("resident", vec![]);
    let first = cache.prepare_insert_tables("a", "shop").unwrap();
    let second = cache.prepare_insert_tables("a", "shop").unwrap();
    drop(first);
    assert!(cache.prepare_insert_databases("other").is_none());
    assert!(cache.get_databases("resident").is_some());
    drop(second);
    let next = cache.prepare_insert_databases("other").unwrap();
    assert_eq!(cache.stats(), MetaCacheStats { hits: 1, misses: 0, entries: 1 });
    assert!(next(Arc::from([])));
    assert!(cache.get_databases("resident").is_none());
    assert!(cache.get_databases("other").unwrap().is_empty());
}

#[test]
fn newest_request_wins_and_direct_writes_supersede_prepared_inserts() {
    let (cache, _) = timed_cache(1, 1);
    let old = cache.prepare_insert_databases("a").unwrap();
    let new = cache.prepare_insert_databases("a").unwrap();
    assert!(!old(vec!["stale".into()].into()));
    let data: Arc<[String]> = vec!["current".into()].into();
    assert!(new(Arc::clone(&data)));
    let held = cache.get_databases("a").unwrap();
    assert!(Arc::ptr_eq(&held, &data));
    let late = cache.prepare_insert_databases("a").unwrap();
    cache.insert_databases("a", vec!["explicit".into()]);
    assert!(!late(Arc::from([])));
    assert_eq!(cache.get_databases("a").unwrap()[0], "explicit");
    assert_eq!(held[0], "current");
    assert_eq!(cache.stats(), MetaCacheStats { hits: 2, misses: 0, entries: 1 });
}

#[test]
fn preparation_does_not_touch_recency_and_ttl_starts_at_publication() {
    let (cache, set) = timed_cache(2, 10);
    cache.insert_tables("a", "one", vec![]);
    cache.insert_tables("a", "two", vec![]);
    let publish = cache.prepare_insert_tables("a", "one").unwrap();
    cache.insert_databases("b", vec![]);
    assert!(cache.get_tables("a", "one").is_none());
    assert!(cache.get_tables("a", "two").is_some());
    set(50);
    let tables: Arc<[Table]> = vec![table("", "fresh")].into();
    assert!(publish(Arc::clone(&tables)));
    set(59);
    let hit = cache.get_tables("a", "one").unwrap();
    assert!(Arc::ptr_eq(&hit, &tables));
    set(60);
    assert!(cache.get_tables("a", "one").is_none());
    assert_eq!(cache.stats(), MetaCacheStats { hits: 2, misses: 2, entries: 0 });
}

#[test]
fn disabled_cache_never_prepares_a_write_or_converts_a_snapshot() {
    struct Unused;
    impl From<Unused> for Arc<Structure> {
        fn from(_: Unused) -> Self {
            panic!("disabled storage must not materialize a snapshot")
        }
    }
    let t = table("", "t");
    for (capacity, ttl) in [(0, 1), (1, 0), (0, 0)] {
        let (cache, _) = timed_cache(capacity, ttl);
        cache.insert_structure("a", "", &t, Unused);
        assert!(cache.prepare_insert_databases("a").is_none());
        assert!(cache.prepare_insert_tables("a", "").is_none());
        assert!(cache.prepare_insert_structure("a", "", &t).is_none());
        assert!(cache.get_structure("a", "", &t).is_none());
        assert_eq!(cache.stats(), MetaCacheStats { hits: 0, misses: 1, entries: 0 });
    }
}

#[test]
fn delayed_driver_result_cannot_overwrite_a_reconnected_snapshot() {
    let (cache, _) = timed_cache(1, 1);
    let t = table("public", "orders");
    cache.insert_structure("a", "shop", &t, structure("before"));
    let held = cache.get_structure("a", "shop", &t).unwrap();
    let publish = cache.prepare_insert_structure("a", "shop", &t).unwrap();
    let fresh = Arc::new(structure("after"));
    thread::scope(|scope| {
        let (resume, wait) = mpsc::channel();
        let worker = scope.spawn(move || {
            wait.recv().unwrap();
            publish(Arc::new(structure("late")))
        });
        assert_eq!(cache.invalidate_connection("a"), 1);
        let next = cache.prepare_insert_structure("a", "shop", &t).unwrap();
        assert!(next(Arc::clone(&fresh)));
        resume.send(()).unwrap();
        assert!(!worker.join().unwrap());
    });
    let current = cache.get_structure("a", "shop", &t).unwrap();
    assert!(Arc::ptr_eq(&current, &fresh));
    assert_eq!(current.indexes[0].definition, "after");
    assert_eq!(held.columns[0].name, "before");
    assert_eq!(cache.stats(), MetaCacheStats { hits: 2, misses: 0, entries: 1 });
}

#[test]
fn racing_publication_and_invalidation_always_leave_the_key_absent() {
    let (cache, _) = timed_cache(2, 1);
    let t = table("public", "orders");
    cache.insert_structure("b", "shop", &t, structure("neighbor"));
    thread::scope(|scope| {
        let (start, requests) = mpsc::sync_channel(0);
        let (finish, counts) = mpsc::channel();
        let shared = &cache;
        scope.spawn(move || {
            for () in requests {
                finish.send(shared.invalidate_connection("a")).unwrap();
            }
        });
        for i in 0..64 {
            let value = Arc::new(structure(&i.to_string()));
            let publish = cache.prepare_insert_structure("a", "shop", &t).unwrap();
            start.send(()).unwrap();
            let stored = publish(Arc::clone(&value));
            if let Some(read) = cache.get_structure("a", "shop", &t) {
                assert!(stored && Arc::ptr_eq(&read, &value));
                assert_eq!(read.columns[0].name, read.indexes[0].definition);
            }
            // Either the write won and was removed, or it lost and was rejected.
            assert_eq!(counts.recv().unwrap(), usize::from(stored));
            assert!(cache.get_structure("a", "shop", &t).is_none());
        }
    });
    let neighbor = cache.get_structure("b", "shop", &t).unwrap();
    assert_eq!(neighbor.columns[0].name, "neighbor");
    let stats = cache.stats();
    assert_eq!(stats.hits + stats.misses, 129);
    assert!(stats.misses >= 64);
    assert_eq!(stats.entries, 1);
}

#[test]
fn disabled_storage_counts_all_reads_without_sampling_the_clock() {
    let t = table("", "");
    for (capacity, ttl) in [(usize::MAX, Duration::ZERO), (0, Duration::MAX)] {
        let cache = MetaCache::with_clock(capacity, ttl, || panic!("no TTL to measure"));
        cache.insert_databases("", vec![]);
        cache.insert_tables("", "", vec![]);
        cache.insert_structure("", "", &t, Structure::default());
        assert!(cache.prepare_insert_databases("").is_none());
        assert!(cache.prepare_insert_tables("", "").is_none());
        assert!(cache.prepare_insert_structure("", "", &t).is_none());
        assert!(cache.get_databases("").is_none());
        assert!(cache.get_tables("", "").is_none());
        assert!(cache.get_structure("", "", &t).is_none());
        assert_eq!(cache.invalidate_connection(""), 0);
        assert_eq!(cache.stats(), MetaCacheStats { hits: 0, misses: 3, entries: 0 });
    }
}

#[test]
fn invalidating_only_pending_requests_needs_no_clock_and_releases_the_slot() {
    let cache = MetaCache::with_clock(1, Duration::MAX, || panic!("no snapshots to age"));
    let stale = cache.prepare_insert_databases("").unwrap();
    assert_eq!(cache.stats(), MetaCacheStats::default());
    assert_eq!(cache.invalidate_connection(""), 0);
    let other = cache.prepare_insert_tables("other", "").unwrap();
    assert!(!stale(Arc::from([])));
    assert!(cache.prepare_insert_databases("").is_none());
    drop(other);
    assert!(cache.prepare_insert_databases("").is_some());
    assert_eq!(cache.stats(), MetaCacheStats::default());
}

// Linux's 64-bit timespec can represent each jump without adding the TTL
// itself to an Instant. Other platforms may have a much smaller clock range.
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
#[test]
fn maximum_ttl_expires_each_write_independently_across_elapsed_overflow() {
    let epoch = Instant::now();
    let tick = Arc::new(std::sync::Mutex::new(epoch));
    let clock = Arc::clone(&tick);
    let cache = MetaCache::with_clock(usize::MAX, Duration::MAX, move || *clock.lock().unwrap());
    let set = |offset: Duration| *tick.lock().unwrap() = epoch + offset;
    let ns = Duration::from_nanos(1);
    let step = Duration::from_secs(1 << 62);
    cache.insert_databases("first", vec![]);
    set(ns);
    cache.insert_databases("second", vec![]);
    set(ns * 2);
    cache.insert_databases("third", vec![]);
    for _ in 0..3 {
        set(step);
        assert_eq!(cache.stats().entries, 3);
        set(Duration::ZERO);
        assert_eq!(cache.stats().entries, 3);
    }
    set(step - ns); // 4 * step - 1 ns = Duration::MAX
    assert!(cache.get_databases("first").is_none());
    assert!(cache.get_databases("second").is_some());
    cache.insert_tables("recent", "", vec![]);
    let publish = cache.prepare_insert_databases("pending").unwrap();

    set(step);
    assert_eq!(cache.stats().entries, 2);
    assert!(cache.get_databases("second").is_none());
    assert!(cache.get_databases("third").is_some());
    assert!(publish(Arc::from([])));
    set(Duration::ZERO);
    assert!(cache.get_databases("third").is_some());
    set(ns);
    assert!(cache.get_databases("third").is_none());
    assert!(cache.get_tables("recent", "").is_some());
    assert!(cache.get_databases("pending").is_some());
    assert_eq!(cache.stats(), MetaCacheStats { hits: 5, misses: 3, entries: 2 });
}

#[test]
fn empty_fields_keep_all_scopes_distinct_and_invalidate_only_the_empty_id() {
    let (cache, _) = timed_cache(5, 1);
    let t = table("", "");
    let view = Table { view: true, ..t.clone() };
    cache.insert_databases("", vec!["".into()]);
    cache.insert_tables("", "", vec![t.clone(), view.clone()]);
    cache.insert_structure("", "", &t, structure("table"));
    cache.insert_structure("", "", &view, structure("view"));
    cache.insert_databases(" ", vec!["space".into()]);
    let stale = cache.prepare_insert_tables("", "").unwrap();
    let keep = cache.prepare_insert_tables(" ", "").unwrap();
    assert_eq!(cache.get_databases("").unwrap()[0], "");
    assert_eq!(cache.get_tables("", "").unwrap().len(), 2);
    assert_eq!(cache.get_structure("", "", &t).unwrap().columns[0].name, "table");
    assert_eq!(cache.get_structure("", "", &view).unwrap().columns[0].name, "view");

    assert_eq!(cache.invalidate_connection(""), 4);
    assert!(!stale(Arc::from([])));
    assert!(keep(Arc::from([])));
    assert!(cache.get_structure("", "", &view).is_none());
    assert_eq!(cache.get_databases(" ").unwrap()[0], "space");
    assert!(cache.get_tables(" ", "").unwrap().is_empty());
    assert_eq!(cache.stats(), MetaCacheStats { hits: 6, misses: 1, entries: 2 });
}

#[test]
fn canonically_equivalent_unicode_spellings_are_distinct_in_each_key_field() {
    let a = "仓库📦é";
    let b = "仓库📦e\u{301}";
    let keys = [
        (a, a, table(a, a)),
        (b, a, table(a, a)),
        (a, b, table(a, a)),
        (a, a, table(b, a)),
        (a, a, table(a, b)),
    ];
    let (cache, _) = timed_cache(keys.len(), 1);
    for (i, (id, db, t)) in keys.iter().enumerate() {
        cache.insert_structure(id, db, t, structure(&i.to_string()));
    }
    let replace = cache.prepare_insert_structure(a, a, &keys[0].2).unwrap();
    assert_eq!(cache.invalidate_connection(b), 1);
    assert!(replace(Arc::new(structure("新"))));
    for (i, (id, db, t)) in keys.iter().enumerate() {
        let current = cache.get_structure(id, db, t);
        match i {
            0 => assert_eq!(current.unwrap().columns[0].name, "新"),
            1 => assert!(current.is_none()),
            _ => assert_eq!(current.unwrap().columns[0].name, i.to_string()),
        }
    }
    assert_eq!(cache.stats(), MetaCacheStats { hits: 4, misses: 1, entries: 4 });
}

#[test]
fn published_replacement_at_capacity_resets_only_its_own_age_after_rollback() {
    let (cache, set) = timed_cache(3, 10);
    let t = table("销售", "明细");
    set(100);
    cache.insert_structure("a", "", &t, structure("old"));
    let held = cache.get_structure("a", "", &t).unwrap();
    cache.insert_databases("b", vec![]);
    cache.insert_tables("peer", "", vec![]);
    let stale = cache.prepare_insert_structure("a", "", &t).unwrap();
    let publish = cache.prepare_insert_structure("a", "", &t).unwrap();
    set(109);
    assert_eq!(cache.stats().entries, 3);
    set(1);
    assert!(publish(Arc::new(structure("new"))));
    assert!(!stale(Arc::new(structure("late"))));
    assert_eq!(cache.stats().entries, 3);
    // No read has promoted the replacement. Its write alone made it MRU.
    cache.insert_tables("c", "", vec![]);
    assert!(cache.get_databases("b").is_none());
    assert_eq!(cache.stats().entries, 3);
    set(2);
    assert!(cache.get_tables("peer", "").is_none());
    set(10);
    let fresh = cache.get_structure("a", "", &t).unwrap();
    assert_eq!(fresh.columns[0].name, "new");
    assert_eq!(held.indexes[0].definition, "old");
    set(0);
    assert!(cache.get_tables("c", "").is_some());
    set(1);
    assert_eq!(cache.invalidate_connection("a"), 0);
    assert_eq!(cache.stats(), MetaCacheStats { hits: 3, misses: 2, entries: 0 });
}

#[test]
fn concurrent_preparations_at_capacity_publish_exactly_one_complete_snapshot() {
    let (cache, _) = timed_cache(1, 1);
    let t = table("销售", "订单");
    let compete = |worker: &str, signal: mpsc::Sender<()>, wait: mpsc::Receiver<()>| {
        let rendezvous = || {
            signal.send(()).unwrap();
            wait.recv().unwrap();
        };
        let mut wins = 0;
        for round in 0..64 {
            let data = Arc::new(structure(&format!("{worker}-{round}")));
            let publish = cache.prepare_insert_structure("", "", &t).unwrap();
            // Both tickets exist before either publishes. The next pair
            // cannot publish until both workers have read this round.
            rendezvous();
            let stored = publish(Arc::clone(&data));
            wins += usize::from(stored);
            rendezvous();
            let read = cache.get_structure("", "", &t).unwrap();
            assert_eq!(Arc::ptr_eq(&read, &data), stored);
            assert_eq!(read.columns[0].name, read.indexes[0].definition);
            assert_eq!(cache.stats().entries, 1);
        }
        wins
    };
    let (left, from_left) = mpsc::channel();
    let (right, from_right) = mpsc::channel();
    let wins = thread::scope(|scope| {
        let peer = scope.spawn(|| compete("left", left, from_right));
        compete("right", right, from_left) + peer.join().unwrap()
    });
    assert_eq!(wins, 64);
    assert_eq!(cache.stats(), MetaCacheStats { hits: 128, misses: 0, entries: 1 });
}
