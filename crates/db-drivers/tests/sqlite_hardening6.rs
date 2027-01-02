use db_core::*;
use std::{fs, path::Path};

const LIMIT: usize = 8 * 1024 * 1024;
const TOO_LONG: &str = "SQLite 单个文本字段不能超过 8 MiB";
const CHANGED_MODE: &str = "SQLite 文件已变为只读，无法写入";

struct Db {
    dir: tempfile::TempDir,
    profile: Profile,
}

fn sample() -> Table {
    Table {
        schema: String::new(),
        name: "sample".into(),
        view: false,
    }
}

impl Db {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let profile = Profile {
            id: "sqlite-hardening6".into(),
            name: "临时库".into(),
            driver: Driver::Sqlite,
            host: String::new(),
            port: 0,
            user: String::new(),
            database: dir.path().join("样本.db").to_str().unwrap().into(),
            tls: false,
            auth_source: String::new(),
            db_index: 0,
            redis: Default::default(),
            timeout_ms: 0,
        };
        Self { dir, profile }
    }

    fn path(&self) -> &Path {
        Path::new(&self.profile.database)
    }

    fn run(&self, request: Request) -> Result<Response> {
        db_drivers::run(&self.profile, None, "main", request)
    }

    fn grid(&self, request: Request) -> Result<Grid> {
        match self.run(request)? {
            Response::Grid(grid) => Ok(grid),
            _ => panic!("expected grid"),
        }
    }

    fn query(&self, sql: &str) -> Result<Grid> {
        self.grid(Request::Query { sql: sql.into() })
    }

    fn browse(&self) -> Result<Grid> {
        self.grid(Request::Browse {
            table: sample(),
            page: 1,
            size: 10,
        })
    }

    fn edit(&self, keys: &[(&str, &str)], value: &str) -> Result<Response> {
        self.run(Request::Update {
            table: sample(),
            edit: Edit {
                column: "note".into(),
                value: Some(value.into()),
                keys: keys.iter().map(|&(k, v)| (k.into(), v.into())).collect(),
            },
        })
    }

    fn while_readonly<T>(&self, check: impl FnOnce() -> T) -> T {
        let original = self.path().metadata().unwrap().permissions();
        let mut locked = original.clone();
        locked.set_readonly(true);
        fs::set_permissions(self.path(), locked).unwrap();
        let result = check();
        fs::set_permissions(self.path(), original).unwrap();
        result
    }
}

#[test]
fn deprecated_directional_formatting_is_rejected_before_creation() {
    let mut db = Db::new();
    for ch in '\u{206a}'..='\u{206f}' {
        let path = db.dir.path().join(format!("样本{ch}库.db"));
        db.profile.database = path.to_str().unwrap().into();
        assert_eq!(db.run(Request::Tables).unwrap_err(), "SQLite 文件路径包含无效字符");
    }
    assert_eq!(fs::read_dir(db.dir.path()).unwrap().count(), 0);
}

#[test]
fn invisible_marks_cannot_disguise_a_file_uri_but_remain_literal_in_paths() {
    let mut db = Db::new();
    let path = db.profile.database.clone();
    for mark in ['\u{feff}', '\u{200b}', '\u{2060}'] {
        db.profile.database = format!("{mark}  Fi{mark}Le:{path}?mode=ro");
        assert_eq!(
            db.run(Request::Databases).unwrap_err(),
            "请提供 SQLite 文件路径，不能使用 URI"
        );
    }
    assert_eq!(fs::read_dir(db.dir.path()).unwrap().count(), 0);
    let literal = db.dir.path().join("文\u{feff}档\u{200b}一\u{2060}.db");
    db.profile.database = literal.to_str().unwrap().into();
    db.query("CREATE TABLE sample(id)").unwrap();
    assert!(literal.is_file());
}

#[cfg(unix)]
#[test]
fn overlong_full_path_with_valid_components_never_creates_a_shorter_file() {
    let mut db = Db::new();
    let component = "长".repeat(64);
    let deep = db.dir.path().join(&component).join(&component).join(&component);
    fs::create_dir_all(&deep).unwrap();
    db.profile.database = deep.join("样本.db").to_str().unwrap().into();
    assert_eq!(db.run(Request::Tables).unwrap_err(), "无法打开 SQLite 文件");
    assert_eq!(fs::read_dir(&deep).unwrap().count(), 0);
    let shorter = db.dir.path().join(&component).join("样本.db");
    db.profile.database = shorter.to_str().unwrap().into();
    db.query("CREATE TABLE sample(id)").unwrap();
    assert!(db.path().is_file());
}

