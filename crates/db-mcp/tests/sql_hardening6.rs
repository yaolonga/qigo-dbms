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
fn nested_query_sources_need_separators_even_inside_an_expression() {
    matrix(&[
        ("SELECT * FROM (VALUES (';') /* UNION */ SELECT 2) v", BLOCK, BLOCK),
        ("SELECT EXISTS (TABLE t -- ;\n VALUES (2))", BLOCK, BLOCK),
        ("SELECT * FROM (((SELECT 1)) /* ; */ (SELECT 2)) v", BLOCK, BLOCK),
        ("UPDATE t SET v=(VALUES (1) /* ; */ TABLE u) WHERE id=2", RO, BLOCK),
        ("INSERT INTO t SELECT * FROM ((SELECT 1) -- UNION\nSELECT 2) v", RO, BLOCK),
        ("SELECT * FROM (VALUES (';'), ('SELECT 2') UNION ALL SELECT 'x') v", OK, OK),
        ("SELECT ((SELECT 1) + (SELECT 2)), f((SELECT 1), (SELECT 2))", OK, OK),
        ("SELECT EXISTS (TABLE t EXCEPT SELECT id FROM u)", OK, OK),
    ]);
}

#[test]
fn a_completed_alias_cannot_introduce_another_query() {
    matrix(&[
        ("SELECT 1 AS n /* ; */ (SELECT 2)", BLOCK, BLOCK),
        ("SELECT 'UNION' AS \"n\" -- ;\n ((VALUES (2)))", BLOCK, BLOCK),
        ("WITH c AS (SELECT 1 AS n (WITH x AS (VALUES (1)) SELECT * FROM x)) SELECT * FROM c",
         BLOCK, BLOCK),
        ("SELECT * FROM (SELECT 1) AS v(n) UNION SELECT 2", OK, OK),
        ("SELECT \"f\"((SELECT 1)) AS n, (SELECT 2) AS m", OK, OK),
    ]);
}

#[test]
fn only_real_terminators_override_nested_source_and_write_checks() {
    matrix(&[
        ("SELECT * FROM (VALUES (';') SELECT 2) v; -- ;\n/**/ ;", MULTI, MULTI),
        ("DELETE FROM t WHERE 'a;''--'='a;''--'; /* ; */ (SELECT 1)", MULTI, MULTI),
        ("WITH c AS (SELECT '/*;*/') SELECT * FROM c; /* ' */ -- ;\n/**/UPDATE t SET v=1",
         MULTI, MULTI),
        ("SELECT 'AS n (SELECT 2);''--', 'VALUES (1) SELECT 2'; -- ;\n/* (TABLE t) */",
         OK, OK),
    ]);
}

#[test]
fn cte_writes_in_predicates_and_row_sources_never_authorize_the_outer_write() {
    matrix(&[
        ("DELETE FROM t WHERE EXISTS (WITH \"WHERE\" AS (VALUES (';')), changed AS \
          (DELETE FROM u WHERE k=1 RETURNING id) SELECT id FROM changed)", RO, BLOCK),
        ("UPDATE t SET (v,k)=(WITH c AS (INSERT INTO u DEFAULT VALUES RETURNING v,k) \
          SELECT v,k FROM c) WHERE id=2", RO, BLOCK),
        ("WITH c AS (VALUES ((WITH d AS (UPDATE t SET v=1 RETURNING v) SELECT v FROM d))) \
          SELECT * FROM c", BLOCK, BLOCK),
        ("DELETE FROM t WHERE EXISTS (WITH \"DELETE\" AS (VALUES ('UPDATE t SET v=1')) \
          SELECT 1 FROM \"DELETE\" WHERE t.id=2)", RO, OK),
        ("SELECT * FROM (VALUES ('WITH c AS (DELETE FROM u)'), (';')) AS v(n)", OK, OK),
    ]);
}

#[test]
fn nested_filters_and_quoted_write_clauses_cannot_supply_a_where() {
    session(Driver::Postgres, &[
        ("DELETE FROM ONLY (t) USING (VALUES ('WHERE id=1')) AS u(k) \
          RETURNING (WITH c AS (SELECT 1 WHERE true) SELECT * FROM c)", RO, MISSING),
        ("UPDATE t SET v=count(*) FILTER (WHERE id=1) FROM u /* WHERE */", RO, MISSING),
        ("UPDATE t SET v=1 WHERE CURRENT OF /* cursor */ RETURNING id", RO, MISSING),
        ("DELETE FROM ONLY (/**/) AS t WHERE id=2", RO, MISSING),
        ("UPDATE ONLY ((/**/)) SET v=1 WHERE id=2", RO, MISSING),
        ("DELETE FROM t USING (/**/) WHERE id=2", RO, MISSING),
        ("DELETE FROM ONLY (t) AS a WHERE CURRENT OF \"where\"", RO, OK),
    ]);
    session(Driver::Mysql, &[
        ("UPDATE LOW_PRIORITY IGNORE /* t */ SET v=1 WHERE k=2", RO, MISSING),
        ("DELETE FROM a,b USING a JOIN b ON a.k=b.k AND a.`where`=2 # WHERE", RO, MISSING),
        ("UPDATE LOW_PRIORITY IGNORE t SET v=1 WHERE k=2", RO, OK),
    ]);
}

