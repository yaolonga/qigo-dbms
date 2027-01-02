//! Only invalid inputs go through run(). Valid inputs exercise SQL and binding
//! without opening a socket or consulting a local connection registry.
use db_core::{Column, DatabaseKind, Driver, Edit, Profile, Protocol, Request, Result, Structure, Table};
use mysql::{Params, Value};

const FAMILY: [(DatabaseKind, u16); 3] = [
    (DatabaseKind::Mysql, 3306),
    (DatabaseKind::OceanBase, 2881),
    (DatabaseKind::TiDb, 4000),
];

fn profile() -> Profile {
    Profile {
        id: "mysql-test".into(),
        name: "示例".into(),
        driver: Driver::Mysql,
        host: "db.example.invalid".into(),
        port: 3306,
        user: "sample@tenant".into(),
        database: String::new(),
        tls: true,
            auth_source: String::new(),
            db_index: 0,
            redis: Default::default(),
            timeout_ms: 0,
    }
}

fn rejected(p: &Profile, database: &str) -> String {
    let err = db_drivers::run(p, Some("fake-password"), database, Request::Databases)
        .expect_err("invalid inputs must fail before Conn::new");
    assert!(!err.contains("fake-password"));
    assert!(!err.contains("sample@tenant"));
    err
}

#[test]
fn invalid_endpoints_fail_before_connecting_without_echoing_input() {
    let mut p = profile();
    p.port = 0;
    assert!(rejected(&p, "").contains("端口"));
    p.port = 3306;
    for host in [
        " ",
        concat!("mysql", "://sample:", "fake-password", "@db.invalid"),
        "db.invalid:3306",
        "[2001:db8::1]:3306",
        "db.invalid?password=fake-password",
        "db.invalid\0fake-password",
        "db.invalid,other.invalid",
        "192.0.2.999",
    ] {
        p.host = host.into();
        assert!(rejected(&p, "").contains("主机"));
    }
    let mut p = profile();
    p.user = "sample\0fake-password".into();
    assert!(rejected(&p, "").contains("用户名"));
}

#[test]
fn validate_the_selected_database_including_request_overrides() {
    let mut p = profile();
    for invalid in [" ", "假\0fake-password", "库.表", "结尾 ", "库🧪", &"库".repeat(65)] {
        p.database = invalid.into();
        let default_error = rejected(&p, "");
        assert!(default_error.contains("标识符"));
        p.database = "默`认库".into();
        assert_eq!(rejected(&p, invalid), default_error);
    }
}

fn table(name: &str) -> Table {
    Table {
        schema: String::new(),
        name: name.into(),
        view: false,
    }
}

#[test]
fn family_catalogs_use_the_selected_database_and_one_raw_table_parameter() -> Result<()> {
    let target = table("订`单``_%'表");
    for (kind, port) in FAMILY {
        let dialect = kind.dialect();
        assert_eq!(dialect.protocol(), Protocol::Mysql);
        assert_eq!(dialect.default_port(), Some(port));
        let catalog = dialect.metadata_sql();
        assert_eq!(catalog.databases, "SHOW DATABASES");
        assert!(catalog.tables.contains("TABLE_SCHEMA = DATABASE()"));
        assert!(catalog.tables.contains("ORDER BY TABLE_NAME"));
        let columns = dialect.columns_query(&target)?;
        let indexes = dialect.indexes_query(&target)?;
        assert!(columns.sql.contains("ORDER BY c.ORDINAL_POSITION"));
        assert!(columns.sql.contains("k.CONSTRAINT_NAME = 'PRIMARY'"));
        assert!(indexes.sql.contains("ORDER BY INDEX_NAME, SEQ_IN_INDEX"));
        for q in [columns, indexes] {
            assert!(q.sql.contains("TABLE_SCHEMA = DATABASE()"));
            assert!(q.sql.contains("TABLE_NAME = ?"));
            assert_eq!(q.sql.matches('?').count(), 1);
            assert!(!q.sql.contains(&target.name));
            assert_eq!(
                Params::from(q.params),
                Params::Positional(vec![Value::from(target.name.as_str())])
            );
        }
    }
    Ok(())
}

#[test]
fn names_are_checked_before_catalog_queries_and_quote_expansion() -> Result<()> {
    let at_limit = "数`".repeat(32);
    let scoped = Table { schema: "其`他库".into(), ..table("表") };
    for (kind, _) in FAMILY {
        let dialect = kind.dialect();
        let quoted = dialect.quote_identifier(&at_limit)?;
        assert_eq!(quoted, format!("`{}`", "数``".repeat(32)));
        assert_eq!(dialect.columns_query(&table(&at_limit))?.params, [at_limit.as_str()]);
        assert!(dialect.columns_query(&scoped).is_err());
        assert!(dialect.indexes_query(&scoped).is_err());
        for name in ["", " ", "库.表", "表\0名", "表 ", "表🧪", "表;名", &"表".repeat(65)] {
            let t = table(name);
            assert!(dialect.columns_query(&t).is_err());
            assert!(dialect.indexes_query(&t).is_err());
            assert!(dialect.quote_identifier(name).is_err());
        }
    }
    Ok(())
}

#[test]
fn page_count_and_edit_quote_identifiers_once_and_bind_values_in_key_order() -> Result<()> {
    let column = |name: &str, pk| Column {
        name: name.into(),
        data_type: "varchar(64)".into(),
        nullable: pk == 0,
        pk,
        read_only: false,
    };
    let structure = Structure {
        columns: vec![column("次`键", 2), column("首键", 1), column("注``释", 0)],
        indexes: vec![],
    };
    let target = table("订`单");
    for (kind, _) in FAMILY {
        let page = kind.dialect().page_sql(&target, &structure, 2, 10)?;
        assert_eq!(page, "SELECT * FROM `订``单` ORDER BY `首键`, `次``键` LIMIT 10 OFFSET 10");
    }
    let driver = Driver::Mysql;
    assert_eq!(driver.qualified(&target), "`订``单`");
    let edit = Edit {
        column: "注``释".into(),
        value: Some("中文'?`".into()),
        keys: [("次`键".into(), "乙".into()), ("首键".into(), "甲".into())].into(),
    };
    let (sql, params) = driver.update_sql(&target, &structure, &edit)?;
    assert_eq!(sql, "UPDATE `订``单` SET `注````释` = ? WHERE `首键` = ? AND `次``键` = ?");
    assert_eq!(params, [edit.value.clone(), Some("甲".into()), Some("乙".into())]);
    assert!(driver.update_sql(&target, &Structure::default(), &edit).is_err());
    Ok(())
}
