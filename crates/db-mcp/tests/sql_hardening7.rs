//! Exercise run_query and its audit stream without opening a database.
use db_core::{Driver, Grid, Profile, Request, Response};
use db_mcp::{Access, Executor, Server};
use serde_json::{json, Value};
use std::fmt::Write;

const OK: &str = "ok";
const BLOCK: &str = "unsupported_sql";
const MULTI: &str = "multiple_statements";
const RO: &str = "read_only";
const MISSING: &str = "missing_where";
const LIMIT: usize = 65_536;

struct Recorder<'a> {
    profile: &'a Profile,
    access: Access,
    calls: &'a mut Vec<String>,
}

impl Executor for Recorder<'_> {
    fn profiles(&mut self) -> &[Profile] {
        std::slice::from_ref(self.profile)
    }

    fn execute(
        &mut self,
        profile: &Profile,
        access: Access,
        request: Request,
    ) -> db_core::Result<Response> {
        assert_eq!(profile, self.profile);
        assert_eq!(access, self.access);
        let Request::Query { sql } = request else {
            panic!("expected a query");
        };
        self.calls.push(sql);
        Ok(Response::Grid(Grid::default()))
    }
}

fn messages(bytes: &[u8]) -> impl Iterator<Item = Value> + '_ {
    serde_json::Deserializer::from_slice(bytes).into_iter().map(Result::unwrap)
}

// SQL, read-only outcome, read-write outcome.
type Case<'a> = (&'a str, &'static str, &'static str);

