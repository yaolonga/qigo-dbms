//! Tool calls across a single, initialized session with an in-memory host.
use db_core::{Driver, Grid, Profile, Request, Response, Structure};
use db_mcp::{Access, Executor, Server};
use serde_json::{json, Value};
use std::io::{self, Write};

const HANDSHAKE: &[u8] = br#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
"#;

fn marker() -> String {
    ["fake", "_test", "_canary"].concat()
}

fn detail() -> String {
    ["postgres", "://", "fixture", ":", &marker(), "@", "fixture.invalid", "/demo"].concat()
}

fn profile(id: &str) -> Profile {
    Profile {
        id: id.into(),
        name: "same display name".into(),
        driver: Driver::Postgres,
        host: "fixture.invalid".into(),
        port: 5432,
        user: "fixture".into(),
        database: "demo".into(),
        tls: false,
            auth_source: String::new(),
            db_index: 0,
            redis: Default::default(),
            timeout_ms: 0,
    }
}

struct Host {
    profiles: [Profile; 2],
    calls: Vec<(Access, Request)>,
    fail: bool,
}

impl Host {
    fn new() -> Self {
        Self {
            profiles: [profile("café"), profile("cafe\u{301}")],
            calls: vec![],
            fail: false,
        }
    }

    fn ready<W: Write>(&mut self, audit: W) -> Server<&mut Self, W> {
        let approved = self.profiles[0].clone();
        let mut server = Server::new(self, audit);
        server.grant(&approved, Access::default()).unwrap();
        server.serve(HANDSHAKE, io::sink()).unwrap();
        server
    }
}

impl Executor for &mut Host {
    fn profiles(&mut self) -> &[Profile] {
        &self.profiles
    }

    fn execute(
        &mut self,
        profile: &Profile,
        access: Access,
        request: Request,
    ) -> db_core::Result<Response> {
        assert_eq!(profile, &self.profiles[0]);
        let response = match &request {
            Request::Tables => Response::Tables(vec![]),
            Request::Describe { .. } => Response::Structure(Structure::default()),
            Request::Query { .. } => Response::Grid(Grid::default()),
            _ => panic!("unexpected tool operation"),
        };
        self.calls.push((access, request));
        if self.fail {
            return Err(detail());
        }
        Ok(response)
    }
}

fn frame(params: Value) -> String {
    let call = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":params});
    format!("{call}\n")
}

fn query(id: &str, sql: &str) -> Value {
    json!({"name":"run_query","arguments":{"connection_id":id,"sql":sql}})
}

fn messages(bytes: &[u8]) -> Vec<Value> {
    let text = std::str::from_utf8(bytes).unwrap();
    assert!(!text.contains(&marker()));
    text.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
}

fn audit(log: &[u8]) -> Vec<Value> {
    let mut events = messages(log);
    for event in &mut events {
        assert!(event.as_object_mut().unwrap().remove("timestamp_ms").unwrap().is_u64());
    }
    events
}

fn send(server: &mut Server<impl Executor, impl Write>, input: &str) -> Value {
    let mut output = Vec::new();
    server.serve(input.as_bytes(), &mut output).unwrap();
    let mut replies = messages(&output);
    assert_eq!(replies.len(), 1);
    replies.pop().unwrap()
}

fn denied(reason: &str) -> Value {
    json!({"jsonrpc":"2.0","id":1,"result":{
        "isError":true,"content":[{"type":"text","text":reason}]
    }})
}

fn invalid_params() -> Value {
    json!({"jsonrpc":"2.0","id":1,"error":{"code":-32602,"message":"Invalid params"}})
}

fn invalid(params: Value, tool: Option<&str>, reason: &str, field: Option<&str>) {
    let mut host = Host::new();
    let mut log = Vec::new();
    let reply = send(&mut host.ready(&mut log), &frame(params));
    assert_eq!(reply, invalid_params());
    assert!(host.calls.is_empty());
    let mut event = json!({"tool":tool,"connection_id":null,"access":null,
        "outcome":"invalid_params","reason":reason});
    if let Some(field) = field {
        event["field"] = json!(field);
    }
    assert_eq!(audit(&log), [event]);
}

#[test]
fn unknown_tool_precedes_bad_arguments_and_extra_fields() {
    for name in [detail(), "run_\u{200b}query".into(), "tools/call".into()] {
        invalid(json!({"name":name,"arguments":[detail()],"extra":true}),
            None, "unknown_tool", None);
    }
}

