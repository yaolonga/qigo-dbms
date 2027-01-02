use db_core::{Driver, Profile, Table};
use db_drivers::transfer::sync::{self, Endpoint, Selection};
use rusqlite::Connection;

struct Db {
    _dir: tempfile::TempDir,
    p: Profile,
    c: Connection,
    t: Table,
}
impl Db {
    fn new(id: &str, ddl: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sync.db");
        let c = Connection::open(&path).unwrap();
        c.execute_batch(ddl).unwrap();
        let p = Profile {
            id: id.into(),
            name: id.into(),
            driver: Driver::Sqlite,
            database: path.to_str().unwrap().into(),
            host: String::new(),
            user: String::new(),
            port: 0,
            tls: false,
            db_index: 0,
            redis: Default::default(),
            timeout_ms: 0,
            auth_source: String::new(),
        };
        Self {
            _dir: dir,
            p,
            c,
            t: Table {
                schema: String::new(),
                name: "sample".into(),
                view: false,
            },
        }
    }
    fn endpoint(&self) -> Endpoint<'_> {
        Endpoint {
            profile: &self.p,
            password: None,
            database: "main",
        }
    }
    fn select(&self) -> Selection<'_> {
        Selection {
            endpoint: self.endpoint(),
            table: &self.t,
        }
    }
    fn count(&self) -> i64 {
        self.c
            .query_row("SELECT COUNT(*) FROM sample", [], |row| row.get(0))
            .unwrap()
    }
}
const TABLE: &str =
    "CREATE TABLE sample(id INTEGER PRIMARY KEY,v TEXT, n INT GENERATED ALWAYS AS (length(v)));";
