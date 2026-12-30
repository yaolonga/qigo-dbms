use db_core::DatabaseKind::*;
use db_core::{Column, DatabaseKind, Driver, Edit, Profile, Protocol, Structure, Table};

const TARGETS: [(DatabaseKind, &str, Protocol, Option<u16>); 9] = [
    (Mysql, "mysql", Protocol::Mysql, Some(3306)),
    (Postgres, "postgres", Protocol::Postgres, Some(5432)),
    (Sqlite, "sqlite", Protocol::Sqlite, None),
    (Dm, "dm", Protocol::Dm, Some(5236)),
    (KingbaseEs, "kingbasees", Protocol::Postgres, Some(54321)),
    (OpenGauss, "opengauss", Protocol::Postgres, Some(5432)),
    (GaussDb, "gaussdb", Protocol::Postgres, Some(8000)),
    (OceanBase, "oceanbase", Protocol::Mysql, Some(2881)),
    (TiDb, "tidb", Protocol::Mysql, Some(4000)),
];

fn table(schema: &str, name: &str) -> Table {
    Table {
        schema: schema.into(),
        name: name.into(),
        view: false,
    }
}

fn structure() -> Structure {
    let columns = [("id", 2), ("label", 0), ("组织", 1)]
        .into_iter()
        .map(|(name, pk)| Column {
            name: name.into(),
            data_type: "text".into(),
            nullable: false,
            pk,
            read_only: false,
        })
        .collect();
    Structure {
        columns,
        indexes: vec![],
    }
}

