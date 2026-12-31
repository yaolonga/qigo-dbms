use db_core::{Column, DdlColumn, DdlDefault, DdlType, Driver, Edit, Structure, Table};

const DRIVERS: [Driver; 3] = [Driver::Mysql, Driver::Postgres, Driver::Sqlite];

fn table(name: &str) -> Table {
    Table {
        name: name.into(),
        schema: String::new(),
        view: false,
    }
}

#[test]
fn adjacent_delimiters_and_combining_marks_stay_in_their_component() {
    for driver in DRIVERS {
        let q = driver.dialect().quote_char();
        let name = format!("{q}中{q}{q}e\u{301}'?$9\\{q}");
        let escaped = format!("{q}{q}{q}中{q}{q}{q}{q}e\u{301}'?$9\\{q}{q}{q}");
        let mut target = table(&name);
        target.schema = format!("前{q}");
        let expected = format!("{q}前{q}{q}{q}.{escaped}");
        assert_eq!(driver.quote(&name), escaped);
        assert_eq!(driver.qualified(&target), expected);
        assert_eq!(driver.dialect().qualified(&target).unwrap(), expected);
        let sql = format!("SELECT {expected}; SELECT 2");
        let first = format!("SELECT {expected}");
        assert_eq!(driver.split_statements(&sql).unwrap(), [first.as_str(), "SELECT 2"]);
        assert_eq!(driver.count_placeholders(&sql).unwrap(), 0);
    }
}

#[test]
fn checked_names_reject_controls_even_between_doubled_delimiters() {
    for driver in DRIVERS {
        let q = driver.dialect().quote_char();
        for control in ['\0', '\t', '\r', '\n', '\u{1f}', '\u{7f}', '\u{85}', '\u{9f}'] {
            let name = format!("甲{q}{control}{q}乙");
            assert!(driver.dialect().quote_identifier(&name).is_err());
            assert_eq!(driver.quote(&name), format!("{q}甲{q}{q}{control}{q}{q}乙{q}"));
        }
    }
}

#[test]
fn update_counts_markers_only_outside_identifiers_and_preserves_bound_controls() {
    for driver in DRIVERS {
        let column = |name: &str, pk| Column {
            name: name.into(),
            data_type: "TEXT".into(),
            pk,
            nullable: true,
            read_only: false,
        };
        let structure = Structure {
            columns: vec![column("列?`\"$2", 0), column("键$1?\"`", 1)],
            indexes: vec![],
        };
        let edit = Edit {
            column: structure.columns[0].name.clone(),
            value: Some("文\0本\r\n' ; ? $8 🧭".into()),
            keys: [(structure.columns[1].name.clone(), "\u{1a}:键;".into())].into(),
        };
        let (sql, values) = driver.update_sql(&table("表?$3"), &structure, &edit).unwrap();
        assert_eq!(values, [edit.value, Some("\u{1a}:键;".into())]);
        assert_eq!(driver.count_placeholders(&sql).unwrap(), values.len());
        assert_eq!(driver.split_statements(&sql).unwrap(), [sql.as_str()]);
    }
}

#[test]
fn ddl_defaults_cannot_add_statements_or_parameters() {
    for driver in DRIVERS {
        for text in ["", "'';?;$2", "🧭'; -- ?\r\n/* $3 */", "末尾;\\", "a\\';?\u{1a}"] {
            let mut column = DdlColumn::new("名", DdlType::VarChar(64));
            column.default = Some(DdlDefault::Text(text.into()));
            let ddl = driver.dialect().create_table_sql(&table("表"), &[column]).unwrap();
            let script = format!("{ddl}; SELECT 1;");
            assert_eq!(driver.split_statements(&script).unwrap(), [ddl.as_str(), "SELECT 1"]);
            assert_eq!(driver.count_placeholders(&script).unwrap(), 0);
        }
    }
}

