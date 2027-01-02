//! Exercise the public run_query path with synthetic profiles and an in-memory executor.
use db_core::{Driver, Grid, Profile, Request, Response};
use db_mcp::{Access, Executor, Server};
use serde_json::{json, Value};

const DRIVERS: [Driver; 3] = [Driver::Mysql, Driver::Postgres, Driver::Sqlite];
const LIMIT: usize = 65_536;

struct Recorder<'a> {
    approved: Profile,
    calls: &'a mut Vec<(Access, String)>,
}

impl Executor for Recorder<'_> {
    fn profiles(&mut self) -> &[Profile] {
        std::slice::from_ref(&self.approved)
    }

    fn execute(
        &mut self,
        profile: &Profile,
        access: Access,
        request: Request,
    ) -> db_core::Result<Response> {
        assert_eq!(profile, &self.approved);
        let Request::Query { sql } = request else {
            panic!("expected run_query");
        };
        self.calls.push((access, sql));
        Ok(Response::Grid(Grid::default()))
    }
}

#[derive(Clone, Copy, Debug)]
enum Expected {
    Allowed,
    Denied(&'static str),
    Invalid(&'static str),
}

use Expected::*;

const UNSUPPORTED: Expected = Denied("unsupported_sql");
const MULTIPLE: Expected = Denied("multiple_statements");
const READ_ONLY: Expected = Denied("read_only");
const MISSING: Expected = Denied("missing_where");

fn messages(bytes: &[u8]) -> impl Iterator<Item = Value> + '_ {
    serde_json::Deserializer::from_slice(bytes).into_iter().map(Result::unwrap)
}

// A single session also checks that one rejection cannot affect the next request.
fn session(driver: Driver, grant: Option<Access>, cases: &[(&str, Expected)]) {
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
    for (i, (sql, _)) in cases.iter().enumerate() {
        let request = json!({
            "jsonrpc":"2.0", "id":i+1, "method":"tools/call",
            "params":{"name":"run_query","arguments":{"connection_id":"demo","sql":sql}}
        });
        input.push_str(&request.to_string());
        input.push('\n');
    }

    let mut calls = Vec::new();
    let mut audit = Vec::new();
    let mut output = Vec::new();
    let recorder = Recorder { approved: profile.clone(), calls: &mut calls };
    let mut server = Server::new(recorder, &mut audit);
    if let Some(access) = grant {
        server.grant(&profile, access).unwrap();
    }
    server.serve(input.as_bytes(), &mut output).unwrap();

    let mut replies = messages(&output);
    let mut events = messages(&audit);
    let mut calls = calls.into_iter();
    assert_eq!(replies.next().unwrap()["id"], 0);
    for (i, &(sql, expected)) in cases.iter().enumerate() {
        let reply = replies.next().unwrap();
        assert_eq!(reply["id"], i + 1);
        let preview: String = sql.escape_debug().take(100).collect();
        let context = format!("{driver:?} {grant:?} {expected:?} {preview}");
        let mut event = json!({
            "tool":"run_query", "connection_id":grant.map(|_| "demo"), "access":grant
        });
        let outcomes: &[&str] = match expected {
            Allowed => {
                assert_eq!(reply["result"]["isError"], false, "{context}: {reply}");
                let (access, original) = calls.next().expect("missing dispatch");
                assert_eq!(Some(access), grant, "{context}");
                assert!(original == sql, "SQL was changed: {context}");
                &["executing", "ok"]
            }
            Denied(reason) => {
                assert_eq!(reply["result"], json!({
                    "isError":true,"content":[{"type":"text","text":reason}]
                }), "{context}: {reply}");
                &[reason]
            }
            Invalid(reason) => {
                assert_eq!(reply["error"], json!({
                    "code":-32602,"message":"Invalid params"
                }), "{context}: {reply}");
                event = json!({
                    "tool":"run_query","connection_id":null,"access":null,
                    "reason":reason,"field":"sql"
                });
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

fn matrix(sqls: &[&str], read_only: Expected, read_write: Expected) {
    for driver in DRIVERS {
        for (access, expected) in [(Access::ReadOnly, read_only), (Access::ReadWrite, read_write)] {
            let cases: Vec<_> = sqls.iter().map(|&sql| (sql, expected)).collect();
            session(driver, Some(access), &cases);
        }
    }
}

#[test]
fn argument_and_grant_checks_precede_policy_and_default_is_read_only() {
    assert_eq!(Access::default(), Access::ReadOnly);
    let long = " ".repeat(LIMIT + 1);
    for driver in DRIVERS {
        session(driver, None, &[
            (&long, Invalid("too_long")),
            ("\u{3000}\t\u{a0}", Invalid("invalid_value")),
            ("SELECT '\0'", Invalid("invalid_value")),
            ("SELECT 1; SELECT 2", Denied("unauthorized")),
            ("DROP TABLE demo", Denied("unauthorized")),
        ]);
        session(driver, Some(Access::default()), &[
            ("iNsErT INTO demo VALUES ('ok')", READ_ONLY),
            ("UPDATE demo SET x=1 WHERE id=2", READ_ONLY),
            ("DELETE FROM demo", READ_ONLY),
            ("SELECT 1", Allowed),
        ]);
    }
}

#[test]
fn keyword_text_inside_comments_literals_and_identifiers_stays_opaque() {
    matrix(&[
        "/* '; DELETE FROM t; */ SeLeCt 'it''s -- DROP; /*' AS \"x\"\";UPDATE\"; -- TRUNCATE",
        "SELECT '/*+ hint */', '/*! command */', 'WITH a AS (DELETE) SELECT 1', 'WHERE'",
        "SELECT 'a\u{2028}b\u{a0}c', \"列\u{3000}名\" /* \u{3000}; UPDATE */ FROM 表名",
        "SELECT 中文where, 更新, select_count, café FROM 订单 -- WHERE id = 1",
    ], Allowed, Allowed);
    matrix(&[
        "UPDATE t SET v='a''; WHERE id=2' /* WHERE id=3 */ -- WHERE id=4",
        "DELETE FROM \"WHERE\" RETURNING 'WHERE', (SELECT 1 WHERE id=1)",
        "UPDATE t SET v=(SELECT v FROM u WHERE id=1) /* WHERE */",
        "UPDATE t SET v=t. /* qualifier */ WhErE + 1",
    ], READ_ONLY, MISSING);
    matrix(&[
        "UPDATE t SET v='; WHERE' /* ; */ WhErE/**/id=2; -- ;",
        "DELETE FROM t WHERE EXISTS (SELECT 1 FROM u WHERE t.id=u.id) RETURNING 'DROP'",
        "INSERT INTO t(v) SELECT replace(v, 'DELETE', 'WHERE') FROM u",
    ], READ_ONLY, Allowed);
}

#[test]
fn executable_or_unclosed_comments_and_ambiguous_quotes_are_rejected() {
    matrix(&[
        "/*m! test */ SELECT 1", "SELECT 1; /*t! test */", "SELECT 1 /*! test */",
        "/*+ hint */ SELECT 1", "SELECT 1 /* outer /* inner */ */",
        "SELECT 1; /* unfinished", "SELECT 'no end; --", "SELECT \"no end",
        "SELECT 'a\\b'", "SELECT $tag$text$tag$", "-- only a comment\n/**/",
    ], UNSUPPORTED, UNSUPPORTED);
}

#[test]
fn dialect_line_endings_and_identifier_quotes_preserve_statement_boundaries() {
    for access in [Access::ReadOnly, Access::ReadWrite] {
        session(Driver::Mysql, Some(access), &[
            ("SELECT `a``;DROP` # ; SELECT 2", Allowed),
            ("SELECT 1 # note\r\n; SELECT 2", MULTIPLE),
            ("SELECT 1--text; SELECT 2", UNSUPPORTED),
            ("SELECT 1; -- note\rSELECT 2", Allowed),
        ]);
        session(Driver::Postgres, Some(access), &[
            ("SELECT 'a;''x'::text --text; SELECT 2", Allowed),
            ("SELECT 1; -- note\rSELECT 2", MULTIPLE),
            ("SELECT `a;b`", UNSUPPORTED),
        ]);
        session(Driver::Sqlite, Some(access), &[
            ("SELECT [a;UPDATE] FROM [DELETE] -- note\r; SELECT 2", Allowed),
            ("SELECT [a;UPDATE]; -- note\nSELECT 2", MULTIPLE),
            ("SELECT 1 # comment", UNSUPPORTED),
        ]);
    }
}

#[test]
fn a_single_terminator_can_only_be_followed_by_whitespace_and_plain_comments() {
    matrix(&[
        "((SELECT ';')) /* ; */ ; \t-- ; SELECT 2\r\n/* ; */",
        "WITH c AS (SELECT 'a;') SELECT * FROM c; /**/",
    ], Allowed, Allowed);
    matrix(&[
        "((SELECT ';')); /**/ ;", "SELECT 1;-- end\n/**/ WITH c AS (SELECT 1) SELECT 2",
        "SELECT 1; /* ; */ (SELECT 2)", "DELETE FROM t WHERE id=1;\nSELECT 1",
        "SELECT 1; 'another token'", "SELECT 1; /* ; */ DrOp TABLE t", "SELECT 1;\u{3000}SELECT 2",
    ], MULTIPLE, MULTIPLE);
    matrix(&[
        ";SELECT 1", "SELECT (1; SELECT 2)", "WITH c AS (SELECT 1;) SELECT * FROM c",
    ], UNSUPPORTED, UNSUPPORTED);
}

#[test]
fn mixed_case_and_ascii_spacing_keep_existing_denial_codes() {
    let destructive = Denied("destructive_sql");
    matrix(&[
        "\t/* note */ ((dRoP/**/TaBlE t))", "-- note\r\nTrUnCaTe\x0cTABLE t",
    ], destructive, destructive);
    matrix(&[
        "uPdAtE\x0bt SET x=2 wHeRe\tid=1", "dElEtE\r\nFROM t/**/WhErE(x=1)",
    ], READ_ONLY, Allowed);
    matrix(&[
        "SeLeCt * FrOm t FoR/**/sHaRe", "SELECT * iNtO t FROM u",
        "SELECT NeXtVaL/**/('fixture')", "EXPLAIN SELECT 1", "PRAGMA table_info(t)",
    ], UNSUPPORTED, UNSUPPORTED);
}

#[test]
fn unicode_spaces_and_invisible_formatting_outside_quotes_are_ambiguous() {
    // All non-ASCII White_Space code points plus the guard's format characters.
    let chars = [
        '\u{85}', '\u{9f}', '\u{a0}', '\u{ad}', '\u{34f}', '\u{61c}', '\u{1680}',
        '\u{180e}', '\u{205f}', '\u{3000}', '\u{feff}',
    ].into_iter()
        .chain('\u{2000}'..='\u{200f}')
        .chain('\u{2028}'..='\u{202f}')
        .chain('\u{2060}'..='\u{206f}');
    for ch in chars {
        matrix(&[
            &format!("dRoP{ch}TABLE t"),
            &format!("SELECT x{ch}INTO y FROM t"),
            &format!("SELECT * FROM t F{ch}oR SHARE"),
            &format!("UPDATE t SET x=1 WHERE {ch}"),
        ], UNSUPPORTED, UNSUPPORTED);
    }
    matrix(&[
        "SELECT 'x\u{200b}y', \"列\u{2060}名\" /* \u{2009} */",
        "SELECT 'ＡＢＣ', 数据 FROM 表 -- ordinary\u{a0}space",
    ], Allowed, Allowed);
}

#[test]
fn unicode_line_breaks_in_line_comments_are_rejected_without_guessing_the_dialect() {
    for ch in ['\u{85}', '\u{2028}', '\u{2029}'] {
        matrix(&[&format!("SELECT 1; -- note{ch}SELECT 2")], UNSUPPORTED, UNSUPPORTED);
        session(Driver::Mysql, Some(Access::ReadWrite), &[
            (&format!("DELETE FROM t # note{ch}WHERE id=1"), UNSUPPORTED),
        ]);
    }
}

#[test]
fn nested_ctes_and_insert_sources_must_only_read() {
    matrix(&[
        "WITH RECURSIVE x(n) AS (VALUES (1)), y(a,b) AS NOT MATERIALIZED \
         (SELECT n,'UPDATE' FROM x) SELECT * FROM y",
        "((WITH \"DELETE\"(\"WHERE\") AS ((SELECT 'DROP')) SELECT * FROM \"DELETE\"))",
        "SELECT (WITH a AS (WITH b AS (SELECT 1) SELECT * FROM b) SELECT * FROM a)",
    ], Allowed, Allowed);
    matrix(&[
        "WiTh/**/a AS MATERIALIZED (dElEtE FROM t WHERE id=1 RETURNING *) SELECT * FROM a",
        "WITH a AS (SELECT 1), b AS (WITH c AS (InSeRt INTO t VALUES (1) RETURNING *) \
         SELECT * FROM c) SELECT * FROM b",
        "SELECT (WITH a AS ((uPdAtE t SET v=1 WHERE id=2 RETURNING v)) SELECT * FROM a)",
        "WITH RECURSIVE a(n) AS (VALUES (1)) /* SELECT */ MeRgE INTO t USING a",
        "WITH a AS (SELECT 'DELETE') InSeRt INTO t SELECT * FROM a",
        "WITH a AS (SELECT 1) DeLeTe FROM t WHERE id IN (SELECT * FROM a)",
        "WITH a AS (SELECT 1) UpDaTe t SET v=(SELECT * FROM a) WHERE id=2",
        "WITH c AS (SELECT * FROM t FOR UPDATE) SELECT * FROM c",
    ], UNSUPPORTED, UNSUPPORTED);
    matrix(&[
        "INSERT INTO t(v) WITH c AS (SELECT 'UPDATE') SELECT * FROM c",
    ], READ_ONLY, Allowed);
    matrix(&[
        "INSERT INTO t(v) WITH c AS (DELETE FROM u WHERE id=1 RETURNING v) SELECT * FROM c",
        "INSERT INTO t SELECT (WITH c AS (UPDATE u SET v=1 RETURNING v) SELECT * FROM c)",
    ], READ_ONLY, UNSUPPORTED);
}

#[test]
fn cte_column_lists_are_nonempty_comma_separated_names() {
    matrix(&[
        "WITH c(/**/) AS (SELECT 1) SELECT * FROM c",
        "WITH c(x,) AS (SELECT 1) SELECT * FROM c",
        "WITH c(,x) AS (SELECT 1) SELECT * FROM c",
        "WITH c(x y) AS (SELECT 1,2) SELECT * FROM c",
        "WITH c((x)) AS (SELECT 1) SELECT * FROM c",
        "SELECT (WITH c(x + y) AS (SELECT 1) SELECT * FROM c)",
    ], UNSUPPORTED, UNSUPPORTED);
    matrix(&[
        "WITH c(列,/**/\"列,二\") AS (SELECT 1,2) SELECT * FROM c",
    ], Allowed, Allowed);
}

#[test]
fn outer_filter_must_start_with_an_operand() {
    matrix(&[
        "DELETE FROM t WHERE /* no predicate */ RETURNING id",
        "UPDATE t SET v=1 WHERE ((NOT /**/))",
        "DELETE FROM t WHERE NOT EXISTS (/**/)",
        "DELETE FROM t WHERE EXISTS",
        "UPDATE t SET v=1 WHERE (/* empty */) ORDER BY id",
        "DELETE FROM t WHERE x=2 OR /**/ LIMIT 1",
    ], READ_ONLY, MISSING);
    matrix(&[
        "DELETE FROM t WHERE NOT EXISTS (SELECT 1 FROM u WHERE u.id=t.id)",
        "UPDATE t SET v=1 WHERE (id=2 OR id=3) AND active=1",
        "DELETE FROM t WHERE flag OR (id IN (SELECT id FROM u WHERE active=1))",
        "UPDATE t SET v=t.where WHERE t.order=1 OR t.limit=2",
    ], READ_ONLY, Allowed);
}

#[test]
fn obvious_unrestricted_predicates_are_denied_but_general_truth_is_not_proven() {
    matrix(&[
        "DELETE FROM t WHERE TrUe",
        "UPDATE t SET x=1 WHERE ((1)) LIMIT 2",
        "DELETE FROM t WHERE (1/**/=/**/1) RETURNING id",
        "UPDATE t SET x=1 WHERE id=3 OR ((42=42)) ORDER BY id",
        "DELETE FROM t WHERE ((TRUE OR id=1))",
        "DELETE FROM t WHERE 0=0",
    ], READ_ONLY, UNSUPPORTED);
    matrix(&[
        "DELETE FROM t WHERE id=1 OR id=2",
        "DELETE FROM t WHERE 1=1 AND id=2",
        "UPDATE t SET x=1 WHERE 1=0",
        "UPDATE t SET x=1 WHERE label='TRUE' OR label='1=1'",
        "UPDATE t SET x=1 WHERE id IN (SELECT id FROM u WHERE 1=1)",
        // Document the lexical boundary. The recorder never runs a database.
        "DELETE FROM t WHERE 2 > 1",
    ], READ_ONLY, Allowed);
    matrix(&["SELECT 1 WHERE TRUE OR 1=1"], Allowed, Allowed);
}

#[test]
fn utf8_byte_limit_includes_whitespace_and_does_not_truncate_the_tail() {
    let mut sql = format!(" SELECT '{}'", "界".repeat(21_800));
    sql.push_str(&" ".repeat(LIMIT - 1 - sql.len()));
    assert_eq!(sql.len(), LIMIT - 1);
    let exact = format!("{sql};");
    let over = format!("{exact}\n");
    assert_eq!(over.len(), LIMIT + 1);
    assert!(over.chars().count() < LIMIT);
    let multiple = format!("{};SELECT 2", &sql[..LIMIT - ";SELECT 2".len()]);
    assert_eq!(multiple.len(), LIMIT);
    let trailing = format!("SELECT 1; /*{}*/", " ".repeat(LIMIT - "SELECT 1; /**/".len() - 1));
    assert_eq!(trailing.len(), LIMIT - 1);
    for driver in DRIVERS {
        for access in [Access::ReadOnly, Access::ReadWrite] {
            session(driver, Some(access), &[
                (&sql, Allowed), (&exact, Allowed), (&over, Invalid("too_long")),
                (&multiple, MULTIPLE), (&format!("{multiple} "), Invalid("too_long")),
                (&format!("{trailing} "), Allowed), (&format!("{trailing};"), MULTIPLE),
                (&format!("{exact}\0"), Invalid("too_long")), ("SELECT 1", Allowed),
            ]);
        }
    }
}

#[test]
fn deep_ctes_and_outer_predicates_use_bounded_iterative_scans() {
    let depth = 1_500;
    let nested = |query: &str| format!(
        "{}{query}{}", "WITH c AS (".repeat(depth), ") SELECT * FROM c".repeat(depth)
    );
    let read = nested("SELECT 1");
    let write = nested("DELETE FROM t WHERE id=1 RETURNING *");
    assert!(write.len() <= LIMIT);
    let prefix = "DELETE FROM t WHERE ";
    let wraps = (LIMIT - prefix.len() - 1) / 2;
    let predicate = format!("{prefix}{}1{}", "(".repeat(wraps), ")".repeat(wraps));
    session(Driver::Postgres, Some(Access::ReadWrite), &[
        (&read, Allowed), (&write, UNSUPPORTED), (&predicate, UNSUPPORTED),
        ("SELECT 1", Allowed),
    ]);
}
