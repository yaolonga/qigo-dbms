//! SQL policy through the public tool boundary, without a database.
use db_core::{Driver, Grid, Profile, Request, Response};
use db_mcp::{Access, Executor, Server};
use serde_json::{json, Value};

const DRIVERS: [Driver; 3] = [Driver::Mysql, Driver::Postgres, Driver::Sqlite];
const UNSUPPORTED: &str = "unsupported_sql";
const MULTIPLE: &str = "multiple_statements";

struct Fixture<'a> {
    approved: &'a Profile,
    calls: &'a mut Vec<(Access, String)>,
}

impl Executor for Fixture<'_> {
    fn profiles(&mut self) -> &[Profile] {
        std::slice::from_ref(self.approved)
    }

    fn execute(
        &mut self,
        profile: &Profile,
        access: Access,
        request: Request,
    ) -> db_core::Result<Response> {
        assert_eq!(profile, self.approved);
        let Request::Query { sql } = request else {
            panic!("expected a query");
        };
        self.calls.push((access, sql));
        Ok(Response::Grid(Grid::default()))
    }
}

fn messages(bytes: &[u8]) -> Vec<Value> {
    serde_json::Deserializer::from_slice(bytes).into_iter().map(Result::unwrap).collect()
}

fn check(driver: Driver, sql: &str, read_only: &str, read_write: &str) {
    let profile = Profile {
        id: "example".into(),
        name: "example".into(),
        driver,
        host: "fixture.invalid".into(),
        port: 5432,
        user: "fixture".into(),
        database: "example.db".into(),
        tls: false,
            auth_source: String::new(),
            db_index: 0,
            redis: Default::default(),
            timeout_ms: 0,
    };
    let init = json!({
        "jsonrpc":"2.0", "id":1, "method":"initialize",
        "params":{"protocolVersion":"2025-11-25","capabilities":{},
                  "clientInfo":{"name":"fixture","version":"1"}}
    });
    let ready = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
    let query = json!({
        "jsonrpc":"2.0", "id":2, "method":"tools/call",
        "params":{"name":"run_query","arguments":{"connection_id":"example","sql":sql}}
    });
    let input = format!("{init}\n{ready}\n{query}\n");

    for (access, expected) in [(Access::ReadOnly, read_only), (Access::ReadWrite, read_write)] {
        let mut calls = Vec::new();
        let mut audit = Vec::new();
        let mut output = Vec::new();
        let fixture = Fixture { approved: &profile, calls: &mut calls };
        let mut server = Server::new(fixture, &mut audit);
        server.grant(&profile, access).unwrap();
        server.serve(input.as_bytes(), &mut output).unwrap();
        let preview: String = sql.chars().take(120).collect();
        let context = format!("{driver:?} {access:?} {preview:?}");
        let replies = messages(&output);
        assert_eq!(replies.len(), 2, "{context}");
        let reply = &replies[1];
        assert_eq!(reply["id"], 2, "{context}");
        let mut event = json!({"tool":"run_query","connection_id":"example","access":access});
        let outcomes: &[&str] = match expected {
            "ok" => {
                assert_eq!(reply["result"]["isError"], false, "{context}: {reply}");
                assert_eq!(calls, [(access, sql.to_owned())], "{context}");
                &["executing", "ok"]
            }
            "invalid_params" => {
                assert_eq!(reply["error"]["code"], -32602, "{context}");
                event = json!({"tool":"run_query","connection_id":null,"access":null,
                               "reason":"invalid_value","field":"sql"});
                &["invalid_params"]
            }
            reason => {
                assert_eq!(reply["result"], json!({
                    "isError":true,"content":[{"type":"text","text":reason}]
                }), "{context}");
                &[reason]
            }
        };
        if expected != "ok" {
            assert!(calls.is_empty(), "{context}");
        }
        let events = messages(&audit);
        assert_eq!(events.len(), outcomes.len(), "{context}");
        for (actual, outcome) in events.iter().zip(outcomes) {
            assert!(actual["timestamp_ms"].is_u64());
            event["timestamp_ms"] = actual["timestamp_ms"].clone();
            event["outcome"] = json!(outcome);
            assert_eq!(actual, &event, "{context}");
        }
    }
}

fn matrix(sqls: &[&str], read_only: &str, read_write: &str) {
    for sql in sqls {
        for driver in DRIVERS {
            check(driver, sql, read_only, read_write);
        }
    }
}

#[test]
fn empty_arguments_and_empty_statements_have_different_audits() {
    matrix(&["", " \r\n\t\x0b\x0c\u{3000}"], "invalid_params", "invalid_params");
    matrix(&[
        " /* ; */ -- no command\r\n ;", "((/**/))", "-- ;\n/* SELECT */\t",
    ], UNSUPPORTED, UNSUPPORTED);
    check(Driver::Mysql, "# SELECT 1;\n /* ; */", UNSUPPORTED, UNSUPPORTED);
}

