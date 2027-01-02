//! Exercise the public path without opening a socket. The invalid DNS label
//! is checked after login fields, even if a check under test is missing.
use db_core::{Driver, Profile, Request};

const BAD_HOST: &str = "请填写单个有效的 MySQL 主机地址，端口请单独填写";
const BAD_USER: &str = "MySQL 用户名无效";
const BAD_DB: &str = "MySQL 数据库标识符无效";

fn profile() -> Profile {
    Profile {
        id: "mysql-offline-6".into(),
        name: "离线校验".into(),
        driver: Driver::Mysql,
        host: "-guard.invalid".into(),
        port: 3306,
        user: "读者@租户#集群".into(),
        database: "默认库".into(),
        tls: true,
            auth_source: String::new(),
            db_index: 0,
            redis: Default::default(),
            timeout_ms: 0,
    }
}

#[track_caller]
fn check(p: &Profile, db: &str, password: &str, expected: &str) {
    let result = db_drivers::run(p, Some(password), db, Request::Tables);
    // Don't print external fields or the returned message even on failure.
    assert!(matches!(result, Err(ref e) if e == expected), "expected {expected}");
}

#[track_caller]
fn check_names(value: &str, user_error: &str, db_error: &str) {
    let password = ["仅供", "-离线-", "🌱", "\u{206e}"].concat();
    let mut p = profile();
    p.user = value.into();
    check(&p, "", &password, user_error);
    let mut p = profile();
    check(&p, value, &password, db_error);
    p.database = value.into();
    check(&p, "", &password, db_error);
    check(&p, "指定库", &password, BAD_HOST);
}

#[test]
fn pasted_authorities_may_end_before_the_host() {
    let sample = ["假", "-数据"].concat();
    for user in ["", "读者", "读者@租户#集群"] {
        for tail in ["@", "@尾@"] {
            let value = [user, ":", &sample, tail].concat();
            check_names(&value, BAD_USER, BAD_DB);
        }
    }
}

#[test]
fn parenthesized_connector_options_are_private() {
    let sample = ["假", "-选项"].concat();
    for key in ["pWd", "pa\u{600}ssword", "password\u{fe0f}2"] {
        let value = ["address=(user=读者)(", key, "　=", &sample, ")"].concat();
        check_names(&value, BAD_USER, BAD_DB);
    }
}

#[test]
fn quoted_password_keys_in_pasted_objects_are_private() {
    let sample = ["离线", "-样例"].concat();
    for key in ["PaSSword", "p\u{200d}wd", "MYSQL_ROOT_PASS\u{34f}WORD", "password3"] {
        for quote in ["\"", "'"] {
            for separator in [":", "="] {
                let value = [
                    "{", quote, key, quote, "\u{200b}　", separator, quote, &sample, quote, "}",
                ].concat();
                check_names(&value, BAD_USER, BAD_DB);
            }
        }
    }
}

#[test]
fn visible_names_still_allow_quotes_punctuation_and_tenant_suffixes() {
    for name in [
        "读者@租户:组", "读者@", "组:部门", "password:分组", "(app_pwd=标记)",
        "{\"password_policy\":1}", "前缀'pwd'=标记", "('pass word'=标记)", "读\u{200d}者\u{fe0f}",
    ] {
        check_names(name, BAD_HOST, BAD_HOST);
    }
}

#[test]
fn incomplete_authorities_at_the_last_scalar_are_not_truncated() {
    let tail = [":", "假", "值", "@"].concat();
    let mut p = profile();
    let password = ["假", "-离线"].concat();
    p.user = "🌱".repeat(256 - tail.chars().count()) + &tail;
    check(&p, "", &password, BAD_USER);
    p.user.push('尾');
    check(&p, "", &password, "MySQL 用户名不能超过 256 个字符");
    let db = "库".repeat(64 - tail.chars().count()) + &tail;
    check(&profile(), &db, &password, BAD_DB);
}

#[test]
fn password_limit_counts_bytes_including_the_last_multibyte_character() {
    const LIMIT: usize = 8 * 1024 * 1024;
    let p = profile();
    let tail = ["\n", "\u{206e}", "🌱"].concat();
    let mut password = "x".repeat(LIMIT - tail.len()) + &tail;
    assert_eq!(password.len(), LIMIT);
    check(&p, "", &password, BAD_HOST);
    password.push('x');
    check(&p, "", &password, "MySQL 单个字段不能超过 8 MiB");
    password.pop();
    password.push('\0');
    check(&p, "", &password, "MySQL 单个字段不能超过 8 MiB");
    password.truncate(LIMIT - "🌱".len());
    password.push('假');
    password.push('\0');
    assert_eq!(password.len(), LIMIT);
    check(&p, "", &password, "MySQL 密码不能包含空字符");
}
