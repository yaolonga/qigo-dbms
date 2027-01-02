//! Only exercise local validation. A second invalid field always prevents
//! Conn::new, including when the specific validation under test is absent.
use db_core::{Driver, Profile, Request};

const BAD_HOST: &str = "请填写单个有效的 MySQL 主机地址，端口请单独填写";
const BAD_USER: &str = "MySQL 用户名无效";
const BAD_DB: &str = "MySQL 数据库标识符无效";

fn profile() -> Profile {
    Profile {
        id: "mysql-offline-5".into(),
        name: "离线测试".into(),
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
fn check(p: &Profile, selected: &str, expected: &str) {
    let password = ["仅供", "离线", "\u{206a}", "🌱"].concat();
    let result = db_drivers::run(p, Some(&password), selected, Request::Tables);
    // Avoid printing either the inputs or a potentially unsafe diagnostic.
    assert!(matches!(result, Err(ref e) if e == expected), "expected {expected}");
}

#[track_caller]
fn reject_both(value: &str) {
    let mut p = profile();
    p.user = value.into();
    check(&p, "", BAD_USER);
    let mut p = profile();
    check(&p, value, BAD_DB);
    p.database = value.into();
    check(&p, "", BAD_DB);
    check(&p, "指定库", BAD_HOST);
}

#[test]
fn format_characters_stop_hosts_and_ipv6_zones_before_option_building() {
    let mut p = profile();
    p.database = "库".repeat(65);
    for ch in [
        '\u{600}', '\u{605}', '\u{6dd}', '\u{70f}', '\u{890}', '\u{891}', '\u{8e2}',
        '\u{fff9}', '\u{fffb}', '\u{110bd}', '\u{110cd}', '\u{13430}', '\u{1343f}',
    ] {
        for host in [format!("d{ch}b.invalid"), format!("[fe80::1%en{ch}0]")] {
            p.host = host;
            check(&p, "", BAD_HOST);
        }
    }
}

#[test]
fn format_only_accounts_and_deprecated_controls_fail_locally() {
    let mut p = profile();
    for ch in ['\u{601}', '\u{6dd}', '\u{fff9}', '\u{110bd}', '\u{13438}'] {
        p.user = format!(" \u{200d}{ch}　");
        check(&p, "", BAD_USER);
    }
    for ch in '\u{206a}'..='\u{206f}' {
        reject_both(&format!("甲{ch}乙"));
    }
}

#[test]
fn hidden_option_boundaries_and_split_keys_are_checked_together() {
    let marker = ["假", "-测试"].concat();
    for key in [
        "p\u{200c}Wd", "pa\u{fe0f}ssword", "PASSWORD\u{600}1", "pass\u{34f}word2",
        "p\u{fffa}assword3", "-\u{200b}-pa\u{200c}ssword",
    ] {
        reject_both(&["库\u{2060}", key, "\u{200b} =", &marker].concat());
    }
}

#[test]
fn mysql_environment_assignments_do_not_become_public_names() {
    let marker = ["样例", "-离线"].concat();
    for key in ["MYSQL_PWD", "mysql_password", "MySQL_ROOT_PASSWORD", "MYSQL_\u{600}PWD"] {
        reject_both(&["db=示例,", key, "=", &marker, "&x=y"].concat());
    }
}

#[test]
fn matching_still_requires_a_complete_option_or_a_blank_name() {
    let mut p = profile();
    for name in ["甲\u{600}乙", "用户\u{fe0f}@租户#集群"] {
        p.user = name.into();
        check(&p, name, BAD_HOST);
    }
    for key in [
        "前缀mysql_pwd", "mysql_password_policy", "app_p\u{200b}wd", "pass word",
        "密码选项", "password4",
    ] {
        p.user = [key, "=", "标志"].concat();
        check(&p, &p.user, BAD_HOST);
    }
}

#[test]
fn a_hidden_assignment_at_the_last_login_character_is_not_truncated() {
    let mut p = profile();
    let tail = ["\u{200c}", "p\u{600}wd", "=", "假", "值"].concat();
    p.user = "🌱".repeat(256 - tail.chars().count()) + &tail;
    check(&p, "", BAD_USER);
    p.user.push('尾');
    check(&p, "", "MySQL 用户名不能超过 256 个字符");
    let db = "库".repeat(64 - tail.chars().count()) + &tail;
    check(&profile(), &db, BAD_DB);
}