#[test]
fn permission_change_blocks_commit_and_end_but_not_rollback_or_read_transactions() {
    let db = Db::new();
    db.query("CREATE TABLE sample(id INTEGER PRIMARY KEY)").unwrap();
    db.query("BEGIN").unwrap();
    db.query("INSERT INTO sample VALUES(1)").unwrap();
    let (commit, end, rollback) = db.while_readonly(|| {
        (
            db.query("/* pending */ ; -- comment\n CoMmIt TRANSACTION"),
            db.query("\u{feff} ; /* pending */ EnD"),
            db.query("ROLLBACK"),
        )
    });
    assert_eq!(commit.unwrap_err(), CHANGED_MODE);
    assert_eq!(end.unwrap_err(), CHANGED_MODE);
    rollback.unwrap();
    db.while_readonly(|| {
        db.query("BEGIN").unwrap();
        assert_eq!(db.browse().unwrap().total, Some(0));
        db.query("COMMIT").unwrap();
    });
    db.query("INSERT INTO sample VALUES(2)").unwrap();
}

#[test]
fn outermost_release_rechecks_permissions_and_can_be_retried() {
    let db = Db::new();
    db.query("CREATE TABLE sample(id INTEGER PRIMARY KEY)").unwrap();
    db.query("SAVEPOINT outer_tx").unwrap();
    db.query("INSERT INTO sample VALUES(1) RETURNING id").unwrap();
    let release = db.while_readonly(|| db.query("-- outer\n RELEASE SAVEPOINT outer_tx"));
    assert_eq!(release.unwrap_err(), CHANGED_MODE);
    db.query("RELEASE outer_tx").unwrap();
    assert_eq!(db.browse().unwrap().total, Some(1));
}

#[cfg(unix)]
#[test]
fn commit_rechecks_a_redirected_parent_link_and_rollback_stays_available() {
    use std::os::unix::fs::symlink;

    let mut db = Db::new();
    let link = db.dir.path().join("current");
    for name in ["first", "second"] {
        fs::create_dir(db.dir.path().join(name)).unwrap();
    }
    symlink("first", &link).unwrap();
    db.profile.database = link.join("data.db").to_str().unwrap().into();
    db.query("CREATE TABLE sample(id INTEGER PRIMARY KEY)").unwrap();
    let other = db.dir.path().join("second/data.db");
    fs::copy(db.path(), &other).unwrap();
    db.query("BEGIN").unwrap();
    db.query("INSERT INTO sample VALUES(1)").unwrap();
    fs::remove_file(&link).unwrap();
    symlink("second", &link).unwrap();
    let commit = db.query("END TRANSACTION");
    let rollback = db.query("ROLLBACK");
    fs::remove_file(&link).unwrap();
    symlink("first", &link).unwrap();
    assert_eq!(commit.unwrap_err(), "无法打开 SQLite 文件");
    rollback.unwrap();
    assert_eq!(fs::read(db.path()).unwrap(), fs::read(other).unwrap());
    db.query("INSERT INTO sample VALUES(2)").unwrap();
}

#[test]
fn readonly_open_rejects_upsert_after_restore_and_allows_temp_transaction() {
    let db = Db::new();
    rusqlite::Connection::open(db.path())
        .unwrap()
        .execute_batch(
            "CREATE TABLE sample(id INTEGER PRIMARY KEY, note TEXT) STRICT;
             INSERT INTO sample VALUES(1,'old')",
        )
        .unwrap();
    let before = fs::read(db.path()).unwrap();
    db.while_readonly(|| db.run(Request::Databases)).unwrap();
    db.query("BEGIN").unwrap();
    db.query("CREATE TEMP TABLE scratch AS SELECT * FROM main.sample").unwrap();
    db.query("UPDATE scratch SET note='temp'").unwrap();
    let sql = "INSERT INTO main.sample VALUES(1,'new')
               ON CONFLICT(id) DO UPDATE SET note=excluded.note RETURNING note";
    assert_eq!(db.query(sql).unwrap_err(), "SQLite 数据库为只读，无法写入");
    db.query("COMMIT").unwrap();
    let grid = db.query("SELECT sample.note, scratch.note FROM sample, scratch").unwrap();
    assert_eq!(grid.rows[0], [Some("old".into()), Some("temp".into())]);
    assert_eq!(fs::read(db.path()).unwrap(), before);
}

