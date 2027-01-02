//! Invalid host label keeps even the positive name cases away from DNS.
use db_core::{Driver, Profile, Request};

const BAD_HOST: &str = "主机仅填写单个地址，端口请单独填写";

fn check(user: &str, configured: &str, selected: &str, expected: &str) {
    let profile = Profile {
        id: "offline-pg5".into(),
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
    let password = ["fake", "-独立", "\u{fff9}", "-口令"].concat();
    let result = db_drivers::run(&profile, Some(&password), selected, Request::Databases);
    // Never dump the input or the returned message on assertion failure.
    assert!(result.is_err_and(|e| e == expected), "expected {expected}");
}

fn reject(name: &str) {
    check(name, "默认", "", "PostgreSQL 用户名无效");
    check("reader", name, "", "PostgreSQL 数据库名无效");
    check("reader", "默认", name, "PostgreSQL 数据库名无效");
    check("reader", name, "指定", BAD_HOST);
}

#[test]
fn format_characters_alone_cannot_supply_a_visible_name() {
    // Unicode 16 Cf outside Default_Ignorable_Code_Point.
    for c in ('\u{600}'..='\u{605}')
        .chain(['\u{6dd}', '\u{70f}', '\u{890}', '\u{891}', '\u{8e2}'])
        .chain('\u{fff9}'..='\u{fffb}')
        .chain(['\u{110bd}', '\u{110cd}'])
        .chain('\u{13430}'..='\u{1343f}')
    {
        reject(&format!("　{c}\u{200d}"));
        let visible = format!("甲{c}乙");
        check(&visible, &visible, "", BAD_HOST);
    }
}

#[test]
fn pasted_options_recognize_format_characters_inside_keys_and_prefixes() {
    let fake = ["fake", "-选项"].concat();
    for option in [
        "PG\u{600}PASSWORD",
        "a=b&sslpass\u{13430}word",
        "name\u{110cd}p\u{fe0f}wd",
        "user=app;-\u{200d}-PassWord",
        "?\u{fff9}-\u{fffa}-p\u{fffb}wd\u{8e2}",
    ] {
        reject(&[option, " = ", &fake].concat());
    }
}

#[test]
fn hidden_scheme_separators_and_unfinished_authorities_are_private() {
    let fake = ["fake", "-仅离线"].concat();
    for separator in [":\u{200b}//", ":/\u{1343f}/", ":\u{fffa}/\u{ad}/"] {
        let pasted = ["postgresql", separator, "db.invalid/demo"].concat();
        reject(&pasted);
    }
    reject(&["reader", ":", &fake, "@"].concat());
}

#[test]
fn visible_spelling_and_option_boundaries_still_matter() {
    let exact = ["\u{13430}", &"界".repeat(19), "ab"].concat();
    assert_eq!(exact.len(), 63);
    for name in [
        exact.as_str(),
        "用户@租户:部门",
        "名字@",
        "项目:\u{600}/目录",
        &["app_pa\u{600}ssword", "=hint"].concat(),
        &["pass word", "=hint"].concat(),
        &["team--p\u{ad}wd", "=hint"].concat(),
    ] {
        check(name, "", name, BAD_HOST);
    }
    reject(&[&exact[..], "x"].concat());
}
