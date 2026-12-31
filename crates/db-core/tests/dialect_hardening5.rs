use db_core::DatabaseKind::*;
use db_core::{Column, DatabaseKind, DdlColumn, DdlType, Driver, Structure, Table};

const TARGETS: [DatabaseKind; 9] = [
    Dm, KingbaseEs, OpenGauss, GaussDb, OceanBase, TiDb, Mysql, Postgres, Sqlite,
];

fn table(kind: DatabaseKind, name: &str) -> Table {
    let schema = if kind.dialect().metadata_sql().requires_schema {
        "业务"
    } else {
        ""
    };
    Table { schema: schema.into(), name: name.into(), view: false }
}

fn structure(columns: &[(&str, usize)]) -> Structure {
    Structure {
        columns: columns
            .iter()
            .map(|&(name, pk)| Column {
                name: name.into(),
                pk,
                data_type: "BIGINT".into(),
                nullable: false,
                read_only: true,
            })
            .collect(),
        indexes: vec![],
    }
}

#[test]
fn pg_database_lists_resolve_connect_checks_in_the_system_catalog() {
    for kind in [KingbaseEs, OpenGauss, GaussDb, Postgres] {
        let d = kind.dialect();
        for filter in [None, Some("库$1_%")] {
            let q = d.databases_query(filter).unwrap();
            assert_eq!(q.params, filter.as_slice());
            assert!(q.sql.contains("FROM pg_catalog.pg_database"));
            assert!(q.sql.contains("datallowconn AND NOT datistemplate"));
            assert!(q.sql.contains("pg_catalog.has_database_privilege(datname, 'CONNECT')"));
            assert_eq!(q.sql.contains("datname::text = $1"), filter.is_some());
            assert_eq!(Driver::Postgres.count_placeholders(q.sql).unwrap(), q.params.len());
            if filter.is_none() {
                assert_eq!(q.sql, d.metadata_sql().databases);
                assert!(q.sql.ends_with("ORDER BY datname"));
            }
        }
    }
}

#[test]
fn pg_denied_database_lists_use_the_same_builtin_for_result_and_filter() {
    for kind in [KingbaseEs, OpenGauss, GaussDb, Postgres] {
        for filter in [None, Some("当前库")] {
            let q = kind.dialect().databases_query(filter).unwrap();
            let sql = q.on_permission_denied.unwrap();
            let tail = sql.strip_prefix("SELECT pg_catalog.current_database()::text").unwrap();
            let expected = if filter.is_some() {
                "WHERE pg_catalog.current_database()::text = $1"
            } else {
                ""
            };
            assert_eq!(tail.trim(), expected);
            assert_eq!(Driver::Postgres.count_placeholders(sql).unwrap(), q.params.len());
        }
    }
}

#[test]
fn mysql_primary_key_join_excludes_foreign_keys_without_dropping_non_key_columns() {
    for kind in [OceanBase, TiDb, Mysql] {
        let d = kind.dialect();
        let t = d.table_from_metadata("", "同名约束", "TABLE").unwrap();
        let q = d.columns_query(&t).unwrap();
        let (join, scope) = q.sql.split_once("WHERE").unwrap();
        assert!(join.contains("LEFT JOIN information_schema.KEY_COLUMN_USAGE k"));
        assert!(join.contains("k.TABLE_SCHEMA = c.TABLE_SCHEMA AND k.TABLE_NAME = c.TABLE_NAME"));
        assert!(join.contains("k.COLUMN_NAME = c.COLUMN_NAME"));
        assert!(join.contains("k.CONSTRAINT_NAME = 'PRIMARY'"));
        assert!(join.contains("k.REFERENCED_TABLE_NAME IS NULL"), "{kind:?}");
        assert!(join.contains("COALESCE(k.ORDINAL_POSITION, 0)"));
        assert!(scope.contains("c.TABLE_SCHEMA = DATABASE() AND c.TABLE_NAME = ?"));
        assert_eq!(q.params, ["同名约束"]);
    }
}

