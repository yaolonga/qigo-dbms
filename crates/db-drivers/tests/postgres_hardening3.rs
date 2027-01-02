//! Even if startup validation regresses, the empty host label stops run() before DNS.
use db_core::{Driver, Profile, Request};

const BAD_USER: &str = "PostgreSQL 用户名无效";
const BAD_DB: &str = "PostgreSQL 数据库名无效";
const BAD_HOST: &str = "主机仅填写单个地址，端口请单独填写";

fn check(user: &str, configured: &str, selected: &str, expected: &str) {
    let profile = Profile {
        id: "offline".into(),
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
    let password = ["fake", "-only", "-口令"].concat();
    let message = db_drivers::run(&profile, Some(&password), selected, Request::Tables)
        .expect_err("invalid host must stop the request");
    // Check the whole message without printing potentially sensitive fields on failure.
    assert!(message == expected, "expected the fixed error {expected}");
}

fn check_invalid_name(name: &str) {
    check(name, "默认库", "", BAD_USER);
    check("reader", name, "", BAD_DB);
    check("reader", "默认库", name, BAD_DB);
    check("reader", name, "指定库", BAD_HOST);
}

#[test]
fn unicode_line_breaks_and_direction_controls_cannot_disguise_startup_fields() {
    for c in [
        '\u{061c}', '\u{200e}', '\u{200f}', '\u{2028}', '\u{2029}', '\u{202a}', '\u{202b}',
        '\u{202c}', '\u{202d}', '\u{202e}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}',
    ] {
        check_invalid_name(&format!("前{c}后"));
        check_invalid_name(&format!("\u{200b}{c}\u{feff}"));
    }
}

#[test]
fn delimited_password_options_and_tls_key_passwords_are_private() {
    let fake = ["fake", "-option", "-密"].concat();
    for prefix in [
        "SSLPASSWORD = ",
        "host=local;PaSsWoRd=",
        "db?password=",
        "u=reader&sslpassword=",
        "user=reader,Password = ",
        "\u{feff}password=",
        "password\u{200b}=",
    ] {
        check_invalid_name(&[prefix, &fake].concat());
    }
}

#[test]
fn pasted_userinfo_without_a_uri_scheme_is_not_a_name() {
    let fake = ["fake", "-private"].concat();
    for host in ["example.invalid", "[2001:db8::1]:5432", "db.invalid/db"] {
        check_invalid_name(&["reader", ":", &fake, "@", host].concat());
    }
}

#[test]
fn ordinary_punctuation_and_unicode_are_still_raw_names() {
    for name in [
        " 租户@本地:部门 ",
        "فريق\u{200c}عمل",
        "开发者👩\u{200d}💻",
        "e\u{301}.数据",
        &["app_password", "=hint"].concat(),
        &["mysslpassword", "=hint"].concat(),
        &["password_policy", "=on"].concat(),
    ] {
        check(name, name, "", BAD_HOST);
        check(name, "", name, BAD_HOST);
    }
}

#[test]
fn oversized_fields_are_never_echoed_or_clipped_to_another_identity() {
    let fake = ["fake", "-prefix"].concat();
    let long = [fake.as_str(), &"数🚆".repeat(16_384), &fake].concat();
    check_invalid_name(&long);
    // Canonically equivalent strings can have different UTF-8 byte counts.
    let composed = format!("{}é", "a".repeat(61));
    let decomposed = format!("{}e\u{301}", "a".repeat(61));
    check(&composed, &composed, "", BAD_HOST);
    check_invalid_name(&decomposed);
}
