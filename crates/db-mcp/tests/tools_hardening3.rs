//! Tool validation and grant boundaries over the public stdio interface.
use db_core::{Driver, Grid, Profile, Request, Response, Structure};
use db_mcp::{Access, Executor, Server};
use serde_json::{json, Value};
use std::io::{self, Write};

const INIT: &[u8] = br#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
"#;

const READER: &str = "组👩\u{200d}💻";
const WRITER: &str = "组👩💻";

fn marker() -> String {
    ["fake", "_tool", "_marker"].concat()
}

fn detail() -> String {
    ["postgres", "://", "fixture", ":", &marker(), "@", "local.invalid", "/demo"].concat()
}

fn profile(id: &str) -> Profile {
    Profile {
        id: id.into(),
        name: "fixture".into(),
        driver: Driver::Postgres,
        host: "local.invalid".into(),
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
    profiles: Vec<Profile>,
    calls: Vec<(String, Access, Request)>,
    next: Option<db_core::Result<Response>>,
}

impl Host {
    fn new() -> Self {
        Self {
            profiles: vec![profile(READER), profile(WRITER)],
            calls: vec![],
            next: None,
        }
    }

    fn ready<W: Write>(&mut self, audit: W) -> Server<&mut Self, W> {
        let mut server = Server::new(self, audit);
        server.grant(&profile(READER), Access::default()).unwrap();
        server.grant(&profile(WRITER), Access::ReadWrite).unwrap();
        server.serve(INIT, io::sink()).unwrap();
        server
    }
}

impl Executor for &mut Host {
    fn profiles(&mut self) -> &[Profile] {
        &self.profiles
    }

    fn execute(
        &mut self,
        approved: &Profile,
        access: Access,
        request: Request,
    ) -> db_core::Result<Response> {
        let response = match &request {
            Request::Tables => Response::Tables(vec![]),
            Request::Describe { .. } => Response::Structure(Structure::default()),
            Request::Query { .. } => Response::Grid(Grid::default()),
            _ => panic!("unexpected request"),
        };
        self.calls.push((approved.id.clone(), access, request));
        self.next.take().unwrap_or(Ok(response))
    }
}

fn messages(bytes: &[u8]) -> Vec<Value> {
    let text = std::str::from_utf8(bytes).unwrap();
    assert!(!text.contains(&marker()));
    text.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
}

fn audit(bytes: &[u8]) -> Vec<Value> {
    let mut events = messages(bytes);
    for event in &mut events {
        assert!(event.as_object_mut().unwrap().remove("timestamp_ms").unwrap().is_u64());
    }
    events
}

fn frame(params: Value) -> String {
    json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":params}).to_string()
}

fn send(server: &mut Server<impl Executor, impl Write>, params: Value) -> Value {
    let mut out = vec![];
    server.serve(frame(params).as_bytes(), &mut out).unwrap();
    let [reply]: [Value; 1] = messages(&out).try_into().unwrap();
    reply
}

fn describe() -> Value {
    json!({"name":"describe_table","arguments":{
        "connection_id":READER,"table":"orders","schema":"public","view":true
    }})
}

fn query(id: &str, sql: &str) -> Value {
    json!({"name":"run_query","arguments":{"connection_id":id,"sql":sql}})
}

fn denied(code: &str) -> Value {
    json!({"jsonrpc":"2.0","id":1,"result":{
        "isError":true,"content":[{"type":"text","text":code}]
    }})
}

fn event(tool: &str, id: &str, access: Access, outcome: &str) -> Value {
    json!({"tool":tool,"connection_id":id,"access":access,"outcome":outcome})
}

fn invalid(params: Value, tool: Option<&str>, reason: &str, field: Option<&str>) {
    let mut host = Host::new();
    let mut log = vec![];
    let reply = send(&mut host.ready(&mut log), params);
    assert_eq!(reply, json!({"jsonrpc":"2.0","id":1,
        "error":{"code":-32602,"message":"Invalid params"}}));
    assert!(host.calls.is_empty());
    let mut event = json!({"tool":tool,"connection_id":null,"access":null,
        "outcome":"invalid_params","reason":reason});
    if let Some(field) = field {
        event["field"] = json!(field);
    }
    assert_eq!(audit(&log), [event]);
}

fn invalid_name(name: &str) {
    let mut host = Host::new();
    let approved = profile(name);
    host.profiles.push(approved.clone());
    let mut server = Server::new(&mut host, io::sink());
    assert!(server.grant(&approved, Access::ReadWrite).is_err(), "{name:?}");
    for field in ["connection_id", "schema", "table"] {
        let mut params = describe();
        params["arguments"][field] = json!(name);
        invalid(params, Some("describe_table"), "invalid_value", Some(field));
    }
}

#[test]
fn invisible_only_names_cannot_be_granted_or_used_as_identifiers() {
    let invisible = "\u{061c}\u{200b}\u{200c}\u{200d}\u{200e}\u{200f}\u{202a}\u{202b}\u{202c}\
        \u{202d}\u{202e}\u{2060}\u{2066}\u{2067}\u{2068}\u{2069}\u{feff}";
    for ch in invisible.chars() {
        invalid_name(&format!("\u{3000}{ch} "));
    }
    invalid_name(invisible);
}

#[test]
fn control_characters_and_unicode_line_and_paragraph_breaks_inside_names_are_invalid() {
    for ch in ('\0'..='\u{1f}').chain('\u{7f}'..='\u{9f}').chain(['\u{2028}', '\u{2029}']) {
        invalid_name(&format!("前{ch}后"));
    }
}

#[test]
fn near_matches_for_each_tool_never_dispatch_or_supply_an_audit_name() {
    for params in [
        json!({"name":"list_connections"}),
        json!({"name":"list_tables","arguments":{"connection_id":WRITER}}),
        describe(),
        query(WRITER, "DELETE FROM orders WHERE id=3"),
    ] {
        let name = params["name"].as_str().unwrap();
        for variant in [
            name.replace('_', "＿"),
            name.replace('_', "\u{202e}_"),
            name.replace('_', "\u{1b}_"),
            format!("tools/{name}"),
            format!("{name}\u{2028}{}", detail()),
            format!("{name}{}", "🙃".repeat(65_536)),
        ] {
            let mut bad = params.clone();
            bad["name"] = json!(variant);
            invalid(bad, None, "unknown_tool", None);
        }
    }
}

#[test]
fn rpc_method_and_tool_name_remain_distinct_after_json_unescaping() {
    let input = br#"{"jsonrpc":"2.0","id":1,"method":"\u200b\u2066 "}
{"jsonrpc":"2.0","id":2,"method":"tools\u2029/call"}
{"jsonrpc":"2.0","id":3,"method":"tools\u200d/call"}
{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"\u200b\u2066 "}}
{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"list\u005fconnections"}}
"#;
    let mut host = Host::new();
    let mut log = vec![];
    let mut out = vec![];
    host.ready(&mut log).serve(&input[..], &mut out).unwrap();
    let replies = messages(&out);
    assert_eq!(replies.len(), 5);
    for (i, code) in [-32600, -32600, -32601, -32602].into_iter().enumerate() {
        assert_eq!(replies[i]["id"], i + 1);
        assert_eq!(replies[i]["error"]["code"], code);
    }
    assert_eq!(replies[4]["id"], 5);
    assert_eq!(replies[4]["result"]["isError"], false);
    assert!(host.calls.is_empty());
    assert_eq!(audit(&log), [
        json!({"tool":null,"connection_id":null,"access":null,
            "outcome":"invalid_params","reason":"unknown_tool"}),
        json!({"tool":"list_connections","connection_id":null,"access":null,"outcome":"ok"}),
    ]);
}

