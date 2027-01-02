use db_core::*;

fn with_db() -> (tempfile::TempDir, Profile) {
    let dir = tempfile::tempdir().unwrap();
    let profile = Profile {
        id: "db".into(),
        name: "本地".into(),
        driver: Driver::Sqlite,
        host: "".into(),
        port: 0,
        user: "".into(),
        database: dir.path().join("test.db").to_str().unwrap().into(),
        tls: false,
            auth_source: String::new(),
            db_index: 0,
            redis: Default::default(),
            timeout_ms: 0,
    };
    (dir, profile)
}

fn grid(r: Response) -> Grid {
    match r {
        Response::Grid(g) => g,
        _ => panic!("expected grid"),
    }
}

fn query(sql: &str) -> Request {
    Request::Query { sql: sql.into() }
}

fn exec(p: &Profile, sql: &str) {
    db_drivers::run(p, None, "main", query(sql)).unwrap();
}

fn browse(table: &Table) -> Request {
    Request::Browse {
        table: table.clone(),
        page: 1,
        size: 10,
    }
}

fn update_name(table: &Table, id: &str, name: &str) -> Request {
    Request::Update {
        table: table.clone(),
        edit: Edit {
            column: "name".into(),
            value: Some(name.into()),
            keys: [("id".into(), id.into())].into(),
        },
    }
}

fn only_table(p: &Profile) -> Table {
    let Response::Tables(mut tables) = db_drivers::run(p, None, "main", Request::Tables).unwrap()
    else {
        panic!("expected tables")
    };
    assert_eq!(tables.len(), 1);
    let table = tables.pop().unwrap();
    assert!(table.schema.is_empty());
    table
}

fn describe(p: &Profile, table: &Table) -> Structure {
    let request = Request::Describe {
        table: table.clone(),
    };
    let Response::Structure(s) = db_drivers::run(p, None, "main", request).unwrap() else {
        panic!("expected structure")
    };
    s
}

fn with_demo() -> (tempfile::TempDir, Profile) {
    let (dir, p) = with_db();
    exec(&p, "CREATE TABLE main.demo(id INTEGER PRIMARY KEY, name TEXT)");
    exec(&p, "INSERT INTO main.demo VALUES (2, 'second'), (1, 'first')");
    exec(&p, "CREATE UNIQUE INDEX main.ix_name ON demo(name)");
    (dir, p)
}

fn shadowed_demo() -> (tempfile::TempDir, Profile, Table) {
    let (dir, p) = with_demo();
    exec(
        &p,
        "CREATE TEMP TABLE demo(id INTEGER PRIMARY KEY, name TEXT, extra TEXT)",
    );
    exec(&p, "INSERT INTO temp.demo VALUES (1, 'temporary', 'extra')");
    exec(&p, "CREATE INDEX temp.ix_extra ON demo(extra)");
    let table = only_table(&p);
    assert_eq!(table.name, "demo");
    assert!(!table.view);
    (dir, p, table)
}

#[test]
fn browse_counts_main_rows_despite_temp_table() {
    let (_dir, p, table) = shadowed_demo();
    let page = grid(db_drivers::run(&p, None, "main", browse(&table)).unwrap());
    assert_eq!(page.columns, ["id", "name"]);
    assert_eq!(page.rows.len(), 2);
    assert_eq!(page.rows[0][1].as_deref(), Some("first"));
    assert_eq!(page.rows[1][1].as_deref(), Some("second"));
    assert_eq!(page.total, Some(2));
    assert_eq!(page.structure.unwrap().columns.len(), 2);
}

#[test]
fn describe_reads_main_columns_and_indexes_despite_temp_table() {
    let (_dir, p, table) = shadowed_demo();
    let s = describe(&p, &table);
    let names: Vec<_> = s.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["id", "name"]);
    assert_eq!(s.keys()[0].name, "id");
    assert_eq!(s.indexes.len(), 1);
    assert_eq!(s.indexes[0].name, "ix_name");
    assert!(s.indexes[0].unique);
    assert!(s.indexes[0].definition.contains("demo(name)"));
}

#[test]
fn update_with_matching_temp_key_modifies_only_main() {
    let (_dir, p, table) = shadowed_demo();
    let run = |r| db_drivers::run(&p, None, "main", r).unwrap();
    assert!(matches!(
        run(update_name(&table, "1", "edited")),
        Response::Updated
    ));
    let actual = grid(run(query(
        "SELECT m.name, t.name FROM main.demo m JOIN temp.demo t USING(id)",
    )));
    assert_eq!(
        actual.rows[0],
        [Some("edited".into()), Some("temporary".into())]
    );
}

