use db_core::*;
use std::{fs, path::Path};

const LIMIT: usize = 8 * 1024 * 1024;
const TOO_LONG: &str = "SQLite 单个文本字段不能超过 8 MiB";
const INVALID_TEXT: &str = "SQLite 文本包含无效 UTF-8";
#[cfg(unix)]
const CANNOT_OPEN: &str = "无法打开 SQLite 文件";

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
            id: "sqlite-hardening5".into(),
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
}

#[test]
fn unicode_line_breaks_and_direction_controls_are_not_file_names() {
    let mut db = Db::new();
    let controls = ['\u{2028}', '\u{2029}', '\u{061c}', '\u{200e}', '\u{200f}']
        .into_iter()
        .chain('\u{202a}'..='\u{202e}')
        .chain('\u{2066}'..='\u{2069}');
    for ch in controls {
        let path = db.dir.path().join(format!("样本{ch}库.db"));
        db.profile.database = path.to_str().unwrap().into();
        assert_eq!(
            db.run(Request::Tables).err().as_deref(),
            Some("SQLite 文件路径包含无效字符")
        );
    }
    assert_eq!(fs::read_dir(db.dir.path()).unwrap().count(), 0);
    let path = db.dir.path().join("مكتبة-می\u{200c}روم-👨‍👦.db");
    db.profile.database = path.to_str().unwrap().into();
    db.query("CREATE TABLE sample(id)").unwrap();
    assert!(path.is_file());
}

#[cfg(unix)]
#[test]
fn link_loop_and_link_to_a_directory_are_rejected_before_opening() {
    use std::os::unix::fs::symlink;

    let db = Db::new();
    let other = db.dir.path().join("other");
    symlink(&other, db.path()).unwrap();
    symlink(db.path(), &other).unwrap();
    assert_eq!(db.run(Request::Tables).unwrap_err(), CANNOT_OPEN);
    fs::remove_file(&other).unwrap();
    fs::create_dir(&other).unwrap();
    assert_eq!(db.run(Request::Tables).unwrap_err(), CANNOT_OPEN);
    fs::remove_dir(&other).unwrap();
    fs::File::create(&other).unwrap();
    db.query("CREATE TABLE sample(id)").unwrap();
    assert!(other.metadata().unwrap().len() > 0);
}

#[cfg(unix)]
#[test]
fn redirecting_a_pooled_symlink_does_not_write_the_old_target() {
    use std::os::unix::fs::symlink;

    let db = Db::new();
    let first = db.dir.path().join("first.db");
    let second = db.dir.path().join("second.db");
    fs::File::create(&first).unwrap();
    symlink(&first, db.path()).unwrap();
    db.query("CREATE TABLE sample(id INTEGER PRIMARY KEY, note TEXT)").unwrap();
    db.query("INSERT INTO sample VALUES(1,'first')").unwrap();
    let original = fs::read(&first).unwrap();
    fs::copy(&first, &second).unwrap();
    fs::remove_file(db.path()).unwrap();
    symlink(&second, db.path()).unwrap();
    let edit = db.edit(&[("id", "1")], "changed");
    let mut mode = second.metadata().unwrap().permissions();
    mode.set_readonly(true);
    fs::set_permissions(&second, mode).unwrap();
    let sql = db.query("UPDATE sample SET note='changed' RETURNING note");
    assert_eq!(edit.unwrap_err(), CANNOT_OPEN);
    assert_eq!(sql.unwrap_err(), CANNOT_OPEN);
    assert_eq!(fs::read(&first).unwrap(), original);
    assert_eq!(fs::read(&second).unwrap(), original);
    fs::remove_file(db.path()).unwrap();
    symlink(&first, db.path()).unwrap();
    db.edit(&[("id", "1")], "restored").unwrap();
    assert_eq!(db.browse().unwrap().rows[0][1].as_deref(), Some("restored"));
}

