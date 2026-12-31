use db_core::DatabaseKind::*;
use db_core::{Column, DatabaseKind, DdlColumn, DdlType, Driver, Structure, Table};

const TARGETS: [DatabaseKind; 9] = [
    Dm, KingbaseEs, OpenGauss, GaussDb, OceanBase, TiDb, Mysql, Postgres, Sqlite,
];

fn table(kind: DatabaseKind, name: &str) -> Table {
    Table {
        schema: if kind.dialect().metadata_sql().requires_schema {
            "业务".into()
        } else {
            String::new()
        },
        name: name.into(),
        view: false,
    }
}

fn keys(names: &[&str]) -> Structure {
    Structure {
        columns: names
            .iter()
            .enumerate()
            .rev()
            .map(|(i, name)| Column {
                name: (*name).into(),
                data_type: "INT".into(),
                nullable: false,
                pk: i + 1,
                read_only: true,
            })
            .collect(),
        indexes: vec![],
    }
}

#[test]
fn pg_lists_limit_both_scopes_to_decodable_objects() {
    for kind in [KingbaseEs, OpenGauss, GaussDb, Postgres] {
        let d = kind.dialect();
        for scope in [None, Some("本地_%")] {
            let q = d.tables_query(scope).unwrap();
            assert!(q.sql.contains("table_type IN ('BASE TABLE', 'VIEW')"), "{kind:?}");
            assert_eq!(q.sql.contains("table_schema::text = $1"), scope.is_some());
            assert_eq!(q.params, scope.as_slice());
        }
        for unsupported in ["FOREIGN", "LOCAL TEMPORARY"] {
            assert!(d.table_from_metadata("业务", "T", unsupported).is_err());
        }
    }
}

#[test]
fn pg_reduced_lists_do_not_reclassify_temporary_objects_as_permanent() {
    for kind in [KingbaseEs, OpenGauss, GaussDb, Postgres] {
        for scope in [None, Some("pg_temp_42")] {
            let q = kind.dialect().tables_query(scope).unwrap();
            let sql = q.on_permission_denied.unwrap();
            assert!(sql.contains("t.relpersistence <> 't'"), "{kind:?} {sql}");
            assert!(sql.contains("t.relkind IN ('r', 'p', 'v')"));
            assert_eq!(sql.contains("n.nspname::text = $1"), scope.is_some());
            assert_eq!(Driver::Postgres.count_placeholders(sql).unwrap(), q.params.len());
        }
    }
}

#[test]
fn mysql_lists_and_show_apply_the_same_kind_filter_in_the_selected_database() {
    for kind in [OceanBase, TiDb, Mysql] {
        let d = kind.dialect();
        for scope in [None, Some("租户_%")] {
            let q = d.tables_query(scope).unwrap();
            let show = q.on_permission_denied.unwrap();
            assert!(q.sql.contains("TABLE_SCHEMA = DATABASE()"));
            assert_eq!(q.sql.contains("TABLE_SCHEMA = ?"), scope.is_some());
            assert!(show.starts_with("SHOW FULL TABLES WHERE "));
            assert_eq!(show.contains("DATABASE() = ?"), scope.is_some());
            for sql in [q.sql, show] {
                assert!(
                    sql.contains("TABLE_TYPE IN ('BASE TABLE', 'VIEW', 'SYSTEM VIEW')"),
                    "{kind:?} {sql}"
                );
                assert_eq!(Driver::Mysql.count_placeholders(sql).unwrap(), scope.as_slice().len());
            }
        }
        assert!(d.table_from_metadata("", "T", "SYSTEM VIEW").unwrap().view);
        assert!(d.table_from_metadata("", "T", "SEQUENCE").is_err());
    }
}

#[test]
fn catalog_kind_allows_horizontal_padding_but_never_a_second_line() {
    for kind in TARGETS {
        let d = kind.dialect();
        let t = table(kind, "T");
        for label in ["TABLE", "BASE TABLE", "VIEW", "SYSTEM VIEW", "MATERIALIZED VIEW"] {
            let padded = format!("\t\u{a0}{label}\u{3000}");
            let result = d.table_from_metadata(&t.schema, &t.name, &padded).unwrap();
            assert_eq!(result.view, label.ends_with("VIEW"));
            for br in ["\n", "\r", "\r\n", "\u{b}", "\u{c}", "\u{85}", "\u{2028}", "\u{2029}"] {
                for bad in [format!("{br}{padded}"), format!("{padded}{br} ")] {
                    assert_eq!(
                        d.table_from_metadata(&t.schema, &t.name, &bad).unwrap_err(),
                        "不支持的目录对象类型",
                        "{kind:?} {bad:?}"
                    );
                }
            }
        }
    }
}

// Unicode 16.0 General_Category=Format outside Default_Ignorable_Code_Point.
fn extra_format_chars() -> impl Iterator<Item = char> {
    ('\u{600}'..='\u{605}')
        .chain(['\u{6dd}', '\u{70f}', '\u{890}', '\u{891}', '\u{8e2}'])
        .chain('\u{fff9}'..='\u{fffb}')
        .chain(['\u{110bd}', '\u{110cd}'])
        .chain('\u{13430}'..='\u{1343f}')
}

