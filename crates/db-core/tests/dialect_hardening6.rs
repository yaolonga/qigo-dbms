use db_core::DatabaseKind::*;
use db_core::{Column, DatabaseKind, DdlColumn, DdlType, Driver, Structure, Table};

const PG: [DatabaseKind; 4] = [KingbaseEs, OpenGauss, GaussDb, Postgres];
const TARGETS: [DatabaseKind; 9] = [
    Dm, KingbaseEs, OpenGauss, GaussDb, OceanBase, TiDb, Mysql, Postgres, Sqlite,
];

fn table(kind: DatabaseKind, name: &str) -> Table {
    let schema = if kind.dialect().metadata_sql().requires_schema { "业务" } else { "" };
    Table { schema: schema.into(), name: name.into(), view: false }
}

fn structure(columns: &[(&str, usize)]) -> Structure {
    Structure {
        columns: columns
            .iter()
            .map(|&(name, pk)| Column {
                name: name.into(),
                pk,
                data_type: "INT".into(),
                nullable: false,
                read_only: true,
            })
            .collect(),
        indexes: vec![],
    }
}

#[test]
fn pg_nullability_follows_domain_bases_without_replacing_the_declared_type() {
    for kind in PG {
        let d = kind.dialect();
        let t = d.table_from_metadata("财务", "金额域", "TABLE").unwrap();
        let query = d.columns_query(&t).unwrap();
        let sql = query.sql;
        assert!(sql.contains("pg_catalog.format_type(a.atttypid, a.atttypmod)"));
        assert!(sql.contains("NOT a.attnotnull AND NOT EXISTS"), "{kind:?}");
        assert!(sql.contains("WITH RECURSIVE"));
        assert!(sql.contains("FROM pg_catalog.pg_type ty"));
        assert!(sql.contains("ty.oid = a.atttypid AND ty.typtype = 'd'"));
        assert!(sql.contains("base.oid = d.typbasetype"));
        assert!(sql.contains("WHERE base.typtype = 'd'"));
        assert!(sql.contains("UNION") && !sql.contains("UNION ALL"));
        assert!(sql.contains("WHERE typnotnull"));
        assert!(!sql.contains("typelem"));
        assert_eq!(query.params, ["财务", "金额域"]);
        assert_eq!(Driver::Postgres.count_placeholders(sql).unwrap(), 2);
        assert!(query.on_permission_denied.unwrap().contains("is_nullable = 'YES'"));
    }
}

#[test]
fn pg_attributes_belong_to_table_like_relations_only() {
    for kind in PG {
        let d = kind.dialect();
        let t = d.table_from_metadata("业务", "报表", "MATERIALIZED VIEW").unwrap();
        let sql = d.columns_query(&t).unwrap().sql;
        // Indexes, sequences and standalone composite types also have pg_attribute rows.
        assert!(sql.contains("t.relkind IN ('r', 'p', 'v', 'm', 'f')"), "{kind:?}");
        assert!(sql.contains("a.attnum > 0 AND NOT a.attisdropped"));
        assert!(sql.contains("c.table_schema = u.table_schema AND c.table_name = u.table_name"));
        assert!(sql.contains("k.table_schema = n.nspname AND k.table_name = t.relname"));
        assert!(sql.contains("k.column_name = a.attname"));
    }
}

#[test]
fn dm_index_columns_must_match_the_index_and_the_indexed_table() {
    let d = Dm.dialect();
    let t = d.table_from_metadata("所有者", "表名", "TABLE").unwrap();
    let q = d.indexes_query(&t).unwrap();
    let (join, scope) = q.sql.split_once("WHERE").unwrap();
    assert!(join.contains("c.INDEX_OWNER = i.OWNER AND c.INDEX_NAME = i.INDEX_NAME"));
    assert!(join.contains("c.TABLE_OWNER = i.TABLE_OWNER AND c.TABLE_NAME = i.TABLE_NAME"));
    assert!(scope.contains("i.TABLE_OWNER = ? AND i.TABLE_NAME = ?"));
    assert_eq!(q.params, ["所有者", "表名"]);
}