#[test]
fn registered_targets_have_stable_ids_endpoints_and_native_type_hints() {
    for (kind, id, protocol, port) in TARGETS {
        assert_eq!(serde_json::to_value(kind).unwrap(), id);
        let decoded = serde_json::from_value::<DatabaseKind>(id.into()).unwrap();
        assert_eq!(decoded, kind);
        let d = kind.dialect();
        assert_eq!(d.protocol(), protocol, "{id}");
        assert_eq!(d.default_port(), port, "{id}");
        let (numeric, binary) = match protocol {
            Protocol::Mysql => ("DECIMAL", "BLOB"),
            Protocol::Postgres => ("numeric", "bytea"),
            Protocol::Sqlite => ("INTEGER", "BLOB"),
            Protocol::Dm => ("NUMBER", "BLOB"),
        };
        assert!(d.type_notes().contains(numeric), "{id}");
        assert!(d.type_notes().contains(binary), "{id}");
    }
    assert!(serde_json::from_str::<DatabaseKind>(r#""unknown""#).is_err());
}

#[test]
fn profiles_keep_only_real_drivers_and_explicit_ports() {
    for (kind, id, _, _) in TARGETS {
        let profile = serde_json::from_value::<Profile>(serde_json::json!({
            "id": "sample", "name": "示例", "driver": id, "host": "db.invalid",
            "port": 12345, "user": "sample", "database": "sample.db", "tls": true
        }));
        if !matches!(kind, Mysql | Postgres | Sqlite) {
            assert!(profile.is_err(), "{id}");
            continue;
        }
        let profile = profile.unwrap();
        profile.validate().unwrap();
        assert_eq!(profile.port, 12345);
        let driver = profile.driver;
        assert_eq!(DatabaseKind::from(driver), kind);
        let t = table("", "order");
        let s = structure();
        assert_eq!(
            driver.page_sql(&t, &s, 2, 10),
            kind.dialect().page_sql(&t, &s, 2, 10)
        );
        assert_eq!(driver.qualified(&t), kind.dialect().qualified(&t).unwrap());
    }
}

#[test]
fn delimiters_are_doubled_inside_each_component() {
    for (kind, id, protocol, _) in TARGETS {
        let d = kind.dialect();
        let (name, quoted, qualified) = if protocol == Protocol::Mysql {
            ("a`b", "`a``b`", "`a``b`.`订单 表`")
        } else {
            ("a\"b", "\"a\"\"b\"", "\"a\"\"b\".\"订单 表\"")
        };
        assert_eq!(d.quote_identifier(name).unwrap(), quoted, "{id}");
        assert_eq!(d.qualified(&table("", name)).unwrap(), quoted, "{id}");
        assert_eq!(d.qualified(&table(name, "订单 表")).unwrap(), qualified, "{id}");
    }
}

#[test]
fn ordered_pages_use_primary_key_positions_and_the_target_syntax() {
    let t = table("业务", "order");
    let s = structure();
    for (kind, id, protocol, _) in TARGETS {
        let expected = match protocol {
            Protocol::Mysql => {
                "SELECT * FROM `业务`.`order` ORDER BY `组织`, `id` LIMIT 25 OFFSET 50"
            }
            Protocol::Dm => concat!(
                r#"SELECT * FROM "业务"."order" ORDER BY "组织", "id" "#,
                "OFFSET 50 ROWS FETCH NEXT 25 ROWS ONLY"
            ),
            Protocol::Postgres | Protocol::Sqlite => {
                r#"SELECT * FROM "业务"."order" ORDER BY "组织", "id" LIMIT 25 OFFSET 50"#
            }
        };
        let actual = kind.dialect().page_sql(&t, &s, 3, 25).unwrap();
        assert_eq!(actual, expected, "{id}");
    }
}

#[test]
fn unordered_pages_check_bounds_and_use_wide_offsets() {
    let t = table("", "t");
    let s = Structure::default();
    for (kind, id, _, _) in TARGETS {
        let d = kind.dialect();
        for (page, size) in [(0, 1), (1, 0), (1, 501), (u32::MAX, u32::MAX)] {
            assert!(d.page_sql(&t, &s, page, size).is_err(), "{id}");
        }
        let first = d.page_sql(&t, &s, 1, 1).unwrap();
        let last = d.page_sql(&t, &s, u32::MAX, 500).unwrap();
        assert!(!first.contains("ORDER BY"), "{id}");
        if kind == Dm {
            assert!(first.ends_with("OFFSET 0 ROWS FETCH NEXT 1 ROWS ONLY"));
            assert!(last.ends_with("OFFSET 2147483647000 ROWS FETCH NEXT 500 ROWS ONLY"));
        } else {
            assert!(first.ends_with("LIMIT 1 OFFSET 0"), "{id}");
            assert!(last.ends_with("LIMIT 500 OFFSET 2147483647000"), "{id}");
        }
    }
}

#[test]
fn metadata_templates_use_native_catalogs_and_binding_order() {
    for (kind, id, protocol, _) in TARGETS {
        let sql = kind.dialect().metadata_sql();
        let sources = match protocol {
            Protocol::Mysql => [
                "SHOW DATABASES",
                "information_schema.TABLES",
                "information_schema.COLUMNS",
                "information_schema.STATISTICS",
            ],
            Protocol::Postgres => [
                "pg_catalog.pg_database",
                "information_schema.tables",
                "pg_catalog.pg_attribute",
                "pg_catalog.pg_index",
            ],
            Protocol::Sqlite => [
                "pragma_database_list",
                "main.sqlite_schema",
                "pragma_table_xinfo",
                "pragma_index_list",
            ],
            Protocol::Dm => ["V$DATABASE", "ALL_OBJECTS", "ALL_TAB_COLUMNS", "ALL_INDEXES"],
        };
        let queries = [sql.databases, sql.tables, sql.columns, sql.indexes];
        for (query, source) in queries.into_iter().zip(sources) {
            assert!(query.contains(source), "{id} {source}");
            assert!(!query.contains(';'), "{id}");
        }
        for query in [sql.databases, sql.tables] {
            assert!(!query.contains('?') && !query.contains("$1"), "{id}");
        }
        for query in [sql.columns, sql.indexes] {
            match protocol {
                Protocol::Postgres => {
                    assert!(query.contains("n.nspname::text = $1 AND t.relname::text = $2"));
                    assert!(!query.contains('?'));
                }
                Protocol::Mysql => {
                    assert!(query.contains("TABLE_SCHEMA = DATABASE()"));
                    assert!(query.contains("TABLE_NAME = ?"));
                    assert_eq!(query.matches('?').count(), 1);
                }
                Protocol::Sqlite => {
                    assert!(query.contains("(?, 'main')"));
                    assert_eq!(query.matches('?').count(), 1);
                }
                Protocol::Dm => {
                    assert!(query.contains("OWNER = ? AND "));
                    assert!(query.contains(".TABLE_NAME = ? ORDER BY"));
                    assert_eq!(query.matches('?').count(), 2);
                }
            }
        }
    }
}

#[test]
fn catalogs_distinguish_primary_keys_and_preserve_column_and_index_order() {
    for (kind, id, protocol, _) in TARGETS {
        let sql = kind.dialect().metadata_sql();
        let (primary, columns, indexes) = match protocol {
            Protocol::Mysql => (
                "k.CONSTRAINT_NAME = 'PRIMARY'",
                "ORDER BY c.ORDINAL_POSITION",
                "ORDER BY INDEX_NAME, SEQ_IN_INDEX",
            ),
            Protocol::Postgres => (
                "c.constraint_type = 'PRIMARY KEY'",
                "ORDER BY a.attnum",
                "pg_catalog.pg_get_indexdef(idx.oid)",
            ),
            Protocol::Sqlite => ("pk, hidden", "ORDER BY cid", "ORDER BY i.name, c.seqno"),
            Protocol::Dm => (
                "c.CONSTRAINT_TYPE = 'P'",
                "ORDER BY t.COLUMN_ID",
                "ORDER BY i.INDEX_NAME, c.COLUMN_POSITION",
            ),
        };
        assert!(sql.columns.contains(primary), "{id}");
        assert!(sql.columns.ends_with(columns), "{id}");
        assert!(sql.indexes.contains(indexes), "{id}");
    }
}

#[test]
fn metadata_binds_names_verbatim_and_rejects_wrong_scope() {
    let scoped = table("财务", "O'Brien");
    let local = table("", "O'Brien");
    for (kind, id, protocol, _) in TARGETS {
        let sql = kind.dialect().metadata_sql();
        if matches!(protocol, Protocol::Postgres | Protocol::Dm) {
            assert_eq!(sql.table_params(&scoped).unwrap(), ["财务", "O'Brien"], "{id}");
            assert!(sql.table_params(&local).is_err(), "{id}");
        } else {
            assert_eq!(sql.table_params(&local).unwrap(), ["O'Brien"], "{id}");
            assert!(sql.table_params(&scoped).is_err(), "{id}");
        }
    }
}

#[test]
fn invalid_names_fail_for_quoting_pagination_and_metadata() {
    for (kind, id, _, _) in TARGETS {
        let d = kind.dialect();
        let sql = d.metadata_sql();
        let schema = if sql.requires_schema { "public" } else { "" };
        for name in [
            "", "  ", "a\0b", "a\nb", "a\tb", "a.b", "*", "a;SELECT 1", "a--b", "a/*b*/",
        ] {
            assert!(d.quote_identifier(name).is_err(), "{id} {name:?}");
            let bad = table(schema, name);
            assert!(sql.table_params(&bad).is_err(), "{id} {name:?}");
            assert!(d.page_sql(&bad, &structure(), 1, 1).is_err(), "{id}");
            if !name.is_empty() {
                let bad = table(name, "t");
                assert!(d.page_sql(&bad, &structure(), 1, 1).is_err(), "{id}");
                assert!(sql.table_params(&bad).is_err(), "{id}");
            }
            let mut s = structure();
            s.columns[0].name = name.into();
            assert!(d.page_sql(&table(schema, "t"), &s, 1, 1).is_err(), "{id}");
        }
    }
}

#[test]
fn legacy_updates_validate_names_but_do_not_filter_bound_data() {
    let t = table("", "t");
    let mut edit = Edit {
        column: "label".into(),
        value: Some("O'Brien; -- 普通数据".into()),
        keys: [("id".into(), "1".into()), ("组织".into(), "杭州".into())].into(),
    };
    for driver in [Driver::Mysql, Driver::Postgres, Driver::Sqlite] {
        let (sql, values) = driver.update_sql(&t, &structure(), &edit).unwrap();
        assert!(!sql.contains("O'Brien"));
        assert_eq!(values[0], edit.value);
        let bad = table("", "t; SELECT 1");
        assert!(driver.update_sql(&bad, &structure(), &edit).is_err());
    }
    let mut s = structure();
    s.columns[1].name = "a.b".into();
    edit.column = "a.b".into();
    assert!(Driver::Postgres.update_sql(&t, &s, &edit).is_err());
    let mut s = structure();
    edit.column = "label".into();
    s.columns[0].name = "id\0".into();
    edit.keys.remove("id");
    edit.keys.insert("id\0".into(), "1".into());
    assert!(Driver::Mysql.update_sql(&t, &s, &edit).is_err());
}