#[test]
fn mysql_reduced_indexes_do_not_mix_in_a_foreign_key_sharing_the_unique_key_name() {
    for kind in [OceanBase, TiDb, Mysql] {
        let d = kind.dialect();
        let t = d.table_from_metadata("", "同名约束", "TABLE").unwrap();
        let q = d.indexes_query(&t).unwrap();
        let sql = q.on_permission_denied.unwrap();
        assert!(sql.contains("c.CONSTRAINT_SCHEMA = u.CONSTRAINT_SCHEMA"));
        assert!(sql.contains("c.CONSTRAINT_NAME = u.CONSTRAINT_NAME"));
        assert!(sql.contains("c.TABLE_SCHEMA = u.TABLE_SCHEMA AND c.TABLE_NAME = u.TABLE_NAME"));
        assert!(sql.contains("u.REFERENCED_TABLE_NAME IS NULL"), "{kind:?}");
        assert!(sql.contains("c.CONSTRAINT_TYPE IN ('PRIMARY KEY', 'UNIQUE')"));
        assert_eq!(q.params, ["同名约束"]);
        assert_eq!(Driver::Mysql.count_placeholders(sql).unwrap(), 1);
    }
}

#[test]
fn dm_owner_and_table_with_identical_spelling_still_need_two_positional_binds() {
    let d = Dm.dialect();
    let raw = "账\"_%?户";
    let t = d.table_from_metadata(raw, raw, "VIEW").unwrap();
    let list = d.tables_query(Some(raw)).unwrap();
    assert_eq!(list.params, [raw]);
    assert!(list.sql.contains("WHERE OWNER = ?"));
    assert!(list.on_permission_denied.unwrap().contains("WHERE USER = ?"));
    for q in [d.columns_query(&t).unwrap(), d.indexes_query(&t).unwrap()] {
        assert_eq!(q.params, [raw, raw]);
        assert!(std::ptr::eq(q.params[0], t.schema.as_str()));
        assert!(std::ptr::eq(q.params[1], t.name.as_str()));
        for sql in [q.sql, q.on_permission_denied.unwrap()] {
            assert_eq!(sql.matches('?').count(), 2);
            assert!(!sql.contains(raw));
        }
    }
    assert_eq!(d.qualified(&t).unwrap(), r#""账""_%?户"."账""_%?户""#);
}

#[test]
fn adjacent_windows_straddling_32_bit_row_counts_keep_their_full_stride() {
    let s = structure(&[("流水", 2), ("备注", 0), ("租户", 1)]);
    for kind in TARGETS {
        let d = kind.dialect();
        let t = table(kind, "明细");
        // Each first offset fits the narrower integer, but its page end does not.
        for (first, offsets) in [
            (4_303_575, [2_147_483_426_u64, 2_147_483_925]),
            (8_607_149, [4_294_966_852, 4_294_967_351]),
        ] {
            for (page, offset) in [first, first + 1].into_iter().zip(offsets) {
                let normal = d.page_sql(&t, &s, page, 499).unwrap();
                let signed = d.page_sql_signed(&t, &s, i64::from(page), 499).unwrap();
                let compact = d.page_sql_compact(&t, &s, page, 499).unwrap();
                assert_eq!(normal, signed);
                let suffix = match kind {
                    Dm => format!("OFFSET {offset} ROWS FETCH NEXT 499 ROWS ONLY"),
                    _ => format!("LIMIT 499 OFFSET {offset}"),
                };
                let prefix = normal.strip_suffix(&suffix).unwrap();
                if matches!(kind, Mysql | OceanBase | TiDb) {
                    assert!(prefix.ends_with("ORDER BY `租户`, `流水` "));
                    assert_eq!(compact, format!("{prefix}LIMIT {offset}, 499"));
                } else {
                    assert!(prefix.ends_with(r#"ORDER BY "租户", "流水" "#));
                    assert_eq!(compact, normal);
                }
            }
        }
    }
}

#[test]
fn mysql_ordering_compares_the_full_lowercase_expansion_at_the_name_limit() {
    let raw = "İ".repeat(64);
    let expanded = "i\u{307}".repeat(64);
    let distinct = "i\u{307}".repeat(63) + "i";
    for kind in [OceanBase, TiDb, Mysql] {
        let d = kind.dialect();
        let t = table(kind, "T");
        let s = structure(&[(&raw, 1), (&expanded, 0)]);
        // The expanded label is too long to quote, but still matches the key.
        assert!(d.quote_identifier(&expanded).is_err());
        assert!(d.page_sql(&t, &s, 1, 1).is_err());
        assert!(d.page_sql_signed(&t, &s, 2, 500).is_err());
        assert!(d.page_sql_compact(&t, &s, u32::MAX, 500).is_err());
        let other = structure(&[(&distinct, 0), (&raw, 1)]);
        assert_eq!(
            d.page_sql_compact(&t, &other, 1, 1).unwrap(),
            format!("SELECT * FROM `T` ORDER BY `{raw}` LIMIT 1")
        );
    }
}

#[test]
fn fullwidth_sql_punctuation_is_bound_and_quoted_without_compatibility_folding() {
    let raw = "＂＇｀．＊；－－＄１？\"｀`";
    for kind in TARGETS {
        let d = kind.dialect();
        let (quoted, driver) = match kind {
            Mysql | OceanBase | TiDb => ("`＂＇｀．＊；－－＄１？\"｀```", Some(Driver::Mysql)),
            _ => (
                "\"＂＇｀．＊；－－＄１？\"\"｀`\"",
                match kind {
                    Dm => None,
                    Sqlite => Some(Driver::Sqlite),
                    _ => Some(Driver::Postgres),
                },
            ),
        };
        let t = table(kind, raw);
        assert_eq!(d.quote_identifier(raw).unwrap(), quoted);
        assert_eq!(d.columns_query(&t).unwrap().params.last(), Some(&raw));
        let page = d.page_sql(&t, &structure(&[(raw, 1)]), 1, 7).unwrap();
        assert!(page.contains(&format!("{quoted} ORDER BY {quoted} ")), "{kind:?}");
        if let Some(driver) = driver {
            assert_eq!(driver.split_statements(&page).unwrap(), [page.as_str()]);
            assert_eq!(driver.count_placeholders(&page).unwrap(), 0);
        }
        for ascii in [".", "*", ";", "--"] {
            assert!(d.quote_identifier(&format!("{raw}{ascii}")).is_err());
        }
    }
}

#[test]
fn displayed_character_widths_survive_both_ddl_and_parser_boundaries() {
    for kind in TARGETS {
        let d = kind.dialect();
        let (ty, limit) = match kind {
            Dm => ("VARCHAR2", 4_000),
            Mysql | OceanBase | TiDb => ("varchar", 16_383),
            _ => ("character varying", 10_485_760),
        };
        for width in [limit, limit + 1, u64::from(u32::MAX), u64::from(u32::MAX) + 1] {
            let label = format!("{ty}({width})");
            let display = d.column_type_or_text(Some(&label));
            assert!(std::ptr::eq(display, label.as_str()));
            let mapped = DdlType::from_native_or_text(display);
            if let Ok(n) = u32::try_from(width) {
                assert_eq!(mapped, DdlType::VarChar(n));
                let col = DdlColumn::new("标题", mapped);
                assert_eq!(d.create_table_sql(&table(kind, "T"), &[col]).is_ok(), width == limit);
            } else {
                assert_eq!(mapped, DdlType::Text);
            }
        }
    }
}

#[test]
fn control_padding_cannot_turn_a_catalog_type_or_ordering_name_into_a_valid_one() {
    for kind in TARGETS {
        let d = kind.dialect();
        let t = table(kind, "T");
        let native = match kind {
            Dm => "NUMBER(12,2)",
            Mysql | OceanBase | TiDb => "DECIMAL(12,2)",
            _ => "NUMERIC(12,2)",
        };
        for c in ['\t', '\n', '\u{b}', '\u{c}', '\r', '\u{85}', '\u{2028}', '\u{2029}'] {
            for label in [format!("{c}{native}"), format!("{native}{c}")] {
                assert_eq!(label.trim(), native);
                assert_eq!(d.column_type_or_text(Some(&label)), "TEXT");
                assert!(d.page_sql_compact(&t, &structure(&[(&label, 1)]), 1, 1).is_err());
                assert!(d.columns_query(&table(kind, &label)).is_err());
            }
        }
        let padded = format!("\u{a0}{native}\u{3000}");
        assert_eq!(d.column_type_or_text(Some(&padded)), padded);
        assert!(d.quote_identifier(&padded).unwrap().contains(&padded));
    }
}
