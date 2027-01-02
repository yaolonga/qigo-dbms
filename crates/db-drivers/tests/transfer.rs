use db_core::{Driver, Profile, Table};
use db_drivers::transfer::{export, import, sample};
use db_transfer::{preview, ExportPlan, Format, ImportPlan, Report};
use rusqlite::Connection;

fn database() -> (tempfile::TempDir, Profile, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("transfer.db");
    let db = Connection::open(&path).unwrap();
    let p = Profile {
        id: "local".into(),
        name: "test".into(),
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
    (dir, p, db)
}
fn table(name: &str) -> Table {
    Table {
        schema: String::new(),
        name: name.into(),
        view: false,
    }
}
fn plan(format: Format) -> ExportPlan {
    ExportPlan {
        format,
        tables: vec![table("sample")],
        limit: 10000,
        batch: 2,
        ddl: format == Format::Sql,
        data: true,
    }
}
fn load(
    p: &Profile,
    f: Format,
    input: &[u8],
    skip: bool,
    targets: &[&str],
) -> Result<Report, String> {
    let options = ImportPlan {
        format: f,
        table: Some(table("sample")),
        skip,
        confirmed: skip,
        mapping: targets
            .iter()
            .map(|s| (!s.is_empty()).then(|| s.to_string()))
            .collect(),
    };
    import(p, None, "main", &options, &mut &input[..], |_| {})
}
fn count(db: &Connection) -> i64 {
    db.query_row("SELECT count(*) FROM sample", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn multi_table_dump_restores_escaped_literals_generated_columns_and_indexes() {
    let (_dir, p, db) = database();
    db.execute_batch(r#"CREATE TABLE sample(id INTEGER PRIMARY KEY, note TEXT, size INT GENERATED ALWAYS AS (length(note)));
        CREATE UNIQUE INDEX ix ON sample(note);
        INSERT INTO sample(id,note) VALUES(1,'O''Brien;\
杭州'),(2,NULL),(3,'');
        CREATE TABLE "t""2"("a""b" INT REFERENCES sample(id));
        INSERT INTO "t""2" VALUES (1);"#).unwrap();
    let mut options = plan(Format::Sql);
    options.tables.insert(0, table("t\"2"));
    let mut output = Vec::new();
    let report = export(&p, None, "main", &options, &mut output, |_| {}).unwrap();
    assert_eq!((report.rows, report.tables), (4, 2));
    let text = std::str::from_utf8(&output).unwrap();
    assert!(text.contains("O''Brien;") && text.contains(r#""t""2" ("a""b")"#));
    assert_eq!(text.matches("INSERT INTO").count(), 3);
    let (_dir2, p2, db2) = database();
    assert!(load(&p2, Format::Sql, &output, false, &[])
        .unwrap_err()
        .contains("拦截"));
    load(&p2, Format::Sql, &output, true, &[]).unwrap();
    assert_eq!(count(&db2), 3);
    assert_eq!(
        db2.query_row("SELECT note FROM sample WHERE id=1", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "O'Brien;\\\n杭州"
    );
    assert_eq!(
        db2.query_row("SELECT size FROM sample WHERE id=3", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert!(db2
        .execute("INSERT INTO sample(note) VALUES ('')", [])
        .is_err());
}

#[test]
fn csv_maps_by_position_skips_bad_rows_and_reports_source_numbers() {
    let (_dir, p, db) = database();
    db.execute_batch("CREATE TABLE sample(id INTEGER PRIMARY KEY,note TEXT NOT NULL,flag BOOLEAN)")
        .unwrap();
    let input = b"x,id,x,b\nfirst,1,ignore,true\nbad,z,ignore,true\nduplicate,1,x,0\nshort,3\n,4,x,0\nlast,5,x,false\n";
    let report = load(&p, Format::Csv, input, true, &["note", "id", "", "flag"]).unwrap();
    assert_eq!(
        (report.rows, report.skipped, report.errors.len()),
        (2, 4, 4)
    );
    for n in 2..=5 {
        assert!(report
            .errors
            .iter()
            .any(|e| e.contains(&format!("第 {n} 行"))));
    }
    let grid = sample(&p, None, "main", &table("sample")).unwrap();
    assert_eq!(
        grid.rows[1],
        [Some("5".into()), Some("last".into()), Some("0".into())]
    );
}

#[test]
fn invalid_mapping_is_rejected_before_writes() {
    let (_dir, p, db) = database();
    db.execute_batch(
        "CREATE TABLE sample(id INTEGER PRIMARY KEY,note TEXT, doubled TEXT AS (note||note))",
    )
    .unwrap();
    for names in [
        ["note", "note"],
        ["doubled", ""],
        ["", ""],
        ["bad) VALUES (0)", "id"],
    ] {
        assert!(load(&p, Format::Csv, b"a,b\n1,2", true, &names).is_err());
    }
    assert_eq!(count(&db), 0);
}

#[test]
fn abort_and_late_syntax_error_roll_back_prior_batches() {
    let (_dir, p, db) = database();
    db.execute_batch("CREATE TABLE sample(id INTEGER PRIMARY KEY)")
        .unwrap();
    let prefix = format!(
        "id\n{}",
        (0..220).map(|v| format!("{v}\n")).collect::<String>()
    );
    for (tail, skip) in [("3", false), ("invalid", false), ("\"unterminated", true)] {
        let err = load(
            &p,
            Format::Csv,
            format!("{prefix}{tail}").as_bytes(),
            skip,
            &["id"],
        )
        .unwrap_err();
        assert!(err.contains("回滚"), "{err}");
        assert_eq!(count(&db), 0);
    }
}

#[test]
fn xlsx_json_csv_round_trip_uses_registry_and_preserves_nulls() {
    let (_dir, p, db) = database();
    db.execute_batch(
        "CREATE TABLE sample(id INTEGER PRIMARY KEY,note TEXT);
        INSERT INTO sample VALUES(1,'001'),(2,NULL),(3,''),(4,'测,试');",
    )
    .unwrap();
    let expected = sample(&p, None, "main", &table("sample")).unwrap().rows;
    for f in [Format::Xlsx, Format::Json, Format::Csv] {
        let mut bytes = vec![];
        export(&p, None, "main", &plan(f), &mut bytes, |_| {}).unwrap();
        let view = preview(&mut bytes.as_slice(), f, Driver::Sqlite).unwrap();
        assert_eq!(view.rows, expected);
        assert_eq!(view.types, ["整数", "文本"]);
        db.execute("DELETE FROM sample", []).unwrap();
        assert_eq!(load(&p, f, &bytes, false, &["id", "note"]).unwrap().rows, 4);
        assert_eq!(
            sample(&p, None, "main", &table("sample")).unwrap().rows,
            expected
        );
    }
}

#[test]
fn export_passes_grid_limit_and_reports_actual_truncation() {
    let (_dir, p, db) = database();
    db.execute_batch(
        "CREATE TABLE sample(id INT); WITH RECURSIVE n(i) AS
        (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<3001) INSERT INTO sample SELECT i FROM n",
    )
    .unwrap();
    let mut options = plan(Format::Json);
    for limit in [2200, 3001] {
        options.limit = limit;
        let mut bytes = vec![];
        let mut events = vec![];
        let report = export(&p, None, "main", &options, &mut bytes, |p| {
            events.push(p.rows)
        })
        .unwrap();
        assert_eq!(report.rows, limit);
        assert_eq!(report.truncated.is_empty(), limit == 3001);
        assert!(events.contains(&1500));
        assert_eq!(
            db_transfer::records(&mut bytes.as_slice(), Format::Json, None, |_, _| Ok(()))
                .unwrap()
                .rows,
            limit
        );
    }
}

#[test]
fn script_preflight_checks_after_preview_before_any_write() {
    let (_dir, p, db) = database();
    db.execute_batch("CREATE TABLE sample(id INT)").unwrap();
    for hazard in [
        "/* comment */ DROP TABLE sample",
        "DELETE FROM sample",
        "UPDATE sample SET id=1",
        "TRUNCATE sample",
    ] {
        let sql = format!(
            "INSERT INTO sample VALUES(1);{} {hazard}",
            "SELECT ';';".repeat(6)
        );
        let view = preview(&mut sql.as_bytes(), Format::Sql, Driver::Sqlite).unwrap();
        assert_eq!((view.rows.len(), view.statements, view.risks), (5, 8, 1));
        assert!(load(&p, Format::Sql, sql.as_bytes(), false, &[]).is_err());
        assert_eq!(count(&db), 0);
    }
    load(
        &p,
        Format::Sql,
        b"INSERT INTO sample VALUES(1); DELETE FROM sample WHERE id=1;",
        false,
        &[],
    )
    .unwrap();
    assert_eq!(count(&db), 0);
}

#[test]
fn failed_export_does_not_serialize_binary_placeholders_or_views() {
    let (_dir, p, db) = database();
    db.execute_batch(
        "CREATE TABLE sample(b TEXT);INSERT INTO sample VALUES(x'FF');CREATE VIEW v AS SELECT 1;",
    )
    .unwrap();
    for name in ["sample", "v", "unknown"] {
        let mut options = plan(Format::Json);
        options.tables = vec![table(name)];
        let mut out = vec![];
        assert!(export(&p, None, "main", &options, &mut out, |_| {}).is_err());
        assert!(!String::from_utf8(out).unwrap().contains("二进制"));
    }
}

#[test]
fn sqlite_dump_preserves_dynamic_storage_classes_and_blob_bytes() {
    let (_dir, p, db) = database();
    db.execute_batch("CREATE TABLE sample(v); INSERT INTO sample VALUES (42),('42'),(42.0),(X'0001FF27'),(NULL);").unwrap();
    let mut out = vec![];
    export(&p, None, "main", &plan(Format::Sql), &mut out, |_| {}).unwrap();
    let (_dest, p2, db2) = database();
    load(&p2, Format::Sql, &out, true, &[]).unwrap();
    let types: String = db2
        .query_row("SELECT group_concat(typeof(v)) FROM sample", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(types, "integer,text,real,blob,null");
    assert_eq!(
        db2.query_row(
            "SELECT hex(v) FROM sample WHERE typeof(v)='blob'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "0001FF27"
    );
}