#[cfg(unix)]
#[test]
fn replacing_a_regular_file_blocks_writes_even_if_the_path_still_exists() {
    let db = Db::new();
    db.query("CREATE TABLE sample(id INTEGER PRIMARY KEY)").unwrap();
    let moved = db.dir.path().join("moved.db");
    fs::rename(db.path(), &moved).unwrap();
    fs::copy(&moved, db.path()).unwrap();
    assert_eq!(db.query("CREATE TEMP TABLE scratch(id)").unwrap_err(), CANNOT_OPEN);
    assert_eq!(db.query("INSERT INTO sample VALUES(1)").unwrap_err(), CANNOT_OPEN);
    assert_eq!(fs::read(db.path()).unwrap(), fs::read(&moved).unwrap());
    fs::rename(moved, db.path()).unwrap();
    db.query("INSERT INTO sample VALUES(2)").unwrap();
    assert_eq!(db.browse().unwrap().total, Some(1));
}

#[cfg(unix)]
#[test]
fn read_only_hard_link_blocks_cte_returning_and_preserves_temp_writes() {
    let db = Db::new();
    let target = db.dir.path().join("target.db");
    rusqlite::Connection::open(&target)
        .unwrap()
        .execute_batch("CREATE TABLE sample(id INTEGER PRIMARY KEY); INSERT INTO sample VALUES(1)")
        .unwrap();
    let before = fs::read(&target).unwrap();
    fs::hard_link(&target, db.path()).unwrap();
    let original = target.metadata().unwrap().permissions();
    let mut locked = original.clone();
    locked.set_readonly(true);
    fs::set_permissions(&target, locked).unwrap();
    let opened = db.browse();
    fs::set_permissions(&target, original).unwrap();
    assert_eq!(opened.unwrap().total, Some(1));
    db.query("CREATE TEMP TABLE scratch AS SELECT * FROM sample").unwrap();
    let deleted = db.query("DELETE FROM scratch RETURNING id").unwrap();
    assert_eq!(deleted.rows[0][0].as_deref(), Some("1"));
    let sql = "WITH ids AS (SELECT 1) DELETE FROM main.sample WHERE id IN ids RETURNING id";
    assert_eq!(db.query(sql).unwrap_err(), "SQLite 数据库为只读，无法写入");
    assert_eq!(db.browse().unwrap().total, Some(1));
    assert_eq!(fs::read(&target).unwrap(), before);
}

#[test]
fn infinite_real_keys_cannot_redirect_an_edit_to_literal_text() {
    let db = Db::new();
    db.query(
        "CREATE TABLE sample(zone TEXT, id DOUBLE, note TEXT,
                             PRIMARY KEY(zone, id)) WITHOUT ROWID",
    )
    .unwrap();
    db.query(
        "INSERT INTO sample VALUES('甲',1e999,'positive'),('甲','inf','text+'),
            ('甲',-1e999,'negative'),('甲','-inf','text-'),('甲','inf'||char(0),'nul'),
            ('甲',1.25,'finite')",
    )
    .unwrap();
    let before = db.browse().unwrap();
    for key in ["inf", "-inf"] {
        assert_eq!(before.rows.iter().filter(|r| r[1].as_deref() == Some(key)).count(), 2);
        let edit = db.edit(&[("zone", "甲"), ("id", key)], "wrong");
        assert_eq!(edit.unwrap_err(), "无法用该类型的主键定位");
    }
    assert_eq!(db.browse().unwrap().rows, before.rows);
    db.edit(&[("zone", "甲"), ("id", "inf\0")], "-inf").unwrap();
    db.edit(&[("zone", "甲"), ("id", "1.25")], "inf").unwrap();
    let count = db.query("SELECT count(*) FROM sample WHERE note IN ('inf','-inf')").unwrap();
    assert_eq!(count.rows[0][0].as_deref(), Some("2"));
}

#[test]
fn unicode_lookalikes_do_not_change_sqlite_ascii_affinity_rules() {
    let db = Db::new();
    db.query(
        "CREATE TABLE sample(id INTEGER PRIMARY KEY, a \"blObıNt\", b \"blObİnt\",
            c \"ＢＬＯＢ\", d \"整数InTBlob\", note \"Text数据Blob\")",
    )
    .unwrap();
    db.query("INSERT INTO sample VALUES(1,'007','007','007','007','007')").unwrap();
    let page = db.browse().unwrap();
    let columns = page.structure.unwrap().columns;
    assert_eq!(
        columns.iter().map(|c| c.read_only).collect::<Vec<_>>(),
        [false, true, true, false, false, false]
    );
    assert_eq!(page.rows[0], ["1", "007", "007", "7", "7", "007"].map(|s| Some(s.into())));
    db.edit(&[("id", "1")], "0003").unwrap();
    assert_eq!(db.browse().unwrap().rows[0][5].as_deref(), Some("0003"));
}

