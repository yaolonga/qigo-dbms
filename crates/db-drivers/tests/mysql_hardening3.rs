//! Offline only. A second invalid field stops each run() before Conn::new,
//! even when the validation being tested is missing.
use db_core::{Column, Driver, Edit, Profile, Request, Result, Structure, Table};
use mysql::{Params, Value};

const BAD_HOST: &str = "请填写单个有效的 MySQL 主机地址，端口请单独填写";
const BAD_USER: &str = "MySQL 用户名无效";
const BAD_DB: &str = "MySQL 数据库标识符无效";

fn profile() -> Profile {
    Profile {
        id: "offline".into(),
        name: "离线测试".into(),
        driver: Driver::Mysql,
        // DNS labels are checked after the login and selected database.
        host: "-guard.invalid".into(),
        port: 3306,
        user: "reader@tenant#cluster".into(),
        database: "默认库".into(),
        tls: true,
            auth_source: String::new(),
            db_index: 0,
            redis: Default::default(),
            timeout_ms: 0,
    }
}

#[track_caller]
fn check_error(p: &Profile, database: &str, expected: &str) {
    let password = ["假", "-离线-", "🌱", "\n"].concat();
    let result = db_drivers::run(p, Some(&password), database, Request::Databases);
    // Do not print the original inputs or a possibly unsanitized diagnostic.
    assert!(matches!(result, Err(ref e) if e == expected), "expected {expected}");
}

#[test]
fn invisible_host_characters_are_rejected_before_idna_and_zone_handling() {
    let mut p = profile();
    p.database = "库".repeat(65);
    for ch in ['\u{ad}', '\u{200b}', '\u{2060}', '\u{feff}', '\u{202e}', '\u{2067}'] {
        for host in [format!("d{ch}b.invalid"), format!("[fe80::1%en{ch}0]")] {
            p.host = host;
            check_error(&p, "", BAD_HOST);
        }
    }
}

#[test]
fn invisible_logins_and_line_or_direction_controls_fail_locally() {
    let mut p = profile();
    for hidden in ["\u{200b}\u{feff}", "　\u{200c} \u{200d}\u{2060}", "\u{ad}"] {
        p.user = hidden.into();
        check_error(&p, "", BAD_USER);
    }
    let mut valid = profile();
    valid.user = "e\u{301} 用户@租户#集群".into();
    // With a valid database the spaced login must reach the guard host.
    check_error(&valid, "", BAD_HOST);
    for ch in [
        '\u{061c}', '\u{200e}', '\u{200f}', '\u{2028}', '\u{2029}', '\u{202a}', '\u{202e}',
        '\u{2066}', '\u{2069}',
    ] {
        p.user = format!("甲{ch}乙");
        check_error(&p, "", BAD_USER);
        // The shared dialect runs first. Newer versions reject line and
        // paragraph separators there, before the MySQL-specific check.
        let name = format!("甲{ch}乙");
        let expected = if matches!(ch, '\u{2028}' | '\u{2029}')
            && Driver::Mysql.dialect().quote_identifier(&name).is_err()
        {
            "标识符不能含有行分隔符或段落分隔符"
        } else {
            BAD_DB
        };
        check_error(&valid, &name, expected);
    }
}

#[test]
fn pasted_password_options_never_become_public_login_fields() {
    let marker = ["仅供", "离线", "样例"].concat();
    for prefix in [
        "password=", "user=reader PaSsWoRd　= ", "db?pwd=", "db&PassWord=",
    ] {
        let pasted = [prefix, &marker].concat();
        let mut p = profile();
        p.user.clone_from(&pasted);
        check_error(&p, "", BAD_USER);
        p.user = ["no_password", "=标记"].concat();
        check_error(&p, &pasted, BAD_DB);
        p.database = pasted;
        check_error(&p, "", BAD_DB);
        check_error(&p, "pwd_label=值", BAD_HOST);
    }
    let mut p = profile();
    for prefix in [" --password=", "user=reader;pwd="] {
        p.user = [prefix, &marker].concat();
        check_error(&p, "", BAD_USER);
    }
}

#[test]
fn login_limit_counts_the_whole_tenant_name_without_cutting_utf8() {
    let mut p = profile();
    let suffix = "@租户#集群";
    for unit in ["a", "账", "🌱"] {
        p.user = unit.repeat(256 - suffix.chars().count()) + suffix;
        check_error(&p, "", BAD_HOST);
        p.user.push('尾');
        check_error(&p, "", "MySQL 用户名不能超过 256 个字符");
    }
    p.user = "长".repeat(65_536);
    check_error(&p, "", "MySQL 用户名不能超过 256 个字符");
}

#[test]
fn long_text_and_key_bindings_keep_their_last_bytes_and_null_semantics() -> Result<()> {
    let table = Table { schema: String::new(), name: "记录".into(), view: false };
    let column = |name: &str, pk| Column {
        name: name.into(),
        data_type: "longtext".into(),
        nullable: pk == 0,
        pk,
        read_only: false,
    };
    let structure = Structure {
        columns: vec![column("键", 1), column("正文", 0)],
        indexes: vec![],
    };
    let key = "首\0e\u{301}\u{200d}终";
    let text = "字".repeat(21_845) + "🌱\r\n\0\u{1b}\u{202e}尾";
    for value in [None, Some(""), Some(text.as_str())] {
        let edit = Edit {
            column: "正文".into(),
            value: value.map(str::to_owned),
            keys: [("键".into(), key.into())].into(),
        };
        let (sql, params) = Driver::Mysql.update_sql(&table, &structure, &edit)?;
        assert_eq!(sql, "UPDATE `记录` SET `正文` = ? WHERE `键` = ?");
        let expected = value.map_or(Value::NULL, Value::from);
        assert!(Params::from(params) == Params::Positional(vec![expected, Value::from(key)]));
    }
    Ok(())
}
