//! Offline only. Either a malformed DNS label or an overlong database name
//! remains as a second guard before Conn::new if the check under test fails.
use db_core::{Driver, Profile, Request};

const BAD_HOST: &str = "请填写单个有效的 MySQL 主机地址，端口请单独填写";
const BAD_USER: &str = "MySQL 用户名无效";
const BAD_DB: &str = "MySQL 数据库标识符无效";

fn profile() -> Profile {
    Profile {
        id: "mysql-offline".into(),
        name: "离线校验".into(),
        driver: Driver::Mysql,
        host: "-guard.invalid".into(),
        port: 3306,
        user: "reader@租户#集群".into(),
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
    let password = ["离线", "-样例-", "🌱", "\u{1b}"].concat();
    let result = db_drivers::run(p, Some(&password), selected, Request::Tables);
    // Never print inputs or a potentially unredacted diagnostic on failure.
    assert!(matches!(result, Err(ref e) if e == expected), "expected {expected}");
}

fn check_pasted(value: &str) {
    let mut p = profile();
    p.user = value.into();
    check(&p, "", BAD_USER);
    p.user = "reader@租户#集群".into();
    check(&p, value, BAD_DB);
    p.database = value.into();
    check(&p, "", BAD_DB);
    check(&p, "指定库", BAD_HOST);
}

#[test]
fn authorities_without_a_scheme_are_not_public_login_fields() {
    let marker = ["仅供", "-离线"].concat();
    for user in ["reader", "reader@租户#集群", ""] {
        for host in ["db", "[2001:db8::1]:3306"] {
            check_pasted(&[user, ":", &marker, "@", host].concat());
        }
    }
}

#[test]
fn comma_delimited_and_mysql_multifactor_password_options_are_private() {
    let marker = ["假", "-参数"].concat();
    for prefix in [
        "user=reader,Pwd", "db,PaSsWoRd", "PASSWORD1", "db?password2", "a=b&Password3",
    ] {
        check_pasted(&[prefix, " =", &marker].concat());
    }
    let mut p = profile();
    for key in ["password1", "PASSWORD2", "Password3"] {
        p.user = ["reader --", key, "=", &marker].concat();
        check(&p, "", BAD_USER);
    }
}

#[test]
fn default_ignorables_cannot_hide_password_options_or_form_a_login() {
    for ch in ['\u{115f}', '\u{180e}', '\u{2063}', '\u{3164}', '\u{fe0f}', '\u{ffa0}'] {
        let mut p = profile();
        p.user = format!("　{ch}\u{200d}");
        check(&p, "", BAD_USER);
        let marker = ["假", "-选项"].concat();
        for key in [format!("{ch}pwd"), format!("password{ch}"), format!("pa{ch}ssword")] {
            check_pasted(&[&key, "=", &marker].concat());
        }
    }
    let mut p = profile();
    p.user = "\u{1d173}\u{e0061}\u{e0100}".into();
    check(&p, "", BAD_USER);
}

#[test]
fn similar_visible_names_still_reach_the_fallback_host_check() {
    for name in [
        "reader@租户:部门#集群", "账:号", "用\u{fe0f}户", "部门\u{200c}一",
        "app_password2=标记", "pwd_label=标记", "password_policy=开启",
    ] {
        let mut p = profile();
        p.user = name.into();
        check(&p, name, BAD_HOST);
    }
}

#[test]
fn variation_selectors_and_tags_cannot_disappear_from_endpoints() {
    let mut p = profile();
    p.database = "库".repeat(65);
    for ch in [
        '\u{17b4}', '\u{180b}', '\u{2062}', '\u{fe0f}', '\u{fff0}', '\u{1bca0}',
        '\u{1d17a}', '\u{e007f}', '\u{e0100}',
    ] {
        for host in [format!("d{ch}b.invalid"), format!("fe80::1%en{ch}0")] {
            p.host = host;
            check(&p, "", BAD_HOST);
        }
    }
}

#[test]
fn excessive_endpoint_input_stops_before_building_options() {
    let mut p = profile();
    p.database = "库".repeat(65);
    for host in ["字".repeat(65_536), format!("[fe80::1%{}]", "区".repeat(85))] {
        p.host = host;
        check(&p, "", BAD_HOST);
    }
}
