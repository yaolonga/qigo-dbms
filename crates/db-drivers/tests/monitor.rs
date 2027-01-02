//! The service tests require disposable, passwordless loopback instances.
use db_core::{Driver, MonitorReport, Profile, Request, Response, StopAction, StopTarget};
use db_drivers::run;
use serde_json::json;

fn profile(driver: Driver, port: u16) -> Profile {
    serde_json::from_value(json!({
        "id":"monitor","name":"monitor","driver":driver,"host":"127.0.0.1","port":port,"tls":false,
        "database":if driver==Driver::Mysql{"mysql"}else{"postgres"},
        "user":if driver==Driver::Mysql{"root"}else{"dbtest"}
    }))
    .unwrap()
}
fn read(p: &Profile) -> MonitorReport {
    let Response::Monitor(r) = run(p, None, "", Request::Monitor).unwrap() else {
        panic!()
    };
    r
}
#[test]
fn sqlite_file_statistics_and_no_kill() {
    let dir = tempfile::tempdir().unwrap();
    let mut p = profile(Driver::Sqlite, 0);
    p.database = dir.path().join("monitor.db").to_str().unwrap().into();
    run(
        &p,
        None,
        "",
        Request::Query {
            sql: "CREATE TABLE t(id INTEGER PRIMARY KEY)".into(),
        },
    )
    .unwrap();
    let report = read(&p);
    assert_eq!(report.metrics.len(), 5);
    assert!(report.metrics[1].1.parse::<u32>().unwrap() >= 2);
    assert!(report.warnings[0].contains("嵌入式"));
    assert!(run(
        &p,
        None,
        "",
        Request::StopSession {
            target: StopTarget {
                action: StopAction::Terminate,
                confirmed: true,
                row: vec![]
            }
        }
    )
    .is_err());
}
#[test]
fn no_network_before_confirmation() {
    for driver in [Driver::Mysql, Driver::Postgres] {
        let p = profile(driver, 1);
        let err = run(
            &p,
            None,
            "",
            Request::StopSession {
                target: StopTarget {
                    action: StopAction::Cancel,
                    confirmed: false,
                    row: vec![],
                },
            },
        )
        .unwrap_err();
        assert!(err.contains("确认"));
    }
}
#[test]
#[ignore = "requires isolated MySQL 8 with performance_schema or slow log to TABLE"]
fn live_mysql_monitor() {
    use mysql::{prelude::Queryable, Conn, OptsBuilder};
    use std::{thread, time::Duration};
    let p = profile(
        Driver::Mysql,
        std::env::var("QIGO_TEST_MYSQL_PORT")
            .unwrap()
            .parse()
            .unwrap(),
    );
    let r = read(&p);
    assert!(r.queries.is_some() && r.transactions.is_some(), "{r:?}");
    assert_eq!(r.locks.columns.len(), 5, "{r:?}");
    assert!(!r.source.is_empty(), "{r:?}");
    if let Ok(source) = std::env::var("QIGO_EXPECT_SLOW_SOURCE") {
        assert!(r.source.contains(&source), "{r:?}");
    }
    let connect = || {
        Conn::new(
            OptsBuilder::default()
                .ip_or_hostname(Some("127.0.0.1"))
                .tcp_port(p.port)
                .user(Some("root"))
                .prefer_socket(false),
        )
        .unwrap()
    };
    for action in [StopAction::Cancel, StopAction::Terminate] {
        let mut conn = connect();
        let id = conn.connection_id().to_string();
        let task = thread::spawn(move || {
            let _ = conn.query_drop("SELECT SLEEP(15) AS qigo_monitor_wait");
            conn.query_drop("SELECT 1").is_ok()
        });
        let row = (0..50)
            .find_map(|_| {
                thread::sleep(Duration::from_millis(80));
                read(&p).sessions.rows.into_iter().find(|r| {
                    r[0].as_ref() == Some(&id)
                        && r[5]
                            .as_deref()
                            .is_some_and(|s| s.contains("qigo_monitor_wait"))
                })
            })
            .expect("missing test session");
        run(
            &p,
            None,
            "",
            Request::StopSession {
                target: StopTarget {
                    action,
                    confirmed: true,
                    row,
                },
            },
        )
        .unwrap();
        assert_eq!(task.join().unwrap(), action == StopAction::Cancel);
    }

    // Fill the entire normal per-key SQL pool. Monitoring and cancellation
    // must make progress while all four user queries are still executing.
    let tasks: Vec<_> = (0..4)
        .map(|i| {
            let p = p.clone();
            thread::spawn(move || {
                run(
                    &p,
                    None,
                    "",
                    Request::Query {
                        sql: format!("SELECT SLEEP(10) AS qigo_pool_{i}"),
                    },
                )
            })
        })
        .collect();
    let rows = (0..40)
        .find_map(|_| {
            thread::sleep(Duration::from_millis(80));
            let busy: Vec<_> = read(&p)
                .sessions
                .rows
                .into_iter()
                .filter(|r| {
                    r[5].as_deref()
                        .is_some_and(|s| s.starts_with("SELECT SLEEP(10) AS qigo_pool_"))
                })
                .collect();
            (busy.len() == 4).then_some(busy)
        })
        .expect("cannot monitor a saturated pool");
    for row in rows {
        run(
            &p,
            None,
            "",
            Request::StopSession {
                target: StopTarget {
                    action: StopAction::Cancel,
                    confirmed: true,
                    row,
                },
            },
        )
        .unwrap();
    }
    for task in tasks {
        let _ = task.join().unwrap();
    }

    let db = format!("qigo_wait_{}", std::process::id());
    let mut holder = connect();
    let mut waiter = connect();
    holder.query_drop(format!("CREATE DATABASE {db}")).unwrap();
    holder
        .query_drop(format!(
            "CREATE TABLE {db}.items (id INT PRIMARY KEY, n INT) ENGINE=InnoDB"
        ))
        .unwrap();
    holder
        .query_drop(format!("INSERT INTO {db}.items VALUES(1,1)"))
        .unwrap();
    holder.query_drop("START TRANSACTION").unwrap();
    let update = format!("UPDATE {db}.items SET n=n+1 WHERE id=1");
    holder.query_drop(&update).unwrap();
    let blocked = waiter.connection_id().to_string();
    let blocker = holder.connection_id().to_string();
    let task = thread::spawn(move || waiter.query_drop(update));
    let seen = (0..30).any(|_| {
        thread::sleep(Duration::from_millis(100));
        read(&p)
            .locks
            .rows
            .iter()
            .any(|r| r[0].as_ref() == Some(&blocked) && r[1].as_ref() == Some(&blocker))
    });
    holder.query_drop("ROLLBACK").unwrap();
    task.join().unwrap().unwrap();
    holder.query_drop(format!("DROP DATABASE {db}")).unwrap();
    assert!(seen, "did not observe the expected InnoDB lock wait");
}
#[test]
#[ignore = "requires an isolated PostgreSQL protocol instance"]
fn live_pg_monitor() {
    let p = profile(
        Driver::Postgres,
        std::env::var("QIGO_TEST_PG_PORT").unwrap().parse().unwrap(),
    );
    let r = read(&p);
    assert!(r.transactions.is_some(), "{r:?}");
    assert_eq!(r.sessions.columns.len(), 7, "{r:?}");
    assert_eq!(r.locks.columns.len(), 5, "{r:?}");
    if std::env::var_os("QIGO_EXPECT_PG_STATEMENTS").is_some() {
        assert!(!r.slow.rows.is_empty(), "{r:?}");
    } else {
        assert!(
            r.warnings.iter().any(|s| s.contains("CREATE EXTENSION")),
            "{r:?}"
        );
    }
}
