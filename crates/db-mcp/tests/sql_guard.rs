//! Check the public run_query boundary, including auditing and dispatch.
use db_core::{Driver, Grid, Profile, Request, Response};
use db_mcp::{Access, Executor, Server};
use serde_json::{json, Value};

struct Fake<'a> {
    profile: Profile,
    calls: &'a mut Vec<(Access, String)>,
}

impl Executor for Fake<'_> {
    fn profiles(&mut self) -> &[Profile] {
        std::slice::from_ref(&self.profile)
    }

    fn execute(
        &mut self,
        profile: &Profile,
        access: Access,
        request: Request,
    ) -> db_core::Result<Response> {
        assert_eq!(profile, &self.profile);
        let Request::Query { sql } = request else {
            panic!("expected run_query");
        };
        self.calls.push((access, sql));
        Ok(Response::Grid(Grid::default()))
    }
}

const INIT: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}}"#;
const READY: &str = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;

fn check(driver: Driver, sql: &str, read_only: &str, read_write: &str) {
    let profile = Profile {
        id: "demo".into(),
        name: "fixture".into(),
        driver,
        host: "fixture.invalid".into(),
        port: 5432,
        user: "fixture".into(),
        database: "fixture.db".into(),
        tls: false,
            auth_source: String::new(),
            db_index: 0,
            redis: Default::default(),
            timeout_ms: 0,
    };
    let query = json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "run_query", "arguments": {"connection_id": "demo", "sql": sql}}
    });
    let input = format!("{INIT}\n{READY}\n{query}\n");
    for (access, expected) in [(Access::ReadOnly, read_only), (Access::ReadWrite, read_write)] {
        let mut calls = Vec::new();
        let mut audit = Vec::new();
        let mut output = Vec::new();
        let fake = Fake {
            profile: profile.clone(),
            calls: &mut calls,
        };
        let mut server = Server::new(fake, &mut audit);
        server.grant(&profile, access).unwrap();
        server.serve(input.as_bytes(), &mut output).unwrap();

        let replies: Vec<Value> = serde_json::Deserializer::from_slice(&output)
            .into_iter()
            .map(Result::unwrap)
            .collect();
        assert_eq!(replies.len(), 2);
        assert_eq!(replies[1]["id"], 2);
        let result = &replies[1]["result"];
        let ok = expected == "ok";
        assert_eq!(result["isError"], !ok, "{driver:?} {access:?} {sql:?} {result}");
        if ok {
            assert_eq!(calls, [(access, sql.to_owned())]);
        } else {
            assert!(calls.is_empty(), "{driver:?} {access:?} {sql:?}");
            assert_eq!(result["content"][0]["text"], expected, "{driver:?} {access:?} {sql:?}");
        }

        let events: Vec<Value> = serde_json::Deserializer::from_slice(&audit)
            .into_iter()
            .map(Result::unwrap)
            .collect();
        let outcomes = if ok {
            vec!["executing", "ok"]
        } else {
            vec![expected]
        };
        assert_eq!(events.len(), outcomes.len());
        for (event, outcome) in events.iter().zip(outcomes) {
            assert!(event["timestamp_ms"].is_u64());
            assert_eq!(*event, json!({
                "timestamp_ms": event["timestamp_ms"], "tool": "run_query",
                "connection_id": "demo", "access": access, "outcome": outcome
            }));
        }
    }
}

fn all_drivers(sqls: &[&str], read_only: &str, read_write: &str) {
    for sql in sqls {
        for driver in [Driver::Mysql, Driver::Postgres, Driver::Sqlite] {
            check(driver, sql, read_only, read_write);
        }
    }
}

#[test]
fn comments_and_whitespace_separate_tokens_without_joining_word_fragments() {
    all_drivers(&[
        "/* SELECT */\tDeLeTe/**/FROM\nt -- WHERE id=2\r\n;",
        "-- header\nUpDaTe\x0c t SET v=1 /* WHERE id=2 */",
        "UPDATE t SET v=2 WH/**/ERE id=1",
        "DELETE FROM t WHERE/**/-- only a comment\n;",
    ], "read_only", "missing_where");
    all_drivers(&[
        "DELETE/**/FROM t/* comment */WhErE(id=4); -- done",
        "UPDATE t SET v=1 -- comment\r\nWHERE/**/id=2",
    ], "read_only", "ok");
    all_drivers(&["DR/**/OP TABLE t", "UP DA TE t SET v=1"], "unsupported_sql", "unsupported_sql");
    check(Driver::Mysql, "# header\nDELETE FROM t # WHERE id=4", "read_only", "missing_where");
    check(Driver::Postgres, "DELETE\x0bFROM t -- x\rWHERE id=1", "read_only", "ok");
    check(Driver::Mysql, "DELETE FROM t -- x\rWHERE id=1", "read_only", "missing_where");
    check(Driver::Sqlite, "DELETE FROM t -- x\rWHERE id=1", "read_only", "missing_where");
}

