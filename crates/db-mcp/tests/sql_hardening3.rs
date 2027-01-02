//! Exercise run_query through stdio framing with synthetic profiles and no database.
use db_core::{Driver, Grid, Profile, Request, Response};
use db_mcp::{Access, Executor, Server};
use serde_json::{json, Value};
use std::fmt::Write;

const LIMIT: usize = 65_536;

struct Recorder<'a> {
    approved: &'a Profile,
    calls: &'a mut Vec<(Access, String)>,
}

impl Executor for Recorder<'_> {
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
            panic!("expected run_query");
        };
        self.calls.push((access, sql));
        Ok(Response::Grid(Grid::default()))
    }
}

#[derive(Clone, Copy, Debug)]
enum Expected {
    Allow,
    Deny(&'static str),
    Invalid(&'static str),
}

use Expected::*;
const UNSUPPORTED: Expected = Deny("unsupported_sql");
const READ_ONLY: Expected = Deny("read_only");
const MULTIPLE: Expected = Deny("multiple_statements");
const DESTRUCTIVE: Expected = Deny("destructive_sql");

// SQL, read-only result, read-write result. Keep each batch in one session.
type Case<'a> = (&'a str, Expected, Expected);

fn messages(bytes: &[u8]) -> impl Iterator<Item = Value> + '_ {
    serde_json::Deserializer::from_slice(bytes).into_iter().map(Result::unwrap)
}

fn check(driver: Driver, cases: &[Case<'_>]) {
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
        "jsonrpc":"2.0", "id":0, "method":"initialize",
        "params":{"protocolVersion":"2025-11-25","capabilities":{},
                  "clientInfo":{"name":"fixture","version":"1"}}
    });
    let ready = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
    let mut input = format!("{init}\n{ready}\n");
    for (i, (sql, ..)) in cases.iter().enumerate() {
        let request = json!({
            "jsonrpc":"2.0", "id":i+1, "method":"tools/call",
            "params":{"name":"run_query","arguments":{"connection_id":"demo","sql":sql}}
        });
        writeln!(input, "{request}").unwrap();
    }

    for access in [Access::ReadOnly, Access::ReadWrite] {
        let mut calls = Vec::new();
        let mut audit = Vec::new();
        let mut output = Vec::new();
        let recorder = Recorder { approved: &profile, calls: &mut calls };
        let mut server = Server::new(recorder, &mut audit);
        server.grant(&profile, access).unwrap();
        server.serve(input.as_bytes(), &mut output).unwrap();

        let mut replies = messages(&output);
        let mut events = messages(&audit);
        let mut calls = calls.into_iter();
        assert_eq!(replies.next().unwrap()["id"], 0);
        for (i, &(sql, ro, rw)) in cases.iter().enumerate() {
            let expected = if access == Access::ReadOnly { ro } else { rw };
            let preview: String = sql.escape_debug().take(90).collect();
            let context = format!("{driver:?} {access:?} #{i} {expected:?} {preview}");
            let reply = replies.next().unwrap();
            assert_eq!(reply["id"], i + 1, "{context}");
            let mut event = json!({"tool":"run_query","connection_id":"demo","access":access});
            let outcomes: &[&str] = match expected {
                Allow => {
                    assert_eq!(reply["result"]["isError"], false, "{context} {reply}");
                    let (granted, original) = calls.next().expect("missing dispatch");
                    assert_eq!(granted, access, "{context}");
                    assert!(original == sql, "changed SQL in {context}");
                    &["executing", "ok"]
                }
                Deny(reason) => {
                    assert_eq!(reply["result"], json!({
                        "isError":true,"content":[{"type":"text","text":reason}]
                    }), "{context}");
                    &[reason]
                }
                Invalid(reason) => {
                    assert_eq!(reply["error"], json!({
                        "code":-32602,"message":"Invalid params"
                    }), "{context}");
                    event = json!({"tool":"run_query","connection_id":null,"access":null,
                                   "field":"sql","reason":reason});
                    &["invalid_params"]
                }
            };
            for outcome in outcomes {
                let actual = events.next().unwrap();
                assert!(actual["timestamp_ms"].is_u64());
                event["timestamp_ms"] = actual["timestamp_ms"].clone();
                event["outcome"] = json!(outcome);
                assert_eq!(actual, event, "{context}");
            }
        }
        assert!(replies.next().is_none());
        assert!(events.next().is_none());
        assert!(calls.next().is_none());
    }
}