#[test]
fn utf16be_preserves_controls_in_keys_fields_and_duplicate_aliases() {
    let db = Db::new();
    db.query("PRAGMA encoding='UTF-16be'").unwrap();
    db.query("CREATE TABLE sample(id TEXT PRIMARY KEY, note TEXT) WITHOUT ROWID").unwrap();
    db.query("INSERT INTO sample VALUES('甲'||char(0)||'𠀀',NULL), ('甲', 'keep')").unwrap();
    let controls = "\u{061c}\u{2028}\u{2029}\u{202e}\u{2066}𠀀\u{2069}";
    let value = format!("\0{controls}\0\u{7f}\u{9f}尾");
    db.edit(&[("id", "甲\0𠀀")], &value).unwrap();
    let grid = db
        .query(&format!(
            "SELECT note AS \"{controls}\", id AS \"{controls}\", hex(id) AS \"\"
             FROM sample ORDER BY id"
        ))
        .unwrap();
    assert_eq!(grid.columns, [controls, controls, ""]);
    assert_eq!(grid.rows[0][0].as_deref(), Some("keep"));
    assert_eq!(
        grid.rows[1],
        [Some(value), Some("甲\0𠀀".into()), Some("75320000D840DC00".into())]
    );
}

#[test]
fn malformed_catalog_names_never_become_partial_or_lossy_table_lists() {
    let db = Db::new();
    db.query("CREATE TABLE a(id)").unwrap();
    db.query("CREATE TABLE sample(id)").unwrap();
    db.query("PRAGMA writable_schema=ON").unwrap();
    for (value, expected) in [
        ("'sample'||char(0)||'tail'", "SQLite 目录字段包含空字符"),
        ("'sample'||CAST(x'ff' AS TEXT)", INVALID_TEXT),
        ("x'73616d706c65'", "SQLite 目录字段类型无效"),
    ] {
        db.query("BEGIN").unwrap();
        db.query(&format!("UPDATE main.sqlite_schema SET name={value} WHERE name='sample'"))
            .unwrap();
        let tables = db.run(Request::Tables);
        db.query("ROLLBACK").unwrap();
        assert_eq!(tables.err().as_deref(), Some(expected));
    }
    db.query("PRAGMA writable_schema=OFF").unwrap();
    assert!(matches!(db.run(Request::Tables), Ok(Response::Tables(t)) if t.len() == 2));
}

#[test]
fn invalid_index_sql_fails_describe_and_edit_until_rolled_back() {
    let db = Db::new();
    db.query("CREATE TABLE sample(id INTEGER PRIMARY KEY, note TEXT)").unwrap();
    db.query("INSERT INTO sample VALUES(1, 'before')").unwrap();
    db.query("CREATE INDEX idx ON sample(note)").unwrap();
    db.query("PRAGMA writable_schema=ON").unwrap();
    db.query("BEGIN").unwrap();
    db.query("UPDATE main.sqlite_schema SET sql=sql||CAST(x'ff' AS TEXT) WHERE name='idx'")
        .unwrap();
    let describe = db.run(Request::Describe { table: sample() });
    let edit = db.edit(&[("id", "1")], "lost");
    db.query("ROLLBACK").unwrap();
    db.query("PRAGMA writable_schema=OFF").unwrap();
    assert_eq!(describe.unwrap_err(), INVALID_TEXT);
    assert_eq!(edit.unwrap_err(), INVALID_TEXT);
    assert_eq!(db.browse().unwrap().rows[0][1].as_deref(), Some("before"));
    db.edit(&[("id", "1")], "after").unwrap();
}

#[test]
fn length_check_precedes_decoding_even_after_an_embedded_nul() {
    let db = Db::new();
    for (bytes, message) in [(LIMIT, INVALID_TEXT), (LIMIT + 1, TOO_LONG)] {
        let sql = format!("SELECT CAST(zeroblob({}) || x'ff' AS TEXT) AS bad", bytes - 1);
        assert_eq!(db.query(&sql).err().as_deref(), Some(message));
    }
    assert_eq!(db.query("SELECT 'ok'").unwrap().rows[0][0].as_deref(), Some("ok"));
}