#[test]
fn a_query_head_needs_content_even_in_a_cte_or_subquery() {
    matrix(&[
        "((SeLeCt /* no expression */)) ;", "SELECT ( /* empty */ )",
        "WITH c AS (SELECT 1) SELECT -- no query", "WITH c AS (SELECT /**/) SELECT * FROM c",
        "WITH c AS ((VALUES /* empty */)) SELECT 1", "SELECT ((/* empty */))",
        "SELECT (SELECT /* empty */)", "SELECT 1 UNION ALL SELECT;",
    ], UNSUPPORTED, UNSUPPORTED);
    matrix(&["INSERT /* empty */", "INSERT INTO t SELECT /**/"], "read_only", UNSUPPORTED);
    matrix(&["SELECT ''", "SELECT count(*) FROM t", "SELECT coalesce(NULL, '')"], "ok", "ok");
}

#[test]
fn a_real_terminator_takes_priority_over_calls_and_permissions() {
    matrix(&[
        "SELECT 'a;''b' /* ; */ ; -- ; SELECT 2\r\n/**/ pG_sLeEp(0)",
        "SELECT pg_sleep(0); /* ; */ SELECT 'text'",
        "INSERT INTO t VALUES (';');\x0b/* ; */; -- tail",
        "WITH c AS (SELECT ';') SELECT * FROM c;/**/\x0c((SeLeCt 1))",
    ], MULTIPLE, MULTIPLE);
}

#[test]
fn adjacent_query_heads_need_a_set_operator_at_the_same_depth() {
    matrix(&[
        "SELECT 'UNION ALL'/**/sEleCt 2", "SELECT (SELECT 1) -- UNION\nSELECT 2",
        "SELECT 1 UNION ALL SELECT 2 SELECT 3", "SELECT (SELECT 1\tSELECT 2)",
        "WITH c AS (SELECT 1 SELECT 2) SELECT * FROM c",
        "WITH c AS (SELECT 1) SELECT * FROM c /**/ SELECT 2",
    ], UNSUPPORTED, UNSUPPORTED);
    matrix(&["INSERT INTO t SELECT 1 SELECT 2"], "read_only", UNSUPPORTED);
    matrix(&[
        "SELECT (SELECT 1), (SELECT 2) UnIoN/**/ALL\nSELECT 3,4",
        "WITH c AS (SELECT 1 UNION DISTINCT SELECT 2) SELECT * FROM c EXCEPT SELECT 3",
        "SELECT 1 INTERSECT SELECT 1 UNION (SELECT 2)",
        "SELECT t.select, (SELECT 2) FROM t UNION SELECT 3, 4",
    ], "ok", "ok");
}

#[test]
fn nested_and_compound_selects_reach_the_byte_limit_without_recursion() {
    const LIMIT: usize = 65_536;
    let depth = (LIMIT - "SELECT 1".len()) / "SELECT ()".len();
    let nested = format!("{}SELECT 1{}", "SELECT (".repeat(depth), ")".repeat(depth));
    let compound = |tail: &str| {
        let arm = " UNION ALL SELECT 1";
        let count = (LIMIT - "SELECT 1".len() - tail.len()) / arm.len();
        format!("SELECT 1{}{tail}", arm.repeat(count))
    };
    for (sql, outcome) in [
        (nested, "ok"), (compound(""), "ok"), (compound(" SELECT 2"), UNSUPPORTED),
    ] {
        let padded = format!("{}{sql}", " ".repeat(LIMIT - sql.len()));
        assert_eq!(padded.len(), LIMIT);
        check(Driver::Postgres, &padded, outcome, outcome);
    }
}

#[test]
fn names_and_quoted_text_are_distinct_from_calls() {
    matrix(&[
        "/* pg_sleep(1); */ SELECT 'pg_notify(''DROP'', '';'')', 'a''; SELECT 2' -- nextval()",
        "SELECT 'SETVAL', 'GET_LOCK', 'load_extension', '/* SELECT */' /* writefile() */",
        "SELECT t.pg_notify, t.load_file, sleep AS nextval FROM t",
        "SELECT pg_sleep_count, nextvalue, readfile_size, my_get_lock FROM t",
        r#"SELECT "pg_sleep", "setval", 'TRUNCATE' AS "SELECT" FROM t"#,
        "SELECT replace('pg_sleep(1); DELETE', 'DELETE', 'UPDATE')",
        "WITH c(nextval) AS (VALUES (1)) SELECT nextval FROM c",
    ], "ok", "ok");
    matrix(&[
        "UPDATE t SET note='x''; SELECT pg_sleep(0)' /* WHERE */ -- WHERE id=3",
    ], "read_only", "missing_where");
    matrix(&[
        "UPDATE t SET note='WHERE; SELECT pg_sleep(0)' WHERE t.pg_notify='setval()'",
    ], "read_only", "ok");
}