#[test]
fn nested_calls_do_not_supply_missing_fields_or_coerce_scalar_arguments() {
    let write = query(WRITER, &format!("INSERT INTO orders VALUES ('{}')", detail()));
    invalid(json!({"arguments":write}), None, "missing", Some("name"));
    invalid(json!({"name":"run_query","arguments":write}),
        Some("run_query"), "missing", Some("connection_id"));
    invalid(json!({"name":"run_query","arguments":{
        "connection_id":WRITER,"arguments":write["arguments"]
    }}), Some("run_query"), "missing", Some("sql"));

    let mut nested = write;
    for _ in 0..32 {
        nested = json!({"arguments":[nested]});
    }
    invalid(json!({"name":nested}), None, "wrong_type", Some("name"));
    for field in ["connection_id", "schema", "table", "view"] {
        let mut params = describe();
        params["arguments"][field] = nested.clone();
        invalid(params, Some("describe_table"), "wrong_type", Some(field));
    }
    let mut params = query(WRITER, "SELECT 1");
    let mut wrong = params.clone();
    wrong["arguments"]["sql"] = nested.clone();
    invalid(wrong, Some("run_query"), "wrong_type", Some("sql"));
    params["arguments"][format!("{}{}", "键".repeat(65_536), detail())] = nested;
    invalid(params, Some("run_query"), "unexpected", None);
}