#[test]
fn cte_writes_are_outside_the_allowlist_even_when_filtered() {
    all_drivers(&[
        "WITH c AS (SELECT 1 WHERE true) DeLeTe/**/FROM t",
        "WITH c AS (SELECT 1) UPDATE t SET v=1 WHERE id=1",
        "WITH c AS (SELECT 1) INSERT INTO t SELECT * FROM c",
        "WITH c AS (SELECT 1) REPLACE INTO t SELECT * FROM c",
        "WITH c AS (DELETE FROM t WHERE id=1 RETURNING *) SELECT * FROM c",
        "WITH c AS ((UPDATE t SET v=1 RETURNING *)) SELECT * FROM c",
        "WITH c AS (SELECT 1), d AS (INSERT INTO t SELECT * FROM c RETURNING *) SELECT * FROM d",
        "WITH c AS (WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d) SELECT * FROM c",
        "(WITH c AS (SELECT 1) (DELETE FROM t WHERE id=1))",
    ], "unsupported_sql", "unsupported_sql");
}

#[test]
fn with_requires_a_read_query_instead_of_any_later_select() {
    all_drivers(&[
        "WITH c AS (SELECT 1) EXPLAIN SELECT * FROM c",
        "WITH c AS (SELECT 1) REPLACE t SELECT * FROM c",
        "WITH c AS (CALL p()) SELECT * FROM c",
        "SELECT (WITH c AS (CALL p()) SELECT 1)",
        "WITH c AS (SELECT 1)",
        "WITH c AS () SELECT 1",
    ], "unsupported_sql", "unsupported_sql");
    all_drivers(&[
        "WITH RECURSIVE c(n) AS (VALUES (1) UNION ALL SELECT n+1 FROM c WHERE n<3) SELECT n FROM c",
        "WITH c AS MATERIALIZED (SELECT 1), d AS NOT MATERIALIZED (SELECT * FROM c) SELECT * FROM d",
        "WITH c AS (WITH d AS (SELECT 1) SELECT * FROM d) SELECT * FROM c",
        "WITH c AS ((SELECT 1)) (SELECT * FROM c)",
        r#"WITH "DELETE"("UPDATE") AS (SELECT 'REPLACE') SELECT "UPDATE" FROM "DELETE""#,
    ], "ok", "ok");
}

#[test]
fn balanced_wrappers_do_not_change_the_statement_or_filter_scope() {
    all_drivers(&[
        "/* header */ (( SELECT 'DROP', (SELECT 1) )) ; -- end",
        "( ( WITH c AS (SELECT 1) SELECT * FROM c ) )",
    ], "ok", "ok");
    all_drivers(&[
        "((DELETE FROM t))",
        "(UPDATE t SET v=(SELECT v FROM u WHERE id=2))",
    ], "read_only", "missing_where");
    all_drivers(&[
        "((INSERT INTO t SELECT 1))", "(UPDATE t SET v=1 WHERE id=1)",
        "(DELETE FROM t WHERE id=1)",
    ], "read_only", "unsupported_sql");
    all_drivers(&[
        "(SELECT 1) DELETE FROM t", "(SELECT 1) (SELECT 2)",
        "(SELECT 1;)", "((SELECT 1)", "SELECT 1)", "()",
    ], "unsupported_sql", "unsupported_sql");
}

#[test]
fn deep_groups_at_the_request_limit_are_scanned_iteratively() {
    let depth = (65_536 - "SELECT 1".len()) / 2;
    let mut sql = format!("{}SELECT 1{}", "(".repeat(depth), ")".repeat(depth));
    assert_eq!(sql.len(), 65_536);
    check(Driver::Postgres, &sql, "ok", "ok");
    sql.pop();
    check(Driver::Postgres, &sql, "unsupported_sql", "unsupported_sql");
}

