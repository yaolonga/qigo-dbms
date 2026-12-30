use db_core::{Column, Index, MetaCache, MetaCacheStats, Structure, Table};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::{Duration, Instant};

// The clock advances only when the test explicitly adds nanoseconds.
fn timed_cache(capacity: usize, ttl_ns: u64) -> (MetaCache, impl Fn(u64)) {
    let epoch = Instant::now();
    let ticks = Arc::new(AtomicU64::new(0));
    let clock = Arc::clone(&ticks);
    let cache = MetaCache::with_clock(capacity, Duration::from_nanos(ttl_ns), move || {
        epoch + Duration::from_nanos(clock.load(Ordering::Relaxed))
    });
    (cache, move |ns| {
        ticks.fetch_add(ns, Ordering::Relaxed);
    })
}

fn table(schema: &str, name: &str) -> Table {
    Table {
        schema: schema.into(),
        name: name.into(),
        view: false,
    }
}

fn structure(column: &str) -> Structure {
    Structure {
        columns: vec![Column {
            name: column.into(),
            data_type: "integer".into(),
            nullable: false,
            pk: 1,
            read_only: false,
        }],
        indexes: vec![Index {
            name: "pk".into(),
            unique: true,
            definition: column.into(),
        }],
    }
}

#[test]
fn exact_ttl_is_a_miss_even_after_a_recent_hit() {
    let (cache, advance) = timed_cache(1, 10);
    let orders = table("public", "orders");
    assert!(cache.get_structure("a", "shop", &orders).is_none());
    cache.insert_structure("a", "shop", &orders, structure("id"));
    advance(9);
    let snapshot = cache.get_structure("a", "shop", &orders).unwrap();
    assert_eq!(snapshot.columns[0].pk, 1);
    advance(1);
    assert!(cache.get_structure("a", "shop", &orders).is_none());
    assert!(cache.get_structure("a", "shop", &orders).is_none());
    assert_eq!(snapshot.indexes[0].definition, "id");
    assert_eq!(cache.stats(), MetaCacheStats { hits: 1, misses: 3, entries: 0 });
}

#[test]
fn replacement_refreshes_age_and_recency_without_evicting_a_neighbor() {
    let (cache, advance) = timed_cache(2, 10);
    cache.insert_databases("a", vec!["old".into()]);
    cache.insert_databases("b", vec!["keep".into()]);
    advance(4);
    cache.insert_databases("a", vec!["new".into()]);
    assert_eq!(cache.stats().entries, 2);
    cache.insert_databases("c", vec!["other".into()]);
    assert!(cache.get_databases("b").is_none());
    advance(6);
    assert_eq!(cache.get_databases("a").unwrap()[0], "new");
    assert_eq!(cache.get_databases("c").unwrap()[0], "other");
    advance(4);
    assert_eq!(cache.stats(), MetaCacheStats { hits: 2, misses: 1, entries: 0 });
    assert_eq!(cache.invalidate_connection("a"), 0);
}

#[test]
fn lru_tracks_reads_across_metadata_kinds_even_when_the_clock_stands_still() {
    let (cache, _) = timed_cache(3, 1);
    let t = table("", "orders");
    cache.insert_databases("a", vec!["shop".into()]);
    cache.insert_tables("a", "shop", vec![t.clone()]);
    cache.insert_structure("a", "shop", &t, structure("id"));
    // Least to most recent after two hits: tables, structure, databases.
    for _ in 0..2 {
        assert!(cache.get_databases("a").is_some());
    }
    assert!(cache.get_tables("missing", "shop").is_none());
    cache.insert_databases("b", vec![]);
    assert!(cache.get_tables("a", "shop").is_none());
    cache.insert_tables("b", "shop", vec![]);
    assert!(cache.get_structure("a", "shop", &t).is_none());
    assert!(cache.get_databases("a").is_some());
    assert!(cache.get_databases("b").unwrap().is_empty());
    assert!(cache.get_tables("b", "shop").unwrap().is_empty());
    assert_eq!(cache.stats(), MetaCacheStats { hits: 5, misses: 3, entries: 3 });
}

#[test]
fn expired_most_recent_entry_is_reclaimed_before_a_live_lru() {
    let (cache, advance) = timed_cache(2, 10);
    cache.insert_databases("a", vec![]);
    advance(5);
    cache.insert_databases("b", vec![]);
    assert!(cache.get_databases("a").is_some());
    advance(5);
    cache.insert_databases("c", vec![]);
    assert!(cache.get_databases("b").is_some());
    assert!(cache.get_databases("a").is_none());
    assert!(cache.get_databases("c").is_some());
    advance(5);
    assert_eq!(cache.invalidate_connection("b"), 0);
    assert_eq!(cache.stats().entries, 1);
}

#[test]
fn zero_capacity_or_ttl_disables_storage_but_counts_lookups() {
    for (capacity, ttl) in [(0, 10), (10, 0), (0, 0)] {
        let (cache, _) = timed_cache(capacity, ttl);
        let t = table("", "items");
        cache.insert_databases("a", vec![]);
        cache.insert_tables("a", "main", vec![t.clone()]);
        cache.insert_structure("a", "main", &t, structure("id"));
        assert!(cache.get_databases("a").is_none());
        assert!(cache.get_tables("a", "main").is_none());
        assert!(cache.get_structure("a", "main", &t).is_none());
        assert_eq!(cache.stats(), MetaCacheStats { hits: 0, misses: 3, entries: 0 });
    }
}