fn session(driver: Driver, cases: &[Case<'_>]) {
    let profile = Profile {
        id: "demo".into(),
        name: "demo".into(),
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
    let init = json!({
        "jsonrpc":"2.0","id":0,"method":"initialize",
        "params":{"protocolVersion":"2025-11-25","capabilities":{},
                  "clientInfo":{"name":"fixture","version":"1"}}
    });
    let ready = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
    let mut input = format!("{init}\n{ready}\n");
    for (i, (sql, ..)) in cases.iter().enumerate() {
        let call = json!({
            "jsonrpc":"2.0","id":i+1,"method":"tools/call",
            "params":{"name":"run_query","arguments":{"connection_id":"demo","sql":sql}}
        });
        writeln!(input, "{call}").unwrap();
    }
    for access in [Access::ReadOnly, Access::ReadWrite] {
        let (mut calls, mut audit, mut output) = (Vec::new(), Vec::new(), Vec::new());
        let recorder = Recorder { profile: &profile, access, calls: &mut calls };
        let mut server = Server::new(recorder, &mut audit);
        server.grant(&profile, access).unwrap();
        server.serve(input.as_bytes(), &mut output).unwrap();
        let mut replies = messages(&output);
        let mut events = messages(&audit);
        let mut calls = calls.into_iter();
        assert_eq!(replies.next().unwrap()["id"], 0);
        for (i, &(sql, ro, rw)) in cases.iter().enumerate() {
            let expected = if access == Access::ReadOnly { ro } else { rw };
            let context = format!("{driver:?} {access:?} case {i}");
            let reply = replies.next().unwrap();
            assert_eq!(reply["id"], i + 1, "{context}");
            let outcomes: &[&str] = if expected == OK {
                assert_eq!(reply["result"]["isError"], false, "{context} {reply}");
                assert!(calls.next().as_deref() == Some(sql), "{context} changed SQL");
                &["executing", OK]
            } else {
                assert_eq!(reply["result"], json!({
                    "isError":true,"content":[{"type":"text","text":expected}]
                }), "{context}");
                &[expected]
            };
            for outcome in outcomes {
                let event = events.next().unwrap();
                assert!(event["timestamp_ms"].is_u64());
                assert_eq!(event, json!({
                    "timestamp_ms":event["timestamp_ms"],"tool":"run_query",
                    "connection_id":"demo","access":access,"outcome":outcome
                }), "{context}");
            }
        }
        assert!(replies.next().is_none());
        assert!(events.next().is_none());
        assert!(calls.next().is_none());
    }
}

fn matrix(cases: &[Case<'_>]) {
    for driver in [Driver::Mysql, Driver::Postgres, Driver::Sqlite] {
        session(driver, cases);
    }
}

#[test]
fn boolean_and_null_literals_do_not_join_queries() {
    matrix(&[
        ("SELECT TRUE /* UNION */ ((SELECT 2))", BLOCK, BLOCK),
        ("SELECT FALSE -- ;\n(VALUES (';'))", BLOCK, BLOCK),
        ("WITH c AS (SELECT NULL /**/ (TABLE u)) SELECT * FROM c", BLOCK, BLOCK),
        ("UPDATE t SET x=NULL (SELECT 1) WHERE id=2", RO, BLOCK),
        ("SELECT TRUE, (SELECT 2) UNION ALL SELECT FALSE, NULL", OK, OK),
        ("SELECT demo.true((SELECT 1)), \"null\"((SELECT 2))", OK, OK),
    ]);
}

#[test]
fn actual_terminators_precede_boolean_and_call_checks() {
    matrix(&[
        ("SELECT TRUE /* ; */ (SELECT 2); -- ;\n/**/;", MULTI, MULTI),
        ("UPDATE t SET v=';''--' WHERE NOT FALSE; /* ; */ SELECT 2", MULTI, MULTI),
        ("SELECT 'NULL (SELECT 2);''--', 'NOT FALSE'; /* ; DELETE */", OK, OK),
    ]);
}

#[test]
fn writable_ctes_in_case_and_lateral_queries_stay_blocked() {
    matrix(&[
        ("SELECT CASE WHEN EXISTS (WITH a AS (VALUES (';')), b AS MATERIALIZED \
          (DELETE FROM t RETURNING id) SELECT id FROM b) THEN 1 ELSE 0 END", BLOCK, BLOCK),
        ("SELECT * FROM LATERAL (WITH c AS (UPDATE t SET v=1 RETURNING v) \
          SELECT v FROM c) AS q", BLOCK, BLOCK),
        ("UPDATE t SET v=CASE WHEN id=1 THEN (WITH x AS (INSERT INTO u DEFAULT VALUES \
          RETURNING v) SELECT v FROM x) ELSE v END WHERE id=1", RO, BLOCK),
        ("SELECT CASE WHEN EXISTS (WITH \"DELETE\" AS (VALUES ('UPDATE t SET v=1')) \
          SELECT * FROM \"DELETE\") THEN 1 ELSE 0 END", OK, OK),
    ]);
}

#[test]
fn source_lists_and_aliases_cannot_end_at_an_outer_filter() {
    matrix(&[
        ("UPDATE t AS /* alias */ SET v=1 WHERE k=2", RO, MISSING),
        ("DELETE FROM t AS -- alias\n WHERE k=2", RO, MISSING),
        ("UPDATE t SET v=1 FROM u, /* v */ WHERE k=2", RO, MISSING),
        ("UPDATE t SET v=1 FROM /* u */, v WHERE k=2", RO, MISSING),
        ("DELETE FROM t AS x RETURNING 'WHERE k=1', (SELECT 1 WHERE NOT FALSE)", RO, MISSING),
        ("UPDATE t AS x SET v=CASE WHEN k=1 THEN 'WHERE' ELSE v END /* WHERE */", RO, MISSING),
        ("UPDATE t AS x SET v=1 FROM u, v WHERE x.k=u.k", RO, OK),
        ("DELETE FROM demo.as WHERE k=2", RO, OK),
    ]);
    session(Driver::Postgres, &[
        ("DELETE FROM t USING u, /**/ WHERE t.k=u.k", RO, MISSING),
        ("DELETE FROM t USING u AS q WHERE t.k=q.k", RO, OK),
    ]);
}

#[test]
fn only_negated_boolean_constants_that_make_a_whole_branch_true_are_blocked() {
    matrix(&[
        ("DELETE FROM t WHERE NOT /* FALSE */ (FaLsE)", RO, BLOCK),
        ("UPDATE t SET v=1 WHERE id=1 OR NOT (NOT (TRUE))", RO, BLOCK),
        ("DELETE FROM t WHERE NOT TRUE OR NOT (NOT FALSE)", RO, OK),
        ("DELETE FROM t WHERE NOT (id=2 OR TRUE) OR NOT FALSE AND tenant=2", RO, OK),
        ("UPDATE t SET v=1 WHERE NOT (/**/) RETURNING id", RO, MISSING),
    ]);
    session(Driver::Mysql, &[
        ("DELETE FROM t WHERE k=2 || ! # TRUE\n(FALSE)", RO, BLOCK),
        ("UPDATE t SET v=1 WHERE !flag AND !FALSE", RO, OK),
    ]);
}

#[test]
fn is_not_null_checks_only_whole_non_null_literals() {
    matrix(&[
        ("DELETE FROM t WHERE (';''WHERE') IS /* id */ NOT NULL", RO, BLOCK),
        ("UPDATE t SET v=1 WHERE k=2 OR ((+000)) IS NOT NULL", RO, BLOCK),
        ("DELETE FROM t WHERE FALSE IS NOT NULL", RO, BLOCK),
        ("DELETE FROM t WHERE NULL IS NOT NULL OR id IS NOT NULL", RO, OK),
        ("UPDATE t SET v=1 WHERE 'x' IS NOT NULL AND k=1", RO, OK),
    ]);
}

#[test]
fn catalog_remote_and_replication_calls_require_exact_names() {
    for name in [
        "Pg_Import_System_Collations", "PG_Log_Standby_Snapshot",
        "DbLink_Get_Result", "dBLINK_Get_Notify",
        "Pg_Logical_Slot_Peek_Changes", "Pg_Logical_Slot_Peek_Binary_Changes",
    ] {
        matrix(&[
            (&format!("SELECT demo.{name} /* ; */ (1)"), BLOCK, BLOCK),
            (&format!("WITH c AS (SELECT \"demo\".\"{name}\" -- ;\n()) SELECT * FROM c"),
             BLOCK, BLOCK),
            (&format!("SELECT t.{name}, '{name}()', {name}_ok(1) AS \"{name}\" FROM t"), OK, OK),
        ]);
    }
}

#[test]
fn quoted_calls_in_writes_keep_denial_order() {
    session(Driver::Mysql, &[
        ("DELETE FROM t WHERE k=1 RETURNING `dBLINK_Get_Notify` # ;\n()", RO, BLOCK),
        ("SELECT `Pg_Log_Standby_Snapshot`(); # ;\n SELECT 2", MULTI, MULTI),
    ]);
    session(Driver::Sqlite, &[
        ("UPDATE t SET v=[Pg_Import_System_Collations] /**/ (1) WHERE id=2", RO, BLOCK),
        ("SELECT [Pg_Import_System_Collations] FROM t /* (1) */", OK, OK),
    ]);
}

#[test]
fn deeply_negated_filters_at_the_byte_limit_use_no_recursion() {
    let predicate = |value: &str| {
        let prefix = "DELETE FROM t WHERE ";
        let count = (LIMIT - prefix.len() - value.len()) / 5;
        let mut sql = format!("{prefix}{}{value}{}", "NOT(".repeat(count), ")".repeat(count));
        sql.push_str(&" ".repeat(LIMIT - sql.len()));
        assert_eq!(sql.len(), LIMIT);
        sql
    };
    session(Driver::Postgres, &[
        (&predicate("FALSE"), RO, OK),
        (&predicate("TRUE"), RO, BLOCK),
    ]);
}
