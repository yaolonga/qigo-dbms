use db_core::*;
use std::fs;
use std::path::Path;

const LIMIT: usize = 8 * 1024 * 1024;
const TOO_LONG: &str = "SQLite 单个文本字段不能超过 8 MiB";

struct Db {
    dir: tempfile::TempDir,
    profile: Profile,
}

impl Db {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let profile = Profile {
            id: "sqlite-hardening4".into(),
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

    fn edit(&self, id: &str, value: &str) -> Result<Response> {
        self.run(Request::Update {
            table: sample(),
            edit: Edit {
                column: "note".into(),
                value: Some(value.into()),
                keys: [("id".into(), id.into())].into(),
            },
        })
    }
}

fn sample() -> Table {
    Table {
        schema: String::new(),
        name: "sample".into(),
        view: false,
    }
}

#[cfg(unix)]
#[test]
fn missing_or_non_directory_component_cannot_be_cancelled_by_dot_dot() {
    let mut db = Db::new();
    fs::write(db.dir.path().join("plain"), b"fixture").unwrap();
    for middle in ["missing", "plain"] {
        let path = db.dir.path().join(middle).join("..").join("alias.db");
        db.profile.database = path.to_str().unwrap().into();
        assert_eq!(db.run(Request::Databases).unwrap_err(), "无法打开 SQLite 文件");
        assert!(!db.dir.path().join("alias.db").exists());
    }
    fs::create_dir(db.dir.path().join("valid")).unwrap();
    let path = db.dir.path().join("valid/../alias.db");
    db.profile.database = path.to_str().unwrap().into();
    db.query("CREATE TABLE sample(id)").unwrap();
    assert!(db.dir.path().join("alias.db").is_file());
}

#[cfg(unix)]
#[test]
fn dangling_link_does_not_create_its_target_and_can_be_repaired() {
    let db = Db::new();
    let target = db.dir.path().join("未创建.db");
    std::os::unix::fs::symlink(target.file_name().unwrap(), db.path()).unwrap();
    assert_eq!(db.run(Request::Databases).unwrap_err(), "无法打开 SQLite 文件");
    assert!(!target.exists());
    fs::File::create(&target).unwrap();
    db.query("CREATE TABLE sample(id)").unwrap();
    assert!(target.metadata().unwrap().len() > 0);
}

#[cfg(unix)]
#[test]
fn link_to_read_only_file_allows_temp_writes_but_cannot_upgrade_main() {
    let db = Db::new();
    let target = db.dir.path().join("只读.db");
    rusqlite::Connection::open(&target)
        .unwrap()
        .execute_batch(
            "CREATE TABLE sample(id TEXT PRIMARY KEY, note TEXT) WITHOUT ROWID;
             INSERT INTO sample VALUES('甲', '原值');",
        )
        .unwrap();
    let before = fs::read(&target).unwrap();
    let original = target.metadata().unwrap().permissions();
    let mut locked = original.clone();
    locked.set_readonly(true);
    fs::set_permissions(&target, locked).unwrap();
    std::os::unix::fs::symlink(&target, db.path()).unwrap();
    let page = db.browse();
    fs::set_permissions(&target, original).unwrap();
    assert_eq!(page.unwrap().rows[0][1].as_deref(), Some("原值"));
    db.query("CREATE TEMP TABLE scratch AS SELECT * FROM sample").unwrap();
    db.query("UPDATE scratch SET note='临时'").unwrap();
    assert_eq!(db.edit("甲", "改动").unwrap_err(), "SQLite 数据库为只读，无法写入");
    assert_eq!(fs::read(&target).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn pooled_writable_connection_requires_a_verifiable_file_before_writing() {
    let db = Db::new();
    db.query("CREATE TABLE sample(id INTEGER PRIMARY KEY, note TEXT)").unwrap();
    db.query("INSERT INTO sample VALUES(1,'original')").unwrap();
    let moved = db.dir.path().join("moved.db");
    fs::rename(db.path(), &moved).unwrap();
    let edit = db.edit("1", "changed");
    let temp = db.query("CREATE TEMP TABLE scratch(id)");
    let page = db.browse();
    fs::rename(&moved, db.path()).unwrap();
    assert_eq!(edit.unwrap_err(), "无法打开 SQLite 文件");
    assert_eq!(temp.unwrap_err(), "无法打开 SQLite 文件");
    assert_eq!(page.unwrap().rows[0][1].as_deref(), Some("original"));
    db.edit("1", "restored").unwrap();
}

#[test]
fn a_nonempty_quoted_whitespace_type_has_numeric_affinity() {
    let db = Db::new();
    db.query("CREATE TABLE sample(id INTEGER PRIMARY KEY, note \"　 \", raw)").unwrap();
    db.query("INSERT INTO sample VALUES(1,'0007','0007')").unwrap();
    let page = db.browse().unwrap();
    let columns = page.structure.unwrap().columns;
    assert_eq!(columns[1].data_type, "　 ");
    assert!(!columns[1].read_only);
    assert!(columns[2].read_only);
    assert_eq!(page.rows[0][1].as_deref(), Some("7"));
    assert_eq!(page.rows[0][2].as_deref(), Some("0007"));
    db.edit("1", "3.0e+5").unwrap();
    assert_eq!(db.browse().unwrap().rows[0][1].as_deref(), Some("300000"));
}

#[test]
fn a_blob_stored_in_a_text_key_cannot_redirect_an_edit_to_a_text_row() {
    let db = Db::new();
    db.query("CREATE TABLE sample(id TEXT PRIMARY KEY, note TEXT)").unwrap();
    db.query(
        "INSERT INTO sample VALUES(x'', 'empty'), ('[二进制 · 0 字节]', 'text'),
            (x'ff00', 'bytes'), ('[二进制 · 2 字节]', 'other'), ('key', 'ok')",
    )
    .unwrap();
    let before = db.browse().unwrap();
    let keys = db.query("SELECT id FROM sample WHERE typeof(id)='blob'").unwrap();
    assert_eq!(keys.rows.len(), 2);
    for key in keys.rows {
        assert_eq!(
            db.edit(key[0].as_deref().unwrap(), "changed").unwrap_err(),
            "无法用该类型的主键定位"
        );
    }
    assert_eq!(db.browse().unwrap().rows, before.rows);
    db.edit("key", "[二进制 · 2 字节]").unwrap();
}

#[test]
fn only_an_exact_blob_summary_is_reserved_in_a_later_composite_key_part() {
    let db = Db::new();
    db.query(
        "CREATE TABLE sample(zone TEXT, id NUMERIC, note TEXT,
                             PRIMARY KEY(zone, id)) WITHOUT ROWID",
    )
    .unwrap();
    db.query(
        "INSERT INTO sample VALUES('甲', x'00', 'binary'), ('甲', '[二进制 · 1 字节]', 'text'),
            ('甲', '[二进制 · 01 字节]', 'leading'), ('甲', '[二进制 · 1 字节]'||char(0), 'nul')",
    )
    .unwrap();
    let edit = |id: &str| {
        db.run(Request::Update {
            table: sample(),
            edit: Edit {
                column: "note".into(),
                value: Some("ok".into()),
                keys: [("zone".into(), "甲".into()), ("id".into(), id.into())].into(),
            },
        })
    };
    assert_eq!(edit("[二进制 · 1 字节]").unwrap_err(), "无法用该类型的主键定位");
    edit("[二进制 · 01 字节]").unwrap();
    edit("[二进制 · 1 字节]\0").unwrap();
    let rows = db.query("SELECT note FROM sample ORDER BY note").unwrap().rows;
    assert_eq!(rows, ["binary", "ok", "ok", "text"].map(|s| vec![Some(s.into())]));
}

#[test]
fn strict_any_integer_key_cannot_redirect_an_edit_to_the_same_text_key() {
    let db = Db::new();
    db.query("CREATE TABLE sample(id ANY PRIMARY KEY, note TEXT) STRICT").unwrap();
    db.query("INSERT INTO sample VALUES(7, 'integer'), ('7', 'text')").unwrap();
    let page = db.browse().unwrap();
    assert_eq!(page.rows[0][0], page.rows[1][0]);
    assert_eq!(db.edit("7", "changed").unwrap_err(), "无法用该类型的主键定位");
    assert_eq!(db.browse().unwrap().rows, page.rows);
    db.query("DROP TABLE sample").unwrap();
    db.query("CREATE TABLE sample(id ANY PRIMARY KEY, note TEXT)").unwrap();
    db.query("INSERT INTO sample VALUES('0007','ordinary')").unwrap();
    db.query("CREATE TEMP TABLE sample(id ANY PRIMARY KEY, note TEXT) STRICT").unwrap();
    db.edit("7", "changed").unwrap();
    assert_eq!(db.browse().unwrap().rows[0][1].as_deref(), Some("changed"));
}

#[test]
fn utf16_file_converts_supplementary_characters_and_controls_without_truncation() {
    let db = Db::new();
    db.query("PRAGMA encoding='UTF-16le'").unwrap();
    db.query("CREATE TABLE sample(id TEXT PRIMARY KEY, note TEXT)").unwrap();
    assert_eq!(db.query("PRAGMA encoding").unwrap().rows[0][0].as_deref(), Some("UTF-16le"));
    db.query("INSERT INTO sample VALUES('𠀀'||char(0)||'尾',NULL)").unwrap();
    let value = "𠀀\0\0\u{feff}\u{2028}\u{2029}\u{1f}\u{80}\u{10fffd}末";
    db.edit("𠀀\0尾", value).unwrap();
    let page = db.browse().unwrap();
    assert_eq!(page.rows[0][1].as_deref(), Some(value));
    let grid = db.query("SELECT length(CAST(note AS BLOB)), note AS \"𝄞\" FROM sample").unwrap();
    assert_eq!(grid.columns[1], "𝄞");
    assert_eq!(grid.rows[0][0], Some((value.encode_utf16().count() * 2).to_string()));
    assert_eq!(grid.rows[0][1].as_deref(), Some(value));
}

#[test]
fn invalid_unicode_sequences_fail_as_text_and_remain_opaque_as_blobs() {
    let db = Db::new();
    for bytes in ["c080", "eda080", "f4908080", "e228a1"] {
        let sql = format!("SELECT 'ok' UNION ALL SELECT CAST(x'{bytes}' AS TEXT)");
        assert_eq!(db.query(&sql).unwrap_err(), "SQLite 文本包含无效 UTF-8");
        let blob = db.query(&format!("SELECT x'{bytes}'")).unwrap();
        assert_eq!(blob.rows[0][0], Some(format!("[二进制 · {} 字节]", bytes.len() / 2)));
    }
    let valid = db.query("SELECT CAST(x'efbfbdf48fbfbf' AS TEXT)").unwrap();
    assert_eq!(valid.rows[0][0].as_deref(), Some("\u{fffd}\u{10ffff}"));
}

#[test]
fn last_retained_row_is_decoded_but_the_truncation_probe_is_not_copied() {
    let db = Db::new();
    let rows = |bad: usize| {
        db.query(&format!(
            "WITH RECURSIVE seq(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM seq WHERE n<={MAX_ROWS})
             SELECT CASE n WHEN {bad} THEN CAST(x'ff' AS TEXT) ELSE n END FROM seq"
        ))
    };
    assert_eq!(rows(MAX_ROWS).unwrap_err(), "SQLite 文本包含无效 UTF-8");
    let grid = rows(MAX_ROWS + 1).unwrap();
    assert!(grid.truncated);
    assert_eq!(grid.rows.len(), MAX_ROWS);
    assert_eq!(grid.rows.last().unwrap()[0], Some(MAX_ROWS.to_string()));
}

#[test]
fn invalid_text_returning_rolls_back_only_the_failed_statement() {
    let db = Db::new();
    db.query("CREATE TABLE sample(id INTEGER PRIMARY KEY, note TEXT)").unwrap();
    db.query("BEGIN").unwrap();
    db.query("INSERT INTO sample VALUES(1,'before'),(2,'before')").unwrap();
    let sql = "/* rows */ WITH ids AS (SELECT id FROM sample)
               UPDATE sample SET note='after' WHERE id IN ids
               RETURNING CASE id WHEN 2 THEN CAST(x'ff' AS TEXT) ELSE note END";
    assert_eq!(db.query(sql).unwrap_err(), "SQLite 文本包含无效 UTF-8");
    db.query("COMMIT").unwrap();
    let page = db.browse().unwrap();
    assert_eq!(page.total, Some(2));
    assert!(page.rows.iter().all(|row| row[1].as_deref() == Some("before")));
    let changed = db.query("UPDATE sample SET note='after' RETURNING note").unwrap();
    assert_eq!(changed.rows.len(), 2);
    assert_eq!(db.browse().unwrap().rows[1][1].as_deref(), Some("after"));
}

#[test]
fn leading_comments_and_empty_statements_preserve_returning_rollback() {
    let db = Db::new();
    db.query("CREATE TABLE sample(id INTEGER PRIMARY KEY, note TEXT)").unwrap();
    db.query("INSERT INTO sample VALUES(1,'before')").unwrap();
    for sql in [
        "\u{feff}; -- first\n/* replace */ RePlAcE INTO sample VALUES(1,'new')
             RETURNING CAST(x'ff' AS TEXT)",
        "/* delete */ ; -- second\r\nDELETE FROM sample RETURNING CAST(x'c0' AS TEXT)",
    ] {
        assert_eq!(db.query(sql).unwrap_err(), "SQLite 文本包含无效 UTF-8");
        assert_eq!(db.browse().unwrap().rows[0][1].as_deref(), Some("before"));
    }
}

#[test]
fn returning_commit_failure_cleans_up_and_does_not_wrap_journal_pragmas() {
    let db = Db::new();
    db.query("CREATE TABLE parent(id INTEGER PRIMARY KEY)").unwrap();
    db.query(
        "CREATE TABLE sample(id INTEGER PRIMARY KEY
             REFERENCES parent(id) DEFERRABLE INITIALLY DEFERRED)",
    )
    .unwrap();
    let sql = "INSERT INTO sample VALUES(1) RETURNING id";
    assert_eq!(db.query(sql).unwrap_err(), "SQLite 约束冲突，操作未完成");
    assert_eq!(db.browse().unwrap().total, Some(0));
    let mode = db.query("/* mode */ PRAGMA main.journal_mode=WAL").unwrap();
    assert_eq!(mode.rows[0][0].as_deref(), Some("wal"));
    db.query("PRAGMA main.journal_mode=DELETE").unwrap();
    db.query("INSERT INTO parent VALUES(1)").unwrap();
    assert_eq!(db.query(sql).unwrap().rows[0][0].as_deref(), Some("1"));
}

#[test]
fn exact_text_limit_is_in_utf8_bytes_and_overlong_bound_values_never_write() {
    let db = Db::new();
    db.query("CREATE TABLE sample(id INTEGER PRIMARY KEY, note TEXT)").unwrap();
    db.query("INSERT INTO sample VALUES(1,NULL)").unwrap();
    let mut value = "𠀀".repeat(LIMIT / 4 - 1);
    value.push_str("\0尾");
    assert_eq!(value.len(), LIMIT);
    db.edit("1", &value).unwrap();
    assert!(db.browse().unwrap().rows[0][1].as_ref() == Some(&value));
    value.push('!');
    assert_eq!(db.edit("1", &value).unwrap_err(), TOO_LONG);
    assert_eq!(db.edit(&value, "other").unwrap_err(), TOO_LONG);
    let bytes = db.query("SELECT length(CAST(note AS BLOB)) FROM sample").unwrap();
    assert_eq!(bytes.rows[0][0], Some(LIMIT.to_string()));
    db.edit("1", "short").unwrap();
}

#[test]
fn overlong_stored_text_fails_query_and_browse_but_large_blob_is_only_summarized() {
    let db = Db::new();
    db.query("CREATE TABLE sample(id INTEGER PRIMARY KEY, note TEXT)").unwrap();
    db.query("INSERT INTO sample VALUES(1,'ok'),(2,CAST(zeroblob(8388609) AS TEXT))")
        .unwrap();
    let query = db.query("SELECT note FROM sample ORDER BY id");
    assert_eq!(query.err().as_deref(), Some(TOO_LONG));
    assert_eq!(db.browse().err().as_deref(), Some(TOO_LONG));
    let blob = db.query("SELECT CAST(note AS BLOB) FROM sample WHERE id=2").unwrap();
    assert_eq!(blob.rows[0][0].as_deref(), Some("[二进制 · 8388609 字节]"));
    db.edit("2", "short").unwrap();
    assert_eq!(db.browse().unwrap().rows[1][1].as_deref(), Some("short"));
}

#[test]
fn oversized_returning_does_not_commit_or_leave_a_savepoint_open() {
    let db = Db::new();
    db.query("CREATE TABLE sample(id INTEGER PRIMARY KEY, note TEXT)").unwrap();
    let sql = "INSERT INTO sample VALUES(1,'ok') RETURNING CAST(zeroblob(8388609) AS TEXT)";
    assert_eq!(db.query(sql).err().as_deref(), Some(TOO_LONG));
    assert_eq!(db.browse().unwrap().total, Some(0));
    db.query("BEGIN").unwrap();
    db.query("INSERT INTO sample VALUES(2,'next') RETURNING id").unwrap();
    db.query("ROLLBACK").unwrap();
    assert_eq!(db.browse().unwrap().total, Some(0));
}
