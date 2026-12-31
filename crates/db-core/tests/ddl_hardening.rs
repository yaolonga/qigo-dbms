use db_core::DatabaseKind::*;
use db_core::DdlType::*;
use db_core::{DatabaseKind, DdlColumn, DdlDefault, DdlType, Table};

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

fn key(name: &str, data_type: DdlType, pk: usize) -> DdlColumn {
    DdlColumn {
        pk,
        ..DdlColumn::new(name, data_type)
    }
}

fn text(name: &str, value: &str) -> DdlColumn {
    DdlColumn {
        default: Some(DdlDefault::Text(value.into())),
        ..DdlColumn::new(name, VarChar(32))
    }
}

fn create(
    kind: DatabaseKind,
    columns: &[DdlColumn],
    unique_keys: &[&[&str]],
) -> db_core::Result<String> {
    kind.dialect()
        .create_table_sql_with_unique_keys(&table("", "t"), columns, unique_keys)
}

#[test]
fn reserved_words_and_independent_key_orders_render_for_all_nine_targets() {
    let columns = [
        key("where", Integer, 2),
        text("group", "O''Brien"),
        key("from", Integer, 1),
        DdlColumn::new("unique", Char(3)),
    ];
    let keys: &[&[&str]] = &[&["from", "group"], &["unique"], &["where", "group"]];
    for kind in TARGETS {
        let schema = if kind == Sqlite { "main" } else { "order" };
        let sql = kind
            .dialect()
            .create_table_sql_with_unique_keys(&table(schema, "select"), &columns, keys)
            .unwrap();
        let expected = match kind {
            Mysql | OceanBase | TiDb => concat!(
                "CREATE TABLE `order`.`select` (`where` INT NOT NULL, ",
                "`group` VARCHAR(32) DEFAULT 'O''''Brien', `from` INT NOT NULL, `unique` CHAR(3), ",
                "PRIMARY KEY (`from`, `where`), UNIQUE (`from`, `group`), ",
                "UNIQUE (`unique`), UNIQUE (`where`, `group`))"
            ),
            Postgres | KingbaseEs | OpenGauss | GaussDb => concat!(
                r#"CREATE TABLE "order"."select" ("where" INTEGER NOT NULL, "#,
                r#""group" VARCHAR(32) DEFAULT 'O''''Brien', "from" INTEGER NOT NULL, "unique" CHAR(3), "#,
                r#"PRIMARY KEY ("from", "where"), UNIQUE ("from", "group"), "#,
                r#"UNIQUE ("unique"), UNIQUE ("where", "group"))"#
            ),
            Sqlite => concat!(
                r#"CREATE TABLE "main"."select" ("where" INTEGER NOT NULL, "#,
                r#""group" VARCHAR(32) DEFAULT 'O''''Brien', "from" INTEGER NOT NULL, "unique" CHAR(3), "#,
                r#"PRIMARY KEY ("from", "where"), UNIQUE ("from", "group"), "#,
                r#"UNIQUE ("unique"), UNIQUE ("where", "group"))"#
            ),
            Dm => concat!(
                r#"CREATE TABLE "order"."select" ("where" INTEGER NOT NULL, "#,
                r#""group" VARCHAR2(32) DEFAULT 'O''''Brien', "from" INTEGER NOT NULL, "unique" CHAR(3), "#,
                r#"PRIMARY KEY ("from", "where"), UNIQUE ("from", "group"), "#,
                r#"UNIQUE ("unique"), UNIQUE ("where", "group"))"#
            ),
        };
        assert_eq!(sql, expected, "{kind:?}");
    }
}

