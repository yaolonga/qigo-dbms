use db_core::DatabaseKind::*;
use db_core::{
    Column, DatabaseKind, DdlColumn, DdlType, Driver, Edit, Protocol, Request, Structure, Table,
};
use serde_json::json;

const TARGETS: [DatabaseKind; 9] = [
    Mysql, Postgres, Sqlite, Dm, KingbaseEs, OpenGauss, GaussDb, OceanBase, TiDb,
];

fn table(schema: &str, name: &str) -> Table {
    Table {
        schema: schema.into(),
        name: name.into(),
        view: false,
    }
}

fn structure(key: &str) -> Structure {
    Structure {
        columns: [("id", 2), ("备注", 0), (key, 1)]
            .into_iter()
            .map(|(name, pk)| Column {
                name: name.into(),
                data_type: "text".into(),
                nullable: false,
                pk,
                read_only: false,
            })
            .collect(),
        indexes: vec![],
    }
}

// The last character is the active delimiter. Its escaped copy must not
// count towards the limit. Each component can independently reach the limit.
fn at_limit(kind: DatabaseKind) -> (String, String) {
    let (prefix, q) = match kind {
        Mysql | OceanBase | TiDb => ("界".repeat(63), '`'),
        Postgres | KingbaseEs | OpenGauss | GaussDb => ("界".repeat(20) + "ab", '"'),
        Dm => ("界".repeat(42) + "a", '"'),
        Sqlite => ("界".repeat(85), '"'),
    };
    (format!("{prefix}{q}"), format!("{q}{prefix}{q}{q}{q}"))
}

#[test]
fn canonical_ids_select_the_established_protocol_and_paging_syntax() {
    let t = table("", "订单");
    for (id, kind, protocol) in [
        ("mysql", Mysql, Protocol::Mysql),
        ("postgres", Postgres, Protocol::Postgres),
        ("sqlite", Sqlite, Protocol::Sqlite),
        ("dm", Dm, Protocol::Dm),
        ("kingbasees", KingbaseEs, Protocol::Postgres),
        ("opengauss", OpenGauss, Protocol::Postgres),
        ("gaussdb", GaussDb, Protocol::Postgres),
        ("oceanbase", OceanBase, Protocol::Mysql),
        ("tidb", TiDb, Protocol::Mysql),
    ] {
        let parsed = id.parse::<DatabaseKind>().unwrap();
        assert_eq!(parsed, kind);
        assert_eq!(serde_json::to_value(parsed).unwrap(), id);
        let d = parsed.dialect();
        assert_eq!(d.protocol(), protocol);
        let sql = d.page_sql_signed(&t, &Structure::default(), 3, 7).unwrap();
        let expected = match protocol {
            Protocol::Mysql => "SELECT * FROM `订单` LIMIT 7 OFFSET 14",
            Protocol::Postgres => r#"SELECT * FROM "订单" LIMIT 7 OFFSET 14"#,
            Protocol::Sqlite => r#"SELECT * FROM "main"."订单" LIMIT 7 OFFSET 14"#,
            Protocol::Dm => r#"SELECT * FROM "订单" OFFSET 14 ROWS FETCH NEXT 7 ROWS ONLY"#,
        };
        assert_eq!(sql, expected, "{id}");
    }
}

#[test]
fn unknown_dialect_ids_do_not_fall_back_to_a_driver_or_compatibility_mode() {
    for id in [
        "", " ", "未知", "DM", "kingbase", "openGauss", "postgresql", "sqlite3",
        "oceanbase-oracle", "mysql ", " dm", "tidb\0", "mysql.dm", "ｍysql",
    ] {
        let err = id.parse::<DatabaseKind>().unwrap_err();
        assert_eq!(err, "不支持的数据库方言", "{id:?}");
        assert!(serde_json::from_value::<DatabaseKind>(json!(id)).is_err());
        assert!(serde_json::from_value::<Driver>(json!(id)).is_err());
    }
    for kind in [Dm, KingbaseEs, OpenGauss, GaussDb, OceanBase, TiDb] {
        assert!(serde_json::from_value::<Driver>(json!(kind)).is_err());
    }
}

