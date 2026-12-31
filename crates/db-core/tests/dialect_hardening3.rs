use db_core::DatabaseKind::*;
use db_core::{Column, DatabaseKind, Driver, Structure, Table};

const TARGETS: [DatabaseKind; 9] = [
    Dm, KingbaseEs, OpenGauss, GaussDb, OceanBase, TiDb, Mysql, Postgres, Sqlite,
];

fn table(schema: &str, name: &str) -> Table {
    Table {
        schema: schema.into(),
        name: name.into(),
        view: false,
    }
}

fn structure(columns: &[(&str, usize)]) -> Structure {
    Structure {
        columns: columns
            .iter()
            .map(|&(name, pk)| Column {
                name: name.into(),
                data_type: "INT".into(),
                nullable: false,
                pk,
                read_only: true,
            })
            .collect(),
        indexes: vec![],
    }
}

#[test]
fn pg_table_lists_exclude_the_literal_toast_prefix_in_both_plans() {
    for kind in [KingbaseEs, OpenGauss, GaussDb, Postgres] {
        let d = kind.dialect();
        // A bare LIKE underscore would also discard these user schemas.
        for scope in [None, Some("pgXtoast"), Some("pg中toast_42")] {
            let query = d.tables_query(scope).unwrap();
            assert_eq!(query.params, scope.as_slice(), "{kind:?}");
            let fallback = query.on_permission_denied.unwrap();
            for (sql, field) in [(query.sql, "table_schema"), (fallback, "n.nspname")] {
                assert!(
                    sql.contains(&format!("{field} NOT LIKE 'pg!_toast%' ESCAPE '!'")),
                    "{kind:?} {sql}"
                );
                assert!(!sql.contains("'pg_toast%'"));
                assert!(sql.contains("NOT IN ('pg_catalog', 'information_schema')"));
                assert_eq!(sql.contains(&format!("{field}::text = $1")), scope.is_some());
            }
        }
    }
}

#[test]
fn catalog_plans_match_the_compatible_lexers_and_preserve_parameter_like_names() {
    for kind in TARGETS {
        // There is no DM lexer. Check its positional templates directly.
        let lexer = match kind {
            Mysql | OceanBase | TiDb => Some(Driver::Mysql),
            Postgres | KingbaseEs | OpenGauss | GaussDb => Some(Driver::Postgres),
            Sqlite => Some(Driver::Sqlite),
            Dm => None,
        };
        let d = kind.dialect();
        let scope = if kind == Sqlite { "main" } else { "范围'_%$2?!" };
        let schema = if d.metadata_sql().requires_schema { scope } else { "" };
        let name = "表\u{fe0f}`\"$1?:列@id";
        let t = d.table_from_metadata(schema, name, "VIEW").unwrap();
        let object = if schema.is_empty() { vec![name] } else { vec![schema, name] };
        for (query, expected) in [
            (d.databases_query(None).unwrap(), vec![]),
            (d.databases_query(Some(scope)).unwrap(), vec![scope]),
            (d.tables_query(None).unwrap(), vec![]),
            (d.tables_query(Some(scope)).unwrap(), vec![scope]),
            (d.columns_query(&t).unwrap(), object.clone()),
            (d.indexes_query(&t).unwrap(), object),
        ] {
            assert_eq!(query.params, expected, "{kind:?}");
            for sql in [Some(query.sql), query.on_permission_denied].into_iter().flatten() {
                assert!(!sql.contains(name));
                if let Some(driver) = lexer {
                    assert_eq!(driver.split_statements(sql).unwrap(), [sql], "{kind:?}");
                    assert_eq!(driver.count_placeholders(sql).unwrap(), expected.len(), "{kind:?}");
                } else {
                    assert_eq!(sql.matches('?').count(), expected.len());
                    assert!(!sql.contains(';'));
                }
            }
        }
        if let Some(driver) = lexer {
            let sql = d.page_sql_compact(&t, &structure(&[("键?$2:列", 1)]), 2, 1).unwrap();
            assert_eq!(driver.split_statements(&sql).unwrap(), [sql.as_str()]);
            assert_eq!(driver.count_placeholders(&sql).unwrap(), 0);
        }
    }
}