#[test]
fn maximum_ttl_and_capacity_do_not_require_a_deadline_or_preallocation() {
    let cache = MetaCache::new(usize::MAX, Duration::MAX);
    assert_eq!(cache.stats(), MetaCacheStats::default());
    cache.insert_databases("a", vec!["main".into()]);
    assert_eq!(cache.get_databases("a").unwrap()[0], "main");
}

#[test]
fn structure_keys_preserve_connection_database_schema_name_and_view() {
    let orders = table("销售", "订单");
    let cases = [
        ("a", "shop", orders.clone()),
        ("b", "shop", orders.clone()),
        ("a", "Shop", orders.clone()),
        ("a", "shop", table("", "订单")),
        ("a", "shop", table("销售", "订单归档")),
        ("a", "shop", Table { view: true, ..orders.clone() }),
        ("a:shop", "test", orders.clone()),
        ("a", "shop:test", orders),
        ("a", "shop", table("销售:本地", "订单")),
        ("a", "shop", table("销售", "本地:订单")),
    ];
    let (cache, _) = timed_cache(cases.len(), 1);
    for (i, (id, db, t)) in cases.iter().enumerate() {
        cache.insert_structure(id, db, t, structure(&i.to_string()));
    }
    for (i, (id, db, t)) in cases.iter().enumerate() {
        let snapshot = cache.get_structure(id, db, t).unwrap();
        assert_eq!(snapshot.columns[0].name, i.to_string());
        assert_eq!(snapshot.indexes[0].definition, i.to_string());
    }
    assert_eq!(cache.stats().entries, cases.len());
}

#[test]
fn invalidation_clears_every_scope_for_exactly_one_connection() {
    let (cache, _) = timed_cache(10, 1);
    let t = table("", "items");
    for id in ["db", "db2"] {
        cache.insert_databases(id, vec!["main".into()]);
        for database in ["", "main"] {
            cache.insert_tables(id, database, vec![t.clone()]);
            cache.insert_structure(id, database, &t, structure(id));
        }
    }
    assert_eq!(cache.invalidate_connection("missing"), 0);
    assert_eq!(cache.invalidate_connection("db"), 5);
    assert_eq!(cache.invalidate_connection("db"), 0);
    assert_eq!(cache.stats(), MetaCacheStats { hits: 0, misses: 0, entries: 5 });
    assert!(cache.get_databases("db").is_none());
    assert_eq!(cache.get_databases("db2").unwrap()[0], "main");
    for database in ["", "main"] {
        assert!(cache.get_tables("db", database).is_none());
        assert!(cache.get_structure("db", database, &t).is_none());
        assert_eq!(cache.get_tables("db2", database).unwrap()[0].name, "items");
        let snapshot = cache.get_structure("db2", database, &t).unwrap();
        assert_eq!(snapshot.columns[0].name, "db2");
    }
    cache.insert_structure("db", "main", &t, structure("reconnected"));
    let fresh = cache.get_structure("db", "main", &t).unwrap();
    assert_eq!(fresh.columns[0].name, "reconnected");
    assert_eq!(cache.stats(), MetaCacheStats { hits: 6, misses: 5, entries: 6 });
}

#[test]
fn readers_share_one_snapshot_and_only_one_thread_removes_it() {
    let (cache, _) = timed_cache(1, 1);
    let t = table("public", "items");
    let original = Arc::new(structure("id"));
    cache.insert_structure("a", "shop", &t, Arc::clone(&original));
    let ready = Barrier::new(4);
    let removed = thread::scope(|scope| {
        let mut readers = Vec::new();
        for _ in 0..4 {
            readers.push(scope.spawn(|| {
                let snapshot = cache.get_structure("a", "shop", &t);
                ready.wait();
                let count = cache.invalidate_connection("a");
                assert!(cache.get_structure("a", "shop", &t).is_none());
                let snapshot = snapshot.unwrap();
                assert!(Arc::ptr_eq(&snapshot, &original));
                assert_eq!(snapshot.columns[0].name, "id");
                count
            }));
        }
        readers.into_iter().map(|r| r.join().unwrap()).sum::<usize>()
    });
    assert_eq!(removed, 1);
    assert_eq!(cache.stats(), MetaCacheStats { hits: 4, misses: 4, entries: 0 });
}

#[test]
fn concurrent_replacements_keep_columns_and_indexes_consistent() {
    let (cache, _) = timed_cache(1, 1);
    let cache = Arc::new(cache);
    let start = Arc::new(Barrier::new(4));
    let mut workers = Vec::new();
    for worker in 0..4 {
        let cache = Arc::clone(&cache);
        let start = Arc::clone(&start);
        workers.push(thread::spawn(move || {
            let t = table("public", "items");
            start.wait();
            for round in 0..64 {
                let name = format!("{worker}-{round}");
                cache.insert_structure("a", "shop", &t, structure(&name));
                let snapshot = cache.get_structure("a", "shop", &t).unwrap();
                // Any worker may have published the latest structure.
                assert_eq!(snapshot.columns[0].name, snapshot.indexes[0].definition);
            }
        }));
    }
    for worker in workers {
        worker.join().unwrap();
    }
    assert_eq!(cache.stats(), MetaCacheStats { hits: 256, misses: 0, entries: 1 });
}
