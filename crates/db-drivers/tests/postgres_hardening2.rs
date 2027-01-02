//! The malformed host doubles as a stop before DNS if a name check regresses.
//! SQL generation below only uses synthetic catalog and edit values.
use db_core::{Column, Driver, Edit, Profile, Request, Result, Structure, Table};

fn profile() -> Profile {
    Profile {
        id: "offline".into(),
        name: "离线".into(),
        driver: Driver::Postgres,
        host: "guard..invalid".into(),
        port: 5432,
        user: "reader".into(),
        database: "默认库".into(),
        tls: true,
            auth_source: String::new(),
            db_index: 0,
            redis: Default::default(),
            timeout_ms: 0,
    }
}

fn rejected(p: &Profile, database: &str) -> String {
    let password = ["fake", "-only", "-口令"].concat();
    let message = db_drivers::run(p, Some(&password), database, Request::Databases)
        .expect_err("the host must never reach DNS");
    assert!(!message.contains(&password));
    message
}

const BAD_USER: &str = "PostgreSQL 用户名无效";
const BAD_DB: &str = "PostgreSQL 数据库名无效";
const BAD_HOST: &str = "主机仅填写单个地址，端口请单独填写";

#[test]
fn startup_names_are_limited_by_utf8_bytes_before_server_truncation() {
    let mut p = profile();
    for name in ["a".repeat(63), "数".repeat(21), format!("{}abc", "🚆".repeat(15))] {
        p.user.clone_from(&name);
        p.database.clone_from(&name);
        assert_eq!(rejected(&p, ""), BAD_HOST);
        let too_long = format!("{name}x");
        assert_eq!(rejected(&p, &too_long), BAD_DB);
        p.user = too_long;
        assert_eq!(rejected(&p, ""), BAD_USER);
    }
}

#[test]
fn only_the_selected_database_is_checked_and_names_are_never_trimmed() {
    let mut p = profile();
    p.user = "some.user@tenant".into();
    for invalid in ["　 ", "\u{200b} \u{2060}", "db\nname", "db\u{85}name", "db\u{7f}"] {
        p.database = invalid.into();
        assert_eq!(rejected(&p, ""), BAD_DB);
        assert_eq!(rejected(&p, " 库.名\" "), BAD_HOST);
        p.database.clear();
        assert_eq!(rejected(&p, invalid), BAD_DB);
    }
    for invalid in ["\u{feff}\u{200c}\u{200d}", "a\rb", "a\tb", "a\u{7f}b"] {
        p.user = invalid.into();
        assert_eq!(rejected(&p, ""), BAD_USER);
    }
}

#[test]
fn pasted_uris_in_separate_fields_return_only_local_errors() {
    let password = ["fake", "-value"].concat();
    for scheme in ["postgres", "PostgreSQL"] {
        let uri = [scheme, "://reader:", &password, "@db.invalid/db"].concat();
        let mut p = profile();
        assert_eq!(rejected(&p, &uri), BAD_DB);
        p.user.clone_from(&uri);
        assert_eq!(rejected(&p, ""), BAD_USER);
    }
}

#[test]
fn keyword_password_assignments_are_not_sent_as_public_startup_names() {
    let password = ["fake", "-value"].concat();
    for prefix in ["password=", "user=reader password = ", " host=db.invalid PaSsWoRd="] {
        let pasted = [prefix, &password].concat();
        let mut p = profile();
        assert_eq!(rejected(&p, &pasted), BAD_DB);
        p.user = pasted;
        assert_eq!(rejected(&p, ""), BAD_USER);
    }
    let ordinary = ["no_password", "=here"].concat();
    assert_eq!(rejected(&profile(), &ordinary), BAD_HOST);
}

fn target(schema: &str) -> Table {
    Table {
        schema: schema.into(),
        name: "Order_%$1".into(),
        view: false,
    }
}

fn column(name: &str, data_type: &str, pk: usize) -> Column {
    Column {
        name: name.into(),
        data_type: data_type.into(),
        nullable: pk == 0,
        pk,
        read_only: false,
    }
}

#[test]
fn cross_schema_names_and_placeholder_like_labels_stay_distinct() -> Result<()> {
    let driver = Driver::Postgres;
    let structure = Structure {
        columns: vec![
            column("Id", "bigint", 2),
            column("id", "uuid", 1),
            column("$3", "numeric(40, 12)", 0),
        ],
        indexes: vec![],
    };
    let edit = Edit {
        column: "$3".into(),
        value: Some("1234567890123456789012345678.000000000001".into()),
        keys: [
            ("Id".into(), i64::MIN.to_string()),
            ("id".into(), "00000000-0000-0000-0000-000000000001".into()),
        ]
        .into(),
    };
    for (schema, quoted) in [("A\"_%", r#""A""_%""#), ("a\"_%", r#""a""_%""#)] {
        let table = target(schema);
        let qualified = format!(r#"{quoted}."Order_%$1""#);
        let query = driver.dialect().indexes_query(&table)?;
        assert_eq!(query.params, [schema, "Order_%$1"]);
        assert_eq!(driver.qualified(&table), qualified);
        assert_eq!(
            driver.page_sql(&table, &structure, 1, 1)?,
            format!(r#"SELECT * FROM {qualified} ORDER BY "id", "Id" LIMIT 1 OFFSET 0"#)
        );
        let (sql, params) = driver.update_sql(&table, &structure, &edit)?;
        assert_eq!(
            sql,
            format!(r#"UPDATE {qualified} SET "$3" = $1 WHERE "id" = $2 AND "Id" = $3"#)
        );
        assert_eq!(driver.count_placeholders(&sql)?, 3);
        assert_eq!(
            params,
            [
                edit.value.clone(),
                Some(edit.keys["id"].clone()),
                Some(i64::MIN.to_string()),
            ]
        );
    }
    Ok(())
}

#[test]
fn empty_catalog_keeps_browse_scoped_but_cannot_authorize_an_edit() -> Result<()> {
    let driver = Driver::Postgres;
    let table = target("select");
    let empty = Structure::default();
    assert_eq!(
        driver.page_sql(&table, &empty, 2, 5)?,
        r#"SELECT * FROM "select"."Order_%$1" LIMIT 5 OFFSET 5"#
    );
    let edit = Edit {
        column: "missing".into(),
        value: None,
        keys: Default::default(),
    };
    assert!(driver.update_sql(&table, &empty, &edit).is_err());
    Ok(())
}