#[test]
fn exact_kind_ids_reject_hidden_characters_and_unknown_json_values() {
    for kind in TARGETS {
        let id = serde_json::to_value(kind).unwrap();
        let id = id.as_str().unwrap();
        for invalid in [
            format!("\u{feff}{id}"),
            format!("{id}\u{200b}"),
            format!("{id}\n"),
        ] {
            assert_eq!(invalid.parse::<DatabaseKind>().unwrap_err(), "不支持的数据库方言");
            assert!(serde_json::from_value::<DatabaseKind>(json!(invalid)).is_err());
        }
    }
    for value in [
        json!(null),
        json!(false),
        json!(0),
        json!(["dm"]),
        json!({"unknown": null}),
    ] {
        assert!(serde_json::from_value::<DatabaseKind>(value).is_err());
    }
    let long = "x".repeat(1 << 20);
    assert_eq!(long.parse::<DatabaseKind>().unwrap_err(), "不支持的数据库方言");
}

// An empty schema denotes an unqualified table. A supplied, blank component
// must never turn into an omitted schema, a missing filter or an empty key.
const BLANK_NAMES: &[&str] = &[
    "",
    "\u{a0}\u{3000}",
    "\u{200b}",
    "\u{200c}",
    "\u{200d}",
    "\u{2060}",
    "\u{feff}",
    "\u{3000}\u{200b} \u{feff}",
];

#[test]
fn blank_components_cannot_be_quoted_or_used_for_ordering() {
    let t = table("", "select");
    for kind in TARGETS {
        let d = kind.dialect();
        assert!(d.qualified(&t).is_ok());
        for &blank in BLANK_NAMES {
            assert!(d.quote_identifier(blank).is_err(), "{kind:?} {blank:?}");
            assert!(d.qualified(&table("", blank)).is_err());
            if !blank.is_empty() {
                assert!(d.qualified(&table(blank, "select")).is_err());
            }
            // Fail the second key after the first has already been quoted.
            let mut s = structure("order");
            s.columns[0].name = blank.into();
            assert!(d.page_sql(&t, &s, 1, 10).is_err());
            assert!(d.page_sql_signed(&t, &s, 1, 10).is_err());
        }
    }
}

#[test]
fn blank_catalog_names_cannot_widen_scope_or_select_an_object() {
    for kind in TARGETS {
        let d = kind.dialect();
        let scoped = d.metadata_sql().requires_schema;
        let schema = if scoped { "业务" } else { "" };
        assert!(d.databases_query(None).unwrap().params.is_empty());
        assert!(d.tables_query(None).unwrap().params.is_empty());
        for &blank in BLANK_NAMES {
            let target = table(schema, blank);
            assert!(d.columns_query(&target).is_err(), "{kind:?} {blank:?}");
            assert!(d.indexes_query(&target).is_err());
            assert!(d.table_from_metadata(schema, blank, "TABLE").is_err());
            assert!(d.databases_query(Some(blank)).is_err());
            assert!(d.tables_query(Some(blank)).is_err());
            if scoped {
                let target = table(blank, "订单");
                assert!(d.columns_query(&target).is_err());
                assert!(d.indexes_query(&target).is_err());
                assert!(d.table_from_metadata(blank, "订单", "VIEW").is_err());
            }
        }
    }
}

#[test]
fn blank_ddl_names_fail_but_legacy_escaping_is_unchanged() {
    for kind in TARGETS {
        let d = kind.dialect();
        for &blank in BLANK_NAMES {
            let column = DdlColumn::new(blank, DdlType::Integer);
            assert!(
                d.create_table_sql(&table("", "t"), &[column]).is_err(),
                "{kind:?} {blank:?}"
            );
        }
    }
    for driver in [Driver::Mysql, Driver::Postgres, Driver::Sqlite] {
        let q = driver.dialect().quote_char();
        for &blank in BLANK_NAMES {
            assert_eq!(driver.quote(blank), format!("{q}{blank}{q}"));
            assert_eq!(driver.qualified(&table("", blank)), driver.quote(blank));
        }
    }
}

