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
        auth_source: String::new(),
        db_index: 0,
        redis: Default::default(),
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
    // Exercise the same cursor, parameter binding, savepoints and DDL that
    // the desktop wizard uses. The database is unique to this test process.
    use db_transfer::{ExportPlan, Format, ImportPlan};
    let mut plan = ImportPlan {
        format: Format::Csv,
        table: Some(t.clone()),
        mapping: vec![Some("note".into()), Some("id".into())],
        skip: true,
        confirmed: false,
    };
    let mut input = &b"note,id\nO'Brien\\;x,2\nduplicate,2\nlast,3"[..];
    let report = db_drivers::transfer::import(&p, None, &name, &plan, &mut input, |_| {}).unwrap();
    assert_eq!((report.rows, report.skipped), (2, 1));
    let dump = ExportPlan {
        format: Format::Sql,
        tables: vec![t.clone()],
        limit: 100,
        batch: 2,
        ddl: true,
        data: true,
    };
    run(
        &name,
        query("ALTER TABLE sample ADD COLUMN twice BIGINT GENERATED ALWAYS AS (id*2) STORED"),
    );
    let mut bytes = vec![];
    let report = db_drivers::transfer::export(&p, None, &name, &dump, &mut bytes, |_| {}).unwrap();
    assert_eq!(report.rows, 3);
    run(&name, query("DROP TABLE sample"));
    plan.format = Format::Sql;
    plan.confirmed = true;
    db_drivers::transfer::import(&p, None, &name, &plan, &mut bytes.as_slice(), |_| {}).unwrap();
    let rows = browse();
    assert_eq!(rows.total, Some(3));
    assert_eq!(rows.rows[0][2].as_deref(), Some("O'Brien\\;x"));
    assert_eq!(rows.rows[0][3].as_deref(), Some("4"));
    assert_eq!(rows.rows[2][1].as_deref(), Some("8.50"));
    run(
        &name,
        query("CREATE TABLE child (child_id BIGINT PRIMARY KEY, parent_id BIGINT,
               FOREIGN KEY(parent_id) REFERENCES sample(id))"),
    );
    let Response::Grid(keys) = run(&name, Request::ForeignKeys { offset: 0 }) else {
        panic!()
    };
    let schema = t.schema.as_str();
    let key = &keys.rows[0];
    assert_eq!(key[0].as_deref(), Some(schema));
    assert_eq!(key[1].as_deref(), Some("child"));
    assert_eq!(key[3].as_deref(), Some("parent_id"));
    assert_eq!(key[4].as_deref(), Some(schema));
    assert_eq!(key[5].as_deref(), Some("sample"));
    assert_eq!(key[6].as_deref(), Some("id"));
    assert_eq!(key[7].as_deref(), Some("0"));
    run(
        &name,
        query("CREATE UNIQUE INDEX child_parent ON child(parent_id)"),
    );
    let Response::Grid(keys) = run(&name, Request::ForeignKeys { offset: 0 }) else {
        panic!()
    };
    assert_eq!(keys.rows[0][7].as_deref(), Some("1"));
    run(&name, query("INSERT INTO child VALUES (1,2)"));
    let select = serde_json::json!({
        "kind":"runSelect", "plan":{
            "from":t, "limit":10,
            "columns":[{"field":{"table":0,"name":"id"}},{"field":{"table":1,"name":"child_id"}}],
            "joins":[{"table":{"schema":schema,"name":"child","view":false},"left":false,
                "on":[{"source":{"table":0,"name":"id"},"column":"parent_id"}]}],
            "groups":[{"any":false,"rules":[{"field":{"table":0,"name":"note"},"op":"eq","value":"O'Brien\\;x"},
                {"field":{"table":1,"name":"child_id"},"op":"ge","value":"1"}]}]
        }
    });
    let Response::Grid(data) = run(&name, serde_json::from_value(select).unwrap()) else {
        panic!()
    };
    assert_eq!(data.rows, vec![vec![Some("2".into()), Some("1".into())]]);
    let force = if driver == Driver::Postgres {
        " WITH (FORCE)"
    } else {
        ""
    };
    run(initial, query(&format!("DROP DATABASE {name}{force}")));
}
