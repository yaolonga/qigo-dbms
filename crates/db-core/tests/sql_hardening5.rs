use db_core::Driver;

fn check(driver: Driver, sql: &str, expected: &[(&str, usize)]) {
    let parts = driver.split_statements(sql).unwrap();
    assert_eq!(parts.len(), expected.len(), "{driver:?}");
    let mut total = 0;
    let mut offset = 0;
    for (i, (part, &(text, count))) in parts.iter().zip(expected).enumerate() {
        assert!(*part == text, "{driver:?} part {i}");
        let start = offset + sql[offset..].find(text).unwrap();
        assert_eq!(part.as_ptr(), sql[start..].as_ptr(), "{driver:?} part {i}");
        offset = start + text.len();
        assert_eq!(driver.count_placeholders(part).unwrap(), count, "{driver:?} part {i}");
        total += count;
    }
    assert_eq!(driver.count_placeholders(sql).unwrap(), total, "{driver:?}");
}

fn reject(driver: Driver, sql: &str, reason: &str) {
    let Err(error) = driver.split_statements(sql) else {
        panic!("{driver:?} accepted invalid SQL");
    };
    assert_eq!(error, reason);
    assert_eq!(driver.count_placeholders(sql).unwrap_err(), reason);
}

#[test]
fn sqlite_bom_between_tokens_keeps_dollar_parameters_visible() {
    let part = "SELECT \u{feff}$1, (\u{feff}\u{feff}$名), ?1 + /*间隔*/\u{feff}$尾";
    check(Driver::Sqlite, part, &[(part, 4)]);
}

#[test]
fn sqlite_bom_before_a_parameter_keeps_its_suffix_opaque() {
    let first = "SELECT [列] || \u{feff}$域::名(x;?1:@a), \u{feff}$::键(';?2), ?";
    let sql = format!("{first}; SELECT ?3");
    check(Driver::Sqlite, &sql, &[(first, 3), ("SELECT ?3", 1)]);
}

#[test]
fn sqlite_bom_cannot_hide_a_malformed_dollar_suffix() {
    for tail in ["x;?1", "x y)", "x\u{85}y)", "x\u{7f}y)"] {
        let sql = format!("SELECT ?; SELECT 1 + \u{feff}$名({tail}");
        reject(Driver::Sqlite, &sql, "SQLite 参数后缀无效");
    }
}

#[test]
fn sqlite_bom_inside_a_name_or_a_quote_stays_in_that_token() {
    let first = "SELECT $甲\u{feff}$乙(x;?1), :\u{feff}(;@a), @域::\u{feff}名(;?), $尾\u{feff}";
    let last = "SELECT [\u{feff}$名(;?1)], '甲''\u{feff}$名(;?2)', \u{feff}$名(;)";
    let sql = format!("{first} \t; {last};");
    check(Driver::Sqlite, &sql, &[(first, 4), (last, 1)]);
}

#[test]
fn sqlite_ends_a_suffix_at_the_first_close_even_after_a_backslash() {
    let first = r"SELECT $名(('\;?1\), ?2, :键(), @名(/**/;--?3)";
    let last = "SELECT $名(\u{a0}\u{2028}　?1), ?4";
    let sql = format!("{first}; {last}");
    check(Driver::Sqlite, &sql, &[(first, 4), (last, 2)]);
}

const PG_PARAM_JUNK: &str = "PostgreSQL 参数编号后不能紧接标识符";

#[test]
fn postgres_numbered_parameter_needs_a_boundary_before_a_name() {
    for suffix in ["and", "_0", "列", "９", "\u{301}", "🧭", "\u{200d}"] {
        let sql = format!("SELECT $1; SELECT $002{suffix}, $3");
        reject(Driver::Postgres, &sql, PG_PARAM_JUNK);
    }
}

#[test]
fn postgres_parameter_junk_cannot_start_an_escape_string_or_swallow_a_tag() {
    for tail in [r"E'甲\';$9'", r"e'尾\'", "x$段$;$8$段$", "a$1"] {
        let sql = format!("SELECT $2; SELECT $1{tail}");
        reject(Driver::Postgres, &sql, PG_PARAM_JUNK);
    }
}

#[test]
fn postgres_separators_allow_a_new_escape_string_after_a_parameter() {
    for gap in [" ", "\t", "\u{b}", "\u{85}", "\u{a0}", "\u{2028}", "　", "/**/", "--\r"] {
        let first = format!(r"SELECT $1{gap}E'甲\';$8junk', $02::text");
        let sql = format!("{first}; SELECT $3");
        check(Driver::Postgres, &sql, &[(&first, 2), ("SELECT $3", 1)]);
    }
}

