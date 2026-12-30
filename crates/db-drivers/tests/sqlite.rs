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
