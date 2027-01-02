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
fn quoted_comment_markers_and_real_terminators_keep_different_priorities() {
    matrix(&[
        ("SELECT '/*;*/''--', '*/;/*' /* ' ( ; */; -- /* ' ;\n/**/((SELECT 2))", MULTI, MULTI),
        ("WITH c AS (DELETE FROM t RETURNING ';') SELECT * FROM c; /* ) ; */ ;", MULTI, MULTI),
        ("UPDATE t SET v=';/*WHERE*/' -- WHERE ;\n;/**/-- ;\n(SELECT 'x')", MULTI, MULTI),
        ("SELECT '/*;*/''--', '*/;/*' /* ' ( ; */; -- /* ' ;\n/**/", OK, OK),
        ("SELECT '/*+ ; */', '/*M! ; */', '/*T! ; */' -- /*! ; */", OK, OK),
    ]);
}

#[test]
fn a_parenthesized_query_cannot_follow_a_completed_expression_directly() {
    matrix(&[
        ("SELECT 1 /**/ ((SELECT 2))", BLOCK, BLOCK),
        ("SELECT (SELECT 'UNION') /* ; */ (WITH c AS (SELECT 2) SELECT * FROM c)", BLOCK, BLOCK),
        ("SELECT 'UNION ALL' -- ;\n(SELECT 2)", BLOCK, BLOCK),
        ("UPDATE t SET v=3 WHERE id=2 /**/ (SELECT 1)", RO, BLOCK),
        ("DELETE FROM t WHERE id IN (1,2) /* ; */ ((SELECT 1))", RO, BLOCK),
        ("INSERT INTO t VALUES (1) /* ; */ (SELECT 2)", RO, BLOCK),
        ("SELECT (SELECT 1), (SELECT 2) UNION ALL ((SELECT 3))", OK, OK),
        ("SELECT coalesce((SELECT 1), 0), 1 + ((SELECT 2))", OK, OK),
        ("INSERT INTO t(v) (SELECT 1)", RO, OK),
    ]);
    session(Driver::Postgres, &[
        ("SELECT DISTINCT ON (id) (SELECT 1) FROM t", OK, OK),
        (r#"SELECT "demo"((SELECT 1)), ARRAY(SELECT id FROM t)"#, OK, OK),
        (r#"SELECT "demo"(table_col), "f"(t.values) FROM t"#, OK, OK),
        ("SELECT DISTINCT ON (id) /* projection */", BLOCK, BLOCK),
    ]);
}

#[test]
fn grouped_set_arms_and_values_rows_need_a_real_separator() {
    matrix(&[
        ("SELECT 1 UNION (SELECT 2) -- UNION\n ((SELECT 3))", BLOCK, BLOCK),
        ("WITH c AS (VALUES ('UNION') /* UNION */ (SELECT 2)) SELECT * FROM c", BLOCK, BLOCK),
        ("SELECT 1 EXCEPT VALUES (2) /* ; */ (VALUES (3))", BLOCK, BLOCK),
        ("WITH c AS (VALUES ((SELECT 1)), (2)) (SELECT * FROM c)", OK, OK),
        ("SELECT 1 EXCEPT ((SELECT 2) UNION ALL (SELECT 3))", OK, OK),
    ]);
}

#[test]
fn grouped_insert_sources_are_distinct_from_target_column_lists() {
    matrix(&[
        ("INSERT INTO t(v) ((SELECT 1)) /* UNION */ (SELECT 2)", RO, BLOCK),
        ("INSERT INTO t (WITH c AS (SELECT 1) SELECT * FROM c) -- ;\nSELECT 2", RO, BLOCK),
        ("INSERT INTO t(v) (VALUES (1)) /* ; */ TABLE u", RO, BLOCK),
        ("INSERT INTO t(v) ((SELECT 1)) UNION (SELECT 2)", RO, OK),
        (r#"INSERT INTO t("SELECT") (WITH c AS (SELECT 1) SELECT * FROM c)"#, RO, OK),
        ("INSERT INTO t(v) (SELECT 1); /* ; */ (SELECT 2)", MULTI, MULTI),
    ]);
}

#[test]
fn writes_in_later_ctes_and_conflict_clauses_stay_out_of_read_sources() {
    matrix(&[
        ("WITH seed AS (VALUES (1)), changed AS (INSERT INTO t SELECT * FROM seed \
          ON CONFLICT DO NOTHING RETURNING id) SELECT * FROM changed", BLOCK, BLOCK),
        ("WITH a AS (SELECT 'RETURNING') /* SELECT */ DELETE FROM ONLY t \
          WHERE CURRENT OF cur RETURNING id", BLOCK, BLOCK),
        ("INSERT INTO t(v) WITH a AS (SELECT 1), b AS MATERIALIZED \
          (UPDATE ONLY u SET (k,v)=(1,2) RETURNING v) SELECT * FROM b", RO, BLOCK),
        ("UPDATE t SET v=2 WHERE id=3 RETURNING (WITH a AS (SELECT 1), b AS \
          (INSERT INTO u DEFAULT VALUES RETURNING v) SELECT v FROM b)", RO, BLOCK),
        ("WITH seed AS (VALUES ('ON CONFLICT DO UPDATE')), changed AS \
          (SELECT 'INSERT INTO t' FROM seed) SELECT * FROM changed", OK, OK),
    ]);
}

#[test]
fn joins_partitions_and_row_assignments_do_not_filter_the_write() {
    session(Driver::Mysql, &[
        ("DELETE QUICK a.* FROM a PARTITION(p) JOIN b ON a.id=b.id AND b.k='WHERE' # WHERE",
         RO, MISSING),
        ("UPDATE t PARTITION(p) AS a JOIN u ON a.k=u.k SET a.v=IF(u.id=2,'WHERE',';')",
         RO, MISSING),
        ("UPDATE t PARTITION(p) AS a SET a.v=2 WHERE a.id=1", RO, OK),
    ]);
    session(Driver::Postgres, &[
        ("UPDATE ONLY (t) AS a SET (k,v)=ROW(1,(SELECT v FROM u WHERE id=2)) \
          FROM u RETURNING a.*", RO, MISSING),
        ("DELETE FROM ONLY (t) AS a USING LATERAL (SELECT * FROM u WHERE k=2) b", RO, MISSING),
        ("UPDATE ONLY (t) SET (k,v)=ROW(1,2) WHERE CURRENT OF cur", RO, OK),
    ]);
    session(Driver::Sqlite, &[
        ("UPDATE OR FAIL t NOT INDEXED SET (k,v)=(1,'WHERE') RETURNING [WHERE]", RO, MISSING),
        ("DELETE FROM t INDEXED BY [where] RETURNING CASE WHEN id=1 THEN 'WHERE' END", RO, MISSING),
    ]);
}

#[test]
fn a_filter_cannot_complete_a_missing_target_or_assignment() {
    matrix(&[
        ("UPDATE t SET v= -- 1\n WHERE id=1", RO, MISSING),
        ("UPDATE t SET v /* = 1 */ WHERE id=1", RO, MISSING),
        ("UPDATE t SET v=(/**/) WHERE id=1", RO, MISSING),
        ("UPDATE t SET v=1, /* k=2 */ WHERE id=1", RO, MISSING),
        ("UPDATE t SET (/**/)=1 WHERE id=1", RO, MISSING),
        ("DELETE FROM (/**/) WHERE id=1", RO, MISSING),
        ("UPDATE t SET (k,v)=(SELECT k,v FROM u WHERE k=1) WHERE id=2", RO, OK),
        ("UPDATE t SET v=coalesce(k,1), k=2 WHERE id=1", RO, OK),
    ]);
    session(Driver::Postgres, &[
        ("DELETE FROM ONLY /* t */ WHERE id=1", RO, MISSING),
        ("DELETE FROM t USING /* u */ WHERE id=1", RO, MISSING),
        ("UPDATE t SET v=2 FROM /* u */ WHERE id=1", RO, MISSING),
        ("UPDATE t SET v=a IS DISTINCT FROM b, k= /* 1 */ WHERE id=2", RO, MISSING),
        ("UPDATE t SET v=a IS NOT DISTINCT FROM b, k=1 WHERE id=2", RO, OK),
        ("DELETE FROM ONLY (t) USING u WHERE t.id=u.id", RO, OK),
    ]);
}

#[test]
fn incomplete_comparisons_and_empty_membership_lists_are_missing_filters() {
    matrix(&[
        ("DELETE FROM t WHERE id <> /* 3 */ RETURNING id", RO, MISSING),
        ("UPDATE t SET v=2 WHERE (id=2 OR (enabled IS /**/))", RO, MISSING),
        ("DELETE FROM t WHERE id NOT IN (/* 1,2 */)", RO, MISSING),
        ("UPDATE t SET v=1 WHERE id=2 OR k IN ((/**/)) ORDER BY id", RO, MISSING),
        ("DELETE FROM t WHERE id=(/**/) RETURNING id", RO, MISSING),
        ("DELETE FROM t WHERE id=1 AND (/**/)", RO, MISSING),
        ("DELETE FROM t WHERE label LIKE -- 'x'\n LIMIT 1", RO, MISSING),
        ("DELETE FROM t WHERE id=2 WHERE id=3", RO, MISSING),
        ("DELETE FROM t WHERE id NOT IN (1,2) AND label LIKE 'x%'", RO, OK),
        ("UPDATE t SET v=1 WHERE active() OR t.is", RO, OK),
        ("UPDATE t SET v=1 WHERE id IN (SELECT id FROM u WHERE k IS NOT NULL)", RO, OK),
    ]);
}

#[test]
fn literal_identities_include_null_safe_comparisons_only_on_whole_branches() {
    matrix(&[
        ("UPDATE t SET v=1 WHERE ((TRUE) IS TRUE)", RO, BLOCK),
        ("DELETE FROM t WHERE id=3 OR ((FALSE) = FALSE)", RO, BLOCK),
        ("UPDATE t SET v=2 WHERE NULL IS NULL RETURNING id", RO, BLOCK),
        ("DELETE FROM t WHERE id=1 OR ((+0007) IS NOT DISTINCT FROM (7))", RO, BLOCK),
        ("DELETE FROM t WHERE id IS NULL OR enabled IS TRUE", RO, OK),
        ("UPDATE t SET v=2 WHERE (TRUE IS TRUE OR k=2) AND id=1", RO, OK),
        ("DELETE FROM t WHERE NULL = NULL OR id IS NOT DISTINCT FROM 7", RO, OK),
        ("DELETE FROM t WHERE v='FALSE=FALSE' OR ((+7) IS NOT DISTINCT FROM (8))", RO, OK),
    ]);
    session(Driver::Mysql, &[
        ("DELETE FROM t WHERE id=2 OR (001 <=> (+1))", RO, BLOCK),
        ("DELETE FROM t WHERE id <=> 1", RO, OK),
    ]);
}

#[test]
fn statistics_resets_and_server_actions_match_exact_mixed_case_call_names() {
    for name in [
        "pg_stat_reset", "pg_stat_reset_shared", "pg_stat_reset_single_table_counters",
        "pg_stat_reset_single_function_counters", "pg_stat_reset_slru",
        "pg_stat_reset_replication_slot", "pg_stat_reset_subscription",
        "pg_stat_statements_reset", "pg_file_sync", "pg_log_backend_memory_contexts",
    ] {
        let mixed: String = name.chars().enumerate().map(|(i, ch)| {
            if i % 2 == 1 { ch.to_ascii_uppercase() } else { ch }
        }).collect();
        matrix(&[
            (&format!("SELECT fixture.{name} /* ( */ ()"), BLOCK, BLOCK),
            (&format!("WITH c AS (SELECT \"fixture\".\"{mixed}\" -- ;\n()) SELECT * FROM c"),
             BLOCK, BLOCK),
            (&format!("SELECT t.{mixed}, '{name}()', {name}_count() AS \"{name}\" FROM t \
                       /* {name}() */"), OK, OK),
        ]);
    }
}

#[test]
fn call_context_preserves_write_and_multi_statement_priorities() {
    session(Driver::Sqlite, &[
        ("INSERT INTO t VALUES ([Pg_StAt_ReSeT] /* ) */ ())", RO, BLOCK),
        ("SELECT [Pg_StAt_ReSeT] /* () */ FROM t", OK, OK),
    ]);
    session(Driver::Mysql, &[
        ("UPDATE t SET v=`Pg_FiLe_SyNc` # ;\n('demo') WHERE id=2", RO, BLOCK),
        ("SELECT `Pg_FiLe_SyNc` # ()\n('demo'); /**/ SELECT 2", MULTI, MULTI),
    ]);
    session(Driver::Postgres, &[
        (r#"DELETE FROM t WHERE id=2 RETURNING pg_catalog."Pg_StAt_ReSeT"()"#, RO, BLOCK),
        ("SELECT pg_stat_reset(); -- ;\rSELECT 2", MULTI, MULTI),
    ]);
}

#[test]
fn last_insert_id_only_changes_session_state_with_an_argument() {
    session(Driver::Mysql, &[
        ("SELECT LaSt_InSeRt_Id /* () */ (0)", BLOCK, BLOCK),
        ("SELECT `LaSt_InSeRt_Id` # ;\n ((SELECT 1))", BLOCK, BLOCK),
        ("INSERT INTO t(v) VALUES (last_insert_id(''))", RO, BLOCK),
        ("SELECT LAST_INSERT_ID( /* 1 */ ), last_insert_id_count(1)", OK, OK),
        ("SELECT t.last_insert_id, 'LAST_INSERT_ID(1)' FROM t", OK, OK),
    ]);
}

#[test]
fn adjacent_and_scalar_queries_at_the_byte_limit_are_checked_iteratively() {
    let nested = |prefix: &str| {
        let query = "SELECT '分号;'";
        let budget = LIMIT - prefix.len() - query.len();
        let depth = budget / 2;
        let padding = " ".repeat(budget % 2);
        let sql = format!("{prefix}{padding}{}{query}{}", "(".repeat(depth), ")".repeat(depth));
        assert_eq!(sql.len(), LIMIT);
        sql
    };
    session(Driver::Postgres, &[
        (&nested("SELECT 1 /* ; */"), BLOCK, BLOCK),
        (&nested("SELECT 1 + "), OK, OK),
        (&nested("INSERT INTO t(v) (SELECT 1) /**/"), RO, BLOCK),
        (&nested("INSERT INTO t(v) "), RO, OK),
    ]);
}

#[test]
fn the_final_assignment_and_filter_still_matter_at_the_byte_limit() {
    let update = |tail: &str| {
        let prefix = "UPDATE t SET ";
        let item = "v=1,";
        let budget = LIMIT - prefix.len() - tail.len();
        let list = item.repeat(budget / item.len());
        let padding = " ".repeat(budget % item.len());
        let sql = format!("{prefix}{list}{padding}{tail}");
        assert_eq!(sql.len(), LIMIT);
        sql
    };
    session(Driver::Sqlite, &[
        (&update("k=/**/ WHERE id=2"), RO, MISSING),
        (&update("k=2 WHERE id NOT IN (/**/)"), RO, MISSING),
        (&update("k=2 WHERE id=2 OR (NULL IS NULL)"), RO, BLOCK),
        (&update("k=2 WHERE id=2"), RO, OK),
    ]);
}
