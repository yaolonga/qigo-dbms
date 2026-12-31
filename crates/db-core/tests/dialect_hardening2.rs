use db_core::DatabaseKind::*;
use db_core::{Column, DatabaseKind, Structure, Table};

const DOMESTIC: [DatabaseKind; 6] = [Dm, KingbaseEs, OpenGauss, GaussDb, OceanBase, TiDb];

#[test]
fn label_tolerance_is_opt_in_and_does_not_change_serialized_ids() {
    for (label, kind, id) in [
        ("DM", Dm, "dm"),
        ("KingbaseES", KingbaseEs, "kingbasees"),
        ("openGauss", OpenGauss, "opengauss"),
        ("GaussDB", GaussDb, "gaussdb"),
        ("OceanBase", OceanBase, "oceanbase"),
        ("TiDB", TiDb, "tidb"),
        ("MySQL", Mysql, "mysql"),
        ("Postgres", Postgres, "postgres"),
        ("SQLite", Sqlite, "sqlite"),
    ] {
        let fallback = if kind == Dm { TiDb } else { Dm };
        for raw in [label.to_owned(), format!(" \t\u{3000}{label}\u{a0}\r\n")] {
            assert!(raw.parse::<DatabaseKind>().is_err());
            assert!(serde_json::from_value::<DatabaseKind>(serde_json::json!(raw)).is_err());
            let selected = DatabaseKind::from_label_or(&raw, fallback);
            assert_eq!(selected, kind);
            assert_eq!(serde_json::to_value(selected).unwrap(), id);
        }
        assert_eq!(DatabaseKind::from_label_or(id, fallback), kind);
    }
}