#[test]
fn dm_reduced_index_join_keeps_an_index_with_no_matching_column() {
    let d = Dm.dialect();
    let t = d.table_from_metadata("当前用户", "表名", "TABLE").unwrap();
    let q = d.indexes_query(&t).unwrap();
    let (join, scope) = q.on_permission_denied.unwrap().split_once("WHERE").unwrap();
    assert!(join.contains("LEFT JOIN USER_IND_COLUMNS c"));
    assert!(join.contains("c.INDEX_NAME = i.INDEX_NAME AND c.TABLE_NAME = i.TABLE_NAME"));
    assert!(!scope.contains("c.TABLE_NAME"));
    assert!(scope.contains("i.TABLE_OWNER = USER AND i.TABLE_OWNER = ? AND i.TABLE_NAME = ?"));
}

#[test]
fn offsets_with_zero_low_bits_do_not_select_the_compact_first_page() {
    let page = 0xc000_0001;
    // A narrowing cast would make both offsets zero. Numeric names are
    // column names, never positional ORDER BY expressions.
    let keys = structure(&[("01", 2), ("1", 1)]);
    for kind in TARGETS {
        let d = kind.dialect();
        let t = table(kind, "0");
        let from = match kind {
            Mysql | OceanBase | TiDb => "`0` ORDER BY `1`, `01`",
            Sqlite => r#""main"."0" ORDER BY "1", "01""#,
            _ => r#""业务"."0" ORDER BY "1", "01""#,
        };
        for (size, offset) in [(4, 12_884_901_888_u64), (500, 1_610_612_736_000)] {
            let suffix = match kind {
                Dm => format!("OFFSET {offset} ROWS FETCH NEXT {size} ROWS ONLY"),
                _ => format!("LIMIT {size} OFFSET {offset}"),
            };
            let expected = format!("SELECT * FROM {from} {suffix}");
            assert_eq!(d.page_sql(&t, &keys, page, size).unwrap(), expected);
            let signed = d.page_sql_signed(&t, &keys, i64::from(page), i64::from(size));
            assert_eq!(signed.unwrap(), expected);
            let compact = match kind {
                Mysql | OceanBase | TiDb => format!("SELECT * FROM {from} LIMIT {offset}, {size}"),
                _ => expected,
            };
            assert_eq!(d.page_sql_compact(&t, &keys, page, size).unwrap(), compact);
        }
    }
}

#[test]
fn mysql_key_comparison_uses_contextual_lowercase_across_combining_marks() {
    // The accent is case-ignorable for the final sigma rule but stays in the name.
    let raw = "ΟΣ\u{301}";
    for kind in [OceanBase, TiDb, Mysql] {
        let d = kind.dialect();
        let t = table(kind, "表");
        for pk in [0, 2] {
            let ambiguous = structure(&[("ος\u{301}", pk), (raw, 1)]);
            assert!(d.page_sql(&t, &ambiguous, 1, 1).is_err());
            assert!(d.page_sql_signed(&t, &ambiguous, 2, 500).is_err());
            assert!(d.page_sql_compact(&t, &ambiguous, u32::MAX, 2).is_err());
        }
        let distinct = structure(&[("οσ\u{301}", 0), (raw, 1)]);
        assert_eq!(
            d.page_sql_compact(&t, &distinct, 1, 2).unwrap(),
            format!("SELECT * FROM `表` ORDER BY `{raw}` LIMIT 2")
        );
    }
}

#[test]
fn mysql_index_projection_keeps_unnamed_components_in_their_native_positions() {
    for kind in [OceanBase, TiDb, Mysql] {
        let d = kind.dialect();
        let t = table(kind, "混合索引");
        let q = d.indexes_query(&t).unwrap();
        // An expression can have a position but no COLUMN_NAME in STATISTICS.
        assert!(q.sql.starts_with("SELECT INDEX_NAME, NON_UNIQUE, COLUMN_NAME, SEQ_IN_INDEX"));
        assert!(!q.sql.split_once("FROM").unwrap().1.contains("COLUMN_NAME"));
        assert!(q.sql.ends_with("ORDER BY INDEX_NAME, SEQ_IN_INDEX"));
        assert_eq!(q.params, ["混合索引"]);
        let fallback = q.on_permission_denied.unwrap();
        assert!(fallback.starts_with("SELECT u.CONSTRAINT_NAME, 0, u.COLUMN_NAME, u.ORDINAL_POSITION"));
    }
}

