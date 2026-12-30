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

fn create(kind: DatabaseKind, columns: &[DdlColumn]) -> db_core::Result<String> {
    kind.dialect().create_table_sql(&table("", "t"), columns)
}

fn key(name: &str, ty: DdlType, pk: usize) -> DdlColumn {
    DdlColumn {
        pk,
        ..DdlColumn::new(name, ty)
    }
}

fn with_default(name: &str, ty: DdlType, value: DdlDefault) -> DdlColumn {
    DdlColumn {
        default: Some(value),
        ..DdlColumn::new(name, ty)
    }
}

#[test]
fn nine_targets_render_all_logical_types_without_a_key() {
    let columns = [
        DdlColumn::new("i", Integer),
        DdlColumn::new("b", BigInt),
        DdlColumn::new("c", Char(4)),
        DdlColumn::new("v", VarChar(50)),
        DdlColumn::new("t", Text),
        DdlColumn::new("n", Decimal { precision: 12, scale: 3 }),
        DdlColumn::new("d", Date),
        DdlColumn::new("h", Time),
        DdlColumn::new("dt", DateTime),
        DdlColumn::new("ok", Boolean),
        DdlColumn::new("bin", Binary),
    ];
    for kind in TARGETS {
        let expected = match kind {
            Mysql | OceanBase | TiDb => concat!(
                "CREATE TABLE `t` (`i` INT, `b` BIGINT, `c` CHAR(4), `v` VARCHAR(50), ",
                "`t` TEXT, `n` DECIMAL(12,3), `d` DATE, `h` TIME, `dt` DATETIME, ",
                "`ok` TINYINT(1), `bin` BLOB)"
            ),
            Postgres | KingbaseEs | OpenGauss | GaussDb => concat!(
                r#"CREATE TABLE "t" ("i" INTEGER, "b" BIGINT, "c" CHAR(4), "v" VARCHAR(50), "#,
                r#""t" TEXT, "n" NUMERIC(12,3), "d" DATE, "h" TIME, "dt" TIMESTAMP, "#,
                r#""ok" BOOLEAN, "bin" BYTEA)"#
            ),
            Sqlite => concat!(
                r#"CREATE TABLE "t" ("i" INTEGER, "b" INTEGER, "c" CHAR(4), "v" VARCHAR(50), "#,
                r#""t" TEXT, "n" NUMERIC(12,3), "d" TEXT, "h" TEXT, "dt" TEXT, "#,
                r#""ok" INTEGER, "bin" BLOB)"#
            ),
            Dm => concat!(
                r#"CREATE TABLE "t" ("i" INTEGER, "b" BIGINT, "c" CHAR(4), "v" VARCHAR2(50), "#,
                r#""t" CLOB, "n" NUMBER(12,3), "d" DATE, "h" TIME, "dt" TIMESTAMP, "#,
                r#""ok" BIT, "bin" BLOB)"#
            ),
        };
        assert_eq!(create(kind, &columns).unwrap(), expected, "{kind:?}");
    }
}

#[test]
fn quoted_schema_table_and_composite_key_keep_independent_orders() {
    for kind in TARGETS {
        let (schema, name, id, expected) = match kind {
            Mysql | OceanBase | TiDb => (
                "业`务",
                "表`名",
                "i`d",
                concat!(
                    "CREATE TABLE `业``务`.`表``名` (`i``d` INT NOT NULL, `select` CHAR(1), ",
                    "`组织 名` BIGINT NOT NULL, PRIMARY KEY (`组织 名`, `i``d`))"
                ),
            ),
            Sqlite => (
                "main",
                "表\"名",
                "i\"d",
                concat!(
                    r#"CREATE TABLE "main"."表""名" ("i""d" INTEGER NOT NULL, "select" CHAR(1), "#,
                    r#""组织 名" INTEGER NOT NULL, PRIMARY KEY ("组织 名", "i""d"))"#
                ),
            ),
            _ => (
                "业\"务",
                "表\"名",
                "i\"d",
                concat!(
                    r#"CREATE TABLE "业""务"."表""名" ("i""d" INTEGER NOT NULL, "select" CHAR(1), "#,
                    r#""组织 名" BIGINT NOT NULL, PRIMARY KEY ("组织 名", "i""d"))"#
                ),
            ),
        };
        let columns = [
            key(id, Integer, 2),
            DdlColumn::new("select", Char(1)),
            key("组织 名", BigInt, 1),
        ];
        let sql = kind.dialect().create_table_sql(&table(schema, name), &columns);
        assert_eq!(sql.unwrap(), expected, "{kind:?}");
    }
}