#[test]
fn metadata_and_similar_keys_cannot_replace_missing_or_mistyped_fields() {
    let meta = query("café", "SELECT 1");
    invalid(json!({"_meta":meta,"arguments":false}), None, "missing", Some("name"));
    invalid(json!({"_meta":meta,"name":[detail()],"arguments":false}),
        None, "wrong_type", Some("name"));
    invalid(json!({"name":"run_query","_meta":meta,"arguments":{
        "connection_id":"café","SQL":detail()
    }}), Some("run_query"), "missing", Some("sql"));
    invalid(json!({"name":"describe_table","arguments":{
        "connection_id":"café","table":detail(),"schema":[detail()],"view":1
    }}), Some("describe_table"), "wrong_type", Some("schema"));
    let mut params = query("café", "SELECT 1");
    params["arguments"][detail()] = json!(marker());
    invalid(params, Some("run_query"), "unexpected", None);
}

#[test]
fn same_display_name_and_unicode_equivalence_do_not_transfer_a_grant() {
    let mut host = Host::new();
    let mut log = Vec::new();
    let mut server = host.ready(&mut log);
    let mut expected = Vec::new();
    for id in ["cafe\u{301}", "café ", "same display name", &detail()] {
        for (tool, args) in [
            ("list_tables", json!({"connection_id":id})),
            ("describe_table", json!({"connection_id":id,"table":detail()})),
            ("run_query", json!({"connection_id":id,"sql":"DELETE FROM demo WHERE id=1"})),
        ] {
            let params = json!({"name":tool,"arguments":args,
                "_meta":{"connection_id":"café","access":"read_write"}});
            assert_eq!(send(&mut server, &frame(params)), denied("unauthorized"));
            expected.push(json!({"tool":tool,"connection_id":null,"access":null,
                "outcome":"unauthorized"}));
        }
    }
    assert!(host.calls.is_empty());
    assert_eq!(audit(&log), expected);
}

#[test]
fn replacing_write_access_takes_effect_on_the_next_call_in_the_same_session() {
    let mut host = Host::new();
    let mut log = Vec::new();
    let mut server = host.ready(&mut log);
    let mut expected = Vec::new();
    let writes = [
        "INSERT INTO demo VALUES (1)",
        "UPDATE demo SET n=2 WHERE id=1",
        "DELETE FROM demo WHERE id=1",
    ];
    for sql in writes {
        let mut params = query("café", sql);
        params["_meta"] = json!({"access":"read_write","read_only":false});
        let input = frame(params);
        server.grant(&profile("café"), Access::ReadWrite).unwrap();
        assert_eq!(send(&mut server, &input)["result"]["isError"], false);
        for outcome in ["executing", "ok"] {
            expected.push(json!({"tool":"run_query","connection_id":"café",
                "access":"read_write","outcome":outcome}));
        }
        server.grant(&profile("café"), Access::ReadOnly).unwrap();
        assert_eq!(send(&mut server, &input), denied("read_only"));
        expected.push(json!({"tool":"run_query","connection_id":"café",
            "access":"read_only","outcome":"read_only"}));
        server.revoke("café");
        assert_eq!(send(&mut server, &input), denied("unauthorized"));
        expected.push(json!({"tool":"run_query","connection_id":null,
            "access":null,"outcome":"unauthorized"}));
    }
    assert_eq!(audit(&log), expected);
    assert_eq!(host.calls.len(), writes.len());
    for ((access, request), original) in host.calls.iter().zip(writes) {
        assert_eq!(*access, Access::ReadWrite);
        assert!(matches!(request, Request::Query { sql } if sql == original));
    }
}

#[test]
fn all_host_tools_discard_connection_details_from_driver_errors() {
    let mut host = Host::new();
    host.fail = true;
    let mut log = Vec::new();
    let mut server = host.ready(&mut log);
    let mut expected = Vec::new();
    for params in [
        json!({"name":"list_tables","arguments":{"connection_id":"café"}}),
        json!({"name":"describe_table","arguments":{
            "connection_id":"café","schema":detail(),"table":detail()
        }}),
        query("café", &format!("SELECT '{}'", detail())),
    ] {
        assert_eq!(send(&mut server, &frame(params.clone())), denied("execution_failed"));
        for outcome in ["executing", "execution_failed"] {
            expected.push(json!({"tool":params["name"],"connection_id":"café",
                "access":"read_only","outcome":outcome}));
        }
    }
    assert_eq!(host.calls.len(), 3);
    assert_eq!(audit(&log), expected);
}

