//! Even a missed credential check must stop at the empty host label before DNS.
use db_core::{Driver, Profile, Request};

const BAD_HOST: &str = "主机仅填写单个地址，端口请单独填写";

fn check(user: &str, configured: &str, selected: &str, expected: &str) {
    let profile = Profile {
        id: "offline-pg6".into(),
        name: "离线".into(),
        driver: Driver::Postgres,
        host: "guard..invalid".into(),
        port: 5432,
        user: user.into(),
        database: configured.into(),
        tls: true,
            auth_source: String::new(),
            db_index: 0,
            redis: Default::default(),
            timeout_ms: 0,
    };
    let password = ["fake", "-独立", "%3D", "\u{2066}"].concat();
    let result = db_drivers::run(&profile, Some(&password), selected, Request::Tables);
    // Do not print the actual error, even if it contains only synthetic data.
    assert!(result.is_err_and(|e| e == expected), "expected {expected}");
}

fn reject(name: &str) {
    assert!(name.len() <= 63);
    check(name, "默认", "", "PostgreSQL 用户名无效");
    check("reader", name, "", "PostgreSQL 数据库名无效");
    check("reader", "默认", name, "PostgreSQL 数据库名无效");
    check("reader", name, "指定", BAD_HOST);
}

#[test]
fn percent_encoded_uri_and_authority_delimiters_are_private() {
    let fake = ["fake", "-口令"].concat();
    for separator in ["%3a%2F%2f", ":%E2%80%8B/%2F", "%3A/\u{fff9}/"] {
        reject(&["postgresql", separator, "db.invalid/demo"].concat());
    }
    for (colon, at) in [("%3A", "@"), (":", "%40"), ("%3a", "%40")] {
        reject(&["reader", colon, &fake, at, "db.invalid"].concat());
        reject(&["reader", colon, &fake, at].concat());
    }
}

#[test]
fn escaped_option_keys_separators_and_unicode_are_checked_together() {
    let fake = ["fake", "-option"].concat();
    for prefix in [
        "db%3Fpa%73sword%3D",
        "other=x%26%2D%2Dssl%50assword=",
        "a%0APG%E2%80%8BPASS%57ORD%20%3d",
        "db%3Bp\u{13430}%57d=",
        "%X%ff%26p%77d%3D",
        "pwd%3D%ff",
    ] {
        reject(&[prefix, &fake].concat());
    }
}

#[test]
fn oauth_client_secret_is_a_standalone_private_option() {
    let fake = ["fake", "-oauth"].concat();
    for key in [
        "oauth_client_secret",
        "user=app&OAuth_ClIeNt_SeCrEt",
        "db?--oauth_client_\u{200d}secret",
        "db%3Foauth%5Fclient%5Fsecret",
    ] {
        reject(&[key, " = ", &fake].concat());
    }
}

#[test]
fn literal_percent_names_and_non_secret_option_suffixes_stay_valid() {
    for name in [
        "进度100%",
        "部门%2",
        "组%G1%FF",
        "reader%40tenant",
        "组%3A%2F目录",
        &["db%3Fpass%20word", "%3D", "demo"].concat(),
        &["app_oauth_client_secret", "=", "hint"].concat(),
        &["oauth_client_secret_hint", "=", "demo"].concat(),
        &["名字%26app%5Fpwd", "%3D", "demo"].concat(),
    ] {
        check(name, name, "", BAD_HOST);
        check(name, "", name, BAD_HOST);
    }
}

#[test]
fn escaped_bytes_count_toward_the_raw_startup_limit() {
    let exact = ["%E6%95%B0", &"字".repeat(18)].concat();
    assert_eq!(exact.len(), 63);
    check(&exact, "", &exact, BAD_HOST);
    let long = [exact.as_str(), "X"].concat();
    check(&long, "", "", "PostgreSQL 用户名无效");
    check("reader", "", &long, "PostgreSQL 数据库名无效");
}