fn check(driver: Driver, sql: &str, expected: &[&str], count: usize) {
    let parts = driver.split_statements(sql).unwrap();
    assert_eq!(parts, expected, "{driver:?}");
    assert_eq!(driver.count_placeholders(sql).unwrap(), count, "{driver:?}");
    let per_part: usize = parts
        .iter()
        .map(|part| driver.count_placeholders(part).unwrap())
        .sum();
    assert_eq!(per_part, count, "{driver:?}");
}

#[test]
fn empty_statements_disappear_but_quoted_empty_text_is_code() {
    for driver in DRIVERS {
        for empty in ["", "\u{feff} \t\r\n　", " ; ;;; ", "-- ; '? $9", "/**/; /* ; */ ;"] {
            check(driver, empty, &[], 0);
        }
        check(
            driver,
            "\u{feff} ; ; \t SELECT '' ; /* ; */ ;\n '' ;; SELECT ';'　",
            &["SELECT ''", "''", "SELECT ';'"],
            0,
        );
    }
}

#[test]
fn doubled_quotes_and_multiline_strings_hide_internal_semicolons() {
    let first = "SELECT '中'';? $8;''🧭\r\n-- ; /*', '''', 'e\u{301}；尾'";
    let second = "SELECT \"列\"\";? $7\", '；'";
    for driver in DRIVERS {
        let sql = format!(" {first};\t{second}; ;");
        check(driver, &sql, &[first, second], 0);
    }
}

#[test]
fn comments_stay_attached_and_do_not_create_parameters() {
    let first = "/* 前; ? */ SELECT 1 -- $1; '\r\n + 2 /* ; */";
    let second = "-- 注释 ; ?\nSELECT '/*' -- ; $8";
    for driver in DRIVERS {
        let sql = format!("-- 空; ?\n; {first}; /**/; {second}");
        check(driver, &sql, &[first, second], 0);
    }
}

#[test]
fn mysql_backslash_escapes_strings_but_never_backticks() {
    let first = r#"SELECT 'a\';?中', "b\";?", 'c\\', `d``;?\`, ?"#;
    let second = "SELECT ? # ; ? '";
    let sql = format!("{first}; {second}\n; # 纯注释 ?");
    check(Driver::Mysql, &sql, &[first, second], 2);
    for driver in [Driver::Sqlite, Driver::Postgres] {
        check(driver, r"SELECT '尾\'; SELECT 2", &[r"SELECT '尾\'", "SELECT 2"], 0);
    }
}

#[test]
fn mysql_dash_comment_requires_a_separator() {
    let sql = "SELECT 1--2, ?; SELECT ? --\t? ;\r\n; SELECT ? -- ?;";
    check(
        Driver::Mysql,
        sql,
        &["SELECT 1--2, ?", "SELECT ? --\t? ;", "SELECT ? -- ?;"],
        3,
    );
    for driver in [Driver::Postgres, Driver::Sqlite] {
        check(driver, "SELECT 1--2, ?; $8", &["SELECT 1--2, ?; $8"], 0);
    }
}

#[test]
fn postgres_escape_strings_and_dollar_tags_close_only_at_their_own_delimiter() {
    let first = r"SELECT E'a\';$2', e'\\', $$; $1 ' --$$, $1";
    let second = "SELECT $段_2$🧭; $段_3$ ? $3 /* $段_2$, $4";
    let third = r"SELECT nameE'尾\', $5";
    let sql = format!("{first};{second}; {third};");
    check(Driver::Postgres, &sql, &[first, second, third], 3);
}

#[test]
fn nested_blocks_and_bare_cr_follow_the_driver() {
    let sql = "/* /* 内 */ SELECT ?; /* 尾 */ */ SELECT ?";
    check(Driver::Postgres, sql, &[sql], 0);
    for driver in [Driver::Mysql, Driver::Sqlite] {
        check(driver, sql, &["/* /* 内 */ SELECT ?", "/* 尾 */ */ SELECT ?"], 2);
        check(driver, "-- ?\rSELECT ?", &[], 0);
    }
    check(Driver::Postgres, "-- $1\rSELECT $2", &["-- $1\rSELECT $2"], 1);
}

