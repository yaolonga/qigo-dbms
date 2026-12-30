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
fn repeated_mixed_delimiters_are_escaped_once_in_schema_table_and_key() {
    for (kind, id, protocol, _) in TARGETS {
        let d = kind.dialect();
        let t = table("业`\"务", "\"\"订单``");
        let mut s = structure();
        s.columns[2].name = "组\"`织".into();
        let (quoted, ordered) = if protocol == Protocol::Mysql {
            (r#"`业``"务`.`""订单`````"#, r#"ORDER BY `组"``织`, `id`"#)
        } else {
            (r#""业`""务"."""""订单``""#, r#"ORDER BY "组""`织", "id""#)
        };
        assert_eq!(d.qualified(&t).unwrap(), quoted, "{id}");
        let prefix = format!("SELECT * FROM {quoted} {ordered} ");
        assert!(d.page_sql(&t, &s, 1, 1).unwrap().starts_with(&prefix), "{id}");
        let driver = match protocol {
            Protocol::Mysql => Driver::Mysql,
            Protocol::Postgres => Driver::Postgres,
            Protocol::Sqlite => Driver::Sqlite,
            Protocol::Dm => continue,
        };
        assert_eq!(driver.qualified(&t), quoted, "{id}");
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
fn sqlite_page_uses_the_catalogs_main_object_even_with_a_temp_namesake() {
    let d = Sqlite.dialect();
    let s = Structure::default();
    for schema in ["", "main"] {
        let t = table(schema, "订\"单");
        assert_eq!(
            d.page_sql(&t, &s, 2, 1).unwrap(),
            r#"SELECT * FROM "main"."订""单" LIMIT 1 OFFSET 1"#
        );
    }
    // The SQL generator still honors an explicitly qualified relation.
    assert_eq!(
        d.page_sql(&table("temp", "订单"), &s, 1, 5).unwrap(),
        r#"SELECT * FROM "temp"."订单" LIMIT 5 OFFSET 0"#
    );
}

#[test]
fn unordered_pages_check_bounds_and_use_wide_offsets() {
    let t = table("", "t");
    let s = Structure::default();
    for (kind, id, _, _) in TARGETS {
        let d = kind.dialect();
        for (page, size) in [
            (0, 1), (0, 500), (1, 0), (1, 501), (u32::MAX, 501), (u32::MAX, u32::MAX),
        ] {
            assert!(d.page_sql(&t, &s, page, size).is_err(), "{id}");
        }
        let first = d.page_sql(&t, &s, 1, 1).unwrap();
        let wide = d.page_sql(&t, &s, 8_589_936, 500).unwrap();
        let last = d.page_sql(&t, &s, u32::MAX, 500).unwrap();
        assert!(!first.contains("ORDER BY"), "{id}");
        if kind == Dm {
            assert!(first.ends_with("OFFSET 0 ROWS FETCH NEXT 1 ROWS ONLY"));
            assert!(wide.ends_with("OFFSET 4294967500 ROWS FETCH NEXT 500 ROWS ONLY"));
            assert!(last.ends_with("OFFSET 2147483647000 ROWS FETCH NEXT 500 ROWS ONLY"));
        } else {
            assert!(first.ends_with("LIMIT 1 OFFSET 0"), "{id}");
            assert!(wide.ends_with("LIMIT 500 OFFSET 4294967500"), "{id}");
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

fn check_bindings(protocol: Protocol, sql: &str, count: usize) {
    assert!(sql.starts_with("SELECT ") || sql.starts_with("SHOW "), "{sql}");
    assert!(!sql.contains(';'), "{sql}");
    // V$DATABASE is a catalog name, not a numbered parameter.
    let numbered: Vec<_> = sql
        .split('$')
        .skip(1)
        .filter_map(|s| {
            let n = s.bytes().take_while(u8::is_ascii_digit).count();
            (n > 0).then(|| &s[..n])
        })
        .collect();
    if protocol == Protocol::Postgres {
        assert_eq!(numbered, ["1", "2"][..count], "{sql}");
        assert!(!sql.contains('?'), "{sql}");
    } else {
        assert!(numbered.is_empty(), "{sql}");
        assert_eq!(sql.matches('?').count(), count, "{sql}");
    }
}

#[test]
fn query_plans_preserve_unfiltered_catalogs_and_bindings_on_permission_denial() {
    for (kind, id, protocol, _) in TARGETS {
        let d = kind.dialect();
        let catalog = d.metadata_sql();
        let schema = if catalog.requires_schema { "财'务_%?" } else { "" };
        let t = table(schema, "订单'$2?`\"表");
        let params = catalog.table_params(&t).unwrap();
        for (q, original, expected) in [
            (d.databases_query(None).unwrap(), catalog.databases, &[][..]),
            (d.tables_query(None).unwrap(), catalog.tables, &[][..]),
            (d.columns_query(&t).unwrap(), catalog.columns, &params[..]),
            (d.indexes_query(&t).unwrap(), catalog.indexes, &params[..]),
        ] {
            assert_eq!(q.sql, original, "{id}");
            assert_eq!(q.params, expected, "{id}");
            assert_eq!(q.on_permission_denied.is_some(), kind != Sqlite, "{id}");
            assert_ne!(q.on_permission_denied, Some(q.sql), "{id}");
            for sql in [Some(q.sql), q.on_permission_denied].into_iter().flatten() {
                check_bindings(protocol, sql, expected.len());
                for name in expected {
                    assert!(!sql.contains(name), "{id}");
                }
            }
        }
    }
}

#[test]
fn database_and_table_filters_are_exact_and_never_interpolated() {
    for (kind, id, protocol, _) in TARGETS {
        let d = kind.dialect();
        let (scope, db_predicate, table_predicate) = match protocol {
            Protocol::Mysql => ("库'_%?`", "SCHEMA_NAME = ?", "TABLE_SCHEMA = ?"),
            Protocol::Postgres => ("模式'_%$1\"", "datname::text = $1", "table_schema::text = $1"),
            Protocol::Dm => ("所有者'_%?\"", "NAME = ?", "OWNER = ?"),
            Protocol::Sqlite => ("main", "name = ?", "'main' = ?"),
        };
        let db = d.databases_query(Some(scope)).unwrap();
        let tables = d.tables_query(Some(scope)).unwrap();
        assert!(db.sql.contains(db_predicate), "{id}");
        assert!(tables.sql.contains(table_predicate), "{id}");
        for q in [db, tables] {
            assert_eq!(q.params, [scope], "{id}");
            assert_eq!(q.on_permission_denied.is_some(), kind != Sqlite, "{id}");
            for sql in [Some(q.sql), q.on_permission_denied].into_iter().flatten() {
                check_bindings(protocol, sql, 1);
                if kind != Sqlite {
                    assert!(!sql.contains(scope), "{id}");
                }
            }
        }
        if kind != Sqlite {
            let literal = "库' OR '1'='1";
            for query in [d.databases_query(Some(literal)), d.tables_query(Some(literal))] {
                let q = query.unwrap();
                assert_eq!(q.params, [literal]);
                assert!(!q.sql.contains(literal));
                assert!(!q.on_permission_denied.unwrap().contains(literal));
            }
        }
    }
}

#[test]
fn catalog_filters_and_table_lookups_refuse_invalid_or_ambiguous_scopes() {
    for (kind, id, _, _) in TARGETS {
        let d = kind.dialect();
        for invalid in ["", " \u{3000}", "x\0", "a.b", "x;y", "x--", "x/*y*/", "a\nb"] {
            assert!(d.databases_query(Some(invalid)).is_err(), "{id}");
            assert!(d.tables_query(Some(invalid)).is_err(), "{id}");
        }
        let wrong = if d.metadata_sql().requires_schema { "" } else { "other" };
        let t = table(wrong, "订单");
        assert!(d.columns_query(&t).is_err(), "{id}");
        assert!(d.indexes_query(&t).is_err(), "{id}");
        assert!(d.table_from_metadata(wrong, "订单", "VIEW").is_err(), "{id}");
        if kind == Sqlite {
            for invalid in ["temp", "attached", "MAIN"] {
                assert!(d.databases_query(Some(invalid)).is_err());
                assert!(d.tables_query(Some(invalid)).is_err());
            }
        }
    }
}

#[test]
fn decoding_catalog_rows_preserves_names_and_refuses_unknown_object_kinds() {
    for (kind, id, protocol, _) in TARGETS {
        let d = kind.dialect();
        let (schema, base) = match protocol {
            Protocol::Postgres => ("财务", "BASE TABLE"),
            Protocol::Mysql => ("", "BASE TABLE"),
            Protocol::Dm => ("财务", "TABLE"),
            Protocol::Sqlite => ("", "table"),
        };
        let name = "O'Brien`\" 表";
        let t = d.table_from_metadata(schema, name, base).unwrap();
        assert_eq!(t.schema, schema, "{id}");
        assert_eq!(t.name, name, "{id}");
        assert!(!t.view, "{id}");
        for label in ["VIEW", "view", " View  ", "SYSTEM VIEW", "MATERIALIZED VIEW"] {
            let v = d.table_from_metadata(schema, name, label).unwrap();
            assert!(v.view, "{id} {label}");
            assert_eq!(d.columns_query(&t).unwrap().params, d.columns_query(&v).unwrap().params);
            assert!(d.page_sql(&v, &Structure::default(), 1, 5).is_ok());
            let column = db_core::DdlColumn::new("i", db_core::DdlType::Integer);
            assert!(d.create_table_sql(&v, &[column]).is_err());
        }
        for unknown in ["", " ", "INDEX", "SEQUENCE", "VIEW LOG", "NOT A TABLE"] {
            assert!(d.table_from_metadata(schema, name, unknown).is_err(), "{id}");
        }
        assert!(d.table_from_metadata(schema, "a.b", base).is_err(), "{id}");
    }
}

#[test]
fn unmapped_column_types_display_as_text_without_losing_native_type_details() {
    for (kind, id, protocol, _) in TARGETS {
        let d = kind.dialect();
        for missing in [None, Some(""), Some(" \t\u{3000}")] {
            assert_eq!(d.column_type_or_text(missing), "TEXT", "{id}");
        }
        let known = match protocol {
            Protocol::Mysql => ["bigint unsigned", "decimal(30,10)", "longblob"],
            Protocol::Postgres => ["uuid[]", "numeric(30,10)", "bytea"],
            Protocol::Dm => ["VARCHAR2(42)", "NUMBER(30,10)", "BLOB"],
            Protocol::Sqlite => ["INTEGER", "NUMERIC(30,10)", "BLOB"],
        };
        for native in known {
            assert_eq!(d.column_type_or_text(Some(native)), native, "{id}");
        }
    }
}

#[test]
fn denied_listings_stay_in_scope_and_still_distinguish_views() {
    for (kind, id, protocol, _) in TARGETS {
        let d = kind.dialect();
        let scope = if kind == Sqlite { "main" } else { "业务" };
        let db = d.databases_query(Some(scope)).unwrap();
        let tables = d.tables_query(Some(scope)).unwrap();
        let (db_guard, table_guard) = match protocol {
            Protocol::Mysql => {
                assert!(tables.sql.contains("TABLE_SCHEMA = DATABASE()"));
                assert!(tables.sql.contains("TABLE_TYPE"));
                ("DATABASE() = ?", "SHOW FULL TABLES WHERE DATABASE() = ?")
            }
            Protocol::Postgres => {
                assert!(db.sql.contains("has_database_privilege(datname, 'CONNECT')"));
                assert!(tables.sql.contains("table_type"));
                for filter in [None, Some(scope)] {
                    let sql = d.tables_query(filter).unwrap().on_permission_denied.unwrap();
                    assert!(sql.contains("has_schema_privilege(n.oid, 'USAGE')"));
                    assert!(sql.contains("has_table_privilege(t.oid, 'SELECT')"));
                    assert!(sql.contains("t.relkind = 'v' THEN 'VIEW' ELSE 'BASE TABLE'"));
                    assert!(sql.contains("t.relkind IN ('r', 'p', 'v')"));
                }
                ("current_database()::text = $1", "n.nspname::text = $1")
            }
            Protocol::Dm => {
                assert!(tables.sql.contains("OBJECT_TYPE IN ('TABLE', 'VIEW')"));
                let sql = tables.on_permission_denied.unwrap();
                assert!(sql.contains("USER_OBJECTS"));
                assert!(sql.contains("OBJECT_TYPE IN ('TABLE', 'VIEW')"));
                ("SYS_CONTEXT('USERENV', 'DB_NAME') = ?", "USER = ?")
            }
            Protocol::Sqlite => {
                assert!(tables.sql.contains("type IN ('table', 'view')"));
                assert!(db.on_permission_denied.is_none());
                assert!(tables.on_permission_denied.is_none());
                continue;
            }
        };
        assert!(db.on_permission_denied.unwrap().contains(db_guard), "{id}");
        assert!(tables.on_permission_denied.unwrap().contains(table_guard), "{id}");
    }
}

#[test]
fn reduced_columns_never_invent_keys_and_reduced_indexes_keep_scope_and_order() {
    for (kind, id, protocol, _) in TARGETS {
        let d = kind.dialect();
        let schema = if d.metadata_sql().requires_schema { "业务" } else { "" };
        let t = table(schema, "同名表");
        let cols = d.columns_query(&t).unwrap().on_permission_denied;
        let keys = d.indexes_query(&t).unwrap().on_permission_denied;
        if kind == Sqlite {
            assert!(cols.is_none() && keys.is_none());
            continue;
        }
        let (cols, keys) = (cols.unwrap(), keys.unwrap());
        assert!(!cols.contains("JOIN"), "{id}");
        match protocol {
            Protocol::Mysql => {
                assert!(cols.contains("IS_NULLABLE, 0, EXTRA, DATA_TYPE"));
                assert!(cols.contains("TABLE_SCHEMA = DATABASE() AND TABLE_NAME = ?"));
                assert!(cols.ends_with("ORDER BY ORDINAL_POSITION"));
                assert!(keys.contains("u.TABLE_SCHEMA = DATABASE() AND u.TABLE_NAME = ?"));
                assert!(keys.contains("c.TABLE_NAME = u.TABLE_NAME"));
                assert!(keys.contains("CONSTRAINT_TYPE IN ('PRIMARY KEY', 'UNIQUE')"));
                assert!(keys.ends_with("ORDER BY u.CONSTRAINT_NAME, u.ORDINAL_POSITION"));
            }
            Protocol::Postgres => {
                assert!(cols.contains("0::int"));
                assert!(cols.contains("information_schema.columns"));
                assert!(cols.ends_with("ORDER BY ordinal_position"));
                for sql in [cols, keys] {
                    assert!(sql.contains("table_schema::text = $1 AND table_name::text = $2"));
                    assert!(!sql.contains("pg_catalog."));
                }
                assert!(keys.contains("constraint_type IN ('PRIMARY KEY', 'UNIQUE')"));
                assert!(keys.ends_with("ORDER BY constraint_name"));
            }
            Protocol::Dm => {
                assert!(cols.contains("NULLABLE, 0"));
                assert!(cols.contains("USER_TAB_COLUMNS"));
                assert!(cols.contains("USER = ? AND TABLE_NAME = ?"));
                assert!(cols.ends_with("ORDER BY COLUMN_ID"));
                assert!(keys.contains("USER_INDEXES"));
                assert!(keys.contains("USER_IND_COLUMNS"));
                assert!(keys.contains("i.TABLE_OWNER = USER AND i.TABLE_OWNER = ? AND i.TABLE_NAME = ?"));
                assert!(keys.ends_with("ORDER BY i.INDEX_NAME, c.COLUMN_POSITION"));
            }
            Protocol::Sqlite => unreachable!(),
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