fn pair() -> (Db, Db) {
    let a = Db::new("a", TABLE);
    let b = Db::new("b", TABLE);
    a.c.execute_batch(
        "WITH RECURSIVE nums(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM nums WHERE i<1201)
        INSERT INTO sample(id,v) SELECT i,'O''Brien; '||i FROM nums",
    )
    .unwrap();
    b.c.execute_batch("INSERT INTO sample(id,v) VALUES(1,NULL),(5000,'keep')")
        .unwrap();
    (a, b)
}
#[test]
fn data_sync_binds_batches_skips_deletes_and_rechecks_preview() {
    let (a, b) = pair();
    let preview = || sync::rows(a.select(), b.select(), 1500).unwrap();
    let plan = preview();
    assert_eq!((plan.inserts, plan.updates, plan.deletes), (1200, 1, 1));
    assert_eq!(plan.samples.len(), 7);
    assert_eq!(plan.columns, ["id", "v"]);
    assert!(sync::apply(
        a.select(),
        b.select(),
        1500,
        &plan.version,
        true,
        false,
        |_| {}
    )
    .is_err());
    assert_eq!(b.count(), 2);
    let mut progress = vec![];
    sync::apply(
        a.select(),
        b.select(),
        1500,
        &plan.version,
        false,
        true,
        |p| progress.push(p.rows),
    )
    .unwrap();
    assert_eq!(progress.last(), Some(&1201));
    assert!(progress.len() >= 13);
    let next = preview();
    assert_eq!((next.inserts, next.updates, next.deletes), (0, 0, 1));
    assert_eq!(b.count(), 1202);
    assert!(sync::apply(
        a.select(),
        b.select(),
        1500,
        &plan.version,
        true,
        true,
        |_| {}
    )
    .unwrap_err()
    .contains("已变化"));
    sync::apply(
        a.select(),
        b.select(),
        1500,
        &next.version,
        true,
        true,
        |_| {},
    )
    .unwrap();
    assert_eq!(b.count(), 1201);
    assert!(preview().samples.is_empty());
}
#[test]
fn truncation_and_changed_source_cannot_delete_records() {
    let (a, b) = pair();
    assert!(sync::rows(a.select(), b.select(), 1000)
        .unwrap_err()
        .contains("上限"));
    assert!(sync::rows(b.select(), a.select(), 1000).is_err());
    assert!(sync::schema(a.endpoint(), a.endpoint()).is_err());
    let v = sync::rows(a.select(), b.select(), 1500).unwrap().version;
    a.c.execute_batch("DELETE FROM sample WHERE id=1").unwrap();
    assert!(
        sync::apply(a.select(), b.select(), 1500, &v, true, true, |_| {})
            .unwrap_err()
            .contains("重新比对")
    );
    assert_eq!(b.count(), 2);
}
#[test]
fn batch_constraint_failure_rolls_everything_back() {
    let (a, b) = pair();
    b.c.execute_batch("CREATE TRIGGER stop BEFORE INSERT ON sample WHEN (SELECT COUNT(*) FROM sample)>105 BEGIN SELECT RAISE(ABORT,'stop');END").unwrap();
    let v = sync::rows(a.select(), b.select(), 1500).unwrap().version;
    let mut last = 0;
    assert!(
        sync::apply(a.select(), b.select(), 1500, &v, true, true, |p| last =
            p.rows)
        .unwrap_err()
        .contains("回滚")
    );
    assert_eq!(last, 100);
    assert_eq!(b.count(), 2);
}
#[test]
fn script_checks_all_statements_and_reports_first_error() {
    let b = Db::new("b", TABLE);
    let sql="INSERT INTO sample VALUES(1,'x;y'); DROP TABLE sample;DROP TABLE missing;CREATE TABLE test(id);";
    assert!(sync::script(b.endpoint(), sql, false, |_| {})
        .unwrap_err()
        .contains("拦截"));
    assert_eq!(b.count(), 0);
    let report = sync::script(b.endpoint(), sql, true, |_| {}).unwrap();
    assert_eq!(
        report.statements.iter().map(|s| s.ok).collect::<Vec<_>>(),
        [true, true, false]
    );
    assert!(report.message.contains("余下 1 条"));
}
#[test]
fn sqlite_catalog_and_transactional_rebuild_converge() {
    let a = Db::new(
        "a",
        "CREATE TABLE parent(a INTEGER,b INTEGER,PRIMARY KEY(a,b));
        CREATE TABLE sample(id INTEGER PRIMARY KEY,v TEXT NOT NULL DEFAULT 'a;b',p INT,q INT,
        FOREIGN KEY (p,q) REFERENCES parent(a,b) ON DELETE CASCADE);
        CREATE UNIQUE INDEX idx_sample ON sample(v DESC);",
    );
    let b=Db::new("b","CREATE TABLE sample(id INTEGER PRIMARY KEY,v TEXT DEFAULT 'b'); INSERT INTO sample VALUES(9,'hello');CREATE INDEX idx_sample ON sample(id);");
    let diff = sync::schema(a.endpoint(), b.endpoint()).unwrap();
    let changes = &diff.differences;
    let fk = changes.iter().find(|d| d.object == "外键").unwrap();
    assert!(fk.after.contains("CASCADE") && fk.after.contains("\"p\", \"q\""));
    assert!(changes.iter().any(|d| d.object == "列"
        && d.before.contains("'b'")
        && d.after.contains("NOT NULL DEFAULT 'a;b'")));
    assert!(changes
        .iter()
        .any(|d| d.object == "索引" && d.kind == "变更"));
    assert!(changes
        .iter()
        .filter(|d| d.table.contains("sample"))
        .all(|d| d.risky && d.group == fk.group));
    let mut steps = changes.iter().flat_map(|d| &d.steps).collect::<Vec<_>>();
    steps.sort_by_key(|s| s.0);
    let sql = steps
        .iter()
        .map(|s| s.1.as_str())
        .collect::<Vec<_>>()
        .join(";\n");
    let report = sync::script(b.endpoint(), &sql, true, |_| {}).unwrap();
    assert!(report.statements.iter().all(|s| s.ok), "{report:?}");
    assert_eq!(b.count(), 1);
    assert!(sync::schema(a.endpoint(), b.endpoint())
        .unwrap()
        .differences
        .is_empty());
}
#[test]
fn sqlite_rebuild_cannot_drop_parent_or_trigger() {
    let a = Db::new("a", TABLE);
    for extra in [
        "CREATE TABLE child(id INT REFERENCES sample(id) ON DELETE CASCADE)",
        "CREATE TRIGGER tr AFTER INSERT ON sample BEGIN SELECT 1; END",
    ] {
        let b = Db::new(
            "b",
            &format!("CREATE TABLE sample(id INTEGER PRIMARY KEY,v INT); {extra}"),
        );
        let diff = sync::schema(a.endpoint(), b.endpoint()).unwrap();
        assert!(diff
            .differences
            .iter()
            .filter(|d| d.table.contains("sample"))
            .all(|d| d.steps.is_empty() && d.warning.contains("手工")));
    }
}
#[test]
fn no_key_is_preview_only_and_binary_is_not_display_text() {
    let a = Db::new(
        "a",
        "CREATE TABLE sample(v TEXT); INSERT INTO sample VALUES('x'),('x')",
    );
    let b = Db::new(
        "b",
        "CREATE TABLE sample(v TEXT); INSERT INTO sample VALUES('x')",
    );
    let plan = sync::rows(a.select(), b.select(), 10000).unwrap();
    assert_eq!(plan.inserts, 1);
    assert!(sync::apply(
        a.select(),
        b.select(),
        10000,
        &plan.version,
        true,
        true,
        |_| {}
    )
    .unwrap_err()
    .contains("无主键"));
    a.c.execute_batch("INSERT INTO sample VALUES(X'0102')")
        .unwrap();
    assert!(sync::rows(a.select(), b.select(), 10000)
        .unwrap_err()
        .contains("二进制"));
}

// Opt-in disposable servers only. Each test creates new databases. PostgreSQL
// accepts two ports so the same test also runs with independent PGlite servers.
#[test]
#[ignore = "requires an isolated MySQL test instance"]
fn mysql_cross_database() {
    server_sync(
        Driver::Mysql,
        "QIGO_TEST_MYSQL_PORT",
        "QIGO_TEST_MYSQL_PORT",
    )
}
#[test]
#[ignore = "requires two isolated PostgreSQL test instances"]
fn postgres_cross_connection() {
    server_sync(
        Driver::Postgres,
        "QIGO_SYNC_PG_SOURCE",
        "QIGO_SYNC_PG_TARGET",
    )
}