#[test]
fn invisible_separators_do_not_join_affinity_keywords() {
    let db = Db::new();
    db.query(
        "CREATE TABLE sample(id INTEGER PRIMARY KEY, a \"BLO\u{200b}B\", b \"BLOB I\u{2060}NT\",
            c \"BLOB TE\u{feff}XT\", d \"BLOB FLOATING POINT\", note \"BLOB\u{206f}CLOB\")",
    )
    .unwrap();
    db.query("INSERT INTO sample VALUES(1,'003','003','003','003','003')").unwrap();
    let page = db.browse().unwrap();
    let columns = page.structure.unwrap().columns;
    assert_eq!(
        columns.iter().map(|c| c.read_only).collect::<Vec<_>>(),
        [false, false, true, true, false, false]
    );
    assert_eq!(page.rows[0], ["1", "3", "003", "003", "3", "003"].map(|v| Some(v.into())));
    db.edit(&[("id", "1")], "002").unwrap();
    assert_eq!(db.browse().unwrap().rows[0][5].as_deref(), Some("002"));
}

#[test]
fn mixed_case_strict_any_second_key_rejects_a_real_and_text_collision() {
    let db = Db::new();
    db.query(
        "CREATE TABLE Sample(zone TEXT, id aNy, note TEXT,
            PRIMARY KEY(zone, id)) WITHOUT ROWID, STRICT",
    )
    .unwrap();
    db.query("INSERT INTO Sample VALUES('区',1.25,'real'),('区','1.25','text')").unwrap();
    db.query("CREATE TEMP TABLE sample(id ANY PRIMARY KEY, note TEXT)").unwrap();
    let page = db.browse().unwrap();
    assert_eq!(page.rows[0][1], page.rows[1][1]);
    assert!(page.structure.unwrap().columns[1].read_only);
    let edit = db.edit(&[("zone", "区"), ("id", "1.25")], "wrong");
    assert_eq!(edit.unwrap_err(), "无法用该类型的主键定位");
    assert_eq!(db.browse().unwrap().rows, page.rows);
}

#[test]
fn numeric_binding_distinguishes_sql_literals_from_text_and_embedded_controls() {
    let db = Db::new();
    db.query("CREATE TABLE sample(id INTEGER PRIMARY KEY, note NUMERIC)").unwrap();
    db.query("INSERT INTO sample VALUES(1,0x10)").unwrap();
    assert_eq!(db.browse().unwrap().rows[0][1].as_deref(), Some("16"));
    for (input, storage, expected) in [
        ("0x10", "text", "0x10"),
        ("1_000", "text", "1_000"),
        ("10\0x", "text", "10\0x"),
        ("\t1.25e2\r", "integer", "125"),
        ("\u{a0}125", "text", "\u{a0}125"),
        ("9223372036854775807", "integer", "9223372036854775807"),
        ("9223372036854775808", "real", "9223372036854776000"),
    ] {
        db.edit(&[("id", "1")], input).unwrap();
        let grid = db.query("SELECT typeof(note), note FROM sample").unwrap();
        assert_eq!(grid.rows[0], [Some(storage.into()), Some(expected.into())]);
    }
}

#[test]
fn late_invalid_upsert_text_rolls_back_trigger_writes_and_preserves_blobs() {
    let db = Db::new();
    db.query("CREATE TABLE sample(id INTEGER PRIMARY KEY, note ANY) STRICT").unwrap();
    db.query("CREATE TABLE audit(id INTEGER)").unwrap();
    db.query(
        "CREATE TRIGGER log_update AFTER UPDATE ON sample
         BEGIN INSERT INTO audit VALUES(new.id); END",
    )
    .unwrap();
    db.query("BEGIN").unwrap();
    db.query("INSERT INTO sample VALUES(1,'一'),(2,x'00ff')").unwrap();
    let before = db.browse().unwrap();
    assert_eq!(before.rows[1][1].as_deref(), Some("[二进制 · 2 字节]"));
    let sql = "INSERT INTO sample VALUES(1,'ok'),(2,x'6100f4908080')
               ON CONFLICT(id) DO UPDATE SET note=excluded.note
               RETURNING id, CAST(note AS TEXT)";
    assert_eq!(db.query(sql).unwrap_err(), "SQLite 文本包含无效 UTF-8");
    db.query("COMMIT").unwrap();
    assert_eq!(db.browse().unwrap().rows, before.rows);
    assert!(db.query("SELECT * FROM audit").unwrap().rows.is_empty());
    db.edit(&[("id", "2")], "新\0值").unwrap();
    assert_eq!(db.query("SELECT id FROM audit").unwrap().rows[0][0].as_deref(), Some("2"));
}