#[test]
fn unknown_labels_use_only_the_callers_fallback_including_its_sql_strategy() {
    let long = "TiDB".repeat(1 << 18);
    for fallback in DOMESTIC.into_iter().chain([Mysql, Postgres, Sqlite]) {
        for label in [
            "", "\t\u{3000}", "达梦", "kingbase", "dm8", "open gauss", "Ti\tDB",
            "ＴiDB", "\u{feff}dm", "dm\u{200b}", "dm\0", "oceanbase-oracle", &long,
        ] {
            assert_eq!(DatabaseKind::from_label_or(label, fallback), fallback);
        }
    }
    let t = table("", "A");
    for (fallback, expected) in [
        (Dm, r#"SELECT * FROM "A" OFFSET 6 ROWS FETCH NEXT 3 ROWS ONLY"#),
        (OpenGauss, r#"SELECT * FROM "A" LIMIT 3 OFFSET 6"#),
        (OceanBase, "SELECT * FROM `A` LIMIT 3 OFFSET 6"),
        (Sqlite, r#"SELECT * FROM "main"."A" LIMIT 3 OFFSET 6"#),
    ] {
        let d = DatabaseKind::from_label_or("unknown", fallback).dialect();
        assert_eq!(d.page_sql(&t, &Structure::default(), 3, 3).unwrap(), expected);
    }
}

fn table(schema: &str, name: &str) -> Table {
    Table {
        schema: schema.into(),
        name: name.into(),
        view: false,
    }
}

fn keys(first: &str, second: &str) -> Structure {
    Structure {
        columns: [(second, 2), (first, 1)]
            .into_iter()
            .map(|(name, pk)| Column {
                name: name.into(),
                data_type: "int".into(),
                nullable: false,
                pk,
                read_only: false,
            })
            .collect(),
        indexes: vec![],
    }
}

#[test]
fn bidi_controls_alone_supply_no_identifier_text() {
    // Unicode Bidi_Control, including both ends of directional isolates.
    let controls = [
        '\u{061c}', '\u{200e}', '\u{200f}', '\u{202a}', '\u{202b}', '\u{202c}',
        '\u{202d}', '\u{202e}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}',
    ];
    for kind in DOMESTIC.into_iter().chain([Mysql, Postgres, Sqlite]) {
        let d = kind.dialect();
        for c in controls {
            for blank in [c.to_string(), format!("\u{3000}{c}\u{200b}\u{feff}")] {
                assert!(d.quote_identifier(&blank).is_err(), "{kind:?} U+{:04X}", c as u32);
                assert!(d.qualified(&table(&blank, "T")).is_err());
                assert!(d.page_sql(&table("", &blank), &Structure::default(), 1, 1).is_err());
                assert!(d.page_sql_signed(&table("", "T"), &keys("id", &blank), 2, 1).is_err());
            }
        }
    }
}

#[test]
fn invisible_catalog_components_do_not_select_an_object_or_scope() {
    let blank = "\u{2067}\u{200f} \u{2069}";
    for kind in DOMESTIC {
        let d = kind.dialect();
        let schema = if d.metadata_sql().requires_schema { "S" } else { "" };
        assert!(d.databases_query(Some(blank)).is_err(), "{kind:?}");
        assert!(d.tables_query(Some(blank)).is_err());
        for t in [table(schema, blank), table(blank, "T")] {
            assert!(d.columns_query(&t).is_err());
            assert!(d.indexes_query(&t).is_err());
            assert!(d.table_from_metadata(&t.schema, &t.name, "VIEW").is_err());
        }
    }
}

#[test]
fn visible_names_keep_case_spaces_direction_marks_and_inactive_quotes() {
    let name = " \u{2066}Ti`D\"b\u{2069}\u{3000}";
    for kind in DOMESTIC {
        let d = kind.dialect();
        let (schema, quoted) = match kind {
            OceanBase | TiDb => ("", "` \u{2066}Ti``D\"b\u{2069}\u{3000}`"),
            _ => ("Ss", "\" \u{2066}Ti`D\"\"b\u{2069}\u{3000}\""),
        };
        let t = d.table_from_metadata(schema, name, "  vIeW\t").unwrap();
        assert!(t.view);
        assert_eq!(d.quote_identifier(name).unwrap(), quoted, "{kind:?}");
        assert_eq!(d.columns_query(&t).unwrap().params.last(), Some(&name));
        assert_eq!(d.indexes_query(&t).unwrap().params.last(), Some(&name));
    }
}

#[test]
fn label_trimming_never_changes_the_table_name_or_its_trailing_space_rule() {
    for (label, kind) in [
        (" Dm ", Dm),
        (" KingbaseES ", KingbaseEs),
        (" openGauss ", OpenGauss),
        (" OceanBase ", OceanBase),
        (" TiDB ", TiDb),
    ] {
        let selected = DatabaseKind::from_label_or(label, Sqlite);
        assert_eq!(selected, kind);
        let d = selected.dialect();
        let t = table("", label);
        let page = d.page_sql_compact(&t, &Structure::default(), 1, 5);
        if matches!(kind, OceanBase | TiDb) {
            assert!(page.is_err());
            assert!(d.tables_query(Some(label)).is_err());
        } else {
            let clause = if kind == Dm { "FETCH FIRST 5 ROWS ONLY" } else { "LIMIT 5" };
            assert_eq!(page.unwrap(), format!(r#"SELECT * FROM "{label}" {clause}"#));
            assert_eq!(d.tables_query(Some(label)).unwrap().params, [label]);
        }
    }
}

#[test]
fn compact_pages_change_only_the_suffix_even_with_clause_text_in_names() {
    let t = table("A`\"a", "LIMIT 7 OFFSET 0");
    let s = keys("K\"`k", "OFFSET 0 ROWS FETCH NEXT 7 ROWS ONLY");
    let mysql = concat!(
        r#"SELECT * FROM `A``"a`.`LIMIT 7 OFFSET 0` "#,
        r#"ORDER BY `K"``k`, `OFFSET 0 ROWS FETCH NEXT 7 ROWS ONLY`"#
    );
    let standard = concat!(
        r#"SELECT * FROM "A`""a"."LIMIT 7 OFFSET 0" "#,
        r#"ORDER BY "K""`k", "OFFSET 0 ROWS FETCH NEXT 7 ROWS ONLY""#
    );
    for kind in DOMESTIC {
        let (prefix, first, third, original) = match kind {
            Dm => (
                standard,
                "FETCH FIRST 7 ROWS ONLY",
                "OFFSET 14 ROWS FETCH NEXT 7 ROWS ONLY",
                "OFFSET 0 ROWS FETCH NEXT 7 ROWS ONLY",
            ),
            OceanBase | TiDb => (mysql, "LIMIT 7", "LIMIT 14, 7", "LIMIT 7 OFFSET 0"),
            _ => (standard, "LIMIT 7", "LIMIT 7 OFFSET 14", "LIMIT 7 OFFSET 0"),
        };
        let d = kind.dialect();
        for (page, suffix) in [(1, first), (3, third)] {
            let sql = d.page_sql_compact(&t, &s, page, 7).unwrap();
            assert_eq!(sql, format!("{prefix} {suffix}"), "{kind:?} page {page}");
        }
        assert_eq!(d.page_sql(&t, &s, 1, 7).unwrap(), format!("{prefix} {original}"));
    }
}

#[test]
fn compact_keyless_pages_keep_the_target_and_full_offset() {
    let t = table("", "T");
    let s = Structure::default();
    for kind in DOMESTIC.into_iter().chain([Mysql, Postgres, Sqlite]) {
        let (target, first, last) = match kind {
            Dm => (
                r#""T""#,
                "FETCH FIRST 1 ROWS ONLY",
                "OFFSET 2147483647000 ROWS FETCH NEXT 500 ROWS ONLY",
            ),
            Mysql | OceanBase | TiDb => ("`T`", "LIMIT 1", "LIMIT 2147483647000, 500"),
            Sqlite => (r#""main"."T""#, "LIMIT 1", "LIMIT 500 OFFSET 2147483647000"),
            _ => (r#""T""#, "LIMIT 1", "LIMIT 500 OFFSET 2147483647000"),
        };
        for (page, size, suffix) in [(1, 1, first), (u32::MAX, 500, last)] {
            let sql = kind.dialect().page_sql_compact(&t, &s, page, size).unwrap();
            assert_eq!(sql, format!("SELECT * FROM {target} {suffix}"), "{kind:?}");
        }
    }
}

#[test]
fn compact_page_bounds_match_the_default_before_rendering_any_names() {
    let t = table("", "");
    let s = Structure::default();
    for kind in DOMESTIC {
        let d = kind.dialect();
        for (page, size) in [(0, 7), (1, 0), (1, 501), (3, 0), (u32::MAX, u32::MAX)] {
            let err = d.page_sql_compact(&t, &s, page, size).unwrap_err();
            assert_eq!(err, "页码或分页大小无效");
            assert_eq!(d.page_sql(&t, &s, page, size).unwrap_err(), err);
        }
    }
}

#[test]
fn compact_pages_validate_each_component_and_allow_an_absent_schema() {
    for kind in DOMESTIC {
        let d = kind.dialect();
        let t = table("", "T");
        let s = keys("ID", "Seq");
        let too_long = "x".repeat(129);
        for page in [1, 3] {
            assert!(d.page_sql_compact(&t, &s, page, 1).is_ok());
            for bad in ["", " ", "\u{200b}\u{202e}", "a.b", "a\tb", &too_long] {
                if !bad.is_empty() {
                    assert!(d.page_sql_compact(&table(bad, "T"), &s, page, 1).is_err());
                }
                assert!(d.page_sql_compact(&table("S", bad), &s, page, 1).is_err());
                for invalid in [keys(bad, "Seq"), keys("ID", bad)] {
                    assert!(d.page_sql_compact(&t, &invalid, page, 1).is_err());
                }
            }
        }
    }
}