#[test]
fn catalog_kinds_require_whole_words_without_embedded_controls_or_lookalikes() {
    let oversized = "TABLE".repeat(210_000);
    for kind in TARGETS {
        let d = kind.dialect();
        let schema = if d.metadata_sql().requires_schema { "S" } else { "" };
        for bad in [
            "\u{422}\u{410}BLE", "ＴＡＢＬＥ", "TAB\u{200d}LE", "BASE\u{a0}TABLE", "VIEW\0",
            "SYSTEM\nVIEW", "TABLE\u{feff}", &oversized,
        ] {
            let err = d.table_from_metadata(schema, "T", bad).unwrap_err();
            assert_eq!(err, "不支持的目录对象类型");
        }
        for (label, view) in [
            ("\u{3000}BaSe TaBlE\u{a0}", false),
            ("  SyStEm ViEw\t", true),
            ("\tMaTeRiAlIzEd vIeW ", true),
        ] {
            assert_eq!(d.table_from_metadata(schema, "T", label).unwrap().view, view);
        }
    }
}

#[test]
fn pages_refuse_gaps_repeated_ordinals_and_extreme_key_positions() {
    let t = table("", "订单");
    for kind in TARGETS {
        let d = kind.dialect();
        for (a, b) in [(0, 2), (1, 3), (1, 1), (2, 2), (usize::MAX, 1)] {
            let s = structure(&[("甲", a), ("乙", b)]);
            assert!(d.page_sql(&t, &s, 1, 1).is_err(), "{kind:?} {a} {b}");
            assert!(d.page_sql_signed(&t, &s, 2, 3).is_err());
            assert!(d.page_sql_compact(&t, &s, u32::MAX, 500).is_err());
        }
    }
}

#[test]
fn repeated_ordering_columns_follow_quoted_name_comparison_rules() {
    let t = table("", "订单");
    for kind in TARGETS {
        let d = kind.dialect();
        let mysql = matches!(kind, Mysql | OceanBase | TiDb);
        for (a, b, collision) in [
            ("序号", "序号", true),
            ("Id", "id", mysql || kind == Sqlite),
            ("É", "é", mysql),
            ("é", "e\u{301}", false),
        ] {
            let s = structure(&[(a, 2), (b, 1)]);
            assert_eq!(d.page_sql(&t, &s, 2, 1).is_err(), collision, "{kind:?} {a} {b}");
            assert_eq!(d.page_sql_compact(&t, &s, 1, 1).is_err(), collision);
        }
    }
}

#[test]
fn compact_pages_keep_key_order_across_signed_and_unsigned_32_bit_offsets() {
    let t = table("业务", "单据");
    // Only ordering columns participate. An unrelated label may be repeated.
    let s = structure(&[("号", 2), ("备注", 0), ("备注", 0), ("户", 1)]);
    for kind in TARGETS {
        let d = kind.dialect();
        let mysql = matches!(kind, Mysql | OceanBase | TiDb);
        let prefix = if mysql {
            "SELECT * FROM `业务`.`单据` ORDER BY `户`, `号`"
        } else {
            r#"SELECT * FROM "业务"."单据" ORDER BY "户", "号""#
        };
        for (page, size, offset) in [
            (2_147_483_648, 1, 2_147_483_647_u64),
            (2_147_483_649, 1, 2_147_483_648),
            (1_431_655_766, 3, 4_294_967_295),
            (2_147_483_649, 2, 4_294_967_296),
            (2_147_483_650, 2, 4_294_967_298),
        ] {
            let suffix = match kind {
                Dm => format!("OFFSET {offset} ROWS FETCH NEXT {size} ROWS ONLY"),
                Mysql | OceanBase | TiDb => format!("LIMIT {offset}, {size}"),
                _ => format!("LIMIT {size} OFFSET {offset}"),
            };
            let sql = d.page_sql_compact(&t, &s, page, size).unwrap();
            assert_eq!(sql, format!("{prefix} {suffix}"), "{kind:?}");
        }
    }
}

#[test]
fn default_ignorable_characters_cannot_supply_a_required_name() {
    for kind in TARGETS {
        let d = kind.dialect();
        let schema = if d.metadata_sql().requires_schema { "S" } else { "" };
        for blank in [
            "\u{ad}", "\u{34f}", "\u{115f}\u{1160}", "\u{17b4}\u{17b5}",
            "\u{180b}\u{180e}\u{180f}", "\u{2061}\u{2065}\u{206f}", "\u{3164}",
            "\u{fe00}\u{fe0f}", "\u{ffa0}", "\u{fff0}\u{fff8}", "\u{1bca0}\u{1bca3}",
            "\u{1d173}\u{1d17a}", "\u{e0001}\u{e007f}\u{e0100}\u{e0fff}",
            "\u{3000}\u{feff}\u{2066}\u{fe0f}\u{200d}\u{2069}",
        ] {
            assert!(d.quote_identifier(blank).is_err(), "{kind:?} {blank:?}");
            assert!(d.qualified(&table(blank, "T")).is_err());
            assert!(d.databases_query(Some(blank)).is_err());
            assert!(d.tables_query(Some(blank)).is_err());
            for bad in [table(schema, blank), table(blank, "T")] {
                assert!(d.columns_query(&bad).is_err());
                assert!(d.indexes_query(&bad).is_err());
                assert!(d.table_from_metadata(&bad.schema, &bad.name, "VIEW").is_err());
            }
            let s = structure(&[("id", 1), (blank, 2)]);
            assert!(d.page_sql_compact(&table(schema, "T"), &s, 2, 7).is_err());
        }
    }
}

