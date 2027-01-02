use db_core::*;
use std::fs;
use std::path::Path;

struct Db {
    _dir: tempfile::TempDir,
    profile: Profile,
}

impl Db {
    fn at(path: &Path) -> Self {
        Self {
            _dir: tempfile::tempdir().unwrap(),
            profile: Profile {
                id: "sqlite-hardening2".into(),
                name: "SQLite 第二轮测试".into(),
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
            },
        }
    }

    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("占位 文件.db");
        Self {
            _dir: dir,
            profile: Profile {
                id: "sqlite-hardening2".into(),
                name: "SQLite 第二轮测试".into(),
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
            },
        }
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

    fn tables(&self) -> Vec<Table> {
        match self.run(Request::Tables).unwrap() {
            Response::Tables(tables) => tables,
            other => panic!("expected tables, got {other:?}"),
        }
    }

    fn describe(&self, table: &Table) -> Structure {
        match self
            .run(Request::Describe {
                table: table.clone(),
            })
            .unwrap()
        {
            Response::Structure(structure) => structure,
            other => panic!("expected structure, got {other:?}"),
        }
    }
}

#[test]
fn spaces_and_unicode_in_file_paths_create_and_reopen_an_empty_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("目录 with spaces 🧪").join("空 库.sqlite");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let db = Db::at(&path);

    assert!(matches!(
        db.run(Request::Databases).unwrap(),
        Response::Databases(names) if names == ["main"]
    ));
    assert!(db.tables().is_empty());
    assert!(path.is_file());

    db.query("CREATE TABLE sample(id INTEGER PRIMARY KEY, note TEXT)")
        .unwrap();
    let reopened = Profile {
        host: "new-session-key".into(),
        ..db.profile.clone()
    };
    let tables = match db_drivers::run(&reopened, None, "main", Request::Tables).unwrap() {
        Response::Tables(tables) => tables,
        other => panic!("expected tables, got {other:?}"),
    };
    assert_eq!(tables.iter().map(|table| table.name.as_str()).collect::<Vec<_>>(), ["sample"]);
}

#[test]
fn zero_byte_file_is_a_valid_empty_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("precreated-empty.sqlite");
    fs::File::create(&path).unwrap();
    assert_eq!(fs::metadata(&path).unwrap().len(), 0);
    let db = Db::at(&path);

    assert!(matches!(
        db.run(Request::Databases).unwrap(),
        Response::Databases(names) if names == ["main"]
    ));
    assert!(db.tables().is_empty());
    assert_eq!(fs::metadata(&path).unwrap().len(), 0);
}

#[test]
fn memory_identifiers_are_rejected_without_creating_files() {
    let dir = tempfile::tempdir().unwrap();
    let aliases = [
        ":memory:",
        " :memory: ",
        "file::memory:?cache=shared",
        "file:memdb?mode=memory&cache=shared",
        "FILE:memdb?CACHE=shared&MODE=MEMORY",
    ];
    for (index, alias) in aliases.iter().enumerate() {
        let profile = Profile {
            id: format!("memory-{index}"),
            name: "内存库假数据".into(),
            driver: Driver::Sqlite,
            host: String::new(),
            port: 0,
            user: String::new(),
            database: (*alias).into(),
            tls: false,
            auth_source: String::new(),
            db_index: 0,
            redis: Default::default(),
            timeout_ms: 0,
        };
        let error = db_drivers::run(&profile, None, "main", Request::Databases).unwrap_err();
        if *alias == ":memory:" {
            assert_eq!(error, "请提供 SQLite 文件路径");
        } else {
            assert_eq!(error, "SQLite 不支持内存库，请提供文件路径");
        }
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn sqlite_affinity_preserves_dynamic_storage_boundaries() {
    let db = Db::new();
    db.query(
        "CREATE TABLE affinity(
            integer_value INTEGER,
            numeric_value NUMERIC,
            real_value REAL,
            text_value TEXT,
            blob_value BLOB,
            raw_value
        )",
    )
    .unwrap();
    db.query(
        "INSERT INTO affinity VALUES ('0007', '3.1400', '2', '0007', x'0080', x'00ff')",
    )
    .unwrap();

    let grid = db
        .query(
            "SELECT typeof(integer_value), integer_value,
                    typeof(numeric_value), numeric_value,
                    typeof(real_value), real_value,
                    typeof(text_value), text_value,
                    typeof(blob_value), blob_value,
                    typeof(raw_value), raw_value
             FROM affinity",
        )
        .unwrap();
    assert_eq!(
        grid.rows[0],
        [
            Some("integer".into()),
            Some("7".into()),
            Some("real".into()),
            Some("3.14".into()),
            Some("real".into()),
            Some("2".into()),
            Some("text".into()),
            Some("0007".into()),
            Some("blob".into()),
            Some("[二进制 · 2 字节]".into()),
            Some("blob".into()),
            Some("[二进制 · 2 字节]".into()),
        ]
    );
}

#[test]
fn blob_affinity_variants_are_read_only_at_the_boundary() {
    let db = Db::new();
    db.query(
        "CREATE TABLE affinity_types(
            exact_blob BLOB,
            sized_blob BLOB(4),
            variable_blob VARBLOB,
            no_declared_type,
            integer_precedence BLOBINT,
            text_precedence TEXTBLOB,
            numeric_type NUMERIC
        )",
    )
    .unwrap();
    let table = db.tables().pop().unwrap();
    let structure = db.describe(&table);
    assert_eq!(
        structure
            .columns
            .iter()
            .map(|column| column.read_only)
            .collect::<Vec<_>>(),
        [true, true, true, true, false, false, false]
    );
}

#[test]
fn sqlite_errors_do_not_echo_paths_sql_or_values() {
    let db = Db::new();
    let marker = concat!("fake", "-secret", "-value");
    let malformed_sql = format!("SELECT * FROM missing_{marker}");
    let sql_error = db.query(&malformed_sql).unwrap_err();
    assert_eq!(sql_error, "SQLite 操作失败");
    assert!(!sql_error.contains(marker));
    assert!(!sql_error.contains(&malformed_sql));

    let missing_parent = db
        ._dir
        .path()
        .join(format!("missing-{marker}"))
        .join("database.sqlite");
    let mut invalid_profile = db.profile.clone();
    invalid_profile.database = missing_parent.to_str().unwrap().into();
    let open_error = db_drivers::run(&invalid_profile, None, "main", Request::Databases)
        .unwrap_err();
    assert_eq!(open_error, "无法打开 SQLite 文件");
    assert!(!open_error.contains(marker));

    db.query("CREATE TABLE constrained(id INTEGER PRIMARY KEY)")
        .unwrap();
    db.query("INSERT INTO constrained VALUES (1)").unwrap();
    let constraint_error = db
        .query("INSERT INTO constrained VALUES (1)")
        .unwrap_err();
    assert_eq!(constraint_error, "SQLite 约束冲突，操作未完成");
    assert!(!constraint_error.contains("constrained"));
}

#[test]
fn invalid_utf8_text_is_rejected_without_lossy_replacement() {
    let db = Db::new();
    let error = db.query("SELECT CAST(x'80' AS TEXT)").unwrap_err();
    assert_eq!(error, "SQLite 文本包含无效 UTF-8");
    assert!(!error.contains("x'80'"));
}