#[test]
fn file_access_delays_and_session_changes_are_denied_as_calls() {
    for name in [
        "load_extension", "eval", "sys_eval", "sys_exec",
        "writefile", "readfile", "load_file", "pg_read_file",
        "pg_read_binary_file", "pg_ls_dir", "pg_stat_file", "lo_import", "lo_export",
        "pg_file_write", "pg_file_rename", "pg_file_unlink",
        "sleep", "benchmark", "pg_sleep", "pg_sleep_for", "pg_sleep_until",
        "nextval", "setval", "set_config", "pg_notify", "pg_cancel_backend",
        "pg_terminate_backend", "pg_reload_conf", "dblink", "dblink_exec",
        "dblink_connect", "dblink_connect_u", "dblink_disconnect", "dblink_send_query",
        "dblink_open", "dblink_fetch", "dblink_close",
    ] {
        let sql = format!("SeLeCt fixture . {name} /* call */ \r\n(0)");
        matrix(&[&sql], UNSUPPORTED, UNSUPPORTED);
    }
}

#[test]
fn lock_functions_are_matched_by_exact_name() {
    for name in [
        "get_lock", "release_lock", "release_all_locks", "pg_advisory_lock",
        "pg_advisory_lock_shared", "pg_try_advisory_lock", "pg_try_advisory_lock_shared",
        "pg_advisory_xact_lock", "pg_advisory_xact_lock_shared", "pg_try_advisory_xact_lock",
        "pg_try_advisory_xact_lock_shared", "pg_advisory_unlock", "pg_advisory_unlock_shared",
        "pg_advisory_unlock_all",
    ] {
        matrix(&[&format!("SELECT {name}(1)")], UNSUPPORTED, UNSUPPORTED);
    }
    matrix(&["SELECT is_free_lock('example'), pg_backend_pid(), length('get_lock')"], "ok", "ok");
}

#[test]
fn quoted_and_qualified_calls_are_denied_across_comments_and_ascii_spacing() {
    for (driver, sql) in [
        (Driver::Postgres, "SELECT pg_catalog./**/\"pG_sLeEp\"\x0c-- note\r(0)"),
        (Driver::Mysql, "SELECT `GeT_lOcK` # comment\n('fixture', 0)"),
        (Driver::Sqlite, "SELECT [ReAdFiLe]/**/\x0b('fixture')"),
        (Driver::Sqlite, "SELECT coalesce(`WrItEfIlE`\t('fixture', 'x'), 0)"),
    ] {
        check(driver, sql, UNSUPPORTED, UNSUPPORTED);
    }
    for gap in ["", " ", "\t", "\n", "\r", "\x0b", "\x0c", "/**/", "-- note\r\n"] {
        matrix(&[&format!("SeLeCt pG_SlEeP{gap}(0)")], UNSUPPORTED, UNSUPPORTED);
    }
}

#[test]
fn cte_bodies_and_main_queries_check_calls_at_every_depth() {
    matrix(&[
        "WITH a AS (SELECT 1), b AS MATERIALIZED (SELECT pg_sleep(0)) SELECT * FROM a",
        "WITH RECURSIVE a(v) AS (VALUES (get_lock('fixture',0))) SELECT v FROM a",
        "SELECT (WITH a AS (SELECT 1) SELECT pg_catalog.set_config('fixture','x',true))",
        "WITH a AS (SELECT 'pg_sleep()') SELECT (SELECT readfile('fixture')) FROM a",
    ], UNSUPPORTED, UNSUPPORTED);
}

#[test]
fn direct_writes_keep_access_priority_for_ctes_and_dangerous_calls() {
    matrix(&[
        "UPDATE t SET x=(WITH c AS (DELETE FROM u WHERE id=2 RETURNING x) SELECT x FROM c) WHERE id=1",
        "DELETE FROM t WHERE EXISTS (WITH c AS (UPDATE u SET x=1 RETURNING x) SELECT x FROM c)",
        "INSERT INTO t WITH c AS (SELECT pg_sleep(0)) SELECT * FROM c",
        "UPDATE t SET x=1 WHERE id=2 RETURNING pg_notify('fixture', 'ok')",
        "DELETE FROM t WHERE id=2 AND get_lock('fixture',0)=1",
    ], "read_only", UNSUPPORTED);
    matrix(&[
        "UPDATE t SET x=(WITH c AS (SELECT 'UPDATE') SELECT * FROM c) WHERE id=2",
        "DELETE FROM t WHERE EXISTS (WITH c AS (SELECT 'DELETE') SELECT * FROM c)",
    ], "read_only", "ok");
}
