use db_core::Driver;

const DRIVERS: [Driver; 3] = [Driver::Mysql, Driver::Postgres, Driver::Sqlite];

fn check(driver: Driver, sql: &str, expected: &[&str], count: usize) {
    let parts = driver.split_statements(sql).unwrap();
    assert_eq!(parts.len(), expected.len(), "{driver:?}");
    assert_eq!(driver.count_placeholders(sql).unwrap(), count, "{driver:?}");
    let mut total = 0;
    for (i, part) in parts.into_iter().enumerate() {
        assert!(part == expected[i], "{driver:?} part {i}");
        assert!(sql.as_bytes().as_ptr_range().contains(&part.as_ptr()));
        total += driver.count_placeholders(part).unwrap();
    }
    assert_eq!(total, count, "{driver:?}");
}

fn reject(driver: Driver, sql: &str) {
    let Err(error) = driver.split_statements(sql) else {
        panic!("{driver:?} accepted invalid SQL");
    };
    assert_eq!(driver.count_placeholders(sql).unwrap_err(), error);
    assert!(!error.contains("样本"));
}

#[test]
fn quoted_identifiers_keep_comment_openers_and_statement_markers_inert() {
    for driver in DRIVERS {
        let q = driver.dialect().quote_char();
        let marker = if driver == Driver::Postgres { "$1" } else { "?" };
        for n in 0..=7 {
            let run = q.to_string().repeat(n);
            let name = format!("{run}甲\\{run}；'?$2:@尾{run}");
            let doubled = run.repeat(2);
            let quoted = format!("{q}{doubled}甲\\{doubled}；'?$2:@尾{doubled}{q}");
            assert_eq!(driver.dialect().quote_identifier(&name).unwrap(), quoted);

            // Legacy quoting also accepts raw delimiters and comment syntax.
            let raw = driver.quote(&format!("{run};/*! ? */-- $7;:名{run}"));
            assert_eq!(raw, format!("{q}{doubled};/*! ? */-- $7;:名{doubled}{q}"));
            let first = format!("SELECT {quoted}.{raw}, {marker}");
            let sql = format!("{first}; SELECT 1");
            check(driver, &sql, &[&first, "SELECT 1"], 1);
        }
    }
}

#[test]
fn escape_parity_controls_whether_the_next_semicolon_splits() {
    for (driver, open, close, marker) in [
        (Driver::Mysql, "'", "'", "?"),
        (Driver::Mysql, "\"", "\"", "?"),
        (Driver::Postgres, "E'", "'", "$3"),
    ] {
        for n in 1..=8 {
            let head = format!("SELECT {open}样本{}{close}", "\\".repeat(n));
            let next = format!("SELECT {marker}");
            let sql = format!("{head};{next}");
            if n % 2 == 0 {
                check(driver, &sql, &[&head, &next], 1);
            } else {
                reject(driver, &sql);
                let first = format!("{sql}{close}");
                check(driver, &format!("{first};{next}"), &[&first, &next], 1);
            }
        }
    }
}

#[test]
fn postgres_escape_mode_follows_newline_separated_string_parts() {
    for gap in ["\n", "\r", " \t\r\n ", "-- '$8;\r\n -- ;\n\t", "\n-- $6;\r"] {
        let first = format!("SELECT e'甲'{gap}'乙\\';$9'{gap}'丙\\';$8', $1");
        let sql = format!("{first}; SELECT $2");
        check(Driver::Postgres, &sql, &[&first, "SELECT $2"], 2);
    }
}

#[test]
fn postgres_escape_mode_stops_at_other_tokens_and_statement_boundaries() {
    for gap in [" ", "\t", "\u{2028}", "\n/* 间隔 */\n", ",\n", " ||\n"] {
        let first = format!("SELECT E'a'{gap}'尾\\'");
        let sql = format!("{first}; SELECT $1");
        check(Driver::Postgres, &sql, &[&first, "SELECT $1"], 1);
    }
    check(
        Driver::Postgres,
        "SELECT E'a';\n'尾\\'; SELECT 'a'\n'尾\\', $1",
        &["SELECT E'a'", "'尾\\'", "SELECT 'a'\n'尾\\', $1"],
        1,
    );
}

#[test]
fn postgres_unclosed_continuation_rejects_previous_statements_too() {
    reject(Driver::Postgres, "SELECT '样本', $1; SELECT E'a'\n'尾\\'");
    reject(Driver::Postgres, "SELECT '样本'; SELECT e''-- 附注\r'\\'; $8");
}

#[test]
fn postgres_looking_for_continuations_keeps_trailing_comments() {
    let first = "SELECT E'甲' -- '$9;\r\n -- ';$7";
    let last = "SELECT e'乙', $1, E'丙'\n-- '尾\\';$2";
    let sql = format!("{first}\t\n; -- ;\n; {last}  ");
    check(Driver::Postgres, &sql, &[first, last], 1);
}

#[test]
fn postgres_unicode_spacing_inside_a_dollar_tag_is_part_of_the_delimiter() {
    let first = "SELECT $段　名$甲;$7; $段 名$乙;$段　名$, $1";
    let sql = format!("{first}; SELECT $1");
    check(Driver::Postgres, &sql, &[first, "SELECT $1"], 2);
    reject(Driver::Postgres, "SELECT '样本'; SELECT $a\u{a0}b$; $a b$");
}

