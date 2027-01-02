use db_core::DatabaseKind::*;
use db_core::{Column, DatabaseKind, Driver, Edit, Structure, Table};
use serde_json::json;

const DRIVERS: [Driver; 3] = [Driver::Mysql, Driver::Postgres, Driver::Sqlite];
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

fn structure(columns: &[(&str, usize)]) -> Structure {
    Structure {
        columns: columns
            .iter()
            .map(|&(name, pk)| Column {
                name: name.into(),
                data_type: "TEXT".into(),
                nullable: pk == 0,
                pk,
                read_only: false,
            })
            .collect(),
        indexes: vec![],
    }
}

fn edit() -> Edit {
    Edit {
        column: "select".into(),
        value: None,
        keys: [
            ("id".into(), "9223372036854775807".into()),
            ("租 户".into(), "乙".into()),
        ]
        .into(),
    }
}

#[test]
fn largest_ordered_page_quotes_each_component_in_all_nine_dialects() {
    let t = table(r#"业`" 务"#, "order");
    let s = structure(&[(r#"a"`b"#, 2), ("select", 0), ("租 户", 1)]);
    for kind in TARGETS {
        let d = kind.dialect();
        let (target, keys) = match kind {
            Mysql | OceanBase | TiDb => (r#"`业``" 务`.`order`"#, r#"`租 户`, `a"``b`"#),
            Postgres | Sqlite | Dm | KingbaseEs | OpenGauss | GaussDb => {
                (r#""业`"" 务"."order""#, r#""租 户", "a""`b""#)
            }
        };
        let suffix = if kind == Dm {
            "OFFSET 2147483647000 ROWS FETCH NEXT 500 ROWS ONLY"
        } else {
            "LIMIT 500 OFFSET 2147483647000"
        };
        let expected = format!("SELECT * FROM {target} ORDER BY {keys} {suffix}");
        assert_eq!(d.qualified(&t).unwrap(), target, "{kind:?}");
        let unsigned = d.page_sql(&t, &s, u32::MAX, 500);
        assert_eq!(unsigned.unwrap(), expected, "{kind:?}");
        let signed = d.page_sql_signed(&t, &s, i64::from(u32::MAX), 500);
        assert_eq!(signed.unwrap(), expected, "{kind:?}");
    }
    assert_eq!(s.columns[0].pk, 2);
}

#[test]
fn driver_pages_cross_the_32_bit_offset_boundary_without_wrapping() {
    let t = table("业务", "order");
    let s = structure(&[("id", 2), ("select", 0), ("租 户", 1)]);
    for driver in DRIVERS {
        for (page, size, offset) in [
            (1, 1, 0_u64),
            (u32::MAX, 1, 4_294_967_294),
            (2_147_483_649, 2, 4_294_967_296),
            (u32::MAX, 500, 2_147_483_647_000),
        ] {
            let sql = driver.page_sql(&t, &s, page, size).unwrap();
            assert!(sql.ends_with(&format!(" LIMIT {size} OFFSET {offset}")), "{sql}");
        }
        for (page, size) in [(0, 1), (1, 0), (1, 501), (u32::MAX, u32::MAX)] {
            assert!(driver.page_sql(&t, &s, page, size).is_err(), "{driver:?}");
        }
    }
}

#[test]
fn keyless_tables_allow_unordered_browsing_but_no_updates() {
    let t = table("", "order");
    let s = structure(&[("id", 0), ("select", 0), ("租 户", 0)]);
    for kind in TARGETS {
        let expected = match kind {
            Mysql | OceanBase | TiDb => "SELECT * FROM `order` LIMIT 1 OFFSET 0",
            Dm => r#"SELECT * FROM "order" OFFSET 0 ROWS FETCH NEXT 1 ROWS ONLY"#,
            Sqlite => r#"SELECT * FROM "main"."order" LIMIT 1 OFFSET 0"#,
            _ => r#"SELECT * FROM "order" LIMIT 1 OFFSET 0"#,
        };
        let sql = kind.dialect().page_sql(&t, &s, 1, 1).unwrap();
        assert_eq!(sql, expected, "{kind:?}");
    }
    for driver in DRIVERS {
        let mut e = edit();
        assert!(driver.update_sql(&t, &s, &e).is_err());
        e.keys.clear();
        assert!(driver.update_sql(&t, &s, &e).is_err());
    }
}

#[test]
fn updates_bind_null_first_then_composite_keys_in_declared_order() {
    // The column order and BTreeMap order both differ from the key order.
    let t = table(r#"业`" 务"#, "order");
    let s = structure(&[(r#"a"`b"#, 3), (r#"列 "`值"#, 0), ("select", 2), ("租 户", 1)]);
    let e = Edit {
        column: r#"列 "`值"#.into(),
        value: None,
        keys: [
            (r#"a"`b"#.into(), "9223372036854775807".into()),
            ("租 户".into(), "乙".into()),
            ("select".into(), "O'Brien".into()),
        ]
        .into(),
    };
    for driver in DRIVERS {
        let expected = match driver {
            Driver::Mysql => concat!(
                r#"UPDATE `业``" 务`.`order` SET `列 "``值` = ? "#,
                r#"WHERE `租 户` = ? AND `select` = ? AND `a"``b` = ?"#
            ),
            Driver::Postgres => concat!(
                r#"UPDATE "业`"" 务"."order" SET "列 ""`值" = $1 "#,
                r#"WHERE "租 户" = $2 AND "select" = $3 AND "a""`b" = $4"#
            ),
            Driver::Sqlite => concat!(
                r#"UPDATE "业`"" 务"."order" SET "列 ""`值" = ? "#,
                r#"WHERE "租 户" = ? AND "select" = ? AND "a""`b" = ?"#
            ),
            Driver::Redis | Driver::Mongodb => unreachable!(),
        };
        let (sql, values) = driver.update_sql(&t, &s, &e).unwrap();
        assert_eq!(sql, expected, "{driver:?}");
        assert_eq!(
            values,
            [
                None,
                Some("乙".into()),
                Some("O'Brien".into()),
                Some("9223372036854775807".into())
            ]
        );
    }
}

#[test]
fn postgres_parameter_numbers_continue_across_ten_key_columns() {
    let names: Vec<_> = (1..=10).map(|i| format!("k{i}")).collect();
    let mut columns = vec![("select", 0)];
    let mut e = edit();
    e.keys.clear();
    for (i, name) in names.iter().enumerate().rev() {
        e.keys.insert(name.clone(), (i + 1).to_string());
        columns.push((name.as_str(), i + 1));
    }
    let (sql, values) = Driver::Postgres
        .update_sql(&table("public", "order"), &structure(&columns), &e)
        .unwrap();
    assert_eq!(
        sql,
        concat!(
            r#"UPDATE "public"."order" SET "select" = $1 WHERE "k1" = $2 "#,
            r#"AND "k2" = $3 AND "k3" = $4 AND "k4" = $5 AND "k5" = $6 "#,
            r#"AND "k6" = $7 AND "k7" = $8 AND "k8" = $9 AND "k9" = $10 AND "k10" = $11"#
        )
    );
    assert_eq!(values.len(), 11);
    assert_eq!(values[0], None);
    for (index, value) in values.iter().enumerate().skip(1) {
        assert_eq!(*value, Some(index.to_string()));
    }
}

#[test]
fn sqlite_direct_updates_respect_the_supplied_schema() {
    let s = structure(&[("id", 1), ("select", 0)]);
    let mut e = edit();
    e.keys.remove("租 户");
    for (schema, target) in [
        ("", r#""订""单""#),
        ("main", r#""main"."订""单""#),
        ("temp", r#""temp"."订""单""#),
    ] {
        let t = table(schema, r#"订"单"#);
        let (sql, values) = Driver::Sqlite.update_sql(&t, &s, &e).unwrap();
        assert_eq!(sql, format!(r#"UPDATE {target} SET "select" = ? WHERE "id" = ?"#));
        assert_eq!(values, [None, Some("9223372036854775807".into())]);
    }
}

#[test]
fn null_empty_text_and_sql_like_values_remain_distinct_parameters() {
    let t = table("", "order");
    let s = structure(&[("id", 2), ("select", 0), ("租 户", 1)]);
    for driver in DRIVERS {
        let (template, _) = driver.update_sql(&t, &s, &edit()).unwrap();
        for value in [None, Some(""), Some("NULL"), Some("  "), Some("假数据' ? $1; -- 🧭")] {
            let e: Edit = serde_json::from_value(json!({
                "column": "select", "value": value, "keys": {"id": "", "租 户": "NULL"}
            }))
            .unwrap();
            let (sql, values) = driver.update_sql(&t, &s, &e).unwrap();
            assert_eq!(sql, template, "{driver:?}");
            assert_eq!(values, [value.map(String::from), Some("NULL".into()), Some("".into())]);
        }
    }
    assert!(serde_json::from_value::<Edit>(json!({
        "column": "select", "value": null, "keys": {"id": null, "租 户": "乙"}
    }))
    .is_err());
}

#[test]
fn update_requires_the_exact_set_of_key_names() {
    let t = table("", "order");
    let s = structure(&[("id", 2), ("select", 0), ("租 户", 1)]);
    for driver in DRIVERS {
        let mut e = edit();
        e.keys.insert("extra".into(), "1".into());
        assert!(driver.update_sql(&t, &s, &e).is_err());
        e.keys.remove("id");
        assert!(driver.update_sql(&t, &s, &e).is_err());
        e.keys.remove("extra");
        assert!(driver.update_sql(&t, &s, &e).is_err());
        e.keys.insert("ID".into(), "1".into());
        assert!(driver.update_sql(&t, &s, &e).is_err());
        e.keys.clear();
        assert!(driver.update_sql(&t, &s, &e).is_err());
    }
}

#[test]
fn views_read_only_columns_and_non_nullable_targets_stay_protected() {
    for driver in DRIVERS {
        let mut t = table("", "order");
        let mut s = structure(&[("id", 2), ("select", 0), ("租 户", 1)]);
        let mut e = edit();
        s.columns[1].nullable = false;
        assert!(driver.update_sql(&t, &s, &e).is_err());
        e.value = Some(String::new());
        assert!(driver.update_sql(&t, &s, &e).is_ok());

        t.view = true;
        assert!(driver.update_sql(&t, &s, &e).is_err());
        t.view = false;
        for index in 0..s.columns.len() {
            s.columns[index].read_only = true;
            assert!(driver.update_sql(&t, &s, &e).is_err());
            s.columns[index].read_only = false;
        }
        for name in ["id", "租 户", "SELECT", "missing"] {
            e.column = name.into();
            assert!(driver.update_sql(&t, &s, &e).is_err(), "{driver:?} {name}");
        }
    }
}

#[test]
fn invalid_identifiers_are_rejected_in_each_update_position() {
    let t = table("", "order");
    let s = structure(&[("id", 2), ("select", 0), ("租 户", 1)]);
    for bad in ["", "　 ", "a.b", "a*", "a\0b", "a\nb", "a;`", r#"a"--b"#] {
        for driver in DRIVERS {
            let mut e = edit();
            assert!(driver.update_sql(&table("", bad), &s, &e).is_err());
            if !bad.is_empty() {
                assert!(driver.update_sql(&table(bad, "order"), &s, &e).is_err());
            }
            let invalid_key = structure(&[(bad, 2), ("select", 0), ("租 户", 1)]);
            e.keys.remove("id");
            e.keys.insert(bad.into(), "1".into());
            assert!(driver.update_sql(&t, &invalid_key, &e).is_err());

            let invalid_target = structure(&[("id", 2), (bad, 0), ("租 户", 1)]);
            let mut e = edit();
            e.column = bad.into();
            assert!(driver.update_sql(&t, &invalid_target, &e).is_err());
        }
    }
}

#[test]
fn legacy_quoting_preserves_raw_names_while_checked_paths_reject_dots() {
    let t = table(r#"甲"` 乙"#, r#"a.`"b"#);
    for driver in DRIVERS {
        let (name, qualified) = match driver {
            Driver::Mysql => (r#"`a.``"b`"#, r#"`甲"`` 乙`.`a.``"b`"#),
            Driver::Postgres | Driver::Sqlite => {
                (r#""a.`""b""#, r#""甲""` 乙"."a.`""b""#)
            }
            Driver::Redis | Driver::Mongodb => unreachable!(),
        };
        assert_eq!(driver.quote(&t.name), name);
        assert_eq!(driver.qualified(&table("", &t.name)), name);
        assert_eq!(driver.qualified(&t), qualified);
        assert!(driver.dialect().qualified(&t).is_err());
        assert!(driver.page_sql(&t, &Structure::default(), 1, 1).is_err());
    }
}

#[test]
fn update_requires_distinct_contiguous_key_positions() {
    let t = table("", "order");
    for (first, second) in [(1, 1), (2, 2), (2, 3), (1, 3), (1, usize::MAX)] {
        let s = structure(&[("id", second), ("select", 0), ("租 户", first)]);
        for driver in DRIVERS {
            assert!(
                driver.update_sql(&t, &s, &edit()).is_err(),
                "{driver:?} accepted key positions {first}, {second}"
            );
        }
    }
}

#[test]
fn duplicate_key_names_cannot_reuse_one_input_and_ignore_another() {
    let t = table("", "order");
    let s = structure(&[("id", 2), ("select", 0), ("id", 1)]);
    for driver in DRIVERS {
        assert!(driver.update_sql(&t, &s, &edit()).is_err(), "{driver:?}");
    }
}

#[test]
fn duplicate_targets_cannot_hide_a_read_only_column_or_key() {
    let t = table("", "order");
    let mut s = structure(&[("id", 2), ("select", 0), ("租 户", 1), ("select", 0)]);
    s.columns[3].read_only = true;
    let shadow = structure(&[("id", 0), ("id", 2), ("租 户", 1)]);
    for driver in DRIVERS {
        assert!(driver.update_sql(&t, &s, &edit()).is_err(), "{driver:?}");
        let mut e = edit();
        e.column = "id".into();
        e.value = Some("新值".into());
        assert!(driver.update_sql(&t, &shadow, &e).is_err(), "{driver:?}");
    }
}

#[test]
fn column_collisions_follow_each_drivers_identifier_rules() {
    let t = table("", "order");
    let mut e = edit();
    e.column = "ID".into();
    let s = structure(&[("ID", 0), ("id", 2), ("租 户", 1)]);
    for driver in [Driver::Mysql, Driver::Sqlite] {
        assert!(driver.update_sql(&t, &s, &e).is_err(), "{driver:?}");
    }
    let (sql, _) = Driver::Postgres.update_sql(&t, &s, &e).unwrap();
    assert_eq!(sql, r#"UPDATE "order" SET "ID" = $1 WHERE "租 户" = $2 AND "id" = $3"#);

    let s = structure(&[("id", 2), ("租 户", 1), ("É", 0), ("é", 0)]);
    e.column = "É".into();
    assert!(Driver::Mysql.update_sql(&t, &s, &e).is_err());
    assert!(Driver::Sqlite.update_sql(&t, &s, &e).is_ok());
}