#[test]
fn postgres_only_applies_to_each_relation_including_from_and_using() {
    session(Driver::Postgres, &[
        ("DELETE FROM ONLY /* t */ USING u WHERE u.k=2", RO, MISSING),
        ("DELETE FROM t USING ONLY /* u */ WHERE t.id=2", RO, MISSING),
        ("DELETE FROM t USING (/**/) AS u WHERE t.id=2", RO, MISSING),
        ("UPDATE t SET k=2 FROM ONLY (/**/) AS u WHERE t.id=2", RO, MISSING),
        ("UPDATE t SET k=2 FROM /* u */ AS s WHERE t.id=2", RO, MISSING),
        ("DELETE FROM ONLY (t) AS a USING ONLY (u) AS b WHERE a.id=b.id", RO, OK),
        ("UPDATE t SET k=u.k FROM ONLY u WHERE t.id=u.id", RO, OK),
    ]);
}

#[test]
fn sqlite_conflict_actions_need_a_target_and_like_can_be_a_function() {
    session(Driver::Sqlite, &[
        ("UPDATE OR IGNORE /* t */ SET v=2 WHERE id=1", RO, MISSING),
        ("UPDATE OR FAIL AS a SET v=2 WHERE id=1", RO, MISSING),
        ("UPDATE OR ABORT t SET v=2 WHERE LIKE /* column */ ('x')", RO, MISSING),
        ("UPDATE OR ABORT t SET v=2 WHERE like('x%', name)", RO, OK),
        ("DELETE FROM t WHERE NOT LIKE('x%', lower(name), '!')", RO, OK),
        ("UPDATE OR ROLLBACK t SET v=2 WHERE name LIKE 'x%'", RO, OK),
    ]);
}

#[test]
fn missing_left_operands_are_not_whole_predicates() {
    matrix(&[
        ("DELETE FROM t WHERE /* id */ IN (1,2)", RO, MISSING),
        ("UPDATE t SET v=1 WHERE id=2 OR (NOT /* column */ LIKE 'x')", RO, MISSING),
        ("DELETE FROM t WHERE ((IS NOT NULL)) RETURNING id", RO, MISSING),
        ("UPDATE t SET v=1 WHERE BETWEEN 1 AND 3", RO, MISSING),
        ("DELETE FROM t WHERE t.is IS NOT NULL AND t.like NOT LIKE 'x'", RO, OK),
        ("UPDATE t SET v=1 WHERE \"between\" BETWEEN 1 AND 3", RO, OK),
    ]);
}

#[test]
fn single_quoted_equalities_preserve_case_delimiters_and_literal_types() {
    matrix(&[
        ("DELETE FROM t WHERE 'a;''--' /* WHERE */ = ('a;''--')", RO, BLOCK),
        ("UPDATE t SET v=1 WHERE id=2 OR (('/*;*/') = '/*;*/')", RO, BLOCK),
        ("DELETE FROM t WHERE '' = ''", RO, BLOCK),
        ("DELETE FROM t WHERE 'a'='A' OR 'TRUE'=TRUE OR '1'=1", RO, OK),
        ("UPDATE t SET v=1 WHERE \"id\"=\"id\" OR 'x'='y'", RO, OK),
        ("DELETE FROM t WHERE ('a'='a' OR k=1) AND id=2", RO, OK),
        ("DELETE FROM t WHERE id IN (SELECT id FROM u WHERE 'a'='a')", RO, OK),
    ]);
    session(Driver::Sqlite, &[
        ("UPDATE t SET v=1 WHERE '文' IS NOT DISTINCT FROM '文'", RO, BLOCK),
        ("DELETE FROM t WHERE '' == ''", RO, BLOCK),
        ("DELETE FROM t WHERE [v]=[v]", RO, OK),
    ]);
}

#[test]
fn mysql_double_pipe_is_a_disjunction_only_at_the_current_level() {
    session(Driver::Mysql, &[
        ("DELETE FROM t WHERE id=4|| /* ; */ (1=1)", RO, BLOCK),
        ("UPDATE t SET v=1 WHERE id=0.||TRUE", RO, BLOCK),
        ("UPDATE t SET v=2 WHERE id=4 OR (k=3 || 'x' <=> 'x')", RO, BLOCK),
        ("DELETE FROM t WHERE id=2 || # 1=1\nLIMIT 1", RO, MISSING),
        ("UPDATE t SET v='|| TRUE' WHERE (id=1 || TRUE) AND tenant=2", RO, OK),
        ("DELETE FROM t WHERE mask | 1=3 || id=2", RO, OK),
    ]);
    for driver in [Driver::Sqlite, Driver::Postgres] {
        session(driver, &[
            ("DELETE FROM t WHERE name = prefix || 'x' || 'x'", RO, OK),
            ("UPDATE t SET v=1 WHERE code = name || 1", RO, OK),
        ]);
    }
}