#[test]
fn query_labels_are_bounded_in_utf8_bytes_even_without_rows() {
    let db = Db::new();
    let mut label = "𠀀".repeat(LIMIT / 4);
    let grid = db.query(&format!("SELECT 1 AS \"{label}\" WHERE 0")).unwrap();
    assert!(grid.rows.is_empty());
    assert!(grid.columns[0] == label);
    drop(grid);
    label.push('a');
    let sql = format!("SELECT 1 AS \"{label}\" WHERE 0");
    assert_eq!(db.query(&sql).err().as_deref(), Some(TOO_LONG));
}

#[test]
fn oversized_returning_label_leaves_an_outer_transaction_usable() {
    let db = Db::new();
    db.query("CREATE TABLE sample(id INTEGER PRIMARY KEY)").unwrap();
    db.query("BEGIN").unwrap();
    db.query("INSERT INTO sample VALUES(1)").unwrap();
    let sql = format!("INSERT INTO sample VALUES(2) RETURNING id AS \"{}\"", "x".repeat(LIMIT + 1));
    assert_eq!(db.query(&sql).err().as_deref(), Some(TOO_LONG));
    db.query("INSERT INTO sample VALUES(3)").unwrap();
    db.query("COMMIT").unwrap();
    let grid = db.browse().unwrap();
    assert_eq!(grid.rows, ["1", "3"].map(|s| vec![Some(s.into())]));
}

#[test]
fn oversized_table_name_is_rejected_by_both_lookup_and_catalog() {
    let db = Db::new();
    let name = "x".repeat(LIMIT + 1);
    let table = Table { name, ..sample() };
    let lookup = db.run(Request::Describe { table: table.clone() });
    assert_eq!(lookup.err().as_deref(), Some(TOO_LONG));
    db.query(&format!("CREATE TABLE \"{}\"(id)", table.name)).unwrap();
    assert_eq!(db.run(Request::Tables).err().as_deref(), Some(TOO_LONG));
    db.query(&format!("DROP TABLE \"{}\"", table.name)).unwrap();
    assert!(matches!(db.run(Request::Tables), Ok(Response::Tables(t)) if t.is_empty()));
}

#[test]
fn oversized_declared_type_stops_describe_before_editing() {
    let db = Db::new();
    let declaration = "数".repeat(LIMIT / 3 + 1);
    db.query(&format!("CREATE TABLE sample(id INTEGER PRIMARY KEY, note \"{declaration}\")"))
        .unwrap();
    db.query("INSERT INTO sample VALUES(1, 'original')").unwrap();
    assert_eq!(db.browse().err().as_deref(), Some(TOO_LONG));
    assert_eq!(db.edit(&[("id", "1")], "changed").err().as_deref(), Some(TOO_LONG));
    let grid = db.query("SELECT note FROM sample").unwrap();
    assert_eq!(grid.rows[0][0].as_deref(), Some("original"));
    db.query("DROP TABLE sample").unwrap();
}

#[test]
fn index_definition_limit_includes_the_create_statement() {
    let db = Db::new();
    db.query("CREATE TABLE sample(id INTEGER PRIMARY KEY, note TEXT)").unwrap();
    let prefix = "CREATE INDEX idx ON sample(note /*";
    let suffix = "*/)";
    for bytes in [LIMIT, LIMIT + 1] {
        let padding = "x".repeat(bytes - prefix.len() - suffix.len());
        db.query(&format!("{prefix}{padding}{suffix}")).unwrap();
        let result = db.run(Request::Describe { table: sample() });
        if bytes == LIMIT {
            let Response::Structure(s) = result.unwrap() else {
                panic!("expected structure")
            };
            assert_eq!(s.indexes[0].definition.len(), LIMIT);
        } else {
            assert_eq!(result.err().as_deref(), Some(TOO_LONG));
        }
        db.query("DROP INDEX idx").unwrap();
    }
    assert!(db.browse().unwrap().structure.unwrap().indexes.is_empty());
}