fn matrix(cases: &[Case<'_>]) {
    for driver in [Driver::Mysql, Driver::Postgres, Driver::Sqlite] {
        check(driver, cases);
    }
}

#[test]
fn comments_and_literals_cannot_supply_or_remove_set_operands() {
    matrix(&[
        ("SeLeCt\tDiStInCt/**/-- 'value'\r\n;", UNSUPPORTED, UNSUPPORTED),
        ("SELECT ALL ((/* FROM */))", UNSUPPORTED, UNSUPPORTED),
        ("WITH c AS (SELECT ALL /* 1 */) SELECT * FROM c", UNSUPPORTED, UNSUPPORTED),
        ("SELECT 1 uNiOn/**/ALL -- SELECT 2\n;", UNSUPPORTED, UNSUPPORTED),
        ("SELECT (SELECT 1 EXCEPT /* SELECT 2 */)", UNSUPPORTED, UNSUPPORTED),
        ("SELECT 1 INTERSECT\x0bDISTINCT ((/**/))", UNSUPPORTED, UNSUPPORTED),
        ("SELECT 1 UNION ALL UNION SELECT 2", UNSUPPORTED, UNSUPPORTED),
        ("INSERT INTO t SELECT 1 UNION /* 2 */", READ_ONLY, UNSUPPORTED),
        ("SELECT DISTINCT 'UNION; SELECT' EXCEPT SELECT ALL ''", Allow, Allow),
        ("SELECT ALL (SELECT 'EXCEPT') UNION /* ; */ (SELECT 2)", Allow, Allow),
        ("SELECT t.except, t.union, t.intersect FROM t", Allow, Allow),
    ]);
}

#[test]
fn values_ctes_require_rows_and_a_separator_before_another_query() {
    matrix(&[
        ("WITH a AS (VALUES (/* 1 */)) SELECT * FROM a", UNSUPPORTED, UNSUPPORTED),
        ("WITH a AS (VALUES (1), ((/**/))) SELECT 1", UNSUPPORTED, UNSUPPORTED),
        ("WITH a AS (VALUES (1) /* UNION */ VALUES (2)) SELECT 1", UNSUPPORTED, UNSUPPORTED),
        ("WITH a AS (VALUES (1) /* UNION */ SeLeCt 2) SELECT 1", UNSUPPORTED, UNSUPPORTED),
        ("WITH a AS (SELECT 1 UNION ALL VALUES (/**/)) SELECT 1", UNSUPPORTED, UNSUPPORTED),
        ("SELECT (WITH c AS (VALUES (1) EXCEPT) SELECT 1)", UNSUPPORTED, UNSUPPORTED),
        ("WITH c AS (VALUES ('SELECT'), ((SELECT 'UPDATE'))) SELECT * FROM c", Allow, Allow),
        ("WITH c AS (VALUES (1) UNION ALL SELECT 2) SELECT * FROM c", Allow, Allow),
        ("WITH c AS (SELECT 1 UNION VALUES (2), (3)) SELECT * FROM c", Allow, Allow),
    ]);
    check(Driver::Mysql, &[
        ("WITH c AS (VALUES ROW(1), ROW(2)) SELECT * FROM c", Allow, Allow),
        ("INSERT INTO t VALUES ()", READ_ONLY, Allow),
    ]);
}

#[test]
fn direct_writes_cannot_append_an_unrelated_query_at_the_same_depth() {
    matrix(&[
        ("uPdAtE t SET x=1 WHERE id=2 /**/ SeLeCt 3", READ_ONLY, UNSUPPORTED),
        ("DELETE FROM t WHERE id IN (SELECT 1) -- ;\nSELECT 2", READ_ONLY, UNSUPPORTED),
        ("INSERT INTO t(v) VALUES (';') /**/ SELECT 2", READ_ONLY, UNSUPPORTED),
        ("INSERT INTO t SET x=(SELECT 1) SELECT 2", READ_ONLY, UNSUPPORTED),
        ("UPDATE t SET x=(SELECT 1) WHERE t.select=2 RETURNING (SELECT 3)", READ_ONLY, Allow),
        ("DELETE FROM t WHERE id=(SELECT 1 UNION SELECT 2)", READ_ONLY, Allow),
        ("INSERT INTO t(v) SELECT (SELECT 1) EXCEPT SELECT 2", READ_ONLY, Allow),
        ("INSERT INTO t(v) VALUES ((SELECT 1)), (2)", READ_ONLY, Allow),
    ]);
}

#[test]
fn nested_values_and_recursive_branches_do_not_authorize_writes() {
    matrix(&[
        ("WiTh/**/ReCuRsIvE a(v) AS (VALUES (1) UNION ALL \
          SELECT (WITH b AS (DeLeTe FROM t WHERE id=1 RETURNING v) SELECT v FROM b)) \
          SELECT * FROM a", UNSUPPORTED, UNSUPPORTED),
        ("SELECT (WITH a AS (VALUES ((WITH b AS (UPDATE t SET v=1 RETURNING v) \
          SELECT v FROM b))) SELECT * FROM a)", UNSUPPORTED, UNSUPPORTED),
        ("INSERT INTO t(v) WITH a AS (VALUES ((WITH b AS (SELECT 1) \
          InSeRt INTO u SELECT * FROM b))) SELECT * FROM a", READ_ONLY, UNSUPPORTED),
        ("WITH a AS (VALUES (1)), b AS ((TrUnCaTe/**/t)) SELECT * FROM a",
         DESTRUCTIVE, DESTRUCTIVE),
        ("WITH a(v) AS (VALUES ('DELETE;'), ('it''s /* UPDATE */')) \
          SELECT v FROM a UNION ALL SELECT 'INSERT' /* DROP; */", Allow, Allow),
        ("UPDATE t SET v='UNION SELECT' /* WHERE id=1 */ RETURNING (SELECT 'WHERE')",
         READ_ONLY, Deny("missing_where")),
    ]);
}

#[test]
fn only_real_terminators_take_priority_over_incomplete_queries_and_calls() {
    matrix(&[
        ("SELECT DISTINCT /* ; */; -- UNION ALL\n /**/ ((SELECT 1))", MULTIPLE, MULTIPLE),
        ("INSERT INTO t SELECT 1 EXCEPT ; /* SELECT 2 */ ;", MULTIPLE, MULTIPLE),
        ("WITH a AS (VALUES (';')) SELECT * FROM a; -- ;\r\n/**/dRoP TABLE t",
         MULTIPLE, MULTIPLE),
        ("SELECT 'x''; SELECT 2' UNION SELECT '/* ; */'; /* ; */ -- ;", Allow, Allow),
    ]);
    check(Driver::Mysql, &[
        ("SELECT 1 UNION # SELECT 2; \r\nALL SELECT 2; # ;", Allow, Allow),
        ("SELECT 1 UNION # SELECT 2; \r\nALL SELECT 2; # ;\nSELECT 3", MULTIPLE, MULTIPLE),
    ]);
    check(Driver::Postgres, &[
        ("SELECT 1 EXCEPT -- ;\rSELECT 2; -- ;\rSELECT 3", MULTIPLE, MULTIPLE),
    ]);
    check(Driver::Sqlite, &[
        ("SELECT [;EXCEPT] FROM [;DROP]; -- ;\rSELECT 3", Allow, Allow),
    ]);
}

#[test]
fn empty_and_overlong_text_are_rejected_before_policy_even_with_complex_tails() {
    let blank = format!("{}\t", "\u{3000}".repeat((LIMIT - 1) / 3));
    let comment = format!("/*{}*/", "界".repeat((LIMIT - 4) / 3));
    let tail = "*/SeLeCt 1/**/UNION ALL";
    let exact = format!("/*{}{tail}", " ".repeat(LIMIT - 2 - tail.len()));
    for sql in [&blank, &comment, &exact] {
        assert_eq!(sql.len(), LIMIT);
    }
    let invalid = Invalid("invalid_value");
    let long = Invalid("too_long");
    matrix(&[
        (&blank, invalid, invalid),
        (&format!("{blank}\n"), long, long),
        (&comment, UNSUPPORTED, UNSUPPORTED),
        (&format!("{comment};"), long, long),
        (&exact, UNSUPPORTED, UNSUPPORTED),
        (&format!("{exact} SELECT 2"), long, long),
        ("SELECT 'after rejection'", Allow, Allow),
    ]);
}

#[test]
fn dangerous_calls_match_whole_names_only_across_all_drivers() {
    for name in [
        "edit", "fsdir", "fts3_tokenizer",
        "pg_ls_logdir", "pg_ls_waldir", "pg_ls_tmpdir", "pg_ls_archive_statusdir",
        "pg_ls_logicalmapdir", "pg_ls_logicalsnapdir", "pg_ls_replslotdir",
        "lo_create", "lo_creat", "lo_from_bytea", "lo_put", "lo_unlink", "lowrite",
        "lo_truncate", "lo_truncate64",
        "master_pos_wait", "source_pos_wait", "wait_for_executed_gtid_set",
        "wait_until_sql_thread_after_gtids", "service_get_read_locks",
        "service_get_write_locks", "service_release_locks",
        "dblink_cancel_query", "query_to_xml", "query_to_xmlschema", "query_to_xml_and_xmlschema",
        "pg_rotate_logfile", "pg_logical_emit_message", "pg_create_restore_point",
        "pg_switch_wal", "pg_switch_xlog", "pg_wal_replay_pause", "pg_wal_replay_resume",
        "pg_promote", "pg_backup_start", "pg_backup_stop", "pg_start_backup", "pg_stop_backup",
        "pg_create_physical_replication_slot", "pg_create_logical_replication_slot",
        "pg_copy_physical_replication_slot", "pg_copy_logical_replication_slot",
        "pg_replication_slot_advance", "pg_drop_replication_slot",
    ] {
        matrix(&[
            (&format!("SELECT fixture.{name}/**/\t(0)"), UNSUPPORTED, UNSUPPORTED),
            (&format!("SELECT t.{name}, '{name}(0)', {name}_count(1) AS {name} FROM t \
                       /* {name}(); */"), Allow, Allow),
        ]);
    }
}

#[test]
fn dialect_quotes_and_comments_keep_the_call_boundary() {
    check(Driver::Postgres, &[
        ("SELECT pg_catalog.\"Lo_PuT\" -- '\r\x0c(1,0,'x')", UNSUPPORTED, UNSUPPORTED),
        ("SELECT \"Lo_PuT\"::text, 'pg_switch_wal()' FROM t", Allow, Allow),
    ]);
    check(Driver::Mysql, &[
        ("SELECT `SoUrCe_PoS_WaIt` # ( ;\r\n/**/('demo',0)", UNSUPPORTED, UNSUPPORTED),
        ("SELECT `SoUrCe_PoS_WaIt` FROM t # (0)", Allow, Allow),
    ]);
    check(Driver::Sqlite, &[
        ("WITH c AS (VALUES ([EdIt]\x0b/* ) */('x'))) SELECT * FROM c", UNSUPPORTED, UNSUPPORTED),
        ("SELECT [EdIt], [FsDiR] FROM [demo] -- (0)", Allow, Allow),
    ]);
}

#[test]
fn calls_inside_ctes_set_branches_and_write_expressions_keep_denial_priority() {
    matrix(&[
        ("WITH c AS (VALUES (1) UNION SELECT Lo_UnLiNk (1)) SELECT * FROM c",
         UNSUPPORTED, UNSUPPORTED),
        ("SELECT 1 EXCEPT (WITH c AS (SELECT 1) SELECT Pg_SwItCh_WaL())",
         UNSUPPORTED, UNSUPPORTED),
        ("INSERT INTO t VALUES ((SELECT pg_ls_logdir()))", READ_ONLY, UNSUPPORTED),
        ("UPDATE t SET x=1 WHERE id=2 RETURNING Lo_CrEaTe(0)", READ_ONLY, UNSUPPORTED),
        ("DELETE FROM t WHERE id=1 AND master_pos_wait('demo',1)=0", READ_ONLY, UNSUPPORTED),
        ("SELECT query_to_xml('SELECT 1',true,false,''); /* ; */ SELECT 2", MULTIPLE, MULTIPLE),
        ("UPDATE t SET x='lo_create(0)' WHERE id=1 RETURNING 'lo_unlink(1)'", READ_ONLY, Allow),
    ]);
}

#[test]
fn final_call_parentheses_at_the_limit_are_scanned_and_not_truncated() {
    let prefix = "WITH c AS (SELECT Pg_SwItCh_WaL/*";
    let suffix = "*/) SELECT * FROM c";
    let padding = " ".repeat(LIMIT - prefix.len() - suffix.len() - 2);
    let call = format!("{prefix}{padding}*/()) SELECT * FROM c");
    let column = format!("{prefix}{padding}  {suffix}");
    assert_eq!(call.len(), LIMIT);
    assert_eq!(column.len(), LIMIT);
    let long = Invalid("too_long");
    matrix(&[
        (&call, UNSUPPORTED, UNSUPPORTED),
        (&format!("{call};"), long, long),
        (&column, Allow, Allow),
    ]);
}

#[test]
fn only_unqualified_set_operators_join_queries_at_the_same_depth() {
    matrix(&[
        ("SELECT t.union/**/SELECT 2", UNSUPPORTED, UNSUPPORTED),
        ("SELECT t.except ALL SELECT 2", UNSUPPORTED, UNSUPPORTED),
        ("SELECT 1 UNION ALL (SELECT 2) SELECT 3", UNSUPPORTED, UNSUPPORTED),
        ("SELECT 1 EXCEPT ALL ((VALUES (/* empty */)))", UNSUPPORTED, UNSUPPORTED),
        ("SELECT 1 UNION ALL /* SELECT */ 'SELECT 2'", UNSUPPORTED, UNSUPPORTED),
        ("SELECT 1 INTERSECT ((/* SELECT */ 'SELECT 2'))", UNSUPPORTED, UNSUPPORTED),
        ("SELECT 1 EXCEPT TABLE /* t */", UNSUPPORTED, UNSUPPORTED),
        ("SELECT t.union FROM t UNION DISTINCT SELECT t.intersect FROM t", Allow, Allow),
        ("SELECT 1 UNION (VALUES (2)) INTERSECT (SELECT 3)", Allow, Allow),
        ("SELECT 1 UNION ((SELECT 2) EXCEPT (SELECT 3))", Allow, Allow),
        ("SELECT 1 UNION (WITH c AS (SELECT 2) SELECT * FROM c)", Allow, Allow),
    ]);
    check(Driver::Postgres, &[
        ("SELECT DISTINCT ON (id) id FROM t UNION TABLE u", Allow, Allow),
        ("INSERT INTO t(v) WITH c AS (SELECT 1) \
          SELECT CAST(v AS TIMESTAMP WITH TIME ZONE) FROM c", READ_ONLY, Allow),
    ]);
}

#[test]
fn long_values_chains_check_the_last_branch_at_the_byte_limit() {
    let prefix = "WITH c AS (VALUES (1)";
    let arm = " UNION ALL VALUES (2)";
    let suffix = ") SELECT * FROM c";
    let chain = |end: &str| {
        let budget = LIMIT - prefix.len() - suffix.len() - end.len();
        let branches = arm.repeat(budget / arm.len());
        let padding = " ".repeat(budget % arm.len());
        let sql = format!("{prefix}{branches}{padding}{end}{suffix}");
        assert_eq!(sql.len(), LIMIT);
        sql
    };
    check(Driver::Postgres, &[
        (&chain(" UNION ALL VALUES ()"), UNSUPPORTED, UNSUPPORTED),
        (&chain(" UNION ALL VALUES (3) SELECT 4"), UNSUPPORTED, UNSUPPORTED),
        (&chain(" UNION ALL VALUES (3)"), Allow, Allow),
    ]);
}

#[test]
fn deeply_grouped_set_operands_keep_quotes_opaque_at_the_limit() {
    let prefix = "SELECT 1 UNION ALL ";
    let wrap = |operand: &str| {
        let budget = LIMIT - prefix.len() - operand.len();
        let open = "(".repeat(budget / 2);
        let close = ")".repeat(budget / 2);
        let pad = " ".repeat(budget % 2);
        let sql = format!("{prefix}{pad}{open}{operand}{close}");
        assert_eq!(sql.len(), LIMIT);
        sql
    };
    check(Driver::Postgres, &[
        (&wrap("'SELECT 2'"), UNSUPPORTED, UNSUPPORTED),
        (&wrap("SELECT 'DELETE;'"), Allow, Allow),
    ]);
}