fn server_sync(driver: Driver, src: &str, dst: &str) {
    let pg = driver == Driver::Postgres;
    let profile = |key: &str| Profile {
        id: key.into(),
        name: "test".into(),
        host: "127.0.0.1".into(),
        port: std::env::var(key).unwrap().parse().unwrap(),
        user: if pg { "dbtest" } else { "root" }.into(),
        database: if pg { "postgres" } else { "mysql" }.into(),
        driver,
        tls: false,
        db_index: 0,
        redis: Default::default(),
        timeout_ms: 0,
        auth_source: String::new(),
    };
    let (a, b) = (profile(src), profile(dst));
    let id = std::process::id();
    let (left, right) = (format!("sync_src_{id}"), format!("sync_dst_{id}"));
    let run = |p: &Profile, db: &str, sql: &str| {
        db_drivers::run(p, None, db, db_core::Request::Query { sql: sql.into() }).unwrap()
    };
    for (p, db) in [(&a, &left), (&b, &right)] {
        run(p, &p.database, &format!("CREATE DATABASE {db}"));
        run(p, db, "CREATE TABLE parent (id INTEGER PRIMARY KEY)");
    }
    run(&a,&left,"CREATE TABLE sample (id INTEGER PRIMARY KEY,note VARCHAR(40) NOT NULL DEFAULT 'O''Brien',pid INTEGER,CONSTRAINT fk_pid FOREIGN KEY(pid) REFERENCES parent(id) ON DELETE CASCADE)");
    run(
        &b,
        &right,
        "CREATE TABLE sample (id INTEGER PRIMARY KEY,note VARCHAR(20),pid INTEGER)",
    );
    run(&a, &left, "CREATE UNIQUE INDEX unique_note ON sample(note)");
    run(&a, &left, "CREATE TABLE extra (id INTEGER PRIMARY KEY)");
    run(
        &a,
        &left,
        "INSERT INTO sample (id,note) VALUES (1,'张三'),(2,'O''Brien;')",
    );
    run(
        &b,
        &right,
        "INSERT INTO sample (id,note) VALUES (1,'old'),(3,'unused')",
    );
    let from = || Endpoint {
        profile: &a,
        password: None,
        database: &left,
    };
    let to = || Endpoint {
        profile: &b,
        password: None,
        database: &right,
    };
    let diff = sync::schema(from(), to()).unwrap();
    for kind in ["表", "列", "索引", "外键"] {
        assert!(
            diff.differences.iter().any(|d| d.object == kind),
            "{diff:?}"
        )
    }
    let mut steps = diff
        .differences
        .iter()
        .flat_map(|d| &d.steps)
        .collect::<Vec<_>>();
    steps.sort_by_key(|s| s.0);
    let sql = steps
        .iter()
        .map(|s| s.1.as_str())
        .collect::<Vec<_>>()
        .join(";\n");
    let report = sync::script(to(), &sql, true, |_| {}).unwrap();
    assert!(report.statements.iter().all(|s| s.ok), "{report:?}");
    let remaining = sync::schema(from(), to()).unwrap();
    assert!(remaining.differences.is_empty(), "{remaining:?}");
    let table = Table {
        schema: if pg { "public" } else { "" }.into(),
        name: "sample".into(),
        view: false,
    };
    let source = || Selection {
        endpoint: from(),
        table: &table,
    };
    let target = || Selection {
        endpoint: to(),
        table: &table,
    };
    let rows = sync::rows(source(), target(), 100).unwrap();
    assert_eq!((rows.inserts, rows.updates, rows.deletes), (1, 1, 1));
    sync::apply(source(), target(), 100, &rows.version, true, true, |_| {}).unwrap();
    assert!(sync::rows(source(), target(), 100)
        .unwrap()
        .samples
        .is_empty());
    for (p, db) in [(&a, &left), (&b, &right)] {
        let force = if pg { " WITH (FORCE)" } else { "" };
        run(p, &p.database, &format!("DROP DATABASE {db}{force}"));
    }
}

#[test]
fn trigger_cannot_change_retained_rows_or_exceed_result_limit() {
    let a = Db::new(
        "a",
        "CREATE TABLE sample(id INTEGER PRIMARY KEY,v TEXT);INSERT INTO sample VALUES(1,'new')",
    );
    let b=Db::new("b","CREATE TABLE sample(id INTEGER PRIMARY KEY,v TEXT);INSERT INTO sample VALUES(2,'keep');
        CREATE TRIGGER tr AFTER INSERT ON sample BEGIN UPDATE sample SET v='changed' WHERE id=2; END");
    for (limit, reason) in [(1, "上限"), (2, "不一致")] {
        let version = sync::rows(a.select(), b.select(), limit).unwrap().version;
        let error =
            sync::apply(a.select(), b.select(), limit, &version, false, true, |_| {}).unwrap_err();
        assert!(error.contains(reason) && error.contains("回滚"), "{error}");
        assert_eq!(b.count(), 1);
        assert_eq!(
            b.c.query_row("SELECT v FROM sample", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "keep"
        );
    }
}