#[test]
fn escaped_surrogate_pairs_and_sql_are_measured_after_json_decoding() {
    let mut host = Host::new();
    let mut log = Vec::new();
    let mut server = host.ready(&mut log);
    let table = "🦀".repeat(128);
    let describe = |name: &str| {
        frame(json!({"name":"describe_table","arguments":{
            "connection_id":"café","schema":"public","table":name
        }})).replace('🦀', r"\ud83e\udd80")
    };
    let sql = format!("SELECT '{}' ", "界".repeat(21_842));
    assert_eq!(sql.len(), 65_536);
    let escaped = |s: &str| frame(query("café", s)).replace('界', r"\u754c");
    let mut expected = Vec::new();
    for (tool, field, over, exact) in [
        ("describe_table", "table", describe(&format!("{table}🦀")), describe(&table)),
        ("run_query", "sql", escaped(&format!("{sql} ")), escaped(&sql)),
    ] {
        assert_eq!(send(&mut server, &over), invalid_params());
        expected.push(json!({"tool":tool,"connection_id":null,"access":null,
            "outcome":"invalid_params","reason":"too_long","field":field}));
        assert_eq!(send(&mut server, &exact)["result"]["isError"], false);
        for outcome in ["executing", "ok"] {
            expected.push(json!({"tool":tool,"connection_id":"café","access":"read_only",
                "outcome":outcome}));
        }
    }
    assert_eq!(audit(&log), expected);
    assert!(matches!(host.calls.as_slice(), [
        (Access::ReadOnly, Request::Describe { table: received }),
        (Access::ReadOnly, Request::Query { sql: text })
    ] if received.name == table && text == &sql));
}

#[test]
fn full_size_frame_reaches_tool_limit_and_next_frame_still_executes() {
    const LIMIT: usize = 1 << 20;
    let mut sql = format!("SELECT '{}'", detail());
    sql.push_str(&" ".repeat(LIMIT - frame(query("café", &sql)).len()));
    let mut input = frame(query("café", &sql));
    assert_eq!(input.len(), LIMIT);
    input.push_str(&frame(query("café", "SELECT 2")));

    let mut host = Host::new();
    let mut log = Vec::new();
    let mut output = Vec::new();
    host.ready(&mut log).serve(input.as_bytes(), &mut output).unwrap();
    let replies = messages(&output);
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0], invalid_params());
    assert_eq!(replies[1]["result"]["isError"], false);
    assert!(matches!(host.calls.as_slice(),
        [(Access::ReadOnly, Request::Query { sql })] if sql == "SELECT 2"));
    assert_eq!(audit(&log), [
        json!({"tool":"run_query","connection_id":null,"access":null,
            "outcome":"invalid_params","reason":"too_long","field":"sql"}),
        json!({"tool":"run_query","connection_id":"café","access":"read_only","outcome":"executing"}),
        json!({"tool":"run_query","connection_id":"café","access":"read_only","outcome":"ok"}),
    ]);
}

struct BrokenAudit {
    fail_on_flush: bool,
    records_left: usize,
}

impl Write for BrokenAudit {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.records_left == 0 && !self.fail_on_flush {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, detail()));
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.records_left == 0 {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, detail()));
        }
        self.records_left -= 1;
        Ok(())
    }
}

fn check_audit_failure(params: Value, records_left: usize) {
    for fail_on_flush in [false, true] {
        let mut host = Host::new();
        let mut server = host.ready(BrokenAudit { fail_on_flush, records_left });
        let mut output = Vec::new();
        let error = server.serve(frame(params.clone()).as_bytes(), &mut output).unwrap_err();
        assert!(output.is_empty());
        assert_eq!(host.calls.len(), records_left);
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(error.to_string() == "MCP audit write failed");
        assert!(!format!("{error:?}").contains(&marker()));
    }
}

#[test]
fn audit_errors_on_denials_and_before_execution_hide_sink_details() {
    check_audit_failure(json!({"name":detail()}), 0);
    check_audit_failure(query("missing", "SELECT 1"), 0);
    check_audit_failure(query("café", "DELETE FROM demo WHERE id=1"), 0);
    check_audit_failure(query("café", "SELECT 1"), 0);
}

#[test]
fn final_audit_failure_hides_sink_details_without_repeating_execution() {
    check_audit_failure(query("café", "SELECT 1"), 1);
}

#[test]
fn temporary_flush_failure_blocks_the_write_and_allows_a_later_read() {
    #[derive(Default)]
    struct Sink {
        data: Vec<u8>,
        attempts: usize,
    }

    impl Write for Sink {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            self.data.write(data)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.attempts += 1;
            if self.attempts == 1 {
                return Err(io::Error::other(detail()));
            }
            Ok(())
        }
    }

    let mut host = Host::new();
    let mut sink = Sink::default();
    let mut server = host.ready(&mut sink);
    server.grant(&profile("café"), Access::ReadWrite).unwrap();
    let write = frame(query("café", "DELETE FROM demo WHERE id=1"));
    assert_eq!(send(&mut server, &write), json!({"jsonrpc":"2.0","id":1,
        "error":{"code":-32603,"message":"Internal error"}}));
    let read = frame(query("café", "SELECT 1"));
    assert_eq!(send(&mut server, &read)["result"]["isError"], false);
    assert!(matches!(host.calls.as_slice(),
        [(Access::ReadWrite, Request::Query { sql })] if sql == "SELECT 1"));
    assert_eq!(sink.attempts, 4);
    let expected = ["executing", "internal_error", "executing", "ok"].map(|outcome| {
        json!({"tool":"run_query","connection_id":"café","access":"read_write","outcome":outcome})
    });
    assert_eq!(audit(&sink.data), expected);
}