#[test]
fn sqlite_named_parameters_keep_unicode_spacing_before_the_suffix() {
    for prefix in [":", "@", "$"] {
        let first = format!("SELECT {prefix}域::甲　乙(x;?7), {prefix}\u{a0}名(末;:名), ?2");
        let sql = format!("{first}; SELECT ?");
        check(Driver::Sqlite, &sql, &[&first, "SELECT ?"], 4);
        reject(Driver::Sqlite, &format!("SELECT '样本'; SELECT {prefix}甲　乙(x;?"));
    }
}

#[test]
fn sqlite_trims_outer_whitespace_without_changing_parameter_names() {
    let sql = "　 SELECT :　 \t; SELECT @名\u{a0}\r\n;　SELECT $域::名　";
    check(
        Driver::Sqlite,
        sql,
        &["SELECT :　", "SELECT @名\u{a0}", "SELECT $域::名　"],
        3,
    );
    let comment = "SELECT :名　 -- 尾注";
    check(Driver::Sqlite, &format!("{comment}  \r\n;"), &[comment], 1);
}

#[test]
fn ascii_whitespace_ends_names_and_never_extends_a_dollar_tag() {
    let pg = "SELECT $a b$, $1";
    check(Driver::Postgres, pg, &[pg], 1);
    let sqlite = "SELECT :名 + (?1), @名\t+ $名, ?2";
    check(Driver::Sqlite, sqlite, &[sqlite], 5);
    for space in [" ", "\n", "\t"] {
        reject(Driver::Sqlite, &format!("SELECT '样本', :名(x{space}y)"));
    }
}

#[test]
fn controls_cannot_bypass_validation_inside_tags_names_or_string_gaps() {
    for c in ('\0'..='\u{1f}').chain('\u{7f}'..='\u{9f}') {
        let sql = format!("SELECT '样本'; {c};");
        for driver in DRIVERS {
            if matches!(c, '\t'..='\r' | '\u{85}') {
                check(driver, &sql, &["SELECT '样本'"], 0);
            } else {
                reject(driver, &sql);
                reject(driver, &format!("SELECT '样本', 甲{c}乙"));
            }
        }
        reject(Driver::Sqlite, &format!("SELECT '样本', $名(x{c}y)"));
        if !c.is_whitespace() {
            reject(Driver::Sqlite, &format!("SELECT '样本', :甲{c}乙(x;?)"));
            reject(Driver::Postgres, &format!("SELECT '样本', $甲{c}乙$x$甲{c}乙$"));
            reject(Driver::Postgres, &format!("SELECT E'样本'\n{c}'尾'"));
        }
    }
}

#[test]
fn empty_segments_around_quoted_tokens_do_not_reuse_previous_code() {
    let empty = "　; /* ' ; ? $1 */ ; -- ; $1 ?\r\n ;;;".repeat(2048);
    for (driver, first, last) in [
        (Driver::Mysql, "\"\"", "SELECT ?"),
        (Driver::Postgres, "$$$$", "SELECT $1"),
        (Driver::Sqlite, "[]", "SELECT :名"),
    ] {
        let sql = format!("\u{feff}{empty}{first};{empty}{last};{empty}");
        check(driver, &sql, &[first, last], 1);
    }
}

#[test]
fn long_sparse_identifier_escaping_preserves_multibyte_edges() {
    let text = "字a".repeat(1 << 18);
    for driver in DRIVERS {
        let q = driver.dialect().quote_char();
        let name = format!("{text}{q}🧭;?$9");
        let quoted = driver.quote(&name);
        assert_eq!(quoted.len(), name.len() + 3);
        assert!(quoted.starts_with(q) && quoted[1..].starts_with(&text));
        assert!(quoted.ends_with(&format!("{q}{q}🧭;?$9{q}")));
        let sql = format!("{quoted}; SELECT 1");
        check(driver, &sql, &[&quoted, "SELECT 1"], 0);
    }
}

#[test]
fn megabyte_escape_continuations_are_iterative_and_fail_closed_at_eof() {
    let part = "\r\n-- $9;\n'甲\\';$7;乙'";
    let body = part.repeat((1 << 20) / part.len() + 1);
    let first = format!("SELECT E'样本'{body}");
    let sql = format!("{first}; SELECT $1");
    check(Driver::Postgres, &sql, &[&first, "SELECT $1"], 1);
    reject(Driver::Postgres, &format!("SELECT $1; {first}\n'尾\\'"));
    reject(Driver::Postgres, &format!("{sql}\0"));
}

#[test]
fn long_dollar_tags_require_an_exact_match_after_repeated_near_matches() {
    let prefix = "段_".repeat(1024);
    let tag = format!("${prefix}A$");
    let body = format!("${prefix}a$;$8;'").repeat(256);
    let first = format!("SELECT {tag}样本{body}{tag}, $2");
    let sql = format!("{first}; SELECT $3");
    check(Driver::Postgres, &sql, &[&first, "SELECT $3"], 2);
    reject(Driver::Postgres, &format!("SELECT $1; SELECT {tag}样本{body}"));
}

#[test]
fn large_counts_and_long_sqlite_indices_are_occurrences_not_slot_numbers() {
    let index = "9".repeat(1 << 20);
    let repeats = 1 << 16;
    let first = format!("SELECT ?{index}{}", ", :名(x;?1)".repeat(repeats));
    let sql = format!("{first}; SELECT ?0, ?0");
    check(Driver::Sqlite, &sql, &[&first, "SELECT ?0, ?0"], repeats + 3);
}
