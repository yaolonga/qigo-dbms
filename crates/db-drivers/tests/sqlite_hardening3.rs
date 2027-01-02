use db_core::*;
use std::fs;
use std::path::Path;

struct Db {
    dir: tempfile::TempDir,
    profile: Profile,
}

impl Db {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.sqlite");
        let profile = Profile {
            id: "sqlite-hardening3".into(),
            name: "临时文件".into(),
            driver: Driver::Sqlite,
            host: String::new(),
            port: 0,
            user: String::new(),
            database: path.to_str().unwrap().into(),
            tls: false,
            auth_source: String::new(),
            db_index: 0,
            redis: Default::default(),
            timeout_ms: 0,
        };
        Self { dir, profile }
    }

    fn run(&self, request: Request) -> Result<Response> {
        db_drivers::run(&self.profile, None, "main", request)
    }

    fn query(&self, sql: &str) -> Result<Grid> {
        match self.run(Request::Query { sql: sql.into() })? {
            Response::Grid(grid) => Ok(grid),
            other => panic!("expected grid, got {other:?}"),
        }
    }

    fn browse(&self) -> Result<Grid> {
        match self.run(Request::Browse {
            table: sample(),
            page: 1,
            size: 10,
        })? {
            Response::Grid(grid) => Ok(grid),
            other => panic!("expected grid, got {other:?}"),
        }
    }

    fn edit(&self, id: &str, column: &str, value: &str) -> Result<Response> {
        self.run(Request::Update {
            table: sample(),
            edit: Edit {
                column: column.into(),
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

fn with_read_only_file<T>(db: &Db, run: impl FnOnce() -> T) -> T {
    let path = &db.profile.database;
    let original = fs::metadata(path).unwrap().permissions();
    let mut locked = original.clone();
    locked.set_readonly(true);
    fs::set_permissions(path, locked).unwrap();
    let result = run();
    fs::set_permissions(path, original).unwrap();
    result
}

#[test]
fn control_characters_in_paths_fail_before_creation() {
    let mut db = Db::new();
    for ch in ['\0', '\t', '\r', '\n', '\u{1b}', '\u{7f}', '\u{85}', '\u{9f}'] {
        let path = db.dir.path().join(format!("示例{ch}文件.db"));
        db.profile.database = path.to_str().unwrap().into();
        assert_eq!(
            db.run(Request::Databases).unwrap_err(),
            "SQLite 文件路径包含无效字符"
        );
    }
    assert_eq!(fs::read_dir(db.dir.path()).unwrap().count(), 0);
}

#[test]
fn uri_options_are_never_treated_as_a_file_path_or_read_only_switch() {
    let mut db = Db::new();
    let path = db.profile.database.clone();
    for (prefix, suffix) in [
        ("file:", "?mode=ro"),
        (" FiLe:", "?mode=rw&immutable=1 "),
        ("file:", "?%6dode=mem%6fry"),
    ] {
        db.profile.database = format!("{prefix}{path}{suffix}");
        assert_eq!(
            db.run(Request::Databases).unwrap_err(),
            "请提供 SQLite 文件路径，不能使用 URI"
        );
    }
    assert!(!Path::new(&path).exists());
}

#[test]
fn directory_syntax_and_oversized_component_cannot_create_a_shorter_name() {
    let mut db = Db::new();
    for name in ["absent/".into(), "absent/.".into(), "absent/sub/..".into(), "长".repeat(2048)] {
        db.profile.database = db.dir.path().join(name).to_str().unwrap().into();
        assert_eq!(db.run(Request::Databases).unwrap_err(), "无法打开 SQLite 文件");
    }
    assert_eq!(fs::read_dir(db.dir.path()).unwrap().count(), 0);
}

#[test]
fn literal_filename_keeps_unicode_joiners_percent_escapes_and_hash() {
    let mut db = Db::new();
    let path = db.dir.path().join(" e\u{301}👩‍💻%2F#主库.sqlite");
    db.profile.database = path.to_str().unwrap().into();
    db.query("CREATE TABLE sample(id INTEGER)").unwrap();
    assert!(path.is_file());
    assert_eq!(fs::read_dir(db.dir.path()).unwrap().count(), 1);
    assert_eq!(db.browse().unwrap().total, Some(0));
}

#[test]
fn read_only_empty_and_invalid_files_are_left_byte_for_byte_intact() {
    for contents in [vec![], vec![b'X'; 512]] {
        let db = Db::new();
        fs::write(&db.profile.database, &contents).unwrap();
        let (tables, create) = with_read_only_file(&db, || {
            (db.run(Request::Tables), db.query("CREATE TABLE sample(id INTEGER)"))
        });
        if contents.is_empty() {
            assert!(matches!(tables, Ok(Response::Tables(tables)) if tables.is_empty()));
            assert_eq!(create.unwrap_err(), "SQLite 数据库为只读，无法写入");
        } else {
            assert_eq!(tables.unwrap_err(), "SQLite 文件格式无效或已损坏");
            assert_eq!(create.unwrap_err(), "SQLite 文件格式无效或已损坏");
        }
        assert_eq!(fs::read(&db.profile.database).unwrap(), contents);
        assert_eq!(fs::read_dir(db.dir.path()).unwrap().count(), 1);
    }
}

#[test]
fn restoring_permissions_requires_a_fresh_connection_for_main_writes() {
    let mut db = Db::new();
    rusqlite::Connection::open(&db.profile.database)
        .unwrap()
        .execute_batch(
            "CREATE TABLE sample(id INTEGER PRIMARY KEY, note TEXT);
             INSERT INTO sample VALUES(1, 'seed');",
        )
        .unwrap();
    let opened = with_read_only_file(&db, || db.browse());
    assert_eq!(opened.unwrap().total, Some(1));

    db.query("PRAGMA query_only = OFF").unwrap();
    for error in [
        db.edit("1", "note", "edit").unwrap_err(),
        db.query("ALTER TABLE sample ADD COLUMN extra TEXT").unwrap_err(),
        db.query("PRAGMA main.user_version=5").unwrap_err(),
    ] {
        assert_eq!(error, "SQLite 数据库为只读，无法写入");
    }
    let version = db.query("PRAGMA main.user_version").unwrap();
    assert_eq!(version.rows[0][0].as_deref(), Some("0"));
    assert_eq!(db.browse().unwrap().rows[0][1].as_deref(), Some("seed"));
    db.profile.host = "fresh-session".into();
    db.edit("1", "note", "fresh").unwrap();
    assert_eq!(db.browse().unwrap().rows[0][1].as_deref(), Some("fresh"));
}

#[test]
fn sql_nul_does_not_execute_a_prefix_or_ignore_a_filter() {
    let db = Db::new();
    db.query("CREATE TABLE sample(id INTEGER PRIMARY KEY, note TEXT)").unwrap();
    db.query("INSERT INTO sample VALUES(1,'a'), (2,'b')").unwrap();
    let err = db.query("UPDATE sample SET note='changed'\0 WHERE id=1").unwrap_err();
    assert_eq!(err, "SQLite 语句包含空字符");
    let grid = db.browse().unwrap();
    assert_eq!(grid.rows[0][1].as_deref(), Some("a"));
    assert_eq!(grid.rows[1][1].as_deref(), Some("b"));
}

#[test]
fn describe_rejects_a_nul_suffix_instead_of_matching_a_different_table() {
    let db = Db::new();
    db.query("CREATE TABLE sample(id INTEGER PRIMARY KEY)").unwrap();
    let mut table = sample();
    table.name.push_str("\0尾部");
    assert_eq!(
        db.run(Request::Describe { table }).unwrap_err(),
        "SQLite 表名包含空字符"
    );
    assert_eq!(db.browse().unwrap().columns, ["id"]);
}

#[test]
fn blob_takes_precedence_over_real_in_both_orders_but_loses_to_character_types() {
    let db = Db::new();
    db.query(
        "CREATE TABLE sample(
            id INTEGER PRIMARY KEY, a RealBlob, b blobFloat, c DOUBLEBLOB,
            d BLOBCHAR, e clobblob, f FLOATINGPOINT, g DOUBLE
        )",
    )
    .unwrap();
    db.query("INSERT INTO sample VALUES(1,'02','02','02','02','02','02','02')")
        .unwrap();
    let grid = db.browse().unwrap();
    let columns = grid.structure.unwrap().columns;
    assert_eq!(
        columns.iter().map(|c| c.read_only).collect::<Vec<_>>(),
        [false, true, true, true, false, false, false, false]
    );
    let types = db.query(
        "SELECT typeof(a), typeof(b), typeof(c), typeof(d), typeof(e), typeof(f), typeof(g)
         FROM sample",
    ).unwrap();
    assert_eq!(
        types.rows[0],
        ["text", "text", "text", "text", "text", "integer", "real"].map(|s| Some(s.into()))
    );
    for name in ["a", "b", "c"] {
        assert_eq!(
            db.edit("1", name, "3").unwrap_err(),
            "视图、主键、生成列或二进制列不可编辑"
        );
    }
    db.edit("1", "d", "003").unwrap();
    let row = db.browse().unwrap().rows.remove(0);
    assert_eq!(row[1..=4], ["02", "02", "02", "003"].map(|s| Some(s.into())));
}

#[test]
fn mixed_blob_primary_key_cannot_be_located_using_its_display_value() {
    let db = Db::new();
    db.query("CREATE TABLE sample(id BLOBREAL PRIMARY KEY, note TEXT)").unwrap();
    db.query("INSERT INTO sample VALUES(x'ff','binary'),('[二进制 · 1 字节]','text')")
        .unwrap();
    let grid = db.browse().unwrap();
    assert_eq!(grid.rows[0][0], grid.rows[1][0]);
    let key = grid.rows[0][0].as_deref().unwrap();
    assert_eq!(db.edit(key, "note", "changed").unwrap_err(), "无法用该类型的主键定位");
    assert_eq!(db.browse().unwrap().rows, grid.rows);
}

#[test]
fn strict_any_preserves_storage_classes_and_type_failure_rolls_back() {
    let db = Db::new();
    db.query("CREATE TABLE sample(id INTEGER PRIMARY KEY, v ANY, n INTEGER) STRICT")
        .unwrap();
    db.query("INSERT INTO sample VALUES(1,'0007',1),(2,x'',2),(3,NULL,3),(4,1.25,4)")
        .unwrap();
    let grid = db.browse().unwrap();
    let cells: Vec<_> = grid.rows.iter().map(|row| row[1].as_deref()).collect();
    assert_eq!(cells, [Some("0007"), Some("[二进制 · 0 字节]"), None, Some("1.25")]);
    assert_eq!(db.edit("1", "n", "1.5").unwrap_err(), "SQLite 约束冲突，操作未完成");
    assert_eq!(db.browse().unwrap().rows, grid.rows);
    db.edit("1", "n", "0008").unwrap();
    assert_eq!(db.browse().unwrap().rows[0][2].as_deref(), Some("8"));
}

#[test]
fn integer_real_and_null_boundaries_follow_runtime_storage() {
    let db = Db::new();
    let grid = db.query(
        "SELECT -9223372036854775808, 9007199254740993, typeof(9223372036854775808),
                9223372036854775808, -0.0, 1e999, -1e999, 1e999-1e999, 5e-324",
    ).unwrap();
    let row = &grid.rows[0];
    assert_eq!(row[0].as_deref(), Some("-9223372036854775808"));
    assert_eq!(row[1].as_deref(), Some("9007199254740993"));
    assert_eq!(row[2].as_deref(), Some("real"));
    assert_eq!(row[3], Some((2_f64.powi(63)).to_string()));
    assert_eq!(row[4].as_deref(), Some("-0"));
    assert_eq!(row[5].as_deref(), Some("inf"));
    assert_eq!(row[6].as_deref(), Some("-inf"));
    assert_eq!(row[7], None);
    let smallest = row[8].as_deref().unwrap().parse::<f64>().unwrap();
    assert_eq!(smallest.to_bits(), 1);
}

#[test]
fn nul_inside_bound_keys_and_values_is_significant_and_unicode_is_not_normalized() {
    let db = Db::new();
    db.query("CREATE TABLE sample(id TEXT PRIMARY KEY, note TEXT)").unwrap();
    db.query(
        "INSERT INTO sample VALUES('é'||char(0)||'甲', 'a'),
                                   ('é'||char(0)||'乙', 'b'),
                                   ('é'||char(0)||'甲', 'c')",
    )
    .unwrap();
    let note = "a\0尾\t\r\n\u{1b}\u{7f}\u{85}\u{9f}e\u{301}👩‍💻\u{fffd}";
    db.edit("é\0甲", "note", note).unwrap();
    let grid = db.query(
        "SELECT id, note, length(CAST(note AS BLOB)) AS \"字节\t数\" FROM sample ORDER BY rowid",
    ).unwrap();
    assert_eq!(grid.columns[2], "字节\t数");
    assert_eq!(grid.rows[0][0].as_deref(), Some("é\0甲"));
    assert_eq!(grid.rows[0][1].as_deref(), Some(note));
    assert_eq!(grid.rows[0][2], Some(note.len().to_string()));
    assert_eq!(grid.rows[1][1].as_deref(), Some("b"));
    assert_eq!(grid.rows[2][0].as_deref(), Some("e\u{301}\0甲"));
    assert_eq!(grid.rows[2][1].as_deref(), Some("c"));
}

#[test]
fn long_text_round_trips_across_a_mib_boundary_and_blob_stays_a_summary() {
    let db = Db::new();
    db.query("CREATE TABLE sample(id INTEGER PRIMARY KEY, note TEXT, data BLOB)").unwrap();
    db.query("INSERT INTO sample VALUES(1,NULL,zeroblob(1048577))").unwrap();
    let note = format!("{}🧪\0尾", "a".repeat((1 << 20) - 1));
    db.edit("1", "note", &note).unwrap();
    let grid = db.browse().unwrap();
    assert!(!grid.truncated);
    assert!(grid.rows[0][1].as_ref() == Some(&note));
    assert_eq!(grid.rows[0][2].as_deref(), Some("[二进制 · 1048577 字节]"));
    let result = db.query("SELECT length(CAST(note AS BLOB)), substr(hex(note), -16) FROM sample")
        .unwrap();
    assert_eq!(result.rows[0][0], Some(note.len().to_string()));
    assert_eq!(result.rows[0][1].as_deref(), Some("F09FA7AA00E5B0BE"));
}

#[test]
fn invalid_utf8_after_a_long_prefix_and_nul_fails_the_whole_grid() {
    let db = Db::new();
    db.query("CREATE TABLE sample(id INTEGER PRIMARY KEY, note TEXT)").unwrap();
    db.query(
        "INSERT INTO sample VALUES(1,'ok'),(2,printf('%065536d',0) || CAST(x'00f09f' AS TEXT))",
    )
    .unwrap();
    for error in [
        db.browse().unwrap_err(),
        db.query("SELECT note FROM sample ORDER BY id").unwrap_err(),
    ] {
        assert_eq!(error, "SQLite 文本包含无效 UTF-8");
    }
    let bytes = db.query("SELECT CAST(note AS BLOB) FROM sample WHERE id=2").unwrap();
    assert_eq!(bytes.rows[0][0].as_deref(), Some("[二进制 · 65539 字节]"));
    db.edit("2", "note", "修复").unwrap();
    assert_eq!(db.browse().unwrap().rows[1][1].as_deref(), Some("修复"));
}

#[test]
fn oversized_zeroblob_fails_before_allocation_and_session_can_be_reused() {
    let db = Db::new();
    // sqlite3_result_zeroblob64 checks SQLITE_LIMIT_LENGTH before allocating.
    db.query("CREATE TABLE sample(id INTEGER PRIMARY KEY, data BLOB)").unwrap();
    let error = db.query("INSERT INTO sample VALUES(1,zeroblob(2147483648))").unwrap_err();
    assert_eq!(error, "SQLite 数据过大或磁盘空间不足");
    assert_eq!(db.browse().unwrap().total, Some(0));
    db.query("INSERT INTO sample VALUES(1,zeroblob(1))").unwrap();
    assert_eq!(db.browse().unwrap().rows[0][1].as_deref(), Some("[二进制 · 1 字节]"));
}