#[test]
fn length_precedes_invalid_characters_and_grant_lookup() {
    for field in ["connection_id", "schema", "table"] {
        let mut params = describe();
        params["arguments"]["connection_id"] = json!("absent");
        let prefix = "字\u{0301}".repeat(63);
        for (suffix, reason) in [("\u{2029}字", "invalid_value"), ("\0字字", "too_long")] {
            params["arguments"][field] = json!(format!("{prefix}{suffix}"));
            invalid(params.clone(), Some("describe_table"), reason, Some(field));
        }
    }
    let sql = format!("\0{}", "💬".repeat(16_384));
    assert_eq!(sql.len(), 65_537);
    invalid(query("absent", &sql), Some("run_query"), "too_long", Some("sql"));
}

#[test]
fn visible_identifiers_keep_joiners_direction_marks_and_combining_scalars_at_limit() {
    let name = "ش\u{200c}س\u{200f}e\u{0301}👩\u{200d}💻";
    let schema = format!("{name}{}", "库".repeat(128 - name.chars().count()));
    let table = format!("{}{}", "表".repeat(128 - name.chars().count()), name);
    let mut params = describe();
    params["arguments"]["schema"] = json!(schema);
    params["arguments"]["table"] = json!(table);
    let mut host = Host::new();
    let mut log = vec![];
    assert_eq!(send(&mut host.ready(&mut log), params)["result"]["isError"], false);
    assert!(matches!(host.calls.as_slice(),
        [(id, Access::ReadOnly, Request::Describe { table: t })]
        if id == READER && t.schema == schema && t.name == table && t.view));
    assert_eq!(audit(&log), ["executing", "ok"].map(|outcome| {
        event("describe_table", READER, Access::ReadOnly, outcome)
    }));
}

#[test]
fn full_size_writes_cannot_borrow_the_grant_of_an_id_with_a_different_joiner() {
    const HIDDEN: &str = "组👩\u{200c}💻";
    let mut host = Host::new();
    host.profiles.push(profile(HIDDEN));
    let mut log = vec![];
    let mut server = host.ready(&mut log);
    let mut expected = vec![];
    let mut writes = vec![];
    for statement in [
        "INSERT INTO orders VALUES (1)",
        "UPDATE orders SET n=2 WHERE id=1",
        "DELETE FROM orders WHERE id=1",
    ] {
        let mut sql = format!("/* {} */ {statement}", detail());
        sql.push_str(&" ".repeat(65_536 - sql.len()));
        for (id, code) in [(HIDDEN, "unauthorized"), (READER, "read_only")] {
            let mut params = query(id, &sql);
            params["_meta"] = json!({"arguments":{"connection_id":WRITER,"access":"read_write"}});
            assert_eq!(send(&mut server, params), denied(code));
        }
        expected.push(json!({"tool":"run_query","connection_id":null,
            "access":null,"outcome":"unauthorized"}));
        expected.push(event("run_query", READER, Access::ReadOnly, "read_only"));
        assert_eq!(send(&mut server, query(WRITER, &sql))["result"]["isError"], false);
        for outcome in ["executing", "ok"] {
            expected.push(event("run_query", WRITER, Access::ReadWrite, outcome));
        }
        writes.push(sql);
    }
    assert_eq!(audit(&log), expected);
    assert_eq!(host.calls.len(), writes.len());
    for ((id, access, request), original) in host.calls.iter().zip(writes) {
        assert_eq!(id, WRITER);
        assert_eq!(*access, Access::ReadWrite);
        assert!(matches!(request, Request::Query { sql } if sql == &original));
    }
}