#[test]
fn single_key_auto_increment_follows_the_target_family() {
    for kind in TARGETS {
        for ty in [Integer, BigInt] {
            let mut id = key("id", ty, 1);
            id.auto_increment = true;
            let result = create(kind, &[id]);
            let expected = match kind {
                Mysql | OceanBase | TiDb => {
                    let ty = if ty == Integer { "INT" } else { "BIGINT" };
                    format!("CREATE TABLE `t` (`id` {ty} NOT NULL AUTO_INCREMENT, PRIMARY KEY (`id`))")
                }
                Postgres | KingbaseEs | OpenGauss | GaussDb => {
                    let ty = if ty == Integer { "SERIAL" } else { "BIGSERIAL" };
                    format!(r#"CREATE TABLE "t" ("id" {ty} NOT NULL, PRIMARY KEY ("id"))"#)
                }
                Sqlite => {
                    r#"CREATE TABLE "t" ("id" INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL)"#.into()
                }
                Dm => {
                    assert!(result.unwrap_err().contains("达梦自增"));
                    continue;
                }
            };
            assert_eq!(result.unwrap(), expected, "{kind:?}");
        }
    }
}

#[test]
fn sqlite_non_generated_single_integer_key_does_not_alias_rowid() {
    for ty in [Integer, BigInt, Boolean] {
        assert_eq!(
            create(Sqlite, &[key("id", ty, 1)]).unwrap(),
            r#"CREATE TABLE "t" ("id" INT NOT NULL, PRIMARY KEY ("id"))"#
        );
    }
}

#[test]
fn auto_increment_checks_the_key_position_not_the_column_order() {
    let mut id = key("id", Integer, 1);
    id.auto_increment = true;
    let mut columns = [key("tenant", Integer, 2), id];
    for kind in [Mysql, TiDb, OceanBase] {
        assert_eq!(
            create(kind, &columns).unwrap(),
            concat!(
                "CREATE TABLE `t` (`tenant` INT NOT NULL, `id` INT NOT NULL AUTO_INCREMENT, ",
                "PRIMARY KEY (`id`, `tenant`))"
            )
        );
    }
    assert!(create(Sqlite, &columns).is_err());
    columns[0].pk = 1;
    columns[1].pk = 2;
    assert!(create(Mysql, &columns).is_err());
    assert!(create(Sqlite, &columns).is_err());
    assert!(create(Postgres, &columns).unwrap().contains("SERIAL NOT NULL"));
    columns[1].pk = 0;
    assert!(create(Mysql, &columns).is_err());
    assert!(create(Sqlite, &columns).is_err());
}

#[test]
fn auto_increment_refuses_multiple_columns_non_integers_and_explicit_defaults() {
    let mut id = key("id", Integer, 1);
    id.auto_increment = true;
    let mut other = key("other", BigInt, 2);
    other.auto_increment = true;
    let columns = [id, other];
    for kind in TARGETS {
        assert!(create(kind, &columns).unwrap_err().contains("自增"));
        let mut bad = columns[0].clone();
        bad.data_type = VarChar(5);
        assert!(create(kind, &[bad]).unwrap_err().contains("整数"));
        for value in [DdlDefault::Integer(0), DdlDefault::Null] {
            let mut bad = columns[0].clone();
            bad.default = Some(value);
            assert!(create(kind, &[bad]).unwrap_err().contains("默认值"));
        }
    }
}

#[test]
fn quoted_defaults_keep_apostrophes_sql_punctuation_newlines_and_empty_strings() {
    for kind in TARGETS {
        let mut col = with_default("s", VarChar(64), DdlDefault::Text("O'Brien'; --\n中".into()));
        col.nullable = false;
        let columns = [
            col,
            with_default("empty", Char(1), DdlDefault::Text(String::new())),
            with_default("word", VarChar(4), DdlDefault::Text("NULL".into())),
            with_default("n", Integer, DdlDefault::Null),
            DdlColumn::new("z", Integer),
        ];
        let sql = create(kind, &columns).unwrap();
        assert!(sql.contains(" NOT NULL DEFAULT 'O''Brien''; --\n中', "), "{sql}");
        assert!(sql.contains("CHAR(1) DEFAULT '', "), "{sql}");
        assert!(sql.contains(" DEFAULT 'NULL', "), "{sql}");
        assert!(sql.contains(" DEFAULT NULL, "), "{sql}");
        assert_eq!(sql.matches(" DEFAULT ").count(), 4);
    }
}

#[test]
fn backslashes_adjacent_to_quotes_are_unambiguous() {
    let columns = [with_default("s", VarChar(8), DdlDefault::Text(r"中\'a".into()))];
    for kind in TARGETS {
        let suffix = match kind {
            Mysql | OceanBase | TiDb => " DEFAULT X'E4B8AD5C2761')",
            Postgres | KingbaseEs | OpenGauss | GaussDb => r" DEFAULT E'中\\''a')",
            Sqlite | Dm => r" DEFAULT '中\''a')",
        };
        let sql = create(kind, &columns).unwrap();
        assert!(sql.ends_with(suffix), "{sql}");
    }
}

#[test]
fn typed_defaults_keep_exact_numbers_boolean_dialect_and_quoted_dates() {
    let columns = [
        with_default("i", Integer, DdlDefault::Integer(i32::MIN.into())),
        with_default("b", BigInt, DdlDefault::Integer(i64::MAX)),
        with_default(
            "n",
            Decimal { precision: 23, scale: 4 },
            DdlDefault::Decimal("-9223372036854775808.0100".into()),
        ),
        with_default("a", Boolean, DdlDefault::Boolean(true)),
        with_default("z", Boolean, DdlDefault::Boolean(false)),
        with_default("dt", DateTime, DdlDefault::Text("2026-12-30 10:00:01".into())),
    ];
    for kind in TARGETS {
        let sql = create(kind, &columns).unwrap();
        assert!(sql.contains(" DEFAULT -2147483648, "));
        assert!(sql.contains(" DEFAULT 9223372036854775807, "));
        assert!(sql.contains(" DEFAULT -9223372036854775808.0100, "));
        assert!(sql.ends_with(" DEFAULT '2026-12-30 10:00:01')"));
        let expected = match kind {
            Postgres | KingbaseEs | OpenGauss | GaussDb => ["TRUE", "FALSE"],
            _ => ["1", "0"],
        };
        for literal in expected {
            assert!(sql.contains(&format!(" DEFAULT {literal}, ")), "{sql}");
        }
    }
}

#[test]
fn decimal_defaults_must_fit_without_rounding_or_expressions() {
    let literal = |value: &str, scale| {
        let ty = Decimal { precision: 3, scale };
        let col = with_default("n", ty, DdlDefault::Decimal(value.into()));
        create(Postgres, &[col])
    };
    for value in [
        "", " ", ".", "-.1", "1.", "1.0.0", "--1", "1e0", "+1", "1 ", " 1", "１",
        "NaN", "1; SELECT 2", "1 + 1", "1\n", "1\0", "10.00", "-0.001",
    ] {
        assert!(literal(value, 2).unwrap_err().contains("小数"), "{value:?}");
    }
    for (value, scale) in [("-9.99", 2), ("0.001", 3), ("0", 3), ("999", 0)] {
        assert!(literal(value, scale).unwrap().ends_with(&format!(" DEFAULT {value})")));
    }
}

#[test]
fn invalid_defaults_do_not_return_partial_sql_or_echo_values() {
    for kind in TARGETS {
        for (ty, value) in [
            (Integer, DdlDefault::Integer(i32::MAX as i64 + 1)),
            (Integer, DdlDefault::Integer(i32::MIN as i64 - 1)),
            (BigInt, DdlDefault::Text("synthetic".into())),
            (Boolean, DdlDefault::Integer(1)),
            (Binary, DdlDefault::Text("synthetic".into())),
            (VarChar(20), DdlDefault::Text("synthetic\0".into())),
            (Char(1), DdlDefault::Text("中文".into())),
        ] {
            let columns = [DdlColumn::new("a", Integer), with_default("b", ty, value)];
            let error = create(kind, &columns).unwrap_err();
            assert!(error.contains("第 2 列") && error.contains("默认值"), "{error}");
            assert!(!error.contains("CREATE TABLE") && !error.contains("synthetic"));
        }
        let mut col = with_default("b", Char(1), DdlDefault::Text("中".into()));
        assert!(create(kind, &[col.clone()]).is_ok());
        col.default = Some(DdlDefault::Null);
        col.nullable = false;
        assert!(create(kind, &[col.clone()]).is_err());
        col.nullable = true;
        col.pk = 1;
        assert!(create(kind, &[col]).is_err());
    }
}

#[test]
fn non_null_large_text_defaults_follow_family_support() {
    let columns = [with_default("c", Text, DdlDefault::Text("text".into()))];
    for kind in TARGETS {
        match kind {
            Mysql | OceanBase | TiDb | Dm => assert!(create(kind, &columns).is_err()),
            _ => assert!(create(kind, &columns).unwrap().contains("TEXT DEFAULT 'text'")),
        }
    }
}

#[test]
fn rejects_empty_definitions_views_and_invalid_name_components() {
    let valid = [DdlColumn::new("id", Integer)];
    for kind in TARGETS {
        let dialect = kind.dialect();
        assert!(create(kind, &[]).unwrap_err().contains("至少"));
        let view = Table { view: true, ..table("", "v") };
        assert!(dialect.create_table_sql(&view, &valid).unwrap_err().contains("视图"));
        for name in [
            "", "  ", "\t", "a\0b", "a\nb", "a.b", "*", "a;SELECT 1", "a--b", "a/*b*/",
        ] {
            let target = table("", name);
            assert!(dialect.create_table_sql(&target, &valid).is_err(), "{name:?}");
            if !name.is_empty() {
                let target = table(name, "t");
                assert!(dialect.create_table_sql(&target, &valid).is_err(), "{name:?}");
            }
            let columns = [valid[0].clone(), DdlColumn::new(name, Boolean)];
            assert!(create(kind, &columns).unwrap_err().contains("标识符"), "{name:?}");
        }
    }
}

#[test]
fn name_limits_check_each_component_and_distinguish_characters_from_bytes() {
    for (kind, limit) in [
        (Mysql, "名".repeat(64)),
        (Postgres, "名".repeat(21)),
        (Dm, "a".repeat(128)),
    ] {
        let columns = [DdlColumn::new(&limit, Integer)];
        let dialect = kind.dialect();
        assert!(dialect.create_table_sql(&table(&limit, &limit), &columns).is_ok());
        let long = limit + "x";
        assert!(dialect.create_table_sql(&table("", &long), &columns).is_err());
        assert!(dialect.create_table_sql(&table(&long, "t"), &columns).is_err());
        assert!(create(kind, &[DdlColumn::new(long, Text)]).is_err());
    }
    let columns = [DdlColumn::new("id", Integer)];
    assert!(Sqlite.dialect().create_table_sql(&table("", "SQLiTe_seq"), &columns).is_err());
    assert!(create(Mysql, &[DdlColumn::new("x ", Text)]).is_err());
    assert!(create(Mysql, &[DdlColumn::new("列\u{10000}", Text)]).is_err());
    assert!(create(Postgres, &[DdlColumn::new("列\u{10000}", Text)]).is_ok());
}

#[test]
fn unsupported_large_object_keys_fail_even_in_a_composite_key() {
    for ty in [Text, Binary] {
        let columns = [key("a", Integer, 1), key("b", ty, 2)];
        for kind in TARGETS {
            match kind {
                Mysql | TiDb | OceanBase | Dm => {
                    assert!(create(kind, &columns).unwrap_err().contains("主键"));
                }
                _ => assert!(create(kind, &columns).is_ok()),
            }
        }
    }
}

#[test]
fn duplicate_columns_observe_quoted_case_rules() {
    let a = DdlColumn::new("id", Integer);
    let b = DdlColumn::new("ID", Text);
    for kind in TARGETS {
        assert!(create(kind, &[a.clone(), a.clone()]).unwrap_err().contains("重复"));
        let insensitive = matches!(kind, Mysql | TiDb | OceanBase | Sqlite);
        assert_eq!(create(kind, &[a.clone(), b.clone()]).is_err(), insensitive);
    }
}

#[test]
fn key_positions_cannot_repeat_skip_or_force_an_oversized_allocation() {
    for (first, second) in [(1, 1), (2, 2), (0, 2), (1, 3), (usize::MAX, 0)] {
        let columns = [key("a", Integer, first), key("b", BigInt, second)];
        assert!(create(Postgres, &columns).unwrap_err().contains("主键序号"));
    }
}

#[test]
fn char_varchar_precision_and_scale_validate_both_sides_of_the_bounds() {
    for kind in TARGETS {
        let (fixed, variable, precision, scale) = match kind {
            Mysql | TiDb | OceanBase => (255, 16_383, 65, 30),
            Dm => (2_000, 4_000, 38, 38),
            _ => (10_485_760, 10_485_760, 1000, 1000),
        };
        let decimal = |precision, scale| Decimal { precision, scale };
        for ty in [
            Char(1), Char(fixed), VarChar(1), VarChar(variable),
            decimal(1, 0), decimal(precision, scale), decimal(scale, scale),
        ] {
            assert!(create(kind, &[DdlColumn::new("x", ty)]).is_ok(), "{kind:?} {ty:?}");
        }
        for ty in [
            Char(0), VarChar(0), Char(fixed + 1), VarChar(variable + 1), VarChar(u32::MAX),
            decimal(0, 0), decimal(precision + 1, 0), decimal(precision, scale + 1),
            decimal(1, 2), decimal(u32::MAX, u32::MAX), decimal(10, u32::MAX),
        ] {
            let columns = [DdlColumn::new("a", Text), DdlColumn::new("b", ty)];
            let err = create(kind, &columns).unwrap_err();
            assert!(err.contains("长度") || err.contains("精度"), "{kind:?} {ty:?} {err}");
        }
    }
}
