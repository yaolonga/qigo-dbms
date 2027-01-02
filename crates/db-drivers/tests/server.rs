//! Opt-in smoke tests for disposable local servers with passwordless loopback auth.
use db_core::*;

#[test]
#[ignore = "requires an isolated MySQL test instance"]
fn mysql() {
    exercise(Driver::Mysql, "root", "mysql", "QIGO_TEST_MYSQL_PORT");
}

#[test]
#[ignore = "requires an isolated PostgreSQL test instance"]
fn postgres() {
    exercise(Driver::Postgres, "dbtest", "postgres", "QIGO_TEST_PG_PORT");
}

fn exercise(driver: Driver, user: &str, initial: &str, port_env: &str) {
    let p = Profile {
        id: "test".into(),
        name: "test".into(),
        host: "127.0.0.1".into(),
        port: std::env::var(port_env).expect("test port").parse().unwrap(),
        driver,
        user: user.into(),
        database: initial.into(),
        tls: false,
            db_index: 0,
            timeout_ms: 0,
    };
    let name = format!("qigo_test_{}", std::process::id());
    let run = |db: &str, r| db_drivers::run(&p, None, db, r).unwrap();
    let query = |sql: &str| Request::Query { sql: sql.into() };
    run(initial, query(&format!("CREATE DATABASE {name}")));
    assert!(matches!(run(initial, Request::Databases),Response::Databases(d) if d.contains(&name)));
    run(&name,query("CREATE TABLE sample (id BIGINT PRIMARY KEY, value DECIMAL(12,2), note VARCHAR(32) UNIQUE)"));
    run(
        &name,
        query("INSERT INTO sample VALUES (9007199254740993,1.25,'杭州')"),
    );
    let Response::Tables(tables) = run(&name, Request::Tables) else {
        panic!()
    };
    let t = tables.into_iter().find(|t| t.name == "sample").unwrap();
    let browse = || {
        let Response::Grid(g) = run(
            &name,
            Request::Browse {
                table: t.clone(),
                page: 1,
                size: 10,
            },
        ) else {
            panic!()
        };
        g
    };
    let g = browse();
    assert_eq!(g.total, Some(1));
    assert_eq!(g.rows[0][0].as_deref(), Some("9007199254740993"));
    let s = g.structure.unwrap();
    assert_eq!(s.keys().len(), 1);
    assert!(s.indexes.len() >= 2);
    for (column, value) in [("value", Some("8.50".into())), ("note", None)] {
        run(
            &name,
            Request::Update {
                table: t.clone(),
                edit: Edit {
                    column: column.into(),
                    value,
                    keys: [("id".into(), "9007199254740993".into())].into(),
                },
            },
        );
    }
    assert_eq!(browse().rows[0][1..], [Some("8.50".into()), None]);
    run(initial, query(&format!("DROP DATABASE {name}")));
}