#[test]
fn postgres_counts_occurrences_without_parsing_indices_or_json_operators() {
    let sql = r#"SELECT $1::text, $1, $12, 列$3, a$tag$, "$9", doc ? '键', doc ?| $4"#;
    check(Driver::Postgres, sql, &[sql], 4);
    let long = ["SELECT $", &"9".repeat(1024)].concat();
    check(Driver::Postgres, &long, &[&long], 1);
}

#[test]
fn sqlite_named_numbered_and_anonymous_markers_are_distinct_from_names() {
    let sql = "SELECT [;?1], `a``;:p`, 项$1, ?, ?12, :名, @名, $名, :名, ':名;@键'";
    check(Driver::Sqlite, sql, &[sql], 6);
    check(Driver::Mysql, "SELECT $1, @a, :a, ?", &["SELECT $1, @a, :a, ?"], 1);
}

#[test]
fn existing_catalog_templates_match_their_binding_lists() {
    for driver in DRIVERS {
        let dialect = driver.dialect();
        let mut target = table("名?$3");
        if driver == Driver::Postgres {
            target.schema = "域$1".into();
        }
        for query in [dialect.columns_query(&target), dialect.indexes_query(&target)] {
            let query = query.unwrap();
            assert_eq!(driver.count_placeholders(query.sql).unwrap(), query.params.len());
        }
    }
}

fn reject(driver: Driver, suffix: &str) {
    let sql = format!("SELECT '仅作标记'; SELECT {suffix}");
    let error = driver.split_statements(&sql).unwrap_err();
    assert_eq!(error, driver.count_placeholders(&sql).unwrap_err());
    assert!(!error.contains("仅作标记"));
    assert!(!error.contains("SELECT"));
}

#[test]
fn unterminated_suffix_rejects_the_whole_script_without_echoing_sql() {
    for driver in DRIVERS {
        for suffix in ["'中;", "'a''", "\"a\"\"", "/*/", "/* 🧭;"] {
            reject(driver, suffix);
        }
    }
    for driver in [Driver::Mysql, Driver::Sqlite] {
        reject(driver, "`a``");
    }
    for suffix in ["$$;", "$tag$; $Tag$", "/* /* */", r"E'尾\'", r"e'\"] {
        reject(Driver::Postgres, suffix);
    }
    reject(Driver::Sqlite, "[表;");
    reject(Driver::Mysql, r"'尾\");
    reject(Driver::Mysql, "/*! SELECT ? */");
    reject(Driver::Mysql, "/*M! SELECT ? */");
}

#[test]
fn nul_is_never_truncated_and_other_controls_cannot_hide_in_unquoted_words() {
    for driver in DRIVERS {
        for suffix in ["\0", "'a\0b'", "\"a\0\"", "-- \0", "/*\0*/", "x\u{7f}y", "甲\u{9f}乙"] {
            reject(driver, suffix);
        }
        let sql = "SELECT 'a\u{1a};? $1\u{7f}\u{9f}'";
        check(driver, sql, &[sql], 0);
    }
}

#[test]
fn deep_comments_and_long_quote_runs_do_not_require_recursion() {
    let nested = ["/*".repeat(4096), "$1;".into(), "*/".repeat(4096)].concat();
    let literal = format!("SELECT '{};🧭$2', $1", "''".repeat(8192));
    let sql = format!("{nested}; {literal};");
    check(Driver::Postgres, &sql, &[&literal], 1);
}

#[test]
fn sqlite_parameter_suffixes_can_contain_punctuation() {
    let first = "SELECT $scope::key(x;?1), :名, $other::nested::id";
    let sql = format!("{first}; SELECT ?2");
    check(Driver::Sqlite, &sql, &[first, "SELECT ?2"], 4);
    reject(Driver::Sqlite, "$scope::key(unclosed");
}