#[test]
fn blank_update_values_remain_bindable_but_blank_column_names_fail() {
    let t = table("", "order");
    for driver in [Driver::Mysql, Driver::Postgres, Driver::Sqlite] {
        for &blank in BLANK_NAMES {
            let mut s = structure("group");
            let mut edit = Edit {
                column: "备注".into(),
                value: Some(blank.into()),
                keys: [("group".into(), blank.into()), ("id".into(), "7".into())].into(),
            };
            let (_, params) = driver.update_sql(&t, &s, &edit).unwrap();
            assert_eq!(params, [Some(blank.into()), Some(blank.into()), Some("7".into())]);
            s.columns[1].name = blank.into();
            edit.column = blank.into();
            assert!(driver.update_sql(&t, &s, &edit).is_err(), "{driver:?} {blank:?}");
        }
    }
}

#[test]
fn embedded_joiners_stay_in_the_quoted_name_and_the_raw_binding() {
    let name = "名\u{200b}\u{200c}\u{200d}e\u{301}\u{2060}\u{feff}称";
    for kind in TARGETS {
        let d = kind.dialect();
        let schema = if d.metadata_sql().requires_schema {
            "业务"
        } else {
            ""
        };
        let t = d.table_from_metadata(schema, name, "VIEW").unwrap();
        let q = match kind {
            Mysql | OceanBase | TiDb => '`',
            _ => '"',
        };
        assert_eq!(d.quote_identifier(name).unwrap(), format!("{q}{name}{q}"));
        assert_eq!(d.columns_query(&t).unwrap().params.last(), Some(&name));
        assert_eq!(d.indexes_query(&t).unwrap().params.last(), Some(&name));
    }
}

