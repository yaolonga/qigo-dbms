//! Keep a second stop before DNS even if a startup field is accepted by mistake.
use db_core::{Driver, Profile, Request};

const BAD_USER: &str = "PostgreSQL 用户名无效";
const BAD_DB: &str = "PostgreSQL 数据库名无效";
const BAD_HOST: &str = "主机仅填写单个地址，端口请单独填写";

fn check(user: &str, configured: &str, selected: &str, password: &str, expected: &str) {
    let p = Profile {
        id: "offline-pg4".into(),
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
    let result = db_drivers::run(&p, Some(password), selected, Request::Tables);
    // Avoid printing even the synthetic input or a potentially leaky error on failure.
    assert!(result.is_err_and(|e| e == expected), "expected {expected}");
}

fn rejected_name(value: &str) {
    let password = ["fake", "-独立", "-字段"].concat();
    check(value, "默认", "", &password, BAD_USER);
    check("reader", value, "", &password, BAD_DB);
    check("reader", "默认", value, &password, BAD_DB);
    check("reader", value, "指定", &password, BAD_HOST);
}

#[test]
fn default_ignorables_cannot_supply_the_only_visible_name_character() {
    for ch in [
        '\u{ad}', '\u{34f}', '\u{115f}', '\u{1160}', '\u{17b4}', '\u{180e}', '\u{180f}',
        '\u{2061}', '\u{2065}', '\u{3164}', '\u{fe0f}', '\u{ffa0}', '\u{fff8}', '\u{1bca0}',
        '\u{1d17a}', '\u{e0061}', '\u{e0100}', '\u{e0fff}',
    ] {
        rejected_name(&format!("　{ch}\u{200b} "));
    }
}

#[test]
fn deprecated_directional_controls_are_invalid_even_inside_visible_names() {
    for ch in '\u{206a}'..='\u{206f}' {
        rejected_name(&format!("开发{ch}组"));
    }
}

#[test]
fn pasted_environment_and_client_options_are_not_public_names() {
    let fake = ["fake", "-option", "-密"].concat();
    for key in ["PGPASSWORD", "pWd", "--password", "--SSLPASSWORD"] {
        for prefix in ["", "用户 ", "db?", "a=b;", "x=y&", "host=db,"] {
            rejected_name(&[prefix, key, " = ", &fake].concat());
        }
    }
}

#[test]
fn hidden_characters_cannot_split_a_password_option() {
    let fake = ["fake", "-split"].concat();
    for key in [
        "pa\u{ad}ssword",
        "sslpass\u{034f}word",
        "PG\u{200d}PASS\u{fe0f}WORD",
        "p\u{e0100}wd",
        "user\u{200b}--pass\u{2060}word",
        "app=reader\u{3164}password\u{180f}",
    ] {
        rejected_name(&[key, "=", &fake].concat());
    }
}

#[test]
fn visible_names_keep_variation_selectors_and_ordinary_option_substrings() {
    let fake = ["fake", "-独立"].concat();
    for name in [
        "✈\u{fe0f} 部门",
        "字\u{e0100}",
        "a\u{034f}\u{301}",
        "a\u{ad}b",
        "租户\u{200d}名",
        &["app_pgpassword", "=hint"].concat(),
        &["otherpwd", "=hint"].concat(),
        &["password_hint", "=demo"].concat(),
        &["--password-policy", "=on"].concat(),
    ] {
        check(name, name, "", &fake, BAD_HOST);
        check(name, "", name, &fake, BAD_HOST);
    }
}

#[test]
fn separate_long_password_is_opaque_but_a_late_nul_still_fails_locally() {
    let fake = ["fake", "-长", &"🌱".repeat(16_384), "\u{206a}\u{e0123}"].concat();
    check("reader", "测试", "", &fake, BAD_HOST);
    let invalid = [&fake[..], "\0", "tail"].concat();
    check("reader", "测试", "", &invalid, "PostgreSQL 连接参数不能包含空字符");
}