#[test]
fn postgres_escape_literals_can_continue_across_a_line_break() {
    session(Driver::Postgres, &[
        ("SELECT pg_catalog.U&\"pg!005fsleep\" UESCAPE ''\n'!' /* ; */ (0)", BLOCK, BLOCK),
        ("SELECT U&\"pg!005fsleep\" UESCAPE E'!' -- (0)\r'' (0)", BLOCK, BLOCK),
        ("WITH c AS (SELECT U&\"lo!005fget\" UESCAPE ''\n'!'\n''(1)) SELECT * FROM c",
         BLOCK, BLOCK),
        ("UPDATE t SET v=U&\"next!0076al\" UESCAPE ''\n'!'('fixture') WHERE id=1", RO, BLOCK),
        ("SELECT U&\"pg!005fsleep\" UESCAPE ''\n'!'(0); -- ;\rSELECT 2", MULTI, MULTI),
        ("SELECT U&\"a!0062\" UESCAPE ''\n'!' FROM t", OK, OK),
        ("SELECT 'U&\"pg!005fsleep\" UESCAPE ''!'' (0)'", OK, OK),
    ]);
}

#[test]
fn large_object_reads_and_descriptor_changes_match_only_exact_call_names() {
    for name in ["lo_get", "lo_open", "lo_close", "loread", "lo_lseek", "lo_lseek64"] {
        let mixed: String = name.chars().enumerate().map(|(i, ch)| {
            if i % 2 == 0 { ch.to_ascii_uppercase() } else { ch }
        }).collect();
        matrix(&[
            (&format!("SELECT pg_catalog.{mixed} /**/ (1)"), BLOCK, BLOCK),
            (&format!("WITH c AS (SELECT \"demo\".\"{mixed}\" -- ;\n(1)) SELECT * FROM c"),
             BLOCK, BLOCK),
            (&format!("SELECT t.{mixed}, '{name}(1)', {name}_size(1) AS \"{name}\" FROM t \
                       /* {name}() */"), OK, OK),
        ]);
    }
}

#[test]
fn dangerous_quoted_calls_preserve_permission_and_statement_priority() {
    session(Driver::Sqlite, &[
        ("SELECT [Lo_OpEn] /* () */ (1,2)", BLOCK, BLOCK),
        ("INSERT INTO t VALUES ([LOreAD](1,2))", RO, BLOCK),
        ("SELECT [Lo_OpEn], 'Lo_OpEn(1)' FROM t", OK, OK),
    ]);
    session(Driver::Mysql, &[
        ("UPDATE t SET v=`lo_LseEk64` # WHERE\n(1,2,0)", RO, BLOCK),
        ("SELECT `Lo_cLoSe` # \n(1); /* ; */ SELECT 2", MULTI, MULTI),
        ("SELECT `Lo_cLoSe`, `Lo_cLoSe_safe`(1)", OK, OK),
    ]);
    session(Driver::Postgres, &[
        ("DELETE FROM t WHERE id=1 RETURNING pg_catalog.\"Lo_GeT\"(id)", RO, BLOCK),
        ("SELECT U&\"Lo_GeT\" /* ; */ (1)", BLOCK, BLOCK),
        ("SELECT \"Lo_GeT\"\"suffix\"(1), 'lo_get(1)'", OK, OK),
    ]);
}

#[test]
fn long_quoted_operands_at_the_limit_keep_the_last_character() {
    let predicate = |last: char| {
        let prefix = "DELETE FROM t WHERE '";
        let n = (LIMIT - prefix.len() - "x'='x'".len()) / 2;
        let text = "a".repeat(n);
        let mut sql = format!("{prefix}{text}x'='{text}{last}'");
        sql.push_str(&" ".repeat(LIMIT - sql.len()));
        assert_eq!(sql.len(), LIMIT);
        sql
    };
    session(Driver::Postgres, &[
        (&predicate('x'), RO, BLOCK),
        (&predicate('X'), RO, OK),
    ]);
}

#[test]
fn grouped_sources_at_the_limit_are_checked_without_recursion() {
    let query = |gap: &str| {
        let head = "SELECT * FROM (";
        let arm = "SELECT 1";
        let tail = "(SELECT 2)) AS v";
        let room = LIMIT - head.len() - arm.len() - gap.len() - tail.len();
        let open = "(".repeat(room / 2);
        let close = ")".repeat(room / 2);
        let pad = " ".repeat(room % 2);
        let sql = format!("{head}{open}{arm}{close}{pad}{gap}{tail}");
        assert_eq!(sql.len(), LIMIT);
        sql
    };
    session(Driver::Postgres, &[
        (&query(" /* UNION */ "), BLOCK, BLOCK),
        (&query(" UNION "), OK, OK),
    ]);
}
