use db_core::Driver;

fn check(driver: Driver, sql: &str, expected: &[(&str, usize)]) {
    let parts = driver.split_statements(sql).unwrap();
    assert_eq!(parts.len(), expected.len(), "{driver:?}");
    let mut offset = 0;
    let mut total = 0;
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
fn postgres_exponents_end_before_a_numbered_parameter() {
    for number in ["1e2", ".5E3", "7.e1", "1.2e+3_4", "9_0.1_2E-3_4"] {
        let part = format!("SELECT {number}$1, {number}$02$3::int");
        check(Driver::Postgres, &part, &[(&part, 3)]);
    }
}

#[test]
fn postgres_digit_separators_and_base_prefixes_do_not_start_names() {
    let part = "SELECT 1_000$1, 0xCA_FE$2, 0O_71$3, 0b10_01$4, 0X_f$5";
    check(Driver::Postgres, part, &[(part, 5)]);
}

#[test]
fn postgres_dollar_quotes_after_numbers_hide_punctuation_and_controls() {
    for (number, tag) in [("1e2", "$$"), ("0xEE", "$段9$"), ("1_2", "$e\u{301}$")] {
        let first = format!("SELECT {number}{tag};$8junk\u{1b}'/*{tag}$1");
        let sql = format!("{first}; SELECT $2");
        check(Driver::Postgres, &sql, &[(&first, 1), ("SELECT $2", 1)]);
    }
}

#[test]
fn postgres_unclosed_dollar_quote_after_a_number_rejects_the_script() {
    for number in ["1e3", "0B_01", "8_9", "0o77"] {
        let sql = format!("SELECT $1; SELECT {number}$段$未闭合; SELECT $2");
        reject(Driver::Postgres, &sql, "SQL 美元引号未闭合");
    }
}

#[test]
fn postgres_parameter_after_a_number_still_checks_its_right_boundary() {
    for number in ["1.5e2", "0X_FF", "8_000"] {
        let sql = format!("SELECT $1; SELECT {number}$02列");
        reject(Driver::Postgres, &sql, "PostgreSQL 参数编号后不能紧接标识符");
    }
}

#[test]
fn postgres_numeric_lookalikes_in_names_do_not_expose_dollars() {
    let part = r#"SELECT e2$1, 列1_0$2, _0xFF$3, １e2$4, "1e2""$5", 表0b1$段$, 1e2$6"#;
    check(Driver::Postgres, part, &[(part, 1)]);
}

#[test]
fn postgres_number_syntax_does_not_extend_parameter_indices() {
    for index in ["1_000", "0b01", "0xFF", "0o77", "1e2", "1E-2"] {
        let sql = format!("SELECT {index}$1; SELECT ${index}");
        reject(Driver::Postgres, &sql, "PostgreSQL 参数编号后不能紧接标识符");
    }
}

#[test]
fn postgres_resumes_escape_and_identifier_quoting_after_a_dollar_body() {
    let first = r#"SELECT 0xE$片$E'尾\';$8$片$E'甲\';$9', 1E2$1"列"";$2""#;
    let sql = format!("{first}; SELECT $3");
    check(Driver::Postgres, &sql, &[(first, 1), ("SELECT $3", 1)]);
    reject(Driver::Postgres, r"SELECT 1e2$$'$$E'末\'", "SQL 引号未闭合");
}

#[test]
fn postgres_number_scan_stops_before_controls_and_unicode_spaces() {
    for c in ['\u{1f}', '\u{7f}', '\u{80}', '\u{9f}'] {
        let sql = format!("SELECT 0X_a{c}$1");
        reject(Driver::Postgres, &sql, "SQL 包含无效控制字符");
    }
    for gap in ['\u{a0}', '\u{2028}', '　'] {
        let part = format!("SELECT 1e2{gap}$1, 0b1$段{gap}尾$;$9$段{gap}尾$");
        check(Driver::Postgres, &part, &[(&part, 1)]);
    }
}

#[test]
fn postgres_next_line_control_separates_tokens_even_in_a_candidate_tag() {
    // U+0085 is whitespace in code but cannot belong to a dollar tag.
    let first = "SELECT 1e2\u{85}$1, 0b1$段\u{85}尾$";
    let last = "$9$段\u{85}尾$";
    let sql = format!("{first};{last}");
    check(Driver::Postgres, &sql, &[(first, 1), (last, 1)]);
}

#[test]
fn only_postgres_treats_paired_dollar_tags_as_quotes() {
    for tag in ["$$", "$片_2$", "$e\u{301}$"] {
        let first = format!("SELECT {tag}");
        let middle = "SELECT ?, '$2;?', $1, ?";
        let last = format!("SELECT {tag}, ?");
        let sql = format!("{first}; {middle}; {last}");
        check(Driver::Postgres, &sql, &[(&sql, 0)]);
        check(Driver::Mysql, &sql, &[(&first, 0), (middle, 2), (&last, 1)]);
        check(Driver::Sqlite, &sql, &[(&first, 1), (middle, 3), (&last, 2)]);
    }
}

#[test]
fn mysql_markers_can_touch_both_ends_of_escaped_strings() {
    for q in ['\'', '"'] {
        let first = format!(r"SELECT ?{q}\🧭{q}{q};?/*!{q}?, ?{q}尾\\{q}?");
        let sql = format!("{first}; SELECT ?");
        check(Driver::Mysql, &sql, &[(&first, 4), ("SELECT ?", 1)]);
        let invalid = format!(r"{first}; SELECT ?{q}\🧭\{q}?");
        reject(Driver::Mysql, &invalid, "SQL 引号未闭合");
    }
}

#[test]
fn sqlite_numbered_and_named_markers_can_touch_quoted_identifiers() {
    let first = r#"SELECT ?007$域::键('";?2)[尾\;?]:名, @名(x';?)`a``;?`?9"#;
    let sql = format!("{first}; SELECT ?3");
    check(Driver::Sqlite, &sql, &[(first, 5), ("SELECT ?3", 1)]);
    let invalid = format!("{first}; SELECT ?1$名([';?)[末");
    reject(Driver::Sqlite, &invalid, "SQL 引号未闭合");
}

#[test]
fn megabyte_postgres_exponent_leaves_a_dollar_boundary_at_the_end() {
    let groups = "_123".repeat(1 << 18);
    let first = format!("SELECT 1.5E+2{groups}$段$;$7junk$段$$1");
    assert!(first.len() > 1 << 20);
    let mut sql = format!("{first}; SELECT $2");
    check(Driver::Postgres, &sql, &[(&first, 1), ("SELECT $2", 1)]);
    sql.push_str("$末$");
    reject(Driver::Postgres, &sql, "SQL 美元引号未闭合");
    sql.push('\0');
    reject(Driver::Postgres, &sql, "SQL 不能包含 NUL");
}

#[test]
fn megabyte_mysql_backticks_close_after_a_literal_backslash() {
    let body = "甲``;?\\\u{1b}".repeat(1 << 17);
    let mut sql = format!("SELECT ?; SELECT ?`{body}\\");
    assert!(sql.len() > 1 << 20);
    reject(Driver::Mysql, &sql, "SQL 引号未闭合");
    sql.push_str("`?");
    let last = &sql["SELECT ?; ".len()..];
    check(Driver::Mysql, &sql, &[("SELECT ?", 1), (last, 2)]);
}

#[test]
fn megabyte_sqlite_namespace_path_keeps_the_final_suffix_opaque() {
    let path = "::甲$乙".repeat(1 << 17);
    let first = format!("SELECT ?1, @{path}(';?2), :末");
    assert!(first.len() > 1 << 20);
    let sql = format!("{first}; SELECT $3");
    check(Driver::Sqlite, &sql, &[(&first, 3), ("SELECT $3", 1)]);
    let invalid = format!("SELECT ?1; SELECT @{path}(';?2\u{85})");
    reject(Driver::Sqlite, &invalid, "SQLite 参数后缀无效");
}
