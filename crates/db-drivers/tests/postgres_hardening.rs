//! No services. Only invalid connection settings reach run(). Valid endpoints
//! are tested against the private Config builder in pg.rs, without connecting.
use db_core::{Column, DatabaseKind, Driver, Edit, Profile, Protocol, Request, Structure, Table};

const FAKE: &str = "fake-only-口令🧪";

fn profile(host: &str, port: u16) -> Profile {
    Profile {
        id: "fake-pg".into(),
        name: "离线".into(),
        driver: Driver::Postgres,
        host: host.into(),
        port,
        user: "tester".into(),
        database: String::new(),
        tls: false,
            auth_source: String::new(),
            db_index: 0,
            redis: Default::default(),
            timeout_ms: 0,
    }
}

fn rejected(p: &Profile, database: &str, password: &str) -> String {
    let message = db_drivers::run(p, Some(password), database, Request::Databases).unwrap_err();
    assert!(!message.contains(FAKE));
    message
}

#[test]
fn profile_rejects_missing_fields_and_embedded_credentials() {
    for host in [
        "",
        " \t ",
        "postgres://fake.invalid/db",
        &format!("u:{FAKE}@fake.invalid"),
    ] {
        assert!(rejected(&profile(host, 5432), "", FAKE).contains("主机"));
    }
    assert!(rejected(&profile("fake.invalid", 0), "", FAKE).contains("端口"));
    let mut p = profile("fake.invalid", 5432);
    p.user = "　".into();
    assert!(rejected(&p, "", FAKE).contains("用户名"));
}

#[test]
fn direct_driver_rejects_malformed_hosts_before_dns() {
    for host in [
        " fake.invalid",
        "db\nname",
        "db\0name",
        "db　name",
        "db\\name",
        "fake.invalid:5432",
        "fake.invalid?sslmode=require",
        "a.invalid,b.invalid",
        "a..invalid",
        ".invalid",
        "a.invalid..",
        "192.0.2.256",
        "192.0.2.01",
        "2001:db8:::1",
        "[2001:db8::1",
        "[2001:db8::1]:5432",
        "[fake.invalid]",
        "fe80::1%",
        "fe80::1%zone:5432",
        "fe80::1%z%z",
        "fake.invalid%zone",
        &format!("fake.invalid;password={FAKE}"),
    ] {
        let p = profile(host, 5432);
        assert_eq!(rejected(&p, "", FAKE), "主机仅填写单个地址，端口请单独填写");
    }
}

#[test]
fn nul_in_startup_fields_fails_without_echoing_values() {
    let mut p = profile("fake.invalid", 5432);
    let invalid = format!("{FAKE}\0tail");
    let expected = "PostgreSQL 连接参数不能包含空字符";
    assert_eq!(rejected(&p, "", &invalid), expected);
    assert_eq!(rejected(&p, &invalid, FAKE), expected);
    p.database = invalid.clone();
    assert_eq!(rejected(&p, "", FAKE), expected);
    p.database.clear();
    p.user = invalid;
    assert_eq!(rejected(&p, "", FAKE), expected);
}

fn table() -> Table {
    Table {
        schema: r#"业"务🚆"#.into(),
        name: r#"订"单 O'Brien"#.into(),
        view: false,
    }
}

#[test]
fn pg_family_binds_raw_names_and_quotes_each_component() {
    let table = table();
    let target = r#""业""务🚆"."订""单 O'Brien""#;
    assert_eq!(Driver::Postgres.qualified(&table), target);
    for (kind, port) in [
        (DatabaseKind::Postgres, 5432),
        (DatabaseKind::OpenGauss, 5432),
        (DatabaseKind::KingbaseEs, 54321),
        (DatabaseKind::GaussDb, 8000),
    ] {
        let dialect = kind.dialect();
        assert_eq!(dialect.protocol(), Protocol::Postgres);
        assert_eq!(dialect.default_port(), Some(port));
        assert_eq!(dialect.qualified(&table).unwrap(), target);
        for query in [dialect.columns_query(&table), dialect.indexes_query(&table)] {
            let query = query.unwrap();
            assert_eq!(query.params, [table.schema.as_str(), table.name.as_str()]);
            assert!(query.sql.contains("n.nspname::text = $1 AND t.relname::text = $2"));
            assert!(!query.sql.contains(&table.schema) && !query.sql.contains(&table.name));
        }
    }
}

#[test]
fn catalog_scope_and_utf8_limits_apply_to_both_names() {
    let dialect = Driver::Postgres.dialect();
    let limit = "表".repeat(21);
    let mut t = table();
    t.schema = limit.clone();
    t.name = limit.clone();
    assert!(dialect.indexes_query(&t).is_ok());
    for invalid in ["", "　", "a.b", "a\0b", &format!("{limit}x")] {
        let mut bad_schema = table();
        bad_schema.schema = invalid.into();
        let mut bad_table = table();
        bad_table.name = invalid.into();
        for bad in [bad_schema, bad_table] {
            assert!(dialect.indexes_query(&bad).is_err());
        }
    }
}

#[test]
fn browse_and_update_keep_quotes_unicode_and_bound_values() {
    let column = |name: &str, pk| Column {
        name: name.into(),
        data_type: "text".into(),
        nullable: true,
        pk,
        read_only: false,
    };
    let structure = Structure {
        columns: vec![column("键\"号", 1), column("备\"注", 0)],
        indexes: Vec::new(),
    };
    let table = table();
    let driver = Driver::Postgres;
    let page = driver.page_sql(&table, &structure, 2, 10).unwrap();
    assert_eq!(
        page,
        r#"SELECT * FROM "业""务🚆"."订""单 O'Brien" ORDER BY "键""号" LIMIT 10 OFFSET 10"#
    );
    let edit = Edit {
        column: "备\"注".into(),
        value: Some("值'✨".into()),
        keys: [("键\"号".into(), "甲\"乙".into())].into(),
    };
    let (sql, params) = driver.update_sql(&table, &structure, &edit).unwrap();
    assert_eq!(
        sql,
        r#"UPDATE "业""务🚆"."订""单 O'Brien" SET "备""注" = $1 WHERE "键""号" = $2"#
    );
    assert_eq!(params, [Some("值'✨".into()), Some("甲\"乙".into())]);
}