#[test]
fn postgres_rechecks_the_boundary_after_each_adjacent_dollar_token() {
    for delimiter in ["$$", "$片_2$", "$e\u{301}$"] {
        let body = format!("{delimiter}$7junk;E'\\;$8_\u{1b}{delimiter}");
        let first = format!("SELECT $01{body}$2{body}$3::int");
        check(Driver::Postgres, &first, &[(&first, 3)]);
        let invalid = format!("SELECT $1{body}$2名");
        reject(Driver::Postgres, &invalid, PG_PARAM_JUNK);
        let truncated = format!("SELECT $1; SELECT $2{delimiter}$7junk;");
        reject(Driver::Postgres, &truncated, "SQL 美元引号未闭合");
    }
}

#[test]
fn postgres_parameter_lookalikes_in_identifiers_and_strings_stay_inert() {
    let first = r#"SELECT "$1a"";$2b", 名$3c, E'甲\'$4d', U&'$5e\0061', $6"列""$7f""#;
    let last = "SELECT $8/*$9g*/+ $10 -- $11h";
    let sql = format!("{first}; {last}");
    check(Driver::Postgres, &sql, &[(first, 1), (last, 2)]);
}

#[test]
fn mysql_quoted_user_variables_use_their_own_delimiters() {
    let first = r#"SELECT @'甲\';?''乙', @"丙\";?""丁", @`列``;?\`, ?"#;
    let last = "SELECT ? + @'\\\u{1a};?', ?列, @\"\\\u{7f};?\", ?";
    let sql = format!("{first}; {last};");
    check(Driver::Mysql, &sql, &[(first, 1), (last, 2)]);
    reject(Driver::Mysql, r#"SELECT ?; SELECT @"尾\""#, "SQL 引号未闭合");
}

#[test]
fn mysql_dash_comment_requires_an_ascii_separator_even_next_to_markers() {
    for separator in ['\u{b}', '\u{1a}', '\u{7f}', '\u{85}', '\u{a0}', '\u{2028}', '　'] {
        let first = format!("SELECT ?--{separator}?");
        let sql = format!("{first}\n; SELECT ?");
        let count = if separator.is_ascii() { 1 } else { 2 };
        check(Driver::Mysql, &sql, &[(&first, count), ("SELECT ?", 1)]);
    }
}

#[test]
fn nul_is_rejected_even_after_an_earlier_parameter_error() {
    for (driver, tail) in [
        (Driver::Postgres, "$9junk, $片$\0$片$"),
        (Driver::Sqlite, "\u{feff}$名(x y), @键(\0)"),
        (Driver::Mysql, "@'\\\0;?'"),
    ] {
        let sql = format!("SELECT '样本'; SELECT {tail}");
        reject(driver, &sql, "SQL 不能包含 NUL");
    }
}

#[test]
fn megabyte_postgres_index_checks_the_very_next_character() {
    let digits = "0".repeat(1 << 20);
    let first = format!("SELECT ${digits}7$段$;$9junk$段$$8");
    let sql = format!("{first}; SELECT $9");
    check(Driver::Postgres, &sql, &[(&first, 2), ("SELECT $9", 1)]);
    let invalid = format!("SELECT $1; SELECT ${digits}7末");
    reject(Driver::Postgres, &invalid, PG_PARAM_JUNK);
}

#[test]
fn megabyte_sqlite_suffix_is_one_token_until_the_first_close() {
    let body = "甲;?1:'@$\u{feff}".repeat(1 << 17);
    let mut sql = format!("SELECT ?; SELECT \u{feff}$域::名({body}");
    assert!(sql.len() > 1 << 20);
    reject(Driver::Sqlite, &sql, "SQLite 参数后缀无效");
    sql.push_str("), ?2");
    check(Driver::Sqlite, &sql, &[("SELECT ?", 1), (&sql["SELECT ?; ".len()..], 2)]);
    sql.insert(sql.find('(').unwrap() + 1, '\u{9f}');
    reject(Driver::Sqlite, &sql, "SQLite 参数后缀无效");
}

#[test]
fn megabyte_mysql_line_comment_ends_only_at_lf() {
    let body = "\r?\u{85};'\u{2028}/*!\u{1a}".repeat(1 << 17);
    let first = format!("SELECT ?# {body}\n + ?");
    let mut sql = format!("{first}; SELECT ?");
    assert!(sql.len() > 1 << 20);
    check(Driver::Mysql, &sql, &[(&first, 2), ("SELECT ?", 1)]);
    sql.push_str("-- \r?\0");
    reject(Driver::Mysql, &sql, "SQL 不能包含 NUL");
}