#[test]
fn mixed_repeated_delimiters_are_doubled_once_in_every_identifier_position() {
    let raw = r#"中``""', 列"#;
    let columns = [key(raw, Char(2), 2), key("id", Char(3), 1)];
    for kind in TARGETS {
        let (quoted, id) = match kind {
            Mysql | OceanBase | TiDb => (r#"`中````""', 列`"#, "`id`"),
            _ => (r#""中``""""', 列""#, r#""id""#),
        };
        let (schema, prefix) = if kind == Sqlite {
            ("main", r#""main""#)
        } else {
            (raw, quoted)
        };
        let sql = kind
            .dialect()
            .create_table_sql_with_unique_keys(&table(schema, raw), &columns, &[&[raw]])
            .unwrap();
        let expected = format!(
            "CREATE TABLE {prefix}.{quoted} ({quoted} CHAR(2) NOT NULL, {id} CHAR(3) NOT NULL, \
             PRIMARY KEY ({id}, {quoted}), UNIQUE ({quoted}))"
        );
        assert_eq!(sql, expected, "{kind:?}");
    }
}

#[test]
fn quoted_defaults_preserve_adjacent_apostrophes_crlf_and_a_trailing_backslash() {
    let columns = [text("s", "'中\\''\r\n\\"), text("t", "'; -- /* */ '")];
    for kind in TARGETS {
        let sql = create(kind, &columns, &[&["s", "t"]]).unwrap();
        let expected = match kind {
            Mysql | OceanBase | TiDb => " DEFAULT X'27E4B8AD5C27270D0A5C', ",
            Postgres | KingbaseEs | OpenGauss | GaussDb => " DEFAULT E'''中\\\\''''\r\n\\\\', ",
            Sqlite | Dm => " DEFAULT '''中\\''''\r\n\\', ",
        };
        assert!(sql.contains(expected), "{kind:?} {sql:?}");
        assert!(sql.contains(" DEFAULT '''; -- /* */ ''', UNIQUE ("), "{kind:?} {sql:?}");
    }
}

#[test]
fn pg_system_columns_are_reserved_even_quoted_but_only_in_column_position() {
    for kind in TARGETS {
        let dialect = kind.dialect();
        for name in ["tableoid", "ctid", "xmin", "xmax", "cmin", "cmax"] {
            let target = table("", name);
            let upper = DdlColumn::new(name.to_uppercase(), Integer);
            let columns = [upper.clone(), DdlColumn::new(name, Integer)];
            match kind {
                Postgres | KingbaseEs | OpenGauss | GaussDb => {
                    assert!(dialect.create_table_sql(&target, &[upper]).is_ok());
                    let err = dialect.create_table_sql(&target, &columns).unwrap_err();
                    assert!(err.contains("第 2 列") && err.contains("系统列"), "{kind:?} {err}");
                }
                _ => assert!(dialect.create_table_sql(&target, &columns[1..]).is_ok()),
            }
        }
    }
}

#[test]
fn sqlite_reserved_prefix_applies_to_tables_but_not_column_or_key_names() {
    let name = "SQLiTe_example";
    let columns = [DdlColumn::new(name, Integer)];
    let err = Sqlite
        .dialect()
        .create_table_sql_with_unique_keys(&table("main", name), &columns, &[&[name]])
        .unwrap_err();
    assert!(err.contains("保留前缀"));
    assert_eq!(
        create(Sqlite, &columns, &[&["sqlite_example"]]).unwrap(),
        r#"CREATE TABLE "t" ("SQLiTe_example" INTEGER, UNIQUE ("SQLiTe_example"))"#
    );
}

#[test]
fn mysql_sub_character_is_preserved_without_a_raw_end_of_file_marker() {
    let columns = [key("id", Integer, 1), text("label", "中\u{1a}'")];
    for kind in TARGETS {
        let sql = kind
            .dialect()
            .create_table_sql(&table("", "t"), &columns)
            .unwrap();
        match kind {
            Mysql | OceanBase | TiDb => assert!(sql.contains(" DEFAULT X'E4B8AD1A27', "), "{sql}"),
            _ => assert!(sql.contains(" DEFAULT '中\u{1a}''', "), "{sql}"),
        }
    }
}

#[test]
fn invalid_column_names_and_key_references_report_positions_without_echoing_inputs() {
    for kind in TARGETS {
        for bad in [
            "", " ", "\u{3000}", "raw\0value", "raw\nvalue", "raw\u{7f}", "raw\u{85}",
            "raw.value", "raw*", "raw;value", "raw--value", "raw/*value*/",
        ] {
            let mut columns = [text("ok", "synthetic"), DdlColumn::new(bad, Integer)];
            let err = create(kind, &columns, &[&["ok"]]).unwrap_err();
            assert!(err.contains("第 2 列名称无效"), "{kind:?} {bad:?} {err}");
            assert!(!err.contains("raw") && !err.contains("synthetic") && !err.contains("CREATE"));
            columns[1].name = "id".into();
            let err = create(kind, &columns, &[&["id"], &["ok", bad]]).unwrap_err();
            assert!(err.contains("第 2 个唯一键") && err.contains("第 2 列名称无效"), "{err}");
            assert!(!err.contains("raw") && !err.contains("synthetic") && !err.contains("CREATE"));
        }
    }
}

#[test]
fn name_limits_apply_to_original_names_before_quoting() {
    for kind in TARGETS {
        let (limit, unit) = match kind {
            Mysql | OceanBase | TiDb => (format!("{}``", "名".repeat(62)), "64 个字符"),
            Postgres | KingbaseEs | OpenGauss | GaussDb => {
                (format!("{}\"\"\"", "名".repeat(20)), "63 字节")
            }
            Dm => (format!("{}\"\"", "名".repeat(42)), "128 字节"),
            Sqlite => continue,
        };
        let mut columns = [DdlColumn::new(&limit, Integer)];
        assert!(create(kind, &columns, &[&[&limit]]).is_ok(), "{kind:?}");
        let long = format!("{limit}x");
        let err = create(kind, &columns, &[&[&long]]).unwrap_err();
        assert!(err.contains(unit) && err.contains("唯一键"), "{kind:?} {err}");
        columns[0].name = long;
        let err = create(kind, &columns, &[]).unwrap_err();
        assert!(err.contains(unit) && err.contains("第 1 列"), "{kind:?} {err}");
    }
    for kind in [Mysql, OceanBase, TiDb] {
        for bad in ["name ", "name\u{10000}"] {
            assert!(create(kind, &[DdlColumn::new(bad, Integer)], &[]).is_err());
        }
    }
}

#[test]
fn empty_unknown_and_repeated_unique_key_members_are_errors() {
    let columns = [DdlColumn::new("a", Integer), DdlColumn::new("b", Integer)];
    for kind in TARGETS {
        let err = create(kind, &columns, &[&[]]).unwrap_err();
        assert!(err.contains("第 1 个唯一键") && err.contains("至少"), "{err}");
        for missing in ["missing", "lower(a)", "a, b", "\"a\"", "`a`"] {
            let err = create(kind, &columns, &[&["a"], &["b", missing]]).unwrap_err();
            assert!(err.contains("第 2 个唯一键") && err.contains("第 2 列未声明"), "{err}");
            assert!(!err.contains(missing));
        }
        let err = create(kind, &columns, &[&["b", "a", "b"]]).unwrap_err();
        assert!(err.contains("第 1 个唯一键") && err.contains("第 3 列重复"), "{err}");
        let err = create(kind, &columns, &[&["b", "a"], &["b", "a"]]).unwrap_err();
        assert!(err.contains("第 2 个唯一键") && err.contains("重复"), "{err}");
    }
}

#[test]
fn a_comma_in_a_declared_column_is_not_a_list_separator() {
    let columns = [
        DdlColumn::new("a, b", Char(1)),
        DdlColumn::new("a", Char(2)),
        DdlColumn::new("b", Char(3)),
    ];
    for kind in TARGETS {
        let sql = create(kind, &columns, &[&["a, b"], &["a", "b"]]).unwrap();
        let suffix = match kind {
            Mysql | OceanBase | TiDb => "UNIQUE (`a, b`), UNIQUE (`a`, `b`))",
            _ => r#"UNIQUE ("a, b"), UNIQUE ("a", "b"))"#,
        };
        assert!(sql.ends_with(suffix), "{kind:?} {sql}");
    }
}

#[test]
fn unique_key_lookup_uses_the_same_case_rules_as_column_declarations() {
    for kind in TARGETS {
        let columns = [DdlColumn::new("Code", Integer), DdlColumn::new("code", Integer)];
        match kind {
            Mysql | OceanBase | TiDb | Sqlite => {
                assert!(create(kind, &columns, &[]).unwrap_err().contains("名称重复"));
                let sql = create(kind, &columns[..1], &[&["code"]]).unwrap();
                let suffix = if kind == Sqlite {
                    r#"UNIQUE ("Code"))"#
                } else {
                    "UNIQUE (`Code`))"
                };
                assert!(sql.ends_with(suffix), "{kind:?} {sql}");
                let repeated = create(kind, &columns[..1], &[&["code", "Code"]]);
                assert!(repeated.unwrap_err().contains("重复"));
                let aliased = create(kind, &columns[..1], &[&["Code"], &["code"]]);
                assert!(aliased.unwrap_err().contains("重复"));
            }
            Postgres | KingbaseEs | OpenGauss | GaussDb | Dm => {
                assert!(create(kind, &columns[..1], &[&["code"]]).unwrap_err().contains("未声明"));
                let sql = create(kind, &columns, &[&["code", "Code"]]).unwrap();
                assert!(sql.ends_with(r#"UNIQUE ("code", "Code"))"#), "{kind:?} {sql}");
            }
        }
        let accented = [DdlColumn::new("Ä", Integer)];
        assert_eq!(
            create(kind, &accented, &[&["ä"]]).is_ok(),
            matches!(kind, Mysql | TiDb | OceanBase),
            "{kind:?}"
        );
    }
}

#[test]
fn unique_keys_do_not_change_nullability_or_null_default_validation() {
    for kind in TARGETS {
        let mut col = DdlColumn::new("id", Integer);
        col.default = Some(DdlDefault::Null);
        let sql = create(kind, &[col.clone()], &[&["id"]]).unwrap();
        assert!(sql.contains(" DEFAULT NULL, UNIQUE ("), "{kind:?} {sql}");
        assert!(!sql.contains("NOT NULL") && !sql.contains("PRIMARY KEY"));
        col.nullable = false;
        let err = create(kind, &[col.clone()], &[&["id"]]).unwrap_err();
        assert!(err.contains("非空列") && err.contains("DEFAULT NULL"), "{err}");
        col.default = Some(DdlDefault::Integer(0));
        let sql = create(kind, &[col], &[&["id"]]).unwrap();
        assert!(sql.contains(" NOT NULL DEFAULT 0, UNIQUE ("), "{kind:?} {sql}");
        let err = create(kind, &[text("id", "\\synthetic\0")], &[&["id"]]).unwrap_err();
        assert!(err.contains("NUL") && !err.contains("synthetic"), "{err}");
    }
}

#[test]
fn unique_and_primary_keys_share_large_object_restrictions() {
    for kind in TARGETS {
        for ty in [Text, Binary] {
            let columns = [DdlColumn::new("id", Integer), DdlColumn::new("value", ty)];
            let result = create(kind, &columns, &[&["id", "value"]]);
            match kind {
                Mysql | OceanBase | TiDb | Dm => {
                    let err = result.unwrap_err();
                    assert!(err.contains("唯一键") && err.contains("第 2 列"), "{kind:?} {err}");
                }
                Postgres | KingbaseEs | OpenGauss | GaussDb | Sqlite => {
                    assert!(result.unwrap().ends_with(r#"UNIQUE ("id", "value"))"#));
                }
            }
        }
    }
}

#[test]
fn invalid_primary_keys_are_rejected_even_with_an_independent_unique_key() {
    for kind in TARGETS {
        for (a, b) in [(1, 1), (0, 2), (1, 3), (usize::MAX, 1)] {
            let columns = [key("a", Integer, a), key("b", Integer, b), text("c", "")];
            let err = create(kind, &columns, &[&["c"]]).unwrap_err();
            assert!(err.contains("主键序号"), "{kind:?} {err}");
        }
        let columns = [key("a", Integer, 2), key("b", Integer, 1)];
        let err = create(kind, &columns, &[&["b", "a"]]).unwrap_err();
        assert!(err.contains("唯一键") && err.contains("重复"), "{kind:?} {err}");
    }
}

#[test]
fn auto_increment_policy_is_independent_of_unique_keys() {
    for kind in TARGETS {
        let mut columns = [key("id", BigInt, 1), DdlColumn::new("code", Char(3))];
        columns[0].auto_increment = true;
        let result = create(kind, &columns, &[&["code"]]);
        let expected = match kind {
            Mysql | OceanBase | TiDb => concat!(
                "CREATE TABLE `t` (`id` BIGINT NOT NULL AUTO_INCREMENT, `code` CHAR(3), ",
                "PRIMARY KEY (`id`), UNIQUE (`code`))"
            ),
            Postgres | KingbaseEs | OpenGauss | GaussDb => concat!(
                r#"CREATE TABLE "t" ("id" BIGSERIAL NOT NULL, "code" CHAR(3), "#,
                r#"PRIMARY KEY ("id"), UNIQUE ("code"))"#
            ),
            Sqlite => concat!(
                r#"CREATE TABLE "t" ("id" INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL, "#,
                r#""code" CHAR(3), UNIQUE ("code"))"#
            ),
            Dm => {
                assert!(result.unwrap_err().contains("达梦自增"));
                continue;
            }
        };
        assert_eq!(result.unwrap(), expected, "{kind:?}");
        let err = create(kind, &columns, &[&["id"]]).unwrap_err();
        assert!(err.contains("唯一键") && err.contains("重复"), "{kind:?} {err}");
        columns[0].pk = 0;
        let result = create(kind, &columns, &[&["id"]]);
        match kind {
            Postgres | KingbaseEs | OpenGauss | GaussDb => {
                assert!(result.unwrap().ends_with(r#"UNIQUE ("id"))"#));
            }
            _ => assert!(result.unwrap_err().contains("主键")),
        }
    }
}

#[test]
fn no_unique_keys_preserve_the_original_entry_point_and_validation() {
    let target = table("", "t");
    for kind in TARGETS {
        let columns = [key("id", Integer, 1), text("alias", "a'b")];
        let original = kind.dialect().create_table_sql(&target, &columns);
        assert_eq!(create(kind, &columns, &[]), original);
        assert!(!original.unwrap().contains("UNIQUE"));
        assert!(create(kind, &[], &[&["id"]]).unwrap_err().contains("至少需要一列"));
        let view = Table { view: true, ..target.clone() };
        let err = kind
            .dialect()
            .create_table_sql_with_unique_keys(&view, &columns, &[&["alias"]]);
        assert!(err.unwrap_err().contains("视图"));
    }
}

fn indexed(
    kind: DatabaseKind,
    columns: &[DdlColumn],
    unique_keys: &[&[&str]],
    indexes: &[(&str, &[&str])],
) -> db_core::Result<(String, Vec<String>)> {
    kind.dialect()
        .create_table_sql_with_indexes(&table("", "t"), columns, unique_keys, indexes)
}

#[test]
fn indexes_preserve_order_and_quote_each_component_for_all_nine_targets() {
    let raw = r#"组 "`名"#;
    let columns = [key("where", Char(1), 2), text(raw, "中'\\验"), key("from", Char(2), 1)];
    let unique: &[&[&str]] = &[&["from", raw]];
    let indexes: &[(&str, &[&str])] = &[(raw, &[raw, "where"]), ("index", &["where", "from"])];
    for kind in TARGETS {
        let schema = if kind == Sqlite { "main" } else { "order" };
        let target = table(schema, "select");
        let dialect = kind.dialect();
        let (create, statements) = dialect
            .create_table_sql_with_indexes(&target, &columns, unique, indexes)
            .unwrap();
        let original = dialect.create_table_sql_with_unique_keys(&target, &columns, unique);
        assert_eq!(create, original.unwrap());
        let expected = match kind {
            Mysql | OceanBase | TiDb => [
                r#"CREATE INDEX `组 "``名` ON `order`.`select` (`组 "``名`, `where`)"#,
                "CREATE INDEX `index` ON `order`.`select` (`where`, `from`)",
            ],
            Postgres | KingbaseEs | OpenGauss | GaussDb => [
                r#"CREATE INDEX "组 ""`名" ON "order"."select" ("组 ""`名", "where")"#,
                r#"CREATE INDEX "index" ON "order"."select" ("where", "from")"#,
            ],
            Sqlite => [
                r#"CREATE INDEX "main"."组 ""`名" ON "select" ("组 ""`名", "where")"#,
                r#"CREATE INDEX "main"."index" ON "select" ("where", "from")"#,
            ],
            Dm => [
                r#"CREATE INDEX "order"."组 ""`名" ON "order"."select" ("组 ""`名", "where")"#,
                r#"CREATE INDEX "order"."index" ON "order"."select" ("where", "from")"#,
            ],
        };
        assert_eq!(statements, expected, "{kind:?}");
    }
}

#[test]
fn no_indexes_preserve_both_table_apis_and_reject_empty_or_duplicate_columns() {
    for kind in TARGETS {
        let columns = [key("id", Integer, 1), text("alias", "")];
        let (sql, indexes) = indexed(kind, &columns, &[], &[]).unwrap();
        assert_eq!(sql, kind.dialect().create_table_sql(&table("", "t"), &columns).unwrap());
        assert!(indexes.is_empty());
        let keys: &[&[&str]] = &[&["alias"]];
        assert_eq!(
            indexed(kind, &columns, keys, &[]).unwrap(),
            (create(kind, &columns, keys).unwrap(), vec![])
        );
        let indexes: &[(&str, &[&str])] = &[("idx", &["id"])];
        let err = indexed(kind, &[], keys, indexes).unwrap_err();
        assert_eq!(err, "建表至少需要一列");
        for name in ["a", "重 名", r#"引"`号"#] {
            let columns = [text(name, "synthetic"), DdlColumn::new(name, Integer)];
            assert_eq!(indexed(kind, &columns, keys, indexes).unwrap_err(), "第 2 列名称重复");
        }
        let view = Table { view: true, ..table("", "v") };
        let err = kind.dialect().create_table_sql_with_indexes(&view, &columns, keys, indexes);
        assert!(err.unwrap_err().contains("视图"));
    }
}

#[test]
fn late_index_errors_are_positional_without_partial_sql_or_echoed_input() {
    let columns = [text("label", "synthetic"), DdlColumn::new("id", Integer)];
    for kind in TARGETS {
        for (bad, reason) in [
            ("", "名称无效"), ("　", "名称无效"), ("raw\0name", "名称无效"),
            ("raw\nname", "名称无效"), ("raw.name", "名称无效"), ("raw*", "名称无效"),
            ("raw;name", "名称无效"), ("raw--name", "名称无效"), ("raw/*name*/", "名称无效"),
            ("first", "名称重复"),
        ] {
            let err = indexed(kind, &columns, &[], &[("first", &["id"]), (bad, &["label"])])
                .unwrap_err();
            assert!(err.contains("第 2 个索引") && err.contains(reason), "{kind:?} {err}");
            assert!(!err.contains("raw") && !err.contains("synthetic") && !err.contains("CREATE"));
        }
        let invalid: &[(&[&str], &str)] = &[
            (&[], "至少需要一列"),
            (&["id", "raw;label"], "第 2 列名称无效"),
            (&["id", "raw\0label"], "第 2 列名称无效"),
            (&["id", "raw(label)"], "第 2 列未声明"),
            (&["label DESC"], "第 1 列未声明"),
            (&["id", "label", "id"], "第 3 列重复"),
        ];
        for &(members, reason) in invalid {
            let err = indexed(kind, &columns, &[], &[("first", &["id"]), ("second", members)])
                .unwrap_err();
            assert!(err.contains("第 2 个索引") && err.contains(reason), "{kind:?} {err}");
            assert!(!err.contains("raw") && !err.contains("synthetic") && !err.contains("CREATE"));
        }
    }
}

#[test]
fn identical_ordered_keys_are_rejected_across_constraints_and_indexes() {
    let columns = [key("a", Integer, 2), key("b", Integer, 1), text("a, b", "")];
    for kind in TARGETS {
        let unique: &[&[&str]] = &[&["a, b"]];
        for repeated in [&["b", "a"][..], &["a, b"], &["a", "b"]] {
            let err = indexed(kind, &columns, unique, &[("ab", &["a", "b"]), ("ix", repeated)])
                .unwrap_err();
            assert!(err.contains("第 2 个索引") && err.contains("重复"), "{kind:?} {err}");
        }
        let (_, sql) =
            indexed(kind, &columns, unique, &[("ab", &["a", "b"]), ("b", &["b"])]).unwrap();
        let expected = match kind {
            Mysql | OceanBase | TiDb => [
                "CREATE INDEX `ab` ON `t` (`a`, `b`)",
                "CREATE INDEX `b` ON `t` (`b`)",
            ],
            _ => [
                r#"CREATE INDEX "ab" ON "t" ("a", "b")"#,
                r#"CREATE INDEX "b" ON "t" ("b")"#,
            ],
        };
        assert_eq!(sql, expected, "{kind:?}");
    }
}

#[test]
fn index_name_and_member_case_rules_follow_the_target() {
    let columns = [DdlColumn::new("Code", Integer), DdlColumn::new("Ä", Integer)];
    for kind in TARGETS {
        let different_case = indexed(kind, &columns, &[], &[("IX", &["Code"]), ("ix", &["Ä"])]);
        let alias = indexed(kind, &columns, &[], &[("ix", &["code"])]);
        let accented = indexed(kind, &columns, &[], &[("Ä", &["Code"]), ("ä", &["Ä"])]);
        match kind {
            Mysql | OceanBase | TiDb | Sqlite => {
                assert!(different_case.unwrap_err().contains("名称重复"));
                let expected = if kind == Sqlite {
                    r#"CREATE INDEX "ix" ON "t" ("Code")"#
                } else {
                    "CREATE INDEX `ix` ON `t` (`Code`)"
                };
                assert_eq!(alias.unwrap().1, [expected]);
                let err = indexed(kind, &columns, &[], &[("ix", &["code", "Code"])]).unwrap_err();
                assert!(err.contains("第 2 列重复"), "{err}");
                let err = indexed(kind, &columns, &[&["Code"]], &[("ix", &["code"])]).unwrap_err();
                assert!(err.contains("重复"), "{err}");
            }
            _ => {
                assert!(different_case.is_ok());
                assert!(alias.unwrap_err().contains("未声明"));
            }
        }
        assert_eq!(accented.is_err(), matches!(kind, Mysql | OceanBase | TiDb));
    }
}

#[test]
fn index_and_key_names_apply_dialect_limits_before_doubling_quotes() {
    for kind in TARGETS {
        let limit = match kind {
            Mysql | TiDb | OceanBase => format!("{}`", "名".repeat(63)),
            Postgres | KingbaseEs | OpenGauss | GaussDb => format!("{}\"\"\"", "名".repeat(20)),
            Dm => format!("{}\"\"", "名".repeat(42)),
            Sqlite => format!("{}\"", "名".repeat(85)),
        };
        let long = format!("{limit}x");
        let columns = [DdlColumn::new(&limit, Integer)];
        let (_, indexes) = indexed(kind, &columns, &[], &[(&limit, &[&limit])]).unwrap();
        let quoted = kind.dialect().quote_identifier(&limit).unwrap();
        assert_eq!(indexes[0].matches(&quoted).count(), 2);
        for error in [
            indexed(kind, &columns, &[], &[(&long, &[&limit])]).unwrap_err(),
            indexed(kind, &columns, &[], &[("ix", &[&long])]).unwrap_err(),
            create(kind, &columns, &[&[&long]]).unwrap_err(),
        ] {
            assert!(error.contains("名称无效") && error.contains("超过"), "{kind:?} {error}");
            assert!(!error.contains(&long));
        }
    }
    for kind in [Mysql, TiDb, OceanBase] {
        for bad in ["trailing ", "国产\u{10000}"] {
            assert!(indexed(kind, &[text("s", "")], &[], &[(bad, &["s"])]).is_err());
        }
    }
}

#[test]
fn index_namespace_and_reserved_names_are_checked_in_the_right_position() {
    let columns = [text("primary", "value")];
    for kind in TARGETS {
        let index = |name: &str| indexed(kind, &columns, &[], &[(name, &["primary"])]);
        assert_eq!(index("PrImArY").is_err(), matches!(kind, Mysql | TiDb | OceanBase));
        assert_eq!(index("sQLiTe_test").is_err(), kind == Sqlite);
        assert_eq!(index("T").is_err(), kind == Sqlite);
        if matches!(kind, Postgres | KingbaseEs | OpenGauss | GaussDb | Sqlite) {
            assert!(index("t").unwrap_err().contains("与表同名"));
        }
        // System column names have no special meaning in the index namespace.
        assert!(index("ctid").is_ok());
        assert_eq!(index("索引😀").is_err(), matches!(kind, Mysql | TiDb | OceanBase));
    }
}

#[test]
fn plain_indexes_do_not_relax_auto_increment_or_large_object_restrictions() {
    let mut id = key("id", Integer, 1);
    id.auto_increment = true;
    for kind in TARGETS {
        let mut columns = [id.clone(), DdlColumn::new("value", Char(4))];
        let result = indexed(kind, &columns, &[&["value"]], &[("ix", &["value", "id"])]);
        if kind == Dm {
            assert!(result.unwrap_err().contains("达梦自增"));
        } else {
            assert_eq!(result.unwrap().0, create(kind, &columns, &[&["value"]]).unwrap());
            let err = indexed(kind, &columns, &[], &[("ix", &["id"])]).unwrap_err();
            assert!(err.contains("重复"), "{kind:?} {err}");
        }
        columns[0].pk = 0;
        let result = indexed(kind, &columns, &[], &[("ix", &["id"])]);
        assert_eq!(result.is_ok(), matches!(kind, Postgres | KingbaseEs | OpenGauss | GaussDb));

        columns[0].auto_increment = false;
        for ty in [Text, Binary] {
            columns[1].data_type = ty;
            let result = indexed(kind, &columns, &[], &[("ix", &["id", "value"])]);
            match kind {
                Mysql | TiDb | OceanBase | Dm => {
                    let err = result.unwrap_err();
                    assert!(err.contains("第 1 个索引") && err.contains("第 2 列"), "{err}");
                }
                _ => assert!(result.unwrap().1[0].ends_with(r#"("id", "value")"#)),
            }
        }
    }
}

#[test]
fn native_mapping_recognizes_complete_names_and_exact_numeric_arguments() {
    for (native, expected) in [
        (" int4 ", Integer),
        ("INTEGER", Integer),
        ("int8", BigInt),
        ("BIGINT", BigInt),
        ("Char(3)", Char(3)),
        ("character (4)", Char(4)),
        ("varchar2 ( 18 )", VarChar(18)),
        ("character varying(0032)", VarChar(32)),
        ("DECIMAL(9)", Decimal { precision: 9, scale: 0 }),
        ("number( 17, 4 )", Decimal { precision: 17, scale: 4 }),
        ("Numeric(2,2)", Decimal { precision: 2, scale: 2 }),
        ("date", Date),
        ("TIME without time zone", Time),
        ("timestamp", DateTime),
        ("timestamp without time zone", DateTime),
        ("datetime", DateTime),
        ("bool", Boolean),
        ("boolean", Boolean),
        ("bytea", Binary),
        ("blob", Binary),
        ("clob", Text),
    ] {
        assert_eq!(DdlType::from_native_or_text(native), expected, "{native:?}");
    }
}

#[test]
fn unmapped_or_malformed_native_types_never_reach_sql_verbatim() {
    for raw in [
        "", "  ", "未知类型", "int[]", "bigint unsigned", "timestamp with time zone",
        "INTEGER\0", "varchar(9) DEFAULT 'raw'", "INT); SELECT 1; --", "integer(1)",
        "varchar", "varchar()", "varchar(+5)", "varchar(９)", "char(4294967296)",
        "numeric(5,)", "number(,1)", "decimal(-5,2)", "decimal(4,2,0)", "numeric((4))",
    ] {
        let mapped = DdlType::from_native_or_text(raw);
        assert_eq!(mapped, Text, "{raw:?}");
        let column = DdlColumn::new("value", mapped);
        for kind in TARGETS {
            let sql = create(kind, std::slice::from_ref(&column), &[]).unwrap();
            let expected = match kind {
                Mysql | OceanBase | TiDb => "CREATE TABLE `t` (`value` TEXT)",
                Dm => r#"CREATE TABLE "t" ("value" CLOB)"#,
                _ => r#"CREATE TABLE "t" ("value" TEXT)"#,
            };
            assert_eq!(sql, expected, "{kind:?} {raw:?}");
        }
    }
}

#[test]
fn native_mapping_keeps_target_limits_and_text_fallback_key_rules() {
    for kind in TARGETS {
        for raw in ["varchar(0)", "char(4294967295)", "number(0)", "numeric(3,4)"] {
            let col = DdlColumn::new("value", DdlType::from_native_or_text(raw));
            assert!(create(kind, &[col], &[]).is_err(), "{kind:?} {raw}");
        }
        let col = DdlColumn::new("value", DdlType::from_native_or_text("vendor_type"));
        let columns = std::slice::from_ref(&col);
        let supports_text_key = !matches!(kind, Mysql | OceanBase | TiDb | Dm);
        assert_eq!(create(kind, columns, &[&["value"]]).is_ok(), supports_text_key);
        assert_eq!(
            indexed(kind, columns, &[], &[("ix", &["value"])]).is_ok(),
            supports_text_key
        );
        assert_eq!(create(kind, &[key("value", col.data_type, 1)], &[]).is_ok(), supports_text_key);
    }
}

#[test]
fn mapped_text_defaults_count_characters_before_escaping_and_stay_out_of_indexes() {
    let mut col = DdlColumn::new("label", DdlType::from_native_or_text("varchar2(3)"));
    for kind in TARGETS {
        col.default = Some(DdlDefault::Text("中'\\".into()));
        let (table, indexes) =
            indexed(kind, std::slice::from_ref(&col), &[], &[("ix", &["label"])]).unwrap();
        let expected = match kind {
            Mysql | OceanBase | TiDb => "CREATE TABLE `t` (`label` VARCHAR(3) DEFAULT X'E4B8AD275C')",
            Postgres | KingbaseEs | OpenGauss | GaussDb => {
                r#"CREATE TABLE "t" ("label" VARCHAR(3) DEFAULT E'中''\\')"#
            }
            Sqlite => r#"CREATE TABLE "t" ("label" VARCHAR(3) DEFAULT '中''\')"#,
            Dm => r#"CREATE TABLE "t" ("label" VARCHAR2(3) DEFAULT '中''\')"#,
        };
        assert_eq!(table, expected, "{kind:?}");
        assert_eq!(indexes.len(), 1);
        assert!(!indexes[0].contains("DEFAULT") && !indexes[0].contains('中'));
        for (value, reason) in [("中'\\x", "超过列长度"), ("'\0\\", "NUL")] {
            col.default = Some(DdlDefault::Text(value.into()));
            let err = indexed(kind, std::slice::from_ref(&col), &[], &[("ix", &["label"])])
                .unwrap_err();
            assert!(err.contains(reason) && !err.contains(value), "{kind:?} {err}");
        }
    }
}