#[test]
fn format_marks_between_delimiters_survive_binds_quoting_and_key_ordering() {
    for kind in TARGETS {
        let d = kind.dialect();
        let q = d.quote_char();
        let raw = format!("{q}\u{200b}{q}\u{2060}{q}");
        let quoted = format!("{q}{q}{q}\u{200b}{q}{q}\u{2060}{q}{q}{q}");
        assert_eq!(d.quote_identifier(&raw).unwrap(), quoted);
        assert!(d.quote_identifier("\u{200b}\u{2060}").is_err());
        let t = table(kind, &raw);
        assert_eq!(d.columns_query(&t).unwrap().params.last(), Some(&raw.as_str()));
        assert_eq!(d.indexes_query(&t).unwrap().params.last(), Some(&raw.as_str()));
        let s = structure(&[(&raw, 1), (&q.to_string().repeat(3), 0)]);
        let sql = d.page_sql_signed(&t, &s, 2, 1).unwrap();
        assert!(sql.contains(&format!("{quoted} ORDER BY {quoted} ")), "{kind:?}");
        for control in ['\0', '\t', '\u{7f}', '\u{85}', '\u{2028}', '\u{2029}'] {
            let bad = raw.replace('\u{2060}', &control.to_string());
            assert!(d.quote_identifier(&bad).is_err());
            assert!(d.indexes_query(&table(kind, &bad)).is_err());
            assert!(d.page_sql_compact(&t, &structure(&[(&bad, 1)]), 1, 1).is_err());
        }
    }
}

fn decimal_name(kind: DatabaseKind) -> &'static str {
    match kind {
        Dm => "NUMBER",
        OceanBase | TiDb | Mysql => "DECIMAL",
        _ => "NUMERIC",
    }
}

#[test]
fn precision_and_scale_overflow_independently_of_the_display_label() {
    for kind in TARGETS {
        let d = kind.dialect();
        let max = u64::from(u32::MAX);
        for (p, s) in [(max, 0), (12, max), (max + 1, 0), (12, max + 1)] {
            let label = format!("{}({p},{s})", decimal_name(kind));
            let display = d.column_type_or_text(Some(&label));
            assert!(std::ptr::eq(display, label.as_str()));
            let mapped = DdlType::from_native_or_text(display);
            if p > max || s > max {
                assert_eq!(mapped, DdlType::Text);
            } else {
                assert_eq!(mapped, DdlType::Decimal { precision: p as u32, scale: s as u32 });
                let c = DdlColumn::new("金额", mapped);
                assert!(d.create_table_sql(&table(kind, "明细"), &[c]).is_err());
            }
        }
    }
}

#[test]
fn inner_numeric_padding_distinguishes_unicode_spaces_from_controls() {
    for kind in TARGETS {
        let d = kind.dialect();
        let ty = decimal_name(kind);
        let decimal = DdlType::Decimal { precision: 12, scale: 2 };
        for space in ['\u{a0}', '\u{2007}', '\u{202f}', '\u{3000}'] {
            let raw = format!("{ty}({space}12,{space}2)");
            let display = d.column_type_or_text(Some(&raw));
            assert_eq!(display, raw);
            assert_eq!(DdlType::from_native_or_text(display), decimal);
        }
        for control in ['\t', '\n', '\r', '\u{85}', '\u{2028}', '\u{2029}'] {
            let raw = format!("{ty}(12,{control}2)");
            // The opt-in DDL parser trims its own arguments. The display
            // policy still sees every code point in the original field.
            assert_eq!(DdlType::from_native_or_text(&raw), decimal);
            assert_eq!(d.column_type_or_text(Some(&raw)), "TEXT");
        }
    }
}
