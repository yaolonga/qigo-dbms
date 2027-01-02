//! The only execution here is recording the SQL delivered by run_query.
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

struct Fixture<'a> {
    profile: &'a Profile,
    access: Access,
    calls: &'a mut Vec<String>,
}

impl Executor for Fixture<'_> {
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
            panic!("unexpected request");
        };
        self.calls.push(sql);
        Ok(Response::Grid(Grid::default()))
    }
}

fn messages(bytes: &[u8]) -> impl Iterator<Item = Value> + '_ {
    serde_json::Deserializer::from_slice(bytes).into_iter().map(Result::unwrap)
}

// SQL, expected read-only outcome, expected read-write outcome.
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
        "jsonrpc":"2.0", "id":0, "method":"initialize",
        "params":{"protocolVersion":"2025-11-25","capabilities":{},
                  "clientInfo":{"name":"fixture","version":"1"}}
    });
    let ready = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
    let mut input = format!("{init}\n{ready}\n");
    for (i, (sql, ..)) in cases.iter().enumerate() {
        let call = json!({
            "jsonrpc":"2.0", "id":i+1, "method":"tools/call",
            "params":{"name":"run_query","arguments":{"connection_id":"demo","sql":sql}}
        });
        writeln!(input, "{call}").unwrap();
    }
    for access in [Access::ReadOnly, Access::ReadWrite] {
        let (mut calls, mut audit, mut output) = (Vec::new(), Vec::new(), Vec::new());
        let fixture = Fixture { profile: &profile, access, calls: &mut calls };
        let mut server = Server::new(fixture, &mut audit);
        server.grant(&profile, access).unwrap();
        server.serve(input.as_bytes(), &mut output).unwrap();

        let mut replies = messages(&output);
        let mut events = messages(&audit);
        let mut calls = calls.into_iter();
        assert_eq!(replies.next().unwrap()["id"], 0);
        for (i, &(sql, ro, rw)) in cases.iter().enumerate() {
            let expected = if access == Access::ReadOnly { ro } else { rw };
            let context = format!("{driver:?} {access:?} #{i} {expected}");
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
                    "timestamp_ms":event["timestamp_ms"], "tool":"run_query",
                    "connection_id":"demo", "access":access, "outcome":outcome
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
fn doubled_delimiters_and_adjacent_comments_leave_only_real_terminators() {
    matrix(&[
        ("SELECT 'a'';/*', '*/''--';/**//* ; */-- ;\r\nWITH c AS (SELECT 1) SELECT 2",
         MULTI, MULTI),
        ("DELETE FROM t /* WHERE ';' */;-- ';'\n/**/;/**/", MULTI, MULTI),
        ("UPDATE t SET v=';'' WHERE id=1' /* ; */; -- WHERE id=2", RO, MISSING),
        ("SELECT 1 /* ; */ DROP TABLE t", "destructive_sql", "destructive_sql"),
        (r#"SELECT "a"";--", '/*'';*/', 'it''s ;' /* -- ' */;/**/-- ;"#, OK, OK),
    ]);
    session(Driver::Mysql, &[
        ("SELECT `a``;#` # ';'\r\n; /**/# ;\n/**/TRUNCATE t", MULTI, MULTI),
        ("SELECT `a``;#`; # '/*\r; DELETE FROM t", OK, OK),
    ]);
}

#[test]
fn a_grouped_cte_main_query_cannot_start_a_second_statement_without_a_separator() {
    matrix(&[
        ("SELECT 1 /* ; */ WiTh/**/c AS (SELECT 2) ((SELECT * FROM c))", BLOCK, BLOCK),
        ("SELECT (SELECT 1 WITH RECURSIVE c(v) AS (VALUES (2)) (SELECT v FROM c))",
         BLOCK, BLOCK),
        ("WITH a AS (VALUES (1) WITH b AS (SELECT 2) (SELECT 3)) SELECT * FROM a",
         BLOCK, BLOCK),
        ("DELETE FROM t WHERE id=1 WITH c AS (SELECT 2) (SELECT * FROM c)", RO, BLOCK),
        ("INSERT INTO t VALUES (1) WITH c AS (SELECT 2) (SELECT * FROM c)", RO, BLOCK),
        ("SELECT (WITH c AS (SELECT 'WITH ;') (SELECT * FROM c))", OK, OK),
        ("INSERT INTO t WITH c AS (VALUES (1)) (SELECT * FROM c)", RO, OK),
    ]);
    session(Driver::Postgres, &[
        ("SELECT CAST(v AS TIMESTAMP WITH TIME ZONE) FROM t FETCH FIRST 1 ROW WITH TIES",
         OK, OK),
        ("SELECT * FROM unnest(items) WITH ORDINALITY AS u(v,n)", OK, OK),
        ("SELECT 1 AS table FROM t", OK, OK),
    ]);
}

#[test]
fn values_and_table_query_heads_also_need_a_set_operator() {
    matrix(&[
        ("SELECT 1 /* UNION */ VaLuEs (2)", BLOCK, BLOCK),
        ("SELECT (SELECT 'UNION' TABLE demo)", BLOCK, BLOCK),
        ("SELECT 1 UNION ALL (SELECT 2) VALUES ROW(3)", BLOCK, BLOCK),
        ("WITH c AS (VALUES (1) TABLE demo) SELECT * FROM c", BLOCK, BLOCK),
        ("DELETE FROM t WHERE id=2 VALUES (3)", RO, BLOCK),
        ("UPDATE t SET v=1 WHERE id=2 TABLE demo", RO, BLOCK),
        ("SELECT t.values, t.table FROM t UNION ALL VALUES (2,3)", OK, OK),
        ("SELECT 1 UNION TABLE demo EXCEPT VALUES (2)", OK, OK),
        ("SELECT * FROM (VALUES (1), (2)) AS v(n)", OK, OK),
    ]);
}

#[test]
fn insert_sources_distinguish_rows_targets_and_identity_overrides() {
    session(Driver::Mysql, &[
        ("INSERT INTO t VALUE (1) /* ; */ SELECT 2", RO, BLOCK),
        ("INSERT INTO value(v) VALUES (1) /* ; */ SELECT 2", RO, BLOCK),
        ("INSERT IGNORE value(v) VALUE (1) /* ; */ SELECT 2", RO, BLOCK),
        ("INSERT INTO t VALUE (1)", RO, OK),
        ("INSERT INTO value(v) SELECT 1", RO, OK),
        ("INSERT IGNORE value(v) SELECT 1", RO, OK),
    ]);
    session(Driver::Postgres, &[
        ("INSERT INTO t TABLE u /* ; */ SELECT 1", RO, BLOCK),
        ("INSERT INTO t TABLE u UNION SELECT 1", RO, OK),
        ("INSERT INTO t OVERRIDING SYSTEM VALUE SELECT 1", RO, OK),
        ("INSERT INTO t OVERRIDING USER VALUE (SELECT 1)", RO, OK),
    ]);
}

#[test]
fn returning_and_set_operands_keep_cte_writes_out_of_read_queries() {
    matrix(&[
        ("SELECT 1 UNION ALL (WITH a AS (VALUES (1)), b AS NOT MATERIALIZED \
          (MeRgE INTO t USING a ON t.id=1 WHEN MATCHED THEN DO NOTHING RETURNING id) \
          SELECT id FROM b)", BLOCK, BLOCK),
        ("WITH a AS (SELECT 'SELECT') /* ; */ UPDATE OR REPLACE t SET x=2 WHERE id=1",
         BLOCK, BLOCK),
        ("DELETE FROM t WHERE id=1 RETURNING (WITH c AS (DELETE FROM u USING v \
          WHERE u.id=v.id RETURNING u.id) SELECT id FROM c)", RO, BLOCK),
        ("UPDATE t SET x=1 WHERE id=2 RETURNING (WITH a AS (VALUES ('MERGE INTO')) \
          SELECT * FROM a)", RO, OK),
        (r#"WITH "MERGE"("DELETE") AS (VALUES ('UPDATE OR REPLACE')) SELECT * FROM "MERGE""#,
         OK, OK),
    ]);
}

#[test]
fn joined_targets_and_returning_expressions_cannot_supply_an_outer_filter() {
    session(Driver::Mysql, &[
        ("DELETE LOW_PRIORITY QUICK IGNORE a,b FROM a JOIN b ON a.id=b.id # WHERE a.id=1",
         RO, MISSING),
        ("UPDATE LOW_PRIORITY IGNORE t JOIN (SELECT id FROM u WHERE k=1) u ON t.id=u.id \
          SET t.v='WHERE x=2' ORDER BY t.id LIMIT 1", RO, MISSING),
        ("DELETE a FROM a JOIN b ON a.id=b.id WHERE b.k=2", RO, OK),
    ]);
    session(Driver::Postgres, &[
        ("DELETE FROM ONLY t USING (WITH c AS (SELECT id FROM u WHERE v=1) SELECT * FROM c) c \
          RETURNING count(*) FILTER (WHERE t.id=c.id)", RO, MISSING),
        ("UPDATE ONLY t SET v=u.v FROM (SELECT v FROM u WHERE k=1) u RETURNING 'WHERE'",
         RO, MISSING),
        ("UPDATE ONLY t SET v=u.v FROM u WHERE t.id=u.id RETURNING t.id", RO, OK),
    ]);
    session(Driver::Sqlite, &[
        ("UPDATE OR IGNORE t INDEXED BY idx SET [WHERE]='x' RETURNING 'WHERE id=1'",
         RO, MISSING),
        ("DELETE FROM t NOT INDEXED ORDER BY (SELECT 1 WHERE id=2) LIMIT 1", RO, MISSING),
        ("UPDATE OR IGNORE t SET [WHERE]='x' WHERE [id]=1", RO, OK),
    ]);
}

#[test]
fn a_where_before_the_write_target_or_assignment_cannot_filter_rows() {
    matrix(&[
        ("UPDATE t /* SET v=1 */ WHERE id=1 SET v=2", RO, MISSING),
        ("UPDATE t JOIN (SELECT 'SET' FROM u) s ON t.k=s.k WHERE k=1", RO, MISSING),
        ("DELETE a WHERE a.id=1 FROM a JOIN b ON a.id=b.id", RO, MISSING),
        ("DELETE FROM /* t */ WHERE id=2", RO, MISSING),
        ("UPDATE t SET /* v=1 */ WHERE id=2", RO, MISSING),
        ("DELETE a FROM a JOIN b ON a.id=b.id WHERE a.id=1", RO, OK),
        ("UPDATE t SET (v,k)=(SELECT v,k FROM u WHERE id=1) WHERE t.id=2", RO, OK),
    ]);
}

#[test]
fn an_incomplete_filter_is_not_repaired_by_grouping_or_a_trailing_clause() {
    matrix(&[
        ("DELETE FROM t WHERE id=3 OR (k=4 OR (NOT /* id */)) RETURNING id", RO, MISSING),
        ("UPDATE t SET v=2 WHERE (id=1 OR /**/) OR k=2 LIMIT 1", RO, MISSING),
        ("DELETE FROM t WHERE id=1 AND /* k=3 */ ORDER BY id", RO, MISSING),
        ("UPDATE t SET v=2 WHERE (id= /* 2 */) RETURNING 'id=1'", RO, MISSING),
        ("DELETE FROM t WHERE id IS NOT /**/", RO, MISSING),
        ("DELETE FROM t WHERE id=1 OR (k=2 OR (NOT archived))", RO, OK),
        ("UPDATE t SET v=2 WHERE id BETWEEN 1 AND 3 AND flag IS NOT NULL", RO, OK),
    ]);
}

#[test]
fn nested_disjunctions_check_whole_branches_without_evaluating_subexpressions() {
    matrix(&[
        ("DELETE FROM t WHERE id=2 OR (k=4 OR ((TrUe)))", RO, BLOCK),
        ("UPDATE t SET v=1 WHERE ((id=2 OR (0/**/=0)) OR k=1) LIMIT 1", RO, BLOCK),
        ("DELETE FROM t WHERE (id=1 OR (k=2 OR 1=1)) AND tenant=3", RO, OK),
        ("DELETE FROM t WHERE NOT (k=4 OR TRUE)", RO, OK),
        ("DELETE FROM t WHERE id IN (SELECT id FROM u WHERE k=4 OR TRUE)", RO, OK),
        ("UPDATE t SET x=1 WHERE id=2 OR (k=1 AND (TRUE OR k=3))", RO, OK),
    ]);
}

#[test]
fn integer_identity_checks_ignore_operand_groups_and_decimal_padding() {
    matrix(&[
        ("UPDATE t SET v=1 WHERE (+001) RETURNING id", RO, BLOCK),
        ("DELETE FROM t WHERE ((+0042)) /* id */ = (42) LIMIT 1", RO, BLOCK),
        ("DELETE FROM t WHERE id=2 OR ((0) = ((000)))", RO, BLOCK),
        ("UPDATE t SET v=1 WHERE (+1)=((01)) AND id=1", RO, OK),
        ("DELETE FROM t WHERE ((+0042))=(41)", RO, OK),
        ("DELETE FROM t WHERE code='001' OR label='(42)=(42)'", RO, OK),
    ]);
    session(Driver::Sqlite, &[
        ("DELETE FROM t WHERE (1)==(+1)", RO, BLOCK),
        ("DELETE FROM t WHERE id==(+1)", RO, OK),
    ]);
}

#[test]
fn postgres_custom_unicode_escape_calls_are_ambiguous_but_columns_remain_data() {
    session(Driver::Postgres, &[
        (r#"SELECT pg_catalog.U&"pg!005fsleep" /* call */ UeScApE '!' (0)"#, BLOCK, BLOCK),
        (r#"SELECT U&"pg!005fsleep" UESCAPE E'!' /**/ (0)"#, BLOCK, BLOCK),
        ("SELECT (WITH c AS (SELECT U&\"Pg_SlEeP\" UESCAPE '#' -- ;\r(0)) SELECT * FROM c)",
         BLOCK, BLOCK),
        (r#"UPDATE t SET v=U&"next!0076al" UESCAPE '!' ('fixture') WHERE id=1"#, RO, BLOCK),
        (r#"SELECT U&"a!0062" UESCAPE '!' FROM t"#, OK, OK),
        (r#"SELECT 'U&"pg!005fsleep" UESCAPE ''!''(0)', "pG_sLeEp" FROM t"#, OK, OK),
        (r#"SELECT u & "flags", length('UESCAPE') FROM t"#, OK, OK),
        (r#"SELECT U&"pg_sleep" UESCAPE '!'(0); /* ; */ SELECT 2"#, MULTI, MULTI),
    ]);
}

#[test]
fn replication_and_version_token_changes_match_only_complete_call_names() {
    for name in [
        "pg_logical_slot_get_changes", "pg_logical_slot_get_binary_changes",
        "pg_replication_origin_create", "pg_replication_origin_drop",
        "pg_replication_origin_advance", "pg_replication_origin_session_setup",
        "pg_replication_origin_session_reset", "pg_replication_origin_xact_setup",
        "pg_replication_origin_xact_reset", "pg_sync_replication_slots",
        "version_tokens_set", "version_tokens_edit", "version_tokens_delete",
        "version_tokens_lock_shared", "version_tokens_lock_exclusive", "version_tokens_unlock",
    ] {
        let mixed: String = name.chars().enumerate().map(|(i, ch)| {
            if i % 2 == 0 { ch.to_ascii_uppercase() } else { ch }
        }).collect();
        matrix(&[
            (&format!("SELECT fixture.{name}/**/(0)"), BLOCK, BLOCK),
            (&format!("SELECT \"fixture\".\"{mixed}\" -- '('\n/**/(0)"), BLOCK, BLOCK),
            (&format!("SELECT t.{mixed}, '{name}()', {name}_count(1) AS \"{name}\" FROM t"),
             OK, OK),
        ]);
    }
}

#[test]
fn quoted_calls_in_write_expressions_preserve_access_and_statement_priority() {
    session(Driver::Mysql, &[
        ("INSERT INTO t(v) VALUES (`VeRsIoN_ToKeNs_EdIt` # ;\n ('demo'))", RO, BLOCK),
        ("SELECT `Version_Tokens_Unlock` # ;\n();/**/ SELECT 1", MULTI, MULTI),
        ("SELECT `Version_Tokens_Unlock` FROM t # ()", OK, OK),
    ]);
    session(Driver::Sqlite, &[
        ("DELETE FROM t WHERE id=2 RETURNING [Pg_SyNc_RePLiCatiOn_SlOtS]/**/()", RO, BLOCK),
        ("SELECT 'LoAd_ExTeNsIoN' /* identifier */ (0)", BLOCK, BLOCK),
        ("SELECT [Pg_SyNc_RePLiCatiOn_SlOtS], 'LoAd_ExTeNsIoN(0)' FROM t", OK, OK),
    ]);
}

#[test]
fn nested_or_chains_at_the_byte_limit_are_checked_iteratively() {
    let nested = |last: &str| {
        let prefix = "DELETE FROM t WHERE ";
        let branch = "k OR (";
        let budget = LIMIT - prefix.len() - last.len();
        let depth = budget / (branch.len() + 1);
        let padding = " ".repeat(budget % (branch.len() + 1));
        let sql = format!("{prefix}{padding}{}{last}{}", branch.repeat(depth), ")".repeat(depth));
        assert_eq!(sql.len(), LIMIT);
        sql
    };
    session(Driver::Postgres, &[
        (&nested("TRUE"), RO, BLOCK),
        (&nested("NOT /**/"), RO, MISSING),
        (&nested("k=2"), RO, OK),
    ]);
}

#[test]
fn long_integer_terms_and_left_nested_branches_remain_bounded() {
    let prefix = "UPDATE t SET v=1 WHERE ";
    let digits = "9".repeat((LIMIT - prefix.len() - 5) / 2);
    let identity = format!("{prefix}(0{digits})={digits} ");
    assert_eq!(identity.len(), LIMIT);
    let depth = (LIMIT - prefix.len() - 4) / 7;
    let deep = format!("{prefix}{}TRUE{}", "(".repeat(depth), " OR k)".repeat(depth));
    assert!(deep.len() <= LIMIT);
    session(Driver::Sqlite, &[
        (&identity, RO, BLOCK),
        (&deep, RO, BLOCK),
        ("UPDATE t SET v=1 WHERE k=2", RO, OK),
    ]);
}
