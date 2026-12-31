use db_core::Driver;

fn check(driver: Driver, sql: &str, expected: &[(&str, usize)]) {
    let parts = driver.split_statements(sql).unwrap();
    assert_eq!(parts.len(), expected.len(), "{driver:?}");
    let mut total = 0;
    for (i, (part, &(text, count))) in parts.iter().zip(expected).enumerate() {
        assert!(*part == text, "{driver:?} part {i}");
        assert!(sql.as_bytes().as_ptr_range().contains(&part.as_ptr()));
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
fn a_retained_bom_at_the_start_of_a_slice_cannot_absorb_a_marker() {
    for driver in [Driver::Postgres, Driver::Sqlite] {
        let sql = "\u{feff}\u{feff}$1; \t　\u{feff}$2; 名\u{feff}$3";
        check(driver, sql, &[("\u{feff}$1", 1), ("\u{feff}$2", 1), ("名\u{feff}$3", 0)]);
    }
}

#[test]
fn only_leading_boms_are_trivia_and_the_original_slice_is_preserved() {
    let empty = "\u{feff} -- ? $1\n\u{feff} /* ; */";
    for (driver, marker) in [
        (Driver::Mysql, "?"),
        (Driver::Postgres, "$1"),
        (Driver::Sqlite, "$名(;?2)"),
    ] {
        let part = format!("\u{feff} /*前*/ \u{feff}\u{feff}{marker}, '\u{feff};? $2'");
        let sql = format!("\u{feff}; {empty};　{part} ; {empty}");
        check(driver, &sql, &[(&part, 1)]);
    }
    let tag = "SELECT $甲\u{feff}乙$;$7$甲\u{feff}乙$, $1";
    check(Driver::Postgres, tag, &[(tag, 1)]);
}

#[test]
fn postgres_dollar_quote_after_a_statement_bom_stays_whole() {
    for tag in ["$$", "$_段9$", "$e\u{301}$"] {
        let part = format!("\u{feff}{tag}字;$9;-- '{tag}, $1");
        let sql = format!("SELECT $2;\r\n{part}; SELECT $3");
        check(Driver::Postgres, &sql, &[("SELECT $2", 1), (&part, 1), ("SELECT $3", 1)]);
    }
}

#[test]
fn postgres_escape_prefix_after_a_statement_bom_keeps_its_mode() {
    let part = "\u{feff}E'甲\\';$8'\n'乙\\';$9', $1";
    let sql = format!("SELECT 0;　{part}; SELECT $2");
    check(Driver::Postgres, &sql, &[("SELECT 0", 0), (part, 1), ("SELECT $2", 1)]);
}

#[test]
fn a_retained_bom_cannot_hide_an_unterminated_token() {
    for (driver, token, reason) in [
        (Driver::Postgres, "$段$正文", "SQL 美元引号未闭合"),
        (Driver::Postgres, r"e'尾\'", "SQL 引号未闭合"),
        (Driver::Sqlite, "$名::键(x;?7", "SQLite 参数后缀无效"),
    ] {
        reject(driver, &format!("SELECT '样本'; \u{feff}{token}"), reason);
    }
}

#[test]
fn mysql_prepared_markers_need_a_right_boundary() {
    for suffix in ["a", "Z", "0", "_列", "$1", "表", "e\u{301}"] {
        let part = format!("SELECT ?{suffix}, ? + ?, '?{suffix}'");
        check(Driver::Mysql, &part, &[(&part, 2)]);
    }
    let sql = "SELECT ?0, ?12, ?, ??";
    check(Driver::Mysql, sql, &[(sql, 3)]);
    check(Driver::Sqlite, sql, &[(sql, 5)]);
}

#[test]
fn sqlite_double_colons_do_not_start_a_second_named_marker() {
    let part = "SELECT id::text, ?1::int, '::名', :a::b(x;?7), @p, $p";
    check(Driver::Sqlite, part, &[(part, 4)]);
    for prefix in [":", "@", "$"] {
        let part = format!("SELECT {prefix}::域::键(x;?1), {prefix}::::名(;:p), ?2");
        check(Driver::Sqlite, &part, &[(&part, 3)]);
    }
}

#[test]
fn sqlite_namespace_needs_a_name_before_it_can_swallow_a_suffix() {
    for prefix in [":", "@", "$"] {
        let part = format!("SELECT {prefix}::(?1), {prefix}::名(?1;@p), {prefix}::");
        check(Driver::Sqlite, &part, &[(&part, 2)]);
        for tail in ["x;?1", "x\u{85}y)", "x\u{7f}y)"] {
            let sql = format!("SELECT 1; SELECT {prefix}::名({tail}");
            reject(Driver::Sqlite, &sql, "SQLite 参数后缀无效");
        }
    }
}

#[test]
fn introducers_and_identifier_quotes_follow_their_dialect() {
    let mysql = r"_utf8mb4'甲\';?''乙', N'丙\';?''丁', `列\``;?`, ?";
    let pg = r#"U&"列"";!0061$8" UESCAPE '!', U&'甲'';\0062$7', $1"#;
    let sqlite = r"[列\], [!';:@参数], `甲\``;?`, '乙\', :键";
    for (driver, expr, last) in [
        (Driver::Mysql, mysql, "SELECT ?"),
        (Driver::Postgres, pg, "SELECT $2"),
        (Driver::Sqlite, sqlite, "SELECT ?2"),
    ] {
        let first = format!("SELECT {expr}");
        check(driver, &format!("{first};{last}"), &[(&first, 1), (last, 1)]);
    }
}

#[test]
fn mysql_marker_boundaries_keep_punctuation_and_comments_separate() {
    for tail in ["+1", "/**/", "# ?\n", "-- ?\r\n", "　AS 列", "\u{85}", ""] {
        let sql = format!("SELECT ?{tail}");
        check(Driver::Mysql, &sql, &[(sql.trim_end(), 1)]);
    }
    let part = "SELECT ?/*?a*/+?, ?--2, ?-- ?名";
    check(Driver::Mysql, part, &[(part, 4)]);
}

#[test]
fn dollar_delimiters_match_exact_scalars_even_with_a_shared_dollar() {
    for (tag, other) in [("é", "e\u{301}"), ("甲\u{200d}乙", "甲乙"), ("１２", "12")] {
        // The last '$' of the near match also begins the real closer.
        let part = format!("SELECT ${tag}$;${other}$;$8;'${other}${tag}$, $1");
        check(Driver::Postgres, &part, &[(&part, 1)]);
        let invalid = format!("SELECT $2; SELECT ${tag}$;${other}$");
        reject(Driver::Postgres, &invalid, "SQL 美元引号未闭合");
    }
}

#[test]
fn positional_markers_touch_dollar_quotes_without_becoming_tags() {
    let part = "SELECT $0$1, $0002::text, ($$;$9$$)$3, $x$;$8$x$$4, 名$5$6";
    check(Driver::Postgres, part, &[(part, 5)]);
}

#[test]
fn control_after_a_marker_is_code_but_a_dollar_body_is_opaque() {
    for control in ['\u{1}', '\u{1b}', '\u{7f}', '\u{80}', '\u{9f}'] {
        let statement = format!("SELECT $段${control};$7$段$, $1");
        check(Driver::Postgres, &statement, &[(&statement, 1)]);
        for (driver, marker) in [
            (Driver::Mysql, "?"),
            (Driver::Postgres, "$1"),
            (Driver::Sqlite, "?1"),
        ] {
            let sql = format!("SELECT '样本'; SELECT {marker}{control}名");
            reject(driver, &sql, "SQL 包含无效控制字符");
        }
    }
    reject(Driver::Postgres, "SELECT $段$\0;$7$段$", "SQL 不能包含 NUL");
}

#[test]
fn megabyte_mysql_escape_pairs_preserve_the_final_marker_boundary() {
    let body = r"\字\';?''".repeat(1 << 17);
    let part = format!("SELECT _utf8mb4'{body}', ?列, ?");
    assert!(part.len() > 1 << 20);
    let sql = format!("{part}; SELECT ?");
    check(Driver::Mysql, &sql, &[(&part, 1), ("SELECT ?", 1)]);
    let truncated = format!("SELECT ?; SELECT _utf8mb4'{body}\\'");
    reject(Driver::Mysql, &truncated, "SQL 引号未闭合");
}

#[test]
fn megabyte_sqlite_colon_runs_respect_parity_and_root_names() {
    let pairs = "::".repeat(1 << 19);
    let first = format!("SELECT x{pairs}名(?1), y{pairs}:名(x;?2), ${pairs}名(;@x)");
    check(Driver::Sqlite, &first, &[(&first, 3)]);
    let incomplete = format!("SELECT ?; SELECT @{pairs}名(;?1");
    reject(Driver::Sqlite, &incomplete, "SQLite 参数后缀无效");
}

#[test]
fn many_nonempty_postgres_slices_borrow_distinct_ranges_and_fail_together() {
    let part = "\u{feff}$段$;$7$段$, $1";
    let record = format!("{part};\n");
    let n = (1 << 16) + 1;
    let mut sql = record.repeat(n);
    assert!(sql.len() > 1 << 20);
    let parts = Driver::Postgres.split_statements(&sql).unwrap();
    assert_eq!(parts.len(), n);
    for (i, slice) in parts.iter().enumerate() {
        // Only the initial BOM of the whole input is removed.
        let skip = if i == 0 { '\u{feff}'.len_utf8() } else { 0 };
        assert_eq!(*slice, &part[skip..]);
        assert_eq!(slice.as_ptr(), sql[i * record.len() + skip..].as_ptr());
    }
    assert_eq!(Driver::Postgres.count_placeholders(&sql).unwrap(), n);
    sql.push_str("\u{feff}$末$");
    reject(Driver::Postgres, &sql, "SQL 美元引号未闭合");
}