#[test]
fn formatting_alone_cannot_name_a_catalog_object_or_a_sort_key() {
    for kind in TARGETS {
        let d = kind.dialect();
        let t = table(kind, "T");
        for ch in extra_format_chars() {
            let empty = format!("\u{3000}{ch}\u{200d}\u{fe0f}");
            let bad = table(kind, &empty);
            assert!(d.quote_identifier(&empty).is_err(), "{kind:?} {ch:?}");
            assert!(d.qualified(&Table { schema: empty.clone(), ..t.clone() }).is_err());
            assert!(d.databases_query(Some(&empty)).is_err());
            assert!(d.tables_query(Some(&empty)).is_err());
            assert!(d.columns_query(&bad).is_err());
            assert!(d.indexes_query(&bad).is_err());
            assert!(d.table_from_metadata(&t.schema, &empty, "VIEW").is_err());
            let s = keys(&["甲", "乙", &empty]);
            assert!(d.page_sql(&t, &s, 1, 1).is_err());
            assert!(d.page_sql_signed(&t, &s, 2, 499).is_err());
            assert!(d.page_sql_compact(&t, &s, u32::MAX, 500).is_err());
        }
    }
}

#[test]
fn formatting_alone_is_not_a_mapped_type_even_outside_the_bmp() {
    for kind in TARGETS {
        let d = kind.dialect();
        for ch in extra_format_chars() {
            for label in [ch.to_string(), format!("\u{2066}{ch}\u{2009}\u{2069}")] {
                assert_eq!(d.column_type_or_text(Some(&label)), "TEXT", "{kind:?} {ch:?}");
            }
        }
    }
}

#[test]
fn a_key_name_must_not_also_resolve_to_a_non_key_column() {
    for kind in TARGETS {
        let d = kind.dialect();
        let t = table(kind, "T");
        let mysql = matches!(kind, Mysql | OceanBase | TiDb);
        for (key, other, ambiguous) in [
            ("序号", "序号", true),
            ("Id", "ID", mysql || kind == Sqlite),
            ("İ", "i\u{307}", mysql),
            ("ß", "ss", false),
            ("字", "字\u{fe0f}", false),
        ] {
            for mut s in [keys(&[key, other]), keys(&["租户", key, other])] {
                s.columns[0].pk = 0;
                for _ in 0..2 {
                    for page in [
                        d.page_sql(&t, &s, 1, 500),
                        d.page_sql_signed(&t, &s, i64::from(u32::MAX), 499),
                        d.page_sql_compact(&t, &s, u32::MAX, 1),
                    ] {
                        assert_eq!(page.is_err(), ambiguous, "{kind:?} {key:?} {other:?}");
                    }
                    s.columns.reverse();
                }
            }
        }
    }
}

#[test]
fn unrelated_column_labels_do_not_participate_in_paging() {
    let long = "İ".repeat(1 << 19);
    let mut s = keys(&["编号", "重复", "重复", "\u{fff9}", "备注\n", &long]);
    for c in &mut s.columns {
        if c.pk > 1 {
            c.pk = 0;
        }
    }
    for kind in TARGETS {
        let d = kind.dialect();
        let t = table(kind, "T");
        let expected = d.page_sql_compact(&t, &keys(&["编号"]), 2, 7).unwrap();
        assert_eq!(d.page_sql_compact(&t, &s, 2, 7).unwrap(), expected);
    }
}

#[test]
fn dm_owner_and_index_owner_stay_distinct_in_catalog_joins() {
    let d = Dm.dialect();
    let owner = "财务\"_%?";
    let name = "账单\u{fff9}'?";
    let t = d.table_from_metadata(owner, name, "TABLE").unwrap();
    let cols = d.columns_query(&t).unwrap();
    let idx = d.indexes_query(&t).unwrap();
    assert_eq!(cols.params, [owner, name]);
    assert_eq!(idx.params, cols.params);
    for join in [
        "c.OWNER = u.OWNER", "c.TABLE_NAME = u.TABLE_NAME",
        "k.OWNER = t.OWNER", "k.TABLE_NAME = t.TABLE_NAME", "k.COLUMN_NAME = t.COLUMN_NAME",
    ] {
        assert!(cols.sql.contains(join), "{join}");
    }
    assert!(idx.sql.contains("c.INDEX_OWNER = i.OWNER AND c.INDEX_NAME = i.INDEX_NAME"));
    assert!(idx.sql.contains("i.TABLE_OWNER = ? AND i.TABLE_NAME = ?"));
    for sql in [cols.sql, cols.on_permission_denied.unwrap()] {
        assert!(sql.contains("DATA_PRECISION") && sql.contains("DATA_SCALE"));
        assert!(sql.contains("DATA_LENGTH"));
    }
}