#[test]
fn update_requires_a_matching_main_key() {
    let (_dir, p, table) = shadowed_demo();
    let run = |r| db_drivers::run(&p, None, "main", r);
    run(query("DELETE FROM main.demo WHERE id=1")).unwrap();
    assert!(run(update_name(&table, "1", "wrong")).is_err());
    run(update_name(&table, "2", "changed")).unwrap();
    let names = grid(run(query("SELECT m.name, t.name FROM main.demo m, temp.demo t")).unwrap());
    assert_eq!(
        names.rows[0],
        [Some("changed".into()), Some("temporary".into())]
    );
}

#[test]
fn quoted_main_table_without_a_shadow() {
    let (_dir, p) = with_demo();
    exec(&p, r#"ALTER TABLE demo RENAME TO "订单 ""A"" 明细""#);
    let table = only_table(&p);
    assert_eq!(table.name, r#"订单 "A" 明细"#);
    assert_eq!(describe(&p, &table).indexes[0].name, "ix_name");
    let run = |r| db_drivers::run(&p, None, "main", r).unwrap();
    run(update_name(&table, "2", "changed"));
    let page = grid(run(browse(&table)));
    assert_eq!(page.total, Some(2));
    assert_eq!(page.rows[1][1].as_deref(), Some("changed"));
}

#[test]
fn explicit_schema_is_still_rejected() {
    let (_dir, p, mut table) = shadowed_demo();
    let run = |r| db_drivers::run(&p, None, "main", r);
    for schema in ["temp", "main", "aux"] {
        table.schema = schema.into();
        assert!(run(Request::Describe { table: table.clone() }).is_err());
        assert!(run(browse(&table)).is_err());
        assert!(run(update_name(&table, "1", "wrong")).is_err());
    }
}

#[test]
fn missing_main_table_does_not_fall_back_to_a_shadow() {
    let (_dir, p, table) = shadowed_demo();
    let run = |r| db_drivers::run(&p, None, "main", r);
    run(query("DROP TABLE main.demo")).unwrap();
    assert!(matches!(run(Request::Tables).unwrap(), Response::Tables(t) if t.is_empty()));
    let s = describe(&p, &table);
    assert!(s.columns.is_empty() && s.indexes.is_empty());
    assert!(run(browse(&table)).is_err());
    assert!(run(update_name(&table, "1", "wrong")).is_err());
    let data = grid(run(query("SELECT name FROM temp.demo")).unwrap());
    assert_eq!(data.rows[0][0].as_deref(), Some("temporary"));
}

#[test]
fn main_view_stays_read_only_under_a_shadowing_table() {
    let (_dir, p, stale) = shadowed_demo();
    let run = |r| db_drivers::run(&p, None, "main", r);
    run(query("DROP TABLE main.demo")).unwrap();
    run(query("CREATE VIEW main.demo AS SELECT 1 AS id, 'view' AS name WHERE 0")).unwrap();
    let view = only_table(&p);
    assert!(view.view);
    let page = grid(run(browse(&view)).unwrap());
    assert_eq!(page.total, Some(0));
    assert!(page.rows.is_empty());
    let s = page.structure.unwrap();
    assert_eq!(s.columns.len(), 2);
    assert!(s.keys().is_empty() && s.indexes.is_empty());
    for table in [&view, &stale] {
        assert!(run(update_name(table, "1", "wrong")).is_err());
    }
    let data = grid(run(query("SELECT name FROM temp.demo")).unwrap());
    assert_eq!(data.rows[0][0].as_deref(), Some("temporary"));
}

#[test]
fn main_table_before_during_and_after_a_shadowing_view() {
    let (_dir, p) = with_demo();
    let run = |r| db_drivers::run(&p, None, "", r).unwrap();
    let table = only_table(&p);
    let before = grid(run(browse(&table)));
    assert_eq!(before.total, Some(2));
    run(query("CREATE TEMP VIEW demo AS SELECT 'view' AS name"));
    assert!(!only_table(&p).view);
    let during = grid(run(browse(&table)));
    assert_eq!(during.total, before.total);
    assert_eq!(during.rows, before.rows);
    assert_eq!(during.structure.unwrap().keys()[0].name, "id");
    run(update_name(&table, "1", "O'Brien"));
    // User SQL still follows SQLite's own name resolution.
    let raw = grid(run(query("SELECT name FROM demo")));
    assert_eq!(raw.rows[0][0].as_deref(), Some("view"));
    run(query("DROP VIEW temp.demo"));
    let after = grid(run(browse(&table)));
    assert_eq!(after.total, before.total);
    assert_eq!(after.rows[0][1].as_deref(), Some("O'Brien"));
}

#[test]
fn same_named_explicit_and_automatic_indexes_use_main_definitions() {
    let (_dir, p) = with_db();
    exec(
        &p,
        "CREATE TABLE demo(id INTEGER PRIMARY KEY, name TEXT, UNIQUE(name, id))",
    );
    exec(&p, "CREATE UNIQUE INDEX main.same ON demo(name)");
    exec(&p, "CREATE TEMP TABLE demo(extra TEXT UNIQUE)");
    exec(&p, "CREATE INDEX temp.same ON demo(extra)");
    let s = describe(&p, &only_table(&p));
    assert_eq!(s.indexes.len(), 2);
    let explicit = s.indexes.iter().find(|i| i.name == "same").unwrap();
    assert!(explicit.unique);
    assert!(explicit.definition.contains("demo(name)"));
    let auto = s.indexes.iter().find(|i| i.name != "same").unwrap();
    assert!(auto.unique);
    assert_eq!(auto.definition, "name, id");
}

#[test]
fn shadowing_pragma_names_does_not_break_metadata() {
    let (_dir, p) = with_demo();
    exec(&p, "CREATE TEMP TABLE pragma_table_xinfo(x)");
    exec(&p, "CREATE TEMP TABLE pragma_index_list(x)");
    exec(&p, "CREATE TEMP TABLE pragma_index_info(x)");
    let s = describe(&p, &only_table(&p));
    assert_eq!(s.columns.len(), 2);
    assert_eq!(s.indexes[0].name, "ix_name");
}

#[test]
fn browse_structure_update_and_null() {
    let (_dir, p) = with_db();
    let run = |r| db_drivers::run(&p, None, "main", r);
    assert!(matches!(run(Request::Databases).unwrap(),Response::Databases(d) if d==["main"]));
    run(query(r#"CREATE TABLE "order" (a TEXT, b INTEGER, note TEXT, len INT GENERATED ALWAYS AS(length(note)), PRIMARY KEY(a,b))"#)).unwrap();
    run(query(r#"CREATE UNIQUE INDEX ix ON "order"(note)"#)).unwrap();
    run(query(
        r#"INSERT INTO "order"(a,b,note) VALUES ('杭州',1,'a'),('杭州',2,'b'),('南京',1,NULL)"#,
    ))
    .unwrap();
    let Response::Tables(tables) = run(Request::Tables).unwrap() else {
        panic!()
    };
    let t = tables[0].clone();
    let page = || {
        grid(
            run(Request::Browse {
                table: t.clone(),
                page: 2,
                size: 1,
            })
            .unwrap(),
        )
    };
    let g = page();
    assert_eq!(g.total, Some(3));
    assert_eq!(g.rows[0][2].as_deref(), Some("a"));
    let s = g.structure.unwrap();
    assert_eq!(s.keys().len(), 2);
    assert!(s.columns[3].read_only);
    assert!(s.indexes.iter().any(|i| i.name == "ix" && i.unique));
    let edit = |b: &str, value: Cell| Request::Update {
        table: t.clone(),
        edit: Edit {
            column: "note".into(),
            value,
            keys: [("a".into(), "杭州".into()), ("b".into(), b.into())].into(),
        },
    };
    assert!(run(edit("1", Some("b".into()))).is_err());
    assert!(run(edit("99", None)).is_err());
    run(edit("1", Some("O'Brien".into()))).unwrap();
    assert_eq!(page().rows[0][2].as_deref(), Some("O'Brien"));
    run(edit("1", None)).unwrap();
    assert_eq!(page().rows[0][2], None);
    assert_eq!(
        grid(run(query(r#"SELECT note FROM "order" WHERE b=2"#)).unwrap()).rows[0][0].as_deref(),
        Some("b")
    );
}

#[test]
fn query_error_types_and_limit() {
    let (_dir, p) = with_db();
    let run = |sql: &str| db_drivers::run(&p, None, "", query(sql));
    assert!(run("SELECT missing FROM nowhere").is_err());
    assert!(run("SELECT 1; SELECT 2").is_err());
    let g = grid(run("SELECT 9223372036854775807 AS x, NULL AS x, x'0102'").unwrap());
    assert_eq!(g.columns[0], g.columns[1]);
    assert_eq!(g.rows[0][0].as_deref(), Some("9223372036854775807"));
    assert_eq!(g.rows[0][1], None);
    let g=grid(run("WITH RECURSIVE r(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM r WHERE x<1001) SELECT x FROM r").unwrap());
    assert!(g.truncated);
    assert_eq!(g.rows.len(), MAX_ROWS);
}

#[test]
fn foreign_keys_resolve_composites_case_and_implicit_pk() {
    let (_dir, p) = with_db();
    exec(&p, "CREATE TABLE Parent(a, b, PRIMARY KEY(b,a))");
    exec(
        &p,
        "CREATE TABLE child(x,y,z, FOREIGN KEY(X,y) REFERENCES parent,
              FOREIGN KEY(y,z) REFERENCES Parent(a,B))",
    );
    let read =
        |offset| grid(db_drivers::run(&p, None, "main", Request::ForeignKeys { offset }).unwrap());
    let all = read(0);
    assert_eq!(all.rows.len(), 4);
    let mut pairs = vec![];
    for row in &all.rows {
        assert_eq!(row[1].as_deref(), Some("child"));
        assert_eq!(row[5].as_deref(), Some("Parent"));
        pairs.push((row[3].as_deref().unwrap(), row[6].as_deref().unwrap()));
    }
    assert!(pairs.windows(2).any(|p| p == [("x", "b"), ("y", "a")]));
    assert!(pairs.windows(2).any(|p| p == [("y", "a"), ("z", "b")]));
    assert_eq!(read(1).rows, all.rows[1..]);
}

#[test]
fn prepared_select_matches_only_bound_values_and_keeps_main_scope() {
    use serde_json::json;
    let (_dir, p) = with_db();
    exec(&p, "CREATE TABLE parent(id INTEGER PRIMARY KEY, name TEXT)");
    exec(&p, "CREATE TABLE items(pid INTEGER, qty INTEGER)");
    exec(
        &p,
        "INSERT INTO parent VALUES (1,'顾客'),(2,'O''Brien'' OR 1=1 --')",
    );
    exec(&p, "INSERT INTO items VALUES (1,9),(2,3),(2,4)");
    exec(&p, "CREATE TEMP TABLE parent(foo)");
    let name = json!({"table":0,"name":"name"});
    let v = json!({
        "from":{"name":"parent","schema":"","view":false},
        "columns":[{"field":name},{"field":{"table":1,"name":"qty"},"aggregate":"SUM"}],
        "joins":[{"table":{"name":"items","schema":"","view":false},"left":false,
             "on":[{"source":{"table":0,"name":"id"},"column":"pid"}]}],
        "groups":[{"any":false,"rules":[{"field":name,"op":"eq","value":"O'Brien' OR 1=1 --"}]}],
        "limit":10
    });
    let read = |kind| {
        db_drivers::run(
            &p,
            None,
            "main",
            serde_json::from_value(json!({"kind":kind,"plan":v})).unwrap(),
        )
        .unwrap()
    };
    let Response::Prepared(q) = read("previewSelect") else {
        panic!()
    };
    assert!(!q.sql.contains("O'Brien"));
    assert_eq!(q.params, ["O'Brien' OR 1=1 --"]);
    let data = grid(read("runSelect"));
    assert_eq!(
        data.rows,
        vec![vec![Some(q.params[0].clone()), Some("7".into())]]
    );
}

#[test]
fn foreign_keys_respect_unique_composites_but_not_partial_indexes() {
    let (_dir, p) = with_db();
    exec(&p, "CREATE TABLE parent(a, b, PRIMARY KEY(a,b))");
    exec(
        &p,
        "CREATE TABLE child(x,y,z,FOREIGN KEY(x,y) REFERENCES parent)",
    );
    let unique = || {
        grid(db_drivers::run(&p, None, "main", Request::ForeignKeys { offset: 0 }).unwrap())
            .rows
            .into_iter()
            .map(|r| r[7].clone().unwrap())
            .collect::<Vec<_>>()
    };
    exec(
        &p,
        "CREATE UNIQUE INDEX partial_key ON child(x,y) WHERE z=1",
    );
    exec(&p, "CREATE UNIQUE INDEX bigger_key ON child(x,y,z)");
    assert_eq!(unique(), ["0", "0"]);
    exec(&p, "CREATE UNIQUE INDEX full_key ON child(y,x)");
    assert_eq!(unique(), ["1", "1"]);
}

#[test]
fn foreign_key_pages_keep_the_component_at_the_grid_boundary() {
    let (_dir, p) = with_db();
    let db = rusqlite::Connection::open(&p.database).unwrap();
    let mut script =
        String::from("BEGIN; CREATE TABLE target(a INTEGER PRIMARY KEY, b, UNIQUE(a,b));");
    for i in 0..999 {
        script.push_str(&format!("CREATE TABLE child{i}(x REFERENCES target(a));"));
    }
    script.push_str("CREATE TABLE last(x,y,FOREIGN KEY(x,y) REFERENCES target(a,b)); COMMIT;");
    db.execute_batch(&script).unwrap();
    drop(db);
    let page =
        |offset| grid(db_drivers::run(&p, None, "main", Request::ForeignKeys { offset }).unwrap());
    let first = page(0);
    assert!(first.truncated);
    assert_eq!(first.rows.len(), 1000);
    let next = page(1000);
    assert!(!next.truncated);
    assert_eq!(next.rows.len(), 1);
    assert_eq!(first.rows[999][0..3], next.rows[0][0..3]);
    assert_eq!(first.rows[999][3].as_deref(), Some("x"));
    assert_eq!(next.rows[0][3].as_deref(), Some("y"));
}