#[test]
fn reserved_words_from_catalogs_are_quoted_only_when_rendering_sql() {
    for kind in TARGETS {
        let d = kind.dialect();
        let (schema, expected) = match kind {
            Mysql | OceanBase | TiDb => ("", "SELECT * FROM `select` LIMIT 1 OFFSET 0"),
            Postgres | KingbaseEs | OpenGauss | GaussDb => {
                ("from", r#"SELECT * FROM "from"."select" LIMIT 1 OFFSET 0"#)
            }
            Dm => (
                "from",
                r#"SELECT * FROM "from"."select" OFFSET 0 ROWS FETCH NEXT 1 ROWS ONLY"#,
            ),
            Sqlite => ("", r#"SELECT * FROM "main"."select" LIMIT 1 OFFSET 0"#),
        };
        let t = d.table_from_metadata(schema, "select", "VIEW").unwrap();
        let params: &[&str] = if schema.is_empty() {
            &["select"]
        } else {
            &["from", "select"]
        };
        assert_eq!(d.columns_query(&t).unwrap().params, params);
        assert_eq!(d.indexes_query(&t).unwrap().params, params);
        let sql = d.page_sql_signed(&t, &Structure::default(), 1, 1).unwrap();
        assert_eq!(sql, expected, "{kind:?}");
    }
}

#[test]
fn reserved_key_names_cannot_change_the_order_or_the_pagination_clause() {
    let t = table("select", "Order");
    let mut s = structure("group");
    s.columns[0].name = "offset".into();
    // The offset is exactly 2^32, so narrowing would silently select page one.
    for kind in TARGETS {
        let expected = match kind {
            Mysql | OceanBase | TiDb => concat!(
                "SELECT * FROM `select`.`Order` ORDER BY `group`, `offset` ",
                "LIMIT 256 OFFSET 4294967296"
            ),
            Dm => concat!(
                r#"SELECT * FROM "select"."Order" ORDER BY "group", "offset" "#,
                "OFFSET 4294967296 ROWS FETCH NEXT 256 ROWS ONLY"
            ),
            Postgres | KingbaseEs | OpenGauss | GaussDb | Sqlite => concat!(
                r#"SELECT * FROM "select"."Order" ORDER BY "group", "offset" "#,
                "LIMIT 256 OFFSET 4294967296"
            ),
        };
        let d = kind.dialect();
        assert_eq!(d.page_sql(&t, &s, 16_777_217, 256).unwrap(), expected, "{kind:?}");
        assert_eq!(d.page_sql_signed(&t, &s, 16_777_217, 256).unwrap(), expected, "{kind:?}");
    }
}

#[test]
fn delimiter_only_names_expand_in_full_at_the_raw_length_limit() {
    for kind in TARGETS {
        let (delimiter, limit) = match kind {
            Mysql | OceanBase | TiDb => ("`", 64),
            Postgres | KingbaseEs | OpenGauss | GaussDb => ("\"", 63),
            Dm => ("\"", 128),
            Sqlite => ("\"", 256),
        };
        let d = kind.dialect();
        let name = delimiter.repeat(limit);
        let escaped = delimiter.repeat(2 * limit + 2);
        assert_eq!(d.quote_identifier(&name).unwrap(), escaped, "{kind:?}");
        assert!(d.quote_identifier(&(name + delimiter)).is_err(), "{kind:?}");
    }
}

#[test]
fn limits_count_raw_characters_or_utf8_bytes_per_component() {
    for kind in TARGETS {
        let d = kind.dialect();
        let (name, quoted) = at_limit(kind);
        let target = table(&name, &name);
        assert_eq!(d.quote_identifier(&name).unwrap(), quoted, "{kind:?}");
        let sql = d.page_sql(&target, &structure(&name), 1, 1).unwrap();
        let prefix = format!("SELECT * FROM {quoted}.{quoted} ORDER BY {quoted}, ");
        assert!(sql.starts_with(&prefix), "{kind:?} {sql}");

        let long = format!("{name}x");
        let err = d.quote_identifier(&long).expect_err("oversized name");
        assert!(err.contains("标识符") && !err.contains(&name), "{kind:?}");
        for bad in [table("", &long), table(&long, "t")] {
            assert!(d.qualified(&bad).is_err(), "{kind:?}");
            assert!(d.page_sql(&bad, &Structure::default(), 1, 1).is_err());
        }
        assert!(d.page_sql(&target, &structure(&long), 1, 1).is_err());
    }
}

#[test]
fn multibyte_names_are_never_truncated_or_normalized() {
    for kind in TARGETS {
        let d = kind.dialect();
        let decomposed = "e\u{301}";
        assert_ne!(
            d.quote_identifier("é").unwrap(),
            d.quote_identifier(decomposed).unwrap()
        );
        let name = " 单'据``\"\"e\u{301}";
        let expected = match kind {
            Mysql | TiDb | OceanBase => "` 单'据````\"\"e\u{301}`",
            _ => "\" 单'据``\"\"\"\"e\u{301}\"",
        };
        assert_eq!(d.quote_identifier(name).unwrap(), expected, "{kind:?}");
        if matches!(kind, Mysql | TiDb | OceanBase) {
            assert!(d.quote_identifier("表\u{ffff}").is_ok());
            assert!(d.quote_identifier("表\u{10000}").is_err());
            assert!(d.quote_identifier("表 ").is_err());
            assert!(d.quote_identifier(&decomposed.repeat(32)).is_ok());
            assert!(d.quote_identifier(&decomposed.repeat(33)).is_err());
        } else {
            assert_eq!(d.quote_identifier("表𠀀 ").unwrap(), "\"表𠀀 \"");
            let (name, _) = at_limit(kind);
            let prefix = "x".repeat(name.len() - 4);
            assert!(d.quote_identifier(&format!("{prefix}𠀀")).is_ok());
            assert!(d.quote_identifier(&format!("{prefix}x𠀀")).is_err());
        }
    }
}

#[test]
fn ddl_and_quoted_names_agree_at_the_limit_and_one_past_it() {
    for kind in TARGETS {
        let d = kind.dialect();
        let (name, quoted) = at_limit(kind);
        let target = table("", &name);
        let column = DdlColumn::new(&name, DdlType::Integer);
        let sql = d.create_table_sql(&target, &[column]).unwrap();
        assert!(sql.starts_with(&format!("CREATE TABLE {quoted} ({quoted} ")));
        let long = format!("{name}x");
        let bad = DdlColumn::new(&long, DdlType::Integer);
        assert!(d.create_table_sql(&target, &[bad]).is_err(), "{kind:?}");
        let valid = DdlColumn::new("id", DdlType::Integer);
        assert!(d.create_table_sql(&table("", &long), &[valid]).is_err());
    }
}

#[test]
fn oversized_runs_of_quotes_are_rejected_without_echoing_the_name() {
    let quotes = "`\"".repeat(1 << 19);
    for kind in TARGETS {
        let d = kind.dialect();
        for err in [
            d.quote_identifier(&quotes).unwrap_err(),
            d.table_from_metadata("业务", &quotes, "TABLE").unwrap_err(),
            d.tables_query(Some(&quotes)).unwrap_err(),
        ] {
            assert!(err.contains("标识符") && !err.contains("`\""), "{kind:?}");
        }
    }
}

#[test]
fn quotes_do_not_hide_invalid_name_components() {
    for kind in TARGETS {
        let d = kind.dialect();
        let q = d.quote_char();
        for invalid in ["\0", "\u{85}", ".", "*", ";", "--", "/* */"] {
            let name = format!("表{q}{invalid}{q}名");
            let target = table("", &name);
            assert!(d.quote_identifier(&name).is_err(), "{kind:?} {invalid:?}");
            assert!(d.page_sql_signed(&target, &Structure::default(), 1, 1).is_err());
            assert!(d.tables_query(Some(&name)).is_err());
        }
    }
}

#[test]
fn legacy_escaping_stays_infallible_while_driver_pages_check_each_name() {
    for driver in [Driver::Mysql, Driver::Postgres, Driver::Sqlite] {
        let (name, quoted) = at_limit(driver.into());
        let q = driver.dialect().quote_char();
        let long = format!("{name}{q}");
        let expected = format!("{quoted}{q}{q}");
        let target = table("", &long);
        assert_eq!(driver.quote(&long), expected);
        assert_eq!(driver.qualified(&target), expected);
        assert!(driver.page_sql(&target, &Structure::default(), 1, 1).is_err());
    }
}

#[test]
fn catalog_names_share_bounds_and_are_bound_without_sql_escaping() {
    for kind in TARGETS {
        let d = kind.dialect();
        let (name, _) = at_limit(kind);
        let long = format!("{name}x");
        let scoped = d.metadata_sql().requires_schema;
        let schema = if scoped { name.as_str() } else { "" };
        let valid = d.table_from_metadata(schema, &name, "TABLE").unwrap();
        let expected = if scoped {
            vec![schema, name.as_str()]
        } else {
            vec![name.as_str()]
        };
        for query in [d.columns_query(&valid), d.indexes_query(&valid)] {
            assert_eq!(query.unwrap().params, expected, "{kind:?}");
        }
        if kind != Sqlite {
            for query in [d.databases_query(Some(&name)), d.tables_query(Some(&name))] {
                assert_eq!(query.unwrap().params, [name.as_str()]);
            }
        }
        assert!(d.databases_query(Some(&long)).is_err(), "{kind:?}");
        assert!(d.tables_query(Some(&long)).is_err(), "{kind:?}");
        for bad in [table(schema, &long), table(&long, &name)] {
            assert!(d.columns_query(&bad).is_err(), "{kind:?}");
            assert!(d.indexes_query(&bad).is_err(), "{kind:?}");
            assert!(d.table_from_metadata(&bad.schema, &bad.name, "VIEW").is_err());
        }
    }
}

#[test]
fn driver_updates_limit_identifiers_but_preserve_long_bound_values() {
    for driver in [Driver::Mysql, Driver::Postgres, Driver::Sqlite] {
        let (key, _) = at_limit(driver.into());
        let target = table("", &key);
        let value = "假数据'`\"𠀀".repeat(1024);
        let mut edit = Edit {
            column: "备注".into(),
            value: Some(value.clone()),
            keys: [(key.clone(), value.clone()), ("id".into(), "7".into())].into(),
        };
        let mut s = structure(&key);
        let (sql, params) = driver.update_sql(&target, &s, &edit).unwrap();
        assert_eq!(params, [Some(value.clone()), Some(value), Some("7".into())]);
        assert!(!sql.contains("假数据"));
        s.columns[1].name = format!("{key}x");
        edit.column = s.columns[1].name.clone();
        assert!(driver.update_sql(&target, &s, &edit).is_err(), "{driver:?}");
    }
}

#[test]
fn browse_rejects_negative_and_out_of_range_numbers_before_unsigned_conversion() {
    for invalid in [json!(-1), json!(i64::MIN), json!(1_u64 << 32), json!(u64::MAX)] {
        for field in ["page", "size"] {
            let mut request = json!({
                "kind": "browse", "table": table("", "示例"), "page": 1, "size": 1,
            });
            request[field] = invalid.clone();
            assert!(serde_json::from_value::<Request>(request).is_err(), "{field} {invalid}");
        }
    }
}

#[test]
fn browse_validates_zero_and_large_pages_after_deserialization() {
    for (page, size) in [(0, 1), (1, 0), (1, 501), (1, u32::MAX), (u32::MAX, 500)] {
        let request = json!({
            "kind": "browse", "table": table("", "示例"), "page": page, "size": size,
        });
        let Request::Browse { table, page, size } = serde_json::from_value(request).unwrap() else {
            panic!("expected browse");
        };
        for kind in TARGETS {
            let result = kind.dialect().page_sql(&table, &Structure::default(), page, size);
            if page == u32::MAX {
                let suffix = match kind {
                    Dm => "OFFSET 2147483647000 ROWS FETCH NEXT 500 ROWS ONLY",
                    _ => "LIMIT 500 OFFSET 2147483647000",
                };
                assert!(result.unwrap().ends_with(suffix), "{kind:?}");
            } else {
                assert!(result.is_err(), "{kind:?} {page} {size}");
            }
        }
    }
}

#[test]
fn signed_pages_reject_negatives_and_values_that_would_wrap_to_valid_u32s() {
    let t = table("", "订单");
    let s = Structure::default();
    for kind in TARGETS {
        let d = kind.dialect();
        for bad in [i64::MIN, 1 - (1_i64 << 32), -1, 0, 1 << 32, (1 << 32) + 1, i64::MAX] {
            assert!(d.page_sql_signed(&t, &s, bad, 1).is_err(), "{kind:?} {bad}");
            assert!(d.page_sql_signed(&t, &s, 1, bad).is_err(), "{kind:?} {bad}");
        }
        for bad in [501, i64::from(u32::MAX)] {
            assert!(d.page_sql_signed(&t, &s, 1, bad).is_err(), "{kind:?} {bad}");
        }
    }
}

#[test]
fn signed_pages_keep_wide_offsets_for_every_allowed_size() {
    let t = table("", "订单");
    let s = structure("单号");
    for kind in TARGETS {
        let d = kind.dialect();
        for size in 1..=500 {
            let page = i64::from(u32::MAX);
            let offset = (page - 1) * size;
            let suffix = match kind {
                Dm => format!("OFFSET {offset} ROWS FETCH NEXT {size} ROWS ONLY"),
                _ => format!("LIMIT {size} OFFSET {offset}"),
            };
            let sql = d.page_sql_signed(&t, &s, page, size).unwrap();
            assert!(sql.ends_with(&suffix), "{kind:?} {size}");
        }
    }
}