#[test]
fn only_an_outer_where_with_a_predicate_counts() {
    all_drivers(&[
        "UPDATE t SET v=(SELECT 1 WHERE id=1) RETURNING id",
        "UPDATE t SET t./* column */where=1",
        "DELETE FROM db./**/where LIMIT 2",
        "DELETE FROM t RETURNING 'WHERE', (SELECT 1 WHERE true)",
        "DELETE FROM t WHERE (/**/)",
        "DELETE FROM t WHERE + /* empty */",
        "DELETE FROM t WHERE NOT /* empty */",
        "DELETE FROM t WHERE AND id=1",
        "DELETE FROM t WHERE WHERE id=1",
        "DELETE FROM t WHERE ORDER BY id LIMIT 1",
        "UPDATE t SET v=1 WHERE LIMIT 1",
        "UPDATE t SET v=1 WHERE RETURNING id",
    ], "read_only", "missing_where");
    all_drivers(&[
        "DELETE FROM t WHERE EXISTS (SELECT 1 FROM u WHERE t.id=u.id) RETURNING id",
        "DELETE FROM t WHERE NOT (id=1) LIMIT 5",
        "UPDATE t SET v=(SELECT 1 WHERE true) WHERE ((id=1))",
        "UPDATE t SET v=t./* field */where WHERE id=2",
        r#"UPDATE "UPDATE" SET "WHERE"='DELETE' WHERE "DROP"=2"#,
    ], "read_only", "ok");
    check(Driver::Sqlite, "UPDATE t SET offset=2 WHERE id=1", "read_only", "ok");
}