#[test]
fn visible_variants_are_bound_verbatim_and_count_toward_the_raw_name_limit() {
    for kind in TARGETS {
        let d = kind.dialect();
        let (prefix, selector, q) = match kind {
            Mysql | OceanBase | TiDb => ("界".repeat(62), "\u{fe0f}", '`'),
            Postgres | KingbaseEs | OpenGauss | GaussDb => ("a".repeat(55) + "界", "\u{e0100}", '"'),
            Dm => ("界".repeat(41), "\u{e0100}", '"'),
            Sqlite => ("a".repeat(248) + "界", "\u{e0100}", '"'),
        };
        let name = format!("{prefix}{selector}{q}");
        let quoted = format!("{q}{prefix}{selector}{q}{q}{q}");
        assert_eq!(d.quote_identifier(&name).unwrap(), quoted, "{kind:?}");
        let schema = if d.metadata_sql().requires_schema { name.as_str() } else { "" };
        let t = d.table_from_metadata(schema, &name, "TABLE").unwrap();
        for query in [d.columns_query(&t).unwrap(), d.indexes_query(&t).unwrap()] {
            assert_eq!(query.params.last(), Some(&name.as_str()));
        }
        let too_long = format!("{name}a");
        assert!(d.quote_identifier(&too_long).is_err());
        assert!(d.columns_query(&table(schema, &too_long)).is_err());
        assert!(d.page_sql(&t, &structure(&[(&too_long, 1)]), 1, 1).is_err());
    }
}

#[test]
fn invisible_or_multiline_type_labels_use_the_display_fallback() {
    for kind in TARGETS {
        let d = kind.dialect();
        for label in [
            "\u{2066}\u{200d}\u{fe0f}\u{2069} ",
            "\u{feff}\u{3000}\u{e0100}",
            "NUMBER(3,\n2)",
            "TEXT\u{2028}BLOB",
            "INT\u{2029}ARRAY",
        ] {
            assert_eq!(d.column_type_or_text(Some(label)), "TEXT", "{kind:?} {label:?}");
        }
    }
}

#[test]
fn native_type_labels_preserve_precision_modifiers_and_visible_unicode() {
    for kind in TARGETS {
        let d = kind.dialect();
        let labels = match kind {
            Dm => ["NUMBER(38,-2)", "TIMESTAMP(9) WITH TIME ZONE", "INTERVAL DAY(9) TO SECOND(6)"],
            Mysql | OceanBase | TiDb => [
                "decimal(65,30) unsigned zerofill", "bit(64)", "enum('甲','乙','字\u{fe0f}')",
            ],
            Postgres | KingbaseEs | OpenGauss | GaussDb => [
                "numeric(1000,500)[]", "timestamp(6) with time zone", "\"业务\".\"字\u{e0100}\"[]",
            ],
            Sqlite => ["UNSIGNED BIG INT", "DOUBLE PRECISION", "  自定义\u{34f}类型  "],
        };
        for label in labels {
            assert_eq!(d.column_type_or_text(Some(label)), label, "{kind:?}");
        }
    }
}

#[test]
fn controls_and_line_separators_never_reach_quoted_names_catalog_binds_or_type_labels() {
    for kind in TARGETS {
        let d = kind.dialect();
        let schema = if d.metadata_sql().requires_schema { "S" } else { "" };
        let controls = ('\0'..='\u{1f}').chain('\u{7f}'..='\u{9f}');
        for control in controls.chain(['\u{2028}', '\u{2029}']) {
            let name = format!("A{control}B");
            let t = table(schema, &name);
            assert!(d.quote_identifier(&name).is_err());
            assert!(d.qualified(&table(&name, "T")).is_err());
            let s = structure(&[(&name, 1)]);
            assert!(d.page_sql(&table(schema, "T"), &s, 1, 2).is_err());
            assert!(d.columns_query(&t).is_err());
            assert!(d.indexes_query(&t).is_err());
            assert!(d.databases_query(Some(&name)).is_err());
            assert!(d.tables_query(Some(&name)).is_err());
            assert!(d.table_from_metadata(schema, &name, "TABLE").is_err());
            assert_eq!(d.column_type_or_text(Some(&name)), "TEXT", "{kind:?} {control:?}");
        }
    }
}