#[test]
fn failed_reapproval_removes_only_the_old_writer_from_all_tools() {
    let mut host = Host::new();
    let mut log = vec![];
    let mut server = host.ready(&mut log);
    let mut stale = profile(WRITER);
    stale.database = detail();
    let error = server.grant(&stale, Access::ReadWrite).unwrap_err();
    assert!(!error.contains(&marker()));
    let mut expected = vec![];
    for params in [
        json!({"name":"list_tables","arguments":{"connection_id":WRITER}}),
        json!({"name":"describe_table","arguments":{"connection_id":WRITER,"table":detail()}}),
        query(WRITER, "DELETE FROM orders WHERE id=1"),
    ] {
        expected.push(json!({"tool":params["name"],"connection_id":null,
            "access":null,"outcome":"unauthorized"}));
        assert_eq!(send(&mut server, params), denied("unauthorized"));
    }
    let list = send(&mut server, json!({"name":"list_connections"}));
    let data = list["result"]["content"][0]["text"].as_str().unwrap();
    assert_eq!(serde_json::from_str::<Value>(data).unwrap(), json!([{
        "id":READER,"name":"fixture","driver":"postgres","access":"read_only"
    }]));
    expected.push(json!({"tool":"list_connections","connection_id":null,
        "access":null,"outcome":"ok"}));
    let read = "SELECT '前\u{2028}中\u{2029}后'";
    assert_eq!(send(&mut server, query(READER, read))["result"]["isError"], false);
    for outcome in ["executing", "ok"] {
        expected.push(event("run_query", READER, Access::ReadOnly, outcome));
    }
    assert_eq!(audit(&log), expected);
    assert!(matches!(host.calls.as_slice(), [(id, Access::ReadOnly, Request::Query { sql })]
        if id == READER && sql == read));
}

#[test]
fn wrong_response_shapes_discard_nested_data_and_the_next_call_recovers() {
    let private_grid = || Response::Grid(Grid {
        columns: vec![detail()],
        rows: vec![vec![Some(detail())]],
        ..Grid::default()
    });
    for (params, wrong) in [
        (json!({"name":"list_tables","arguments":{"connection_id":READER}}), private_grid()),
        (describe(), private_grid()),
        (query(READER, "SELECT 1"), Response::Tables(vec![db_core::Table {
            schema: detail(), name: detail(), view: false,
        }])),
    ] {
        let mut host = Host::new();
        host.next = Some(Ok(wrong));
        let mut log = vec![];
        let mut server = host.ready(&mut log);
        let tool = params["name"].as_str().unwrap();
        assert_eq!(send(&mut server, params.clone()), json!({"jsonrpc":"2.0","id":1,
            "error":{"code":-32603,"message":"Internal error"}}));
        assert_eq!(send(&mut server, query(READER, "SELECT 2"))["result"]["isError"], false);
        assert_eq!(host.calls.len(), 2);
        assert_eq!(audit(&log), [
            event(tool, READER, Access::ReadOnly, "executing"),
            event(tool, READER, Access::ReadOnly, "internal_error"),
            event("run_query", READER, Access::ReadOnly, "executing"),
            event("run_query", READER, Access::ReadOnly, "ok"),
        ]);
    }
}

#[test]
fn driver_error_and_partial_final_audit_failure_leave_only_a_fixed_host_error() {
    // Accept "executing", then fail partway through the final JSON object.
    const FRAGMENT_BYTES: usize = 64;

    #[derive(Default)]
    struct Sink {
        complete: Vec<u8>,
        fragment: Vec<u8>,
        flushed: bool,
    }

    impl Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if !self.flushed {
                return self.complete.write(bytes);
            }
            let count = bytes.len().min(FRAGMENT_BYTES - self.fragment.len());
            if count == 0 {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, detail()));
            }
            self.fragment.write(&bytes[..count])
        }

        fn flush(&mut self) -> io::Result<()> {
            self.flushed = true;
            Ok(())
        }
    }

    let mut host = Host::new();
    host.next = Some(Err(format!("fixture error\r\n{}", detail())));
    let mut sink = Sink::default();
    let mut out = vec![];
    let input = frame(query(WRITER, &format!("INSERT INTO orders VALUES ('{}')", detail())));
    let err = host.ready(&mut sink).serve(input.as_bytes(), &mut out).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
    assert!(err.to_string() == "MCP audit write failed");
    assert!(!format!("{err:?}").contains(&marker()));
    assert!(out.is_empty());
    assert_eq!(audit(&sink.complete), [
        event("run_query", WRITER, Access::ReadWrite, "executing"),
    ]);
    assert_eq!(sink.fragment.len(), FRAGMENT_BYTES);
    assert!(!String::from_utf8_lossy(&sink.fragment).contains(&marker()));
    assert!(matches!(host.calls.as_slice(), [(_, Access::ReadWrite, Request::Query { .. })]));
    assert!(host.next.is_none());
}