#[test]
fn quoted_identifiers_and_literals_are_opaque_in_their_dialect() {
    all_drivers(&[
        r#"SELECT "DrOp", "x"";DELETE", 'it''s /* ALTER */ -- ; TRUNCATE' FROM "GRANT""#,
        "SELECT 'WITH c AS (DELETE FROM t) SELECT 1', 'REPLACE INTO', 'WHERE', 'nextval'",
        "SELECT replace/**/('DROP TABLE t', 'DROP', 'CREATE') AS replacement",
        "SELECT dropped, somewhere, 中文where, alter_id FROM grant_log",
    ], "ok", "ok");
    all_drivers(&[
        r#"UPDATE "DROP" SET "WhErE"='WHERE id=1'"#,
        "UPDATE t SET v='it''s WHERE id=1; DELETE FROM t'",
    ], "read_only", "missing_where");
    for driver in [Driver::Mysql, Driver::Sqlite] {
        check(driver, "SELECT `x``;GRANT`, `aLtEr` FROM `UPDATE`", "ok", "ok");
        check(driver, "UPDATE t SET `WHERE`='DELETE'", "read_only", "missing_where");
    }
    check(Driver::Sqlite, "SELECT [UPDATE; DROP], [TRUNCATE] FROM [INSERT]", "ok", "ok");
    check(Driver::Sqlite, "DELETE FROM [WHERE]", "read_only", "missing_where");
    check(Driver::Postgres, r#"SELECT "DELETE"::text FROM "ALTER""#, "ok", "ok");
}

#[test]
fn replace_is_denied_and_insert_select_needs_write_access() {
    all_drivers(&[
        "REPLACE INTO t VALUES (1)", "rePLAce/**/INTO t SELECT * FROM u",
        "(REPLACE INTO t SELECT 'SELECT')",
    ], "unsupported_sql", "unsupported_sql");
    all_drivers(&[
        "INSERT/**/INTO t SELECT * FROM u",
        "INSERT INTO t(v) SELECT replace(v, 'DROP', 'ALTER') FROM u WHERE id=1",
        "INSERT INTO t WITH c AS (SELECT 1) SELECT * FROM c",
        "INSERT INTO t(v) VALUES ('WHERE; DELETE')",
    ], "read_only", "ok");
    all_drivers(&[
        "INSERT OR REPLACE INTO t SELECT * FROM u",
        "INSERT INTO t SELECT v INTO other FROM u",
        "INSERT INTO t SELECT (SELECT v INTO other FROM u)",
        "INSERT t SELECT v INTO other FROM u",
        "INSERT INTO t WITH c AS (CALL p()) SELECT * FROM c",
        "INSERT INTO t WITH c AS (DELETE FROM u RETURNING *) SELECT * FROM c",
    ], "read_only", "unsupported_sql");
    check(Driver::Sqlite, "INSERT OR IGNORE INTO t SELECT * FROM u", "read_only", "ok");
    check(Driver::Mysql, "INSERT LOW_PRIORITY IGNORE INTO t VALUES (1)", "read_only", "ok");
    check(Driver::Mysql, "INSERT t SELECT * FROM u", "read_only", "ok");
    check(
        Driver::Postgres,
        "INSERT INTO t SELECT CAST(v AS TIMESTAMP WITH TIME ZONE) FROM u",
        "read_only",
        "ok",
    );
}

#[test]
fn ddl_and_privilege_commands_never_reach_the_executor() {
    all_drivers(&[
        "-- heading\nDrOp/**/TABLE IF EXISTS t", "/* note */ TRUNCATE\tt",
        "((DROP DATABASE demo))", "(TrUnCaTe/**/TABLE t)",
        "WITH c AS (DROP TABLE t) SELECT 1",
    ], "destructive_sql", "destructive_sql");
    all_drivers(&[
        "CREATE TABLE t AS SELECT 1", "CREATE OR REPLACE VIEW v AS SELECT 1",
        "(ALTER/**/TABLE t ADD COLUMN v INT)", "RENAME TABLE t TO u",
        "GRANT SELECT ON t TO demo", "REVOKE ALL ON t FROM demo",
        "COMMENT ON TABLE t IS 'example'", "CREATE INDEX idx ON t(v)",
        "WITH c AS (SELECT 1) CREATE VIEW v AS SELECT * FROM c",
        "WITH c AS (ALTER TABLE t ADD v INT) SELECT 1",
        "WITH c AS (GRANT SELECT ON t TO demo) SELECT 1",
        "SELECT (CREATE TABLE t AS SELECT 1)",
    ], "unsupported_sql", "unsupported_sql");
}

#[test]
fn only_one_final_semicolon_is_allowed_outside_quotes_and_comments() {
    all_drivers(&[
        "SELECT ';';/**/SELECT 2", "SELECT 1;-- done\nDROP TABLE t", "SELECT 1; /* ; */ ;",
        "(SELECT 1); /* SELECT 2 */ (SELECT 3)",
    ], "multiple_statements", "multiple_statements");
    all_drivers(&[
        "SELECT ';--'; /* ; DROP TABLE t */ -- ; SELECT 2",
        "SELECT 'a;''DELETE FROM t' /* ; */",
    ], "ok", "ok");
    check(Driver::Mysql, "SELECT 1 # ; SELECT 2", "ok", "ok");
    check(Driver::Postgres, "SELECT 1--x\r; SELECT 2", "multiple_statements", "multiple_statements");
    check(Driver::Sqlite, "SELECT 1--x\r; SELECT 2", "ok", "ok");
}

#[test]
fn ambiguous_delimiters_comments_and_side_effects_stay_denied() {
    all_drivers(&[
        "/* comment only */", "SELECT /* unclosed", "SELECT 'unclosed",
        "SELECT 1 /*!40101 anything */", "/*m! foo */ SELECT 1",
        "/*T! hint */ SELECT 1", "SELECT\u{00a0}1",
        "SELECT /*+ hint */ 1", "SELECT /* outer /* inner */ */ 1",
        "SELECT 1\u{feff}", "SELECT $q$DROP$q$", r"SELECT 'a\b'",
        "SELECT 1 INTO t", "SELECT * FROM t FOR UPDATE", "SELECT nextval/**/('x')",
    ], "unsupported_sql", "unsupported_sql");
    for (driver, sql) in [
        (Driver::Mysql, "SELECT 1--x; SELECT 2"),
        (Driver::Mysql, "SELECT `load_file`/**/('x')"),
        (Driver::Postgres, r#"SELECT "nextval" /* function */ ('x')"#),
        (Driver::Postgres, "SELECT `x;y`"),
        (Driver::Sqlite, "SELECT [load_extension]('x')"),
        (Driver::Sqlite, "SELECT 1 # comment"),
    ] {
        check(driver, sql, "unsupported_sql", "unsupported_sql");
    }
}