#[test]
fn utf16_storage_and_utf8_result_limits_are_independent() {
    let db = Db::new();
    let mut text = "界".repeat(LIMIT / 3);
    text.push_str("\0!");
    assert_eq!(text.len(), LIMIT);
    let conn = rusqlite::Connection::open(db.path()).unwrap();
    conn.execute_batch(
        "PRAGMA encoding='UTF-16le';
         CREATE TABLE sample(id INTEGER PRIMARY KEY, note TEXT)",
    )
    .unwrap();
    conn.execute("INSERT INTO sample VALUES(1, ?)", [&text]).unwrap();
    drop(conn);
    let page = db.browse().unwrap();
    assert!(page.rows[0][1].as_deref() == Some(&text));
    drop(page);
    db.query("UPDATE sample SET note=note||'x'").unwrap();
    let bytes = db.query("SELECT length(CAST(note AS BLOB)) FROM sample").unwrap();
    assert_eq!(bytes.rows[0][0], Some(((LIMIT / 3 + 3) * 2).to_string()));
    assert_eq!(db.browse().err().as_deref(), Some(TOO_LONG));
    let ascii = "a".repeat(LIMIT / 2 + 1);
    db.edit(&[("id", "1")], &ascii).unwrap();
    let page = db.query("SELECT note, length(CAST(note AS BLOB)) FROM sample").unwrap();
    assert!(page.rows[0][0].as_deref() == Some(&ascii));
    assert_eq!(page.rows[0][1], Some((LIMIT + 2).to_string()));
}

#[test]
fn later_composite_key_is_bounded_independently_through_a_nul_and_multibyte_tail() {
    let db = Db::new();
    let mut id = "a".repeat(LIMIT - 5);
    id.push_str("\0𠀀");
    let conn = rusqlite::Connection::open(db.path()).unwrap();
    conn.execute_batch(
        "CREATE TABLE sample(zone TEXT, id TEXT, note TEXT,
             PRIMARY KEY(zone, id)) WITHOUT ROWID",
    )
    .unwrap();
    conn.execute("INSERT INTO sample VALUES('区',?,'before')", [&id]).unwrap();
    drop(conn);
    db.edit(&[("id", &id), ("zone", "区")], "exact").unwrap();
    id.push('x');
    let edit = db.edit(&[("id", &id), ("zone", "区")], "changed");
    assert_eq!(edit.err().as_deref(), Some(TOO_LONG));
    let grid = db.query("SELECT note FROM sample").unwrap();
    assert_eq!(grid.rows[0][0].as_deref(), Some("exact"));
}

#[test]
fn automatic_indexes_follow_member_order_across_cached_queries() {
    let db = Db::new();
    db.query(
        "CREATE TABLE sample(a TEXT, b TEXT, \"列, 名\" TEXT, note TEXT,
            PRIMARY KEY(b, a), UNIQUE(\"列, 名\", b, a)) WITHOUT ROWID",
    )
    .unwrap();
    db.query("PRAGMA reverse_unordered_selects=ON").unwrap();
    for _ in 0..2 {
        let Response::Structure(schema) = db.run(Request::Describe { table: sample() }).unwrap()
        else {
            panic!("expected structure");
        };
        let mut definitions: Vec<_> = schema.indexes.into_iter().map(|i| i.definition).collect();
        definitions.sort_unstable();
        assert_eq!(definitions, ["b, a", "列, 名, b, a"]);
    }
}

#[test]
fn automatic_index_definition_counts_separators_and_preserves_empty_names() {
    let db = Db::new();
    let mut last = "𠀀".repeat((LIMIT - 4) / 4);
    last.push_str("ab");
    for bytes in [LIMIT, LIMIT + 1] {
        db.query(&format!(
            "CREATE TABLE sample(\"\" TEXT, \"{last}\" TEXT, UNIQUE(\"\", \"{last}\"))"
        ))
        .unwrap();
        let result = db.run(Request::Describe { table: sample() });
        if bytes == LIMIT {
            let Response::Structure(schema) = result.unwrap() else {
                panic!("expected structure");
            };
            let definition = &schema.indexes[0].definition;
            assert_eq!(definition.len(), LIMIT);
            assert!(definition.strip_prefix(", ") == Some(last.as_str()));
        } else {
            assert_eq!(result.err().as_deref(), Some(TOO_LONG));
        }
        db.query("DROP TABLE sample").unwrap();
        last.push('x');
    }
}
