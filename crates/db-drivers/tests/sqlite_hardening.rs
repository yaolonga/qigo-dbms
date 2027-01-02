use db_core::*;
use std::fs;

struct Db {
    _dir: tempfile::TempDir,
    profile: Profile,
}

impl Db {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("临时库.db");
        Self {
            _dir: dir,
            profile: Profile {
                id: "local".into(),
                name: "本地测试".into(),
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

    fn sql(&self, sql: &str) -> Grid {
        grid(self.run(query(sql)).unwrap())
    }

    fn tables(&self) -> Vec<Table> {
        match self.run(Request::Tables).unwrap() {
            Response::Tables(tables) => tables,
            other => panic!("expected tables, got {other:?}"),
        }
    }

    fn only_table(&self) -> Table {
        let mut tables = self.tables();
        assert_eq!(tables.len(), 1);
        let table = tables.pop().unwrap();
        assert!(table.schema.is_empty());
        table
    }

    fn describe(&self, table: &Table) -> Structure {
        let request = Request::Describe {
            table: table.clone(),
        };
        match self.run(request).unwrap() {
            Response::Structure(s) => s,
            other => panic!("expected structure, got {other:?}"),
        }
    }

    fn page(&self, table: &Table, page: u32, size: u32) -> Grid {
        let request = Request::Browse {
            table: table.clone(),
            page,
            size,
        };
        grid(self.run(request).unwrap())
    }

    fn update(
        &self,
        table: &Table,
        column: &str,
        value: Option<&str>,
        keys: &[(&str, &str)],
    ) -> Result<()> {
        let edit = Edit {
            column: column.into(),
            value: value.map(String::from),
            keys: keys.iter().map(|&(k, v)| (k.into(), v.into())).collect(),
        };
        let response = self.run(Request::Update {
            table: table.clone(),
            edit,
        })?;
        assert!(matches!(response, Response::Updated));
        Ok(())
    }
}

fn query(sql: &str) -> Request {
    Request::Query { sql: sql.into() }
}

fn grid(response: Response) -> Grid {
    match response {
        Response::Grid(g) => g,
        other => panic!("expected grid, got {other:?}"),
    }
}

#[test]
fn new_file_and_empty_table_have_distinct_catalogs() {
    let db = Db::new();
    let databases = db.run(Request::Databases).unwrap();
    assert!(matches!(databases, Response::Databases(names) if names == ["main"]));
    assert!(db.tables().is_empty());

    db.sql("CREATE TABLE empty(id INTEGER PRIMARY KEY AUTOINCREMENT, note TEXT)");
    let table = db.only_table(); // sqlite_sequence stays hidden.
    assert_eq!(table.name, "empty");
    assert!(!table.view);
    let page = db.page(&table, 1, 10);
    assert_eq!(page.total, Some(0));
    assert!(page.rows.is_empty() && !page.truncated);
    assert_eq!(page.columns, ["id", "note"]);
    assert_eq!(page.structure.unwrap().keys()[0].name, "id");
    assert!(db.update(&table, "note", None, &[("id", "1")]).is_err());
    assert_eq!(db.page(&table, 1, 10).total, Some(0));
}

#[test]
fn failed_open_does_not_prevent_creating_a_file_at_the_same_path() {
    let db = Db::new();
    let path = &db.profile.database;
    fs::create_dir(path).unwrap();
    assert!(db.run(Request::Databases).is_err());
    fs::remove_dir(path).unwrap();
    assert!(db.tables().is_empty());
}

#[test]
fn quotes_and_unicode_survive_catalog_metadata_paging_and_editing() {
    let db = Db::new();
    db.sql(r#"CREATE TABLE "订单 '北' ""🚆"""("键""值" TEXT PRIMARY KEY, "备注'列" TEXT)"#);
    db.sql(r#"CREATE UNIQUE INDEX "索引""🚆" ON "订单 '北' ""🚆"""("备注'列")"#);
    db.sql(r#"INSERT INTO "订单 '北' ""🚆""" VALUES ('甲''乙', '原值')"#);
    let table = db.only_table();
    assert_eq!(table.name, r#"订单 '北' "🚆""#);
    let s = db.describe(&table);
    assert_eq!(s.keys()[0].name, "键\"值");
    assert!(s.indexes.iter().any(|i| i.unique && i.name == "索引\"🚆"));
    let value = "O'Brien \"📝\"";
    db.update(&table, "备注'列", Some(value), &[("键\"值", "甲'乙")])
        .unwrap();
    let page = db.page(&table, 1, 1);
    assert_eq!(page.total, Some(1));
    assert_eq!(page.columns, ["键\"值", "备注'列"]);
    assert_eq!(page.rows[0], [Some("甲'乙".into()), Some(value.into())]);
}

#[test]
fn replacement_view_is_read_only_even_with_a_stale_descriptor_and_temp_table() {
    let db = Db::new();
    db.sql("CREATE TABLE demo(id INTEGER PRIMARY KEY, note TEXT)");
    let stale = db.only_table();
    let create_view = "CREATE VIEW main.Demo AS SELECT 1 AS id, 'view' AS note";
    assert!(db.run(query(create_view)).is_err());
    db.sql("CREATE TEMP TABLE demo(id INTEGER PRIMARY KEY, note TEXT UNIQUE)");
    db.sql("INSERT INTO temp.demo VALUES (1, 'temp')");
    db.sql("DROP TABLE main.demo");
    db.sql(create_view);
    let view = db.only_table();
    assert!(view.view);
    assert_eq!(view.name, "Demo");
    for descriptor in [&view, &stale] {
        let page = db.page(descriptor, 1, 10);
        assert_eq!(page.total, Some(1));
        assert_eq!(page.rows[0][1].as_deref(), Some("view"));
        let s = page.structure.unwrap();
        assert_eq!(s.columns.len(), 2);
        assert!(s.keys().is_empty() && s.indexes.is_empty());
        assert!(s.columns.iter().all(|c| c.read_only));
        assert!(db.update(descriptor, "note", None, &[("id", "1")]).is_err());
    }
    let temp = db.sql("SELECT note FROM temp.demo");
    assert_eq!(temp.rows[0][0].as_deref(), Some("temp"));
}

fn composite_db() -> (Db, Table) {
    let db = Db::new();
    // Declared column order and Edit's map order both differ from the key order.
    db.sql(
        "CREATE TABLE items(id INTEGER, zone TEXT, note TEXT UNIQUE,
                            PRIMARY KEY(zone, id)) WITHOUT ROWID",
    );
    db.sql("INSERT INTO items VALUES (1, 'b', 'b1'), (2, 'a', 'a2'), (1, 'a', 'a1')");
    db.sql("CREATE TEMP VIEW items AS SELECT 2 AS id, 'a' AS zone, 'temp' AS note");
    let table = db.only_table();
    assert!(!table.view);
    (db, table)
}

#[test]
fn composite_key_orders_pages_and_updates_only_the_main_row_under_a_temp_view() {
    let (db, table) = composite_db();
    let s = db.describe(&table);
    let keys: Vec<_> = s.keys().into_iter().map(|k| k.name.as_str()).collect();
    assert_eq!(keys, ["zone", "id"]);
    assert!(!s.columns[2].read_only);
    for (page, note) in [(1, "a1"), (2, "a2"), (3, "b1")] {
        let grid = db.page(&table, page, 1);
        assert_eq!(grid.total, Some(3));
        assert_eq!(grid.rows.len(), 1);
        assert_eq!(grid.rows[0][2].as_deref(), Some(note));
    }
    assert!(db.page(&table, 4, 1).rows.is_empty());
    db.update(&table, "note", None, &[("id", "2"), ("zone", "a")])
        .unwrap();
    let page = db.page(&table, 1, 3);
    let notes: Vec<_> = page.rows.iter().map(|r| r[2].as_deref()).collect();
    assert_eq!(notes, [Some("a1"), None, Some("b1")]);
    let raw = db.sql("SELECT note FROM items");
    assert_eq!(raw.rows[0][0].as_deref(), Some("temp"));
}

#[test]
fn invalid_composite_keys_and_constraint_errors_leave_the_session_usable() {
    let (db, table) = composite_db();
    let before = db.page(&table, 1, 3).rows;
    let keys = [("zone", "a"), ("id", "1")];
    for wrong in [
        &keys[..1],
        &[("zone", "a"), ("other", "1")],
        &[("zone", "a"), ("id", "1"), ("extra", "x")],
        &[("zone", "b"), ("id", "2")], // Each part exists, the pair does not.
    ] {
        assert!(db.update(&table, "note", None, wrong).is_err());
    }
    assert!(db.update(&table, "zone", Some("c"), &keys).is_err());
    assert!(db.update(&table, "note", Some("b1"), &keys).is_err());
    assert_eq!(db.page(&table, 1, 3).rows, before);
    db.update(&table, "note", Some("ok"), &keys).unwrap();
    assert_eq!(db.page(&table, 1, 1).rows[0][2].as_deref(), Some("ok"));
}

#[test]
fn null_empty_and_literal_null_round_trip_without_coercion() {
    let db = Db::new();
    db.sql("CREATE TABLE data(id INTEGER PRIMARY KEY, note TEXT, required TEXT NOT NULL)");
    db.sql("INSERT INTO data VALUES (1, NULL, 'value')");
    let table = db.only_table();
    let keys = [("id", "1")];
    let s = db.describe(&table);
    assert!(s.columns[1].nullable);
    assert!(!s.columns[2].nullable);
    assert_eq!(db.page(&table, 1, 1).rows[0][1], None);
    for value in [Some(""), None, Some("NULL"), Some(""), None] {
        db.update(&table, "note", value, &keys).unwrap();
        assert_eq!(db.page(&table, 1, 1).rows[0][1].as_deref(), value);
        let raw = db.sql("SELECT note, typeof(note) FROM data");
        let kind = if value.is_some() { "text" } else { "null" };
        assert_eq!(raw.rows[0][0].as_deref(), value);
        assert_eq!(raw.rows[0][1].as_deref(), Some(kind));
    }
    assert!(db.update(&table, "required", None, &keys).is_err());
    db.update(&table, "required", Some(""), &keys).unwrap();
    assert_eq!(db.page(&table, 1, 1).rows[0][2].as_deref(), Some(""));
}

#[test]
fn empty_text_key_does_not_match_a_null_key_in_a_rowid_table() {
    let db = Db::new();
    db.sql("CREATE TABLE data(zone TEXT, id INTEGER, note TEXT, PRIMARY KEY(zone, id))");
    db.sql("INSERT INTO data VALUES (NULL, 1, 'keep'), ('', 1, 'old')");
    let keys = [("zone", ""), ("id", "1")];
    db.update(&db.only_table(), "note", Some("new"), &keys)
        .unwrap();
    let rows = db.sql("SELECT zone, note FROM data ORDER BY rowid").rows;
    assert_eq!(rows[0], [None, Some("keep".into())]);
    assert_eq!(rows[1], [Some("".into()), Some("new".into())]);
}

fn seeded_file() -> Db {
    let db = Db::new();
    // Close the fixture writer before the first pool checkout.
    rusqlite::Connection::open(&db.profile.database)
        .unwrap()
        .execute_batch(
            "CREATE TABLE data(id INTEGER PRIMARY KEY, note TEXT);
             INSERT INTO data VALUES (1, 'original');",
        )
        .unwrap();
    db
}

fn with_read_only_file(db: &Db, check: impl FnOnce()) {
    let path = &db.profile.database;
    let original = fs::metadata(path).unwrap().permissions();
    let mut permissions = original.clone();
    permissions.set_readonly(true);
    fs::set_permissions(path, permissions).unwrap();
    check();
    fs::set_permissions(path, original).unwrap();
}

fn assert_read_only(db: &Db) {
    let table = db.only_table();
    assert_eq!(db.describe(&table).keys()[0].name, "id");
    for error in [
        db.update(&table, "note", Some("edit"), &[("id", "1")])
            .unwrap_err(),
        db.run(query("UPDATE main.data SET note='sql' WHERE id=1"))
            .unwrap_err(),
        db.run(query("DELETE FROM main.data WHERE id=1 RETURNING id"))
            .unwrap_err(),
    ] {
        assert!(
            error.contains("只读") || error.contains("readonly"),
            "{error}"
        );
    }
    let page = db.page(&table, 1, 10);
    assert_eq!(page.total, Some(1));
    assert_eq!(page.rows[0][1].as_deref(), Some("original"));
}

#[test]
fn read_only_main_rejects_writes_but_allows_browsing_and_temp_objects() {
    let db = seeded_file();
    with_read_only_file(&db, || {
        assert_read_only(&db);
        // SQLite still permits session-local objects on a read-only main connection.
        db.sql("CREATE TEMP TABLE data(other TEXT)");
        assert_read_only(&db);
    });
}

#[test]
fn removing_write_permissions_after_checkout_protects_a_pooled_file() {
    let db = seeded_file();
    let table = db.only_table();
    with_read_only_file(&db, || assert_read_only(&db));
    db.update(&table, "note", Some("restored"), &[("id", "1")])
        .unwrap();
    let page = db.page(&table, 1, 1);
    assert_eq!(page.rows[0][1].as_deref(), Some("restored"));
}

#[test]
fn sqlite_query_only_errors_roll_back_and_leave_the_session_usable() {
    let db = seeded_file();
    db.sql("PRAGMA query_only = ON");
    assert_read_only(&db);
    db.sql("PRAGMA query_only = OFF");
    db.update(&db.only_table(), "note", None, &[("id", "1")])
        .unwrap();
    assert_eq!(db.sql("SELECT note FROM data").rows[0][0], None);
}