#[test]
fn format_characters_next_to_visible_text_are_retained_and_counted() {
    for kind in TARGETS {
        let d = kind.dialect();
        for ch in extra_format_chars() {
            let name = format!("键{ch}列");
            let label = format!("类型({ch}甲)");
            assert_eq!(d.column_type_or_text(Some(&label)), label);
            let valid = !matches!(kind, Mysql | OceanBase | TiDb) || ch <= '\u{ffff}';
            assert_eq!(d.quote_identifier(&name).is_ok(), valid);
            let t = table(kind, &name);
            let cols = d.columns_query(&t);
            assert_eq!(cols.is_ok(), valid);
            if valid {
                assert_eq!(cols.unwrap().params.last(), Some(&name.as_str()));
                assert!(d.quote_identifier(&name).unwrap().contains(&name));
            }
        }
        let exact = match kind {
            Mysql | OceanBase | TiDb => "界".repeat(63) + "\u{fff9}",
            KingbaseEs | OpenGauss | GaussDb | Postgres => "x".repeat(59) + "\u{1343f}",
            Dm => "x".repeat(124) + "\u{1343f}",
            Sqlite => "x".repeat(252) + "\u{1343f}",
        };
        assert!(d.quote_identifier(&exact).is_ok());
        assert!(d.quote_identifier(&(exact + "x")).is_err());
    }
}

#[test]
fn backslashes_do_not_escape_the_following_identifier_delimiter() {
    for kind in TARGETS {
        let d = kind.dialect();
        let (raw, escaped, lexer) = match kind {
            Mysql | OceanBase | TiDb => (r"表\`?@键\", r"`表\``?@键\`", Some(Driver::Mysql)),
            _ => (
                r#"表\"$1?\"#,
                r#""表\""$1?\""#,
                match kind {
                    Dm => None,
                    Sqlite => Some(Driver::Sqlite),
                    _ => Some(Driver::Postgres),
                },
            ),
        };
        let t = table(kind, raw);
        assert_eq!(d.quote_identifier(raw).unwrap(), escaped);
        assert_eq!(d.indexes_query(&t).unwrap().params.last(), Some(&raw));
        let sql = d.page_sql_compact(&t, &keys(&[raw]), 2, 3).unwrap();
        assert!(sql.contains(&format!("{escaped} ORDER BY {escaped} ")), "{sql}");
        if let Some(driver) = lexer {
            assert_eq!(driver.count_placeholders(&sql).unwrap(), 0);
            assert_eq!(driver.split_statements(&sql).unwrap(), [sql.as_str()]);
        }
    }
}

#[test]
fn last_two_pages_preserve_wide_key_positions_and_exact_stride() {
    let names: Vec<_> = (1..=257).map(|i| format!("键{i}")).collect();
    let s = keys(&names.iter().map(String::as_str).collect::<Vec<_>>());
    for kind in TARGETS {
        let d = kind.dialect();
        let q = d.quote_char();
        let order = names.iter().map(|n| format!("{q}{n}{q}")).collect::<Vec<_>>().join(", ");
        let t = table(kind, "T");
        for page in [u32::MAX - 1, u32::MAX] {
            let offset = (u64::from(page) - 1) * 499;
            let suffix = match kind {
                Dm => format!("OFFSET {offset} ROWS FETCH NEXT 499 ROWS ONLY"),
                Mysql | OceanBase | TiDb => format!("LIMIT {offset}, 499"),
                _ => format!("LIMIT 499 OFFSET {offset}"),
            };
            let sql = d.page_sql_compact(&t, &s, page, 499).unwrap();
            assert!(sql.ends_with(&format!(" ORDER BY {order} {suffix}")), "{kind:?}");
        }
    }
    assert_eq!(s.columns[0].pk, 257);
}

#[test]
fn native_precision_display_is_independent_of_target_ddl_limits() {
    for kind in TARGETS {
        let d = kind.dialect();
        let (ty, precision, scale) = match kind {
            Dm => ("NUMBER", 38, 38),
            Mysql | TiDb | OceanBase => ("DECIMAL", 65, 30),
            _ => ("NUMERIC", 1000, 1000),
        };
        for (p, s, valid) in [
            (precision, scale, true), (precision + 1, scale, false), (precision, scale + 1, false),
        ] {
            let label = format!("{ty}({p},{s})");
            let display = d.column_type_or_text(Some(&label));
            assert_eq!(display, label);
            let mapped = DdlType::from_native_or_text(display);
            assert_eq!(mapped, DdlType::Decimal { precision: p, scale: s });
            let column = DdlColumn::new("金额", mapped);
            assert_eq!(d.create_table_sql(&table(kind, "T"), &[column]).is_ok(), valid);
        }
    }
}

#[test]
fn long_visible_types_are_borrowed_and_a_final_control_invalidates_the_label() {
    let d = OceanBase.dialect();
    let mut label = format!("enum({}'末')", "'甲',".repeat(180_000));
    assert!(label.len() > 1 << 20);
    let display = d.column_type_or_text(Some(&label));
    assert!(std::ptr::eq(display, label.as_str()));
    label.push('\u{85}');
    assert_eq!(d.column_type_or_text(Some(&label)), "TEXT");
    assert!(label.ends_with('\u{85}'));
}
