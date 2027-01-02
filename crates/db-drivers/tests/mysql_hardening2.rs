//! Offline only. Every run() call has a second invalid field so a regression
//! in the check under test still stops before DNS or a socket is needed.
use db_core::{Column, Driver, Edit, Profile, Request, Result, Structure, Table};
use mysql::{Params, Value};

fn profile() -> Profile {
    Profile {
        id: "my-offline".into(),
        name: "参数测试".into(),
        driver: Driver::Mysql,
        host: "db.example.invalid".into(),
        port: 3306,
        user: "reader@tenant#cluster".into(),
        database: "库".repeat(65),
        tls: true,
            auth_source: String::new(),
            db_index: 0,
            redis: Default::default(),
            timeout_ms: 0,
    }
}

fn rejected(p: &Profile, password: &str, database: &str) -> String {
    db_drivers::run(p, Some(password), database, Request::Databases).unwrap_err()
}

#[test]
fn passwords_with_nul_are_never_truncated_or_echoed() {
    let mut p = profile();
    for tls in [true, false] {
        p.tls = tls;
        for parts in [["\0", "假", "尾"], ["假", "\0", "尾"], ["假", "尾", "\0"]] {
            assert_eq!(
                rejected(&p, &parts.concat(), ""),
                "MySQL 密码不能包含空字符"
            );
        }
    }
}

#[test]
fn control_characters_and_pasted_urls_are_not_usernames() {
    let mut p = profile();
    let password = ["仅供", "离线"].concat();
    for control in ['\n', '\r', '\t', '\u{7f}', '\u{85}'] {
        p.user = format!("reader{control}tenant");
        assert_eq!(rejected(&p, &password, ""), "MySQL 用户名无效");
    }
    p.user = ["mysql", "://", "reader:", &password, "@db.invalid"].concat();
    assert_eq!(rejected(&p, &password, ""), "MySQL 用户名无效");
}

#[test]
fn database_paths_are_rejected_after_selecting_the_effective_database() {
    let mut p = profile();
    // This invalid DNS label is checked after the startup fields.
    p.host = "-bad.invalid".into();
    let password = ["离线", "样例"].concat();
    for name in ["数据/子库", "数据\\子库"] {
        p.database = name.into();
        assert_eq!(rejected(&p, &password, ""), "MySQL 数据库标识符无效");
        assert!(rejected(&p, &password, &"名".repeat(64)).contains("主机"));
        p.database = "正常库".into();
        assert_eq!(rejected(&p, &password, name), "MySQL 数据库标识符无效");
    }
}

fn edit_sql(key: &str, target: &str, value: &str) -> Result<(String, Vec<Option<String>>)> {
    let column = |name: &str, pk| Column {
        name: name.into(),
        data_type: "varchar(128)".into(),
        nullable: false,
        pk,
        read_only: false,
    };
    let table = Table {
        schema: String::new(),
        name: "表".into(),
        view: false,
    };
    let structure = Structure {
        columns: vec![column(key, 1), column(target, 0)],
        indexes: vec![],
    };
    let edit = Edit {
        column: target.into(),
        value: Some(value.into()),
        keys: [(key.into(), "标识".into())].into(),
    };
    Driver::Mysql.update_sql(&table, &structure, &edit)
}

#[test]
fn long_key_and_edit_column_names_cannot_be_silently_shortened() {
    for name in ["键".repeat(65), "`".repeat(16_384)] {
        for (key, target) in [(name.as_str(), "列"), ("键", name.as_str())] {
            let error = edit_sql(key, target, "值").unwrap_err();
            assert!(error.contains("64") && !error.contains(&name));
        }
    }
}

#[test]
fn four_byte_characters_and_combining_marks_belong_in_values() -> Result<()> {
    let key = "主".repeat(64);
    let target = "e\u{301}".repeat(32);
    let value = "🌱e\u{301}\0尾";
    let (sql, params) = edit_sql(&key, &target, value)?;
    assert!(!sql.contains(value));
    assert_eq!(
        Params::from(params),
        Params::Positional(vec![Value::Bytes(value.as_bytes().to_vec()), Value::from("标识")])
    );
    assert!(edit_sql(&key, "列🌱", value).is_err());
    Ok(())
}
