use db_core::Driver;

fn check(driver: Driver, first: &str, count: usize, last: &str) {
    let sql = format!("{first}; {last}");
    let parts = driver.split_statements(&sql).unwrap();
    assert_eq!(parts.len(), 2);
    assert!(parts[0] == first && parts[1] == last);
    assert_eq!(parts[0].as_ptr(), sql.as_ptr());
    assert_eq!(parts[1].as_ptr(), sql[first.len() + 2..].as_ptr());
    assert_eq!(driver.count_placeholders(parts[0]).unwrap(), count);
    assert_eq!(driver.count_placeholders(parts[1]).unwrap(), 1);
    assert_eq!(driver.count_placeholders(&sql).unwrap(), count + 1);
}

fn reject(driver: Driver, sql: &str, message: &str) {
    assert_eq!(driver.split_statements(sql).err().as_deref(), Some(message));
    assert_eq!(driver.count_placeholders(sql).unwrap_err(), message);
}

#[test]
fn sqlite_hex_ends_before_a_dollar_parameter() {
    for number in ["0x0", "0Xfa", "0xCA_FE", "0x1_2_3"] {
        let first = format!("SELECT {number}$域::键(x;?9), {number}$1");
        check(Driver::Sqlite, &first, 2, "SELECT ?");
    }
}

#[test]
fn sqlite_hex_does_not_hide_a_bad_parameter_suffix() {
    for suffix in ["(x", "(x y)", "(x\u{7f})", "(x\u{85})"] {
        let sql = format!("SELECT ?; SELECT 0xFF$名{suffix}");
        reject(Driver::Sqlite, &sql, "SQLite 参数后缀无效");
    }
}

#[test]
fn sqlite_requires_a_real_hex_prefix_at_the_token_start() {
    let first = "SELECT 0x$甲, 0x_FF$乙, 10xA$丙, 表0xEE$丁, 0xFG$戊, 0xFF$己";
    check(Driver::Sqlite, first, 1, "SELECT ?1");
}

#[test]
fn sqlite_suffix_keeps_quotes_and_unicode_opaque_until_the_close() {
    let first = "SELECT 0Xf$e\u{301}::键('\"[;?\\)@甲, [0xF$名;?], '0x1$乙'';?'";
    check(Driver::Sqlite, first, 2, "SELECT :末");
    reject(Driver::Sqlite, "SELECT 0xf$名(x)\u{1b}", "SQL 包含无效控制字符");
    reject(Driver::Sqlite, "SELECT 0xf$名( \0)", "SQL 不能包含 NUL");
}

#[test]
fn hex_followed_by_dollars_and_a_backslash_depends_on_the_dialect() {
    let first = r"SELECT 0xA$段$'甲\';?;$9'$段$$1";
    check(Driver::Postgres, first, 1, "SELECT $2");
    check(Driver::Mysql, first, 0, "SELECT ?");
    reject(Driver::Sqlite, first, "SQL 引号未闭合");
}

#[test]
fn sqlite_megabyte_hex_leaves_the_last_parameter_visible() {
    let hex = "CA_FE".repeat(1 << 18);
    let first = format!("SELECT 0x{hex}$列(x;?2)");
    check(Driver::Sqlite, &first, 1, "SELECT ?");
    reject(Driver::Sqlite, &first[..first.len() - 1], "SQLite 参数后缀无效");
}
