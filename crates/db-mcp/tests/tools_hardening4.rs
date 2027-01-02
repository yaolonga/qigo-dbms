//! Exercise tool names, grant refresh and the wire representation of audit IDs.
use db_core::{Driver, Grid, Profile, Request, Response, Structure, Table};
use db_mcp::{Access, Executor, Server};
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    io::{self, Write},
};

const INIT: &[u8] = br#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
"#;

fn marker() -> String {
    ["fixture", "_private", "_four"].concat()
}

fn detail() -> String {
    ["postgres", "://", "fixture", ":", &marker(), "@", "fixture.invalid", "/demo"].concat()
}

struct Host {
    profiles: Vec<Profile>,
    visible: Cell<usize>,
    calls: RefCell<Vec<(String, Access, Request)>>,
}

impl Host {
    fn new(ids: &[&str]) -> Self {
        let profiles = ids.iter().map(|id| Profile {
            id: (*id).into(),
            name: "fixture".into(),
            driver: Driver::Postgres,
            host: "fixture.invalid".into(),
            port: 5432,
            user: marker(),
            database: "fixture".into(),
            tls: false,
            auth_source: String::new(),
            db_index: 0,
            redis: Default::default(),
            timeout_ms: 0,
        }).collect();
        Self { profiles, visible: Cell::new(ids.len()), calls: RefCell::default() }
    }

    fn ready<W: Write>(&self, log: W, grants: &[(usize, Access)]) -> Server<&Self, W> {
        let mut server = Server::new(self, log);
        for &(index, access) in grants {
            server.grant(&self.profiles[index], access).unwrap();
        }
        server.serve(INIT, io::sink()).unwrap();
        server
    }
}

impl Executor for &Host {
    fn profiles(&mut self) -> &[Profile] {
        &self.profiles[..self.visible.get()]
    }

    fn execute(
        &mut self,
        profile: &Profile,
        access: Access,
        request: Request,
    ) -> db_core::Result<Response> {
        let response = match &request {
            Request::Tables => Response::Tables(vec![Table {
                schema: "public".into(), name: marker(), view: false,
            }]),
            Request::Describe { .. } => Response::Structure(Structure::default()),
            Request::Query { .. } => Response::Grid(Grid {
                columns: vec![marker()],
                rows: vec![vec![Some(marker())]],
                ..Grid::default()
            }),
            _ => panic!("unexpected request"),
        };
        self.calls.borrow_mut().push((profile.id.clone(), access, request));
        Ok(response)
    }
}

fn send(server: &mut Server<impl Executor, impl Write>, input: &str) -> Value {
    let mut output = vec![];
    server.serve(input.as_bytes(), &mut output).unwrap();
    serde_json::from_slice(&output).unwrap()
}

fn call(server: &mut Server<impl Executor, impl Write>, params: Value) -> Value {
    let message = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":params});
    send(server, &message.to_string())
}

fn describe(id: &str) -> Value {
    json!({"name":"describe_table","arguments":{
        "connection_id":id,"schema":"public","table":"orders","view":true
    }})
}

fn query(id: &str, sql: &str) -> Value {
    json!({"name":"run_query","arguments":{"connection_id":id,"sql":sql}})
}

fn invalid_params() -> Value {
    json!({"jsonrpc":"2.0","id":1,"error":{"code":-32602,"message":"Invalid params"}})
}

fn denied(code: &str) -> Value {
    json!({"jsonrpc":"2.0","id":1,"result":{
        "isError":true,"content":[{"type":"text","text":code}]
    }})
}

fn invalid(tool: Option<&str>, reason: &str, field: Option<&str>) -> Value {
    let mut event = json!({"tool":tool,"connection_id":null,"access":null,
        "outcome":"invalid_params","reason":reason});
    if let Some(field) = field {
        event["field"] = json!(field);
    }
    event
}

fn event(tool: &str, id: &str, access: Access, outcome: &str) -> Value {
    json!({"tool":tool,"connection_id":id,"access":access,"outcome":outcome})
}

fn assert_audit(log: &[u8], expected: &[Value]) {
    let text = std::str::from_utf8(log).unwrap();
    assert!(!text.contains(&marker()));
    assert!(text.ends_with('\n'));
    let events: Vec<_> = text.lines().map(|line| {
        let mut event: Value = serde_json::from_str(line).unwrap();
        assert!(event.as_object_mut().unwrap().remove("timestamp_ms").unwrap().is_u64());
        event
    }).collect();
    assert_eq!(events, expected);
}

#[test]
fn discovery_explains_the_blank_rule_only_on_name_fields() {
    let host = Host::new(&[]);
    let mut log = vec![];
    let reply = send(&mut host.ready(&mut log, &[]),
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#);
    let mut count = 0;
    for tool in reply["result"]["tools"].as_array().unwrap() {
        for (key, spec) in tool["inputSchema"]["properties"].as_object().unwrap() {
            let name = matches!(key.as_str(), "connection_id" | "table" | "schema" | "key" | "database" | "collection");
            assert_eq!(spec["description"].as_str().unwrap().contains("默认可忽略字符"), name);
            count += usize::from(name);
        }
    }
    assert_eq!(count, 28);
    assert!(log.is_empty());
}

#[test]
fn audit_escapes_invisible_scalars_but_decodes_to_the_exact_approved_id() {
    // Include a literal escape, a quote and both BMP and supplementary characters.
    let id = "库\\u202e\"\u{202e}\u{fe0f}\u{e0100}\u{e0fff}";
    let host = Host::new(&[id]);
    let mut log = vec![];
    let mut server = host.ready(&mut log, &[(0, Access::ReadOnly)]);
    let mut missing = describe(id);
    missing["arguments"]["schema"] = json!("");
    missing["arguments"]["table"] = json!(detail());
    assert_eq!(call(&mut server, missing), invalid_params());
    assert_eq!(call(&mut server, query(id, "DELETE FROM t WHERE id=1")), denied("read_only"));
    assert_eq!(call(&mut server, query(id, "SELECT 1"))["result"]["isError"], false);
    let raw = std::str::from_utf8(&log).unwrap();
    for line in raw.lines() {
        assert!(line.contains(r#"库\\u202e\"\u202e\ufe0f\udb40\udd00\udb43\udfff"#));
    }
    assert_audit(&log, &[
        json!({"tool":"describe_table","connection_id":id,"access":"read_only",
            "outcome":"invalid_params","reason":"missing","field":"schema"}),
        event("run_query", id, Access::ReadOnly, "read_only"),
        event("run_query", id, Access::ReadOnly, "executing"),
        event("run_query", id, Access::ReadOnly, "ok"),
    ]);
}

#[test]
fn newly_covered_ignorable_ranges_fail_grant_and_all_three_name_fields() {
    let edges = "\u{ad}\u{34f}\u{115f}\u{1160}\u{17b4}\u{17b5}\u{180b}\u{180f}\
        \u{2061}\u{2065}\u{206a}\u{206f}\u{3164}\u{fe00}\u{fe0f}\u{ffa0}\u{fff0}\u{fff8}\
        \u{1bca0}\u{1bca3}\u{1d173}\u{1d17a}\u{e0000}\u{e007f}\u{e0100}\u{e0fff}";
    for ch in edges.chars() {
        let name = format!("\u{3000}{ch}\u{200b} ");
        let host = Host::new(&["approved", &name]);
        let mut log = vec![];
        let mut server = host.ready(&mut log, &[(0, Access::ReadWrite)]);
        assert!(server.grant(&host.profiles[1], Access::ReadWrite).is_err(), "{ch:?}");
        let mut expected = vec![];
        for field in ["connection_id", "table", "schema"] {
            let mut params = describe("approved");
            params["arguments"][field] = json!(name);
            assert_eq!(call(&mut server, params), invalid_params(), "{field} {ch:?}");
            expected.push(invalid(Some("describe_table"), "invalid_value", Some(field)));
        }
        assert_audit(&log, &expected);
        assert!(host.calls.borrow().is_empty());
    }
}

#[test]
fn escaped_selectors_remain_distinct_in_methods_tools_and_parameter_keys() {
    let id = "open\u{e0100}";
    let host = Host::new(&[id]);
    let mut log = vec![];
    let mut server = host.ready(&mut log, &[(0, Access::ReadOnly)]);
    for (method, code) in [(r"\u00ad\udb40\udd00", -32600), (r"tools/call\udb40\udd00", -32601)] {
        let input = format!(r#"{{"jsonrpc":"2.0","id":1,"method":"{method}"}}"#);
        assert_eq!(send(&mut server, &input)["error"]["code"], code);
    }
    let input = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
        "\u006eame":"run\u005fquery","\u0061rguments":{
        "connection\u005fid":"open\udb40\udd00","\u0073ql":"SELECT 1"}}}"#.replace('\n', "");
    for token in [r"run\u005fquery", r"\u0073ql"] {
        let bad = input.replace(token, &format!(r"{token}\udb40\udd00"));
        assert_eq!(send(&mut server, &bad), invalid_params());
    }
    assert_eq!(send(&mut server, &input)["result"]["isError"], false);
    assert!(matches!(host.calls.borrow().as_slice(),
        [(actual, Access::ReadOnly, Request::Query { sql })] if actual == id && sql == "SELECT 1"));
    assert_audit(&log, &[
        invalid(None, "unknown_tool", None),
        invalid(Some("run_query"), "missing", Some("sql")),
        event("run_query", id, Access::ReadOnly, "executing"),
        event("run_query", id, Access::ReadOnly, "ok"),
    ]);
}

#[test]
fn invisible_key_suffixes_neither_supply_nor_override_declared_fields() {
    let host = Host::new(&["open"]);
    let mut log = vec![];
    let mut server = host.ready(&mut log, &[(0, Access::ReadWrite)]);
    let mut expected = vec![];
    for key in ["name", "arguments", "_meta", "connection_id", "table", "schema", "view", "sql"] {
        let outer = matches!(key, "name" | "arguments" | "_meta");
        let tool = if key == "sql" { "run_query" } else { "describe_table" };
        for keep in [false, true] {
            let mut params = if key == "sql" {
                query("open", "DELETE FROM t WHERE id=1")
            } else {
                describe("open")
            };
            params["_meta"] = json!({"access":"read_write"});
            let fields = if outer { &mut params } else { &mut params["arguments"] };
            let alias = format!("{key}\u{034f}");
            fields[&alias] = fields[key].clone();
            if keep {
                fields[&alias] = json!(detail());
            } else {
                fields.as_object_mut().unwrap().remove(key);
            }
            assert_eq!(call(&mut server, params), invalid_params(), "{key} {keep}");
            let audited = (!outer).then_some(tool);
            expected.push(if !keep && matches!(key, "name" | "connection_id" | "table" | "sql") {
                invalid(audited, "missing", Some(key))
            } else {
                invalid(audited, "unexpected", None)
            });
        }
    }
    assert!(host.calls.borrow().is_empty());
    assert_audit(&log, &expected);
}

#[test]
fn first_visible_scalar_at_128_is_preserved_and_129_is_always_too_long() {
    let prefix = "\u{e0100}".repeat(127);
    let id = format!("{prefix}库");
    let schema = format!("\u{2070}{prefix}");
    let table = format!("{prefix}\u{fe10}");
    let blank = format!("{prefix}\u{e0fff}");
    let long = format!("{blank}库");
    let host = Host::new(&[&id, &blank, &long]);
    let mut log = vec![];
    let mut server = host.ready(&mut log, &[(0, Access::ReadOnly)]);
    for denied in &host.profiles[1..] {
        assert!(server.grant(denied, Access::ReadWrite).is_err());
    }
    let mut valid = describe(&id);
    valid["arguments"]["schema"] = json!(schema);
    valid["arguments"]["table"] = json!(table);
    let mut expected = vec![];
    for field in ["connection_id", "schema", "table"] {
        for (name, reason) in [(&blank, "invalid_value"), (&long, "too_long")] {
            let mut bad = valid.clone();
            bad["arguments"][field] = json!(name);
            assert_eq!(call(&mut server, bad), invalid_params());
            expected.push(invalid(Some("describe_table"), reason, Some(field)));
        }
    }
    assert_eq!(call(&mut server, valid)["result"]["isError"], false);
    assert!(matches!(host.calls.borrow().as_slice(),
        [(actual, Access::ReadOnly, Request::Describe { table: t })]
            if *actual == id && t.name == table && t.schema == schema && t.view));
    for outcome in ["executing", "ok"] {
        expected.push(event("describe_table", &id, Access::ReadOnly, outcome));
    }
    assert_audit(&log, &expected);
}

#[test]
fn selector_variants_of_one_id_have_independent_write_permissions() {
    let reader = "表\u{e0100}";
    let writer = "表\u{fe00}";
    let hidden = "表\u{e0101}";
    let host = Host::new(&[reader, writer, hidden]);
    let mut log = vec![];
    let mut server = host.ready(&mut log, &[(0, Access::default()), (1, Access::ReadWrite)]);
    let sql = format!("UPDATE orders SET label='{}' WHERE id=7", detail());
    for (id, code) in [(hidden, "unauthorized"), ("表", "unauthorized"), (reader, "read_only")] {
        let mut params = query(id, &sql);
        params["_meta"] = json!({"connection_id":writer,"access":"read_write","read_only":false});
        assert_eq!(call(&mut server, params), denied(code));
    }
    assert_eq!(call(&mut server, query(writer, &sql))["result"]["isError"], false);
    assert!(matches!(host.calls.borrow().as_slice(),
        [(id, Access::ReadWrite, Request::Query { sql: text })] if id == writer && text == &sql));
    let unauthorized = json!({"tool":"run_query","connection_id":null,
        "access":null,"outcome":"unauthorized"});
    assert_audit(&log, &[
        unauthorized.clone(), unauthorized,
        event("run_query", reader, Access::ReadOnly, "read_only"),
        event("run_query", writer, Access::ReadWrite, "executing"),
        event("run_query", writer, Access::ReadWrite, "ok"),
    ]);
}

#[test]
fn transient_duplicate_during_invalid_call_revokes_only_that_exact_grant() {
    let writer = "group";
    let reader = "group\u{ad}";
    let mut host = Host::new(&[writer, reader, writer]);
    host.profiles[2].tls = true;
    host.visible.set(2);
    let mut log = vec![];
    let mut server = host.ready(&mut log, &[(0, Access::ReadWrite), (1, Access::ReadOnly)]);
    host.visible.set(3);
    assert_eq!(call(&mut server, query("\u{ad}", "SELECT 1")), invalid_params());
    host.visible.set(2);

    let list = call(&mut server, json!({"name":"list_connections"}));
    let text = list["result"]["content"][0]["text"].as_str().unwrap();
    assert_eq!(serde_json::from_str::<Value>(text).unwrap(), json!([{
        "id":reader,"name":"fixture","driver":"postgres","access":"read_only"
    }]));
    let mut expected = vec![
        invalid(Some("run_query"), "invalid_value", Some("connection_id")),
        json!({"tool":"list_connections","connection_id":null,"access":null,"outcome":"ok"}),
    ];
    let write = query(writer, "INSERT INTO t VALUES (1)");
    for params in [
        json!({"name":"list_tables","arguments":{"connection_id":writer}}),
        describe(writer),
        write.clone(),
    ] {
        expected.push(json!({"tool":params["name"],"connection_id":null,
            "access":null,"outcome":"unauthorized"}));
        assert_eq!(call(&mut server, params), denied("unauthorized"));
    }
    server.grant(&host.profiles[0], Access::default()).unwrap();
    assert_eq!(call(&mut server, write), denied("read_only"));
    expected.push(event("run_query", writer, Access::ReadOnly, "read_only"));
    for id in [reader, writer] {
        assert_eq!(call(&mut server, query(id, "SELECT 2"))["result"]["isError"], false);
        for outcome in ["executing", "ok"] {
            expected.push(event("run_query", id, Access::ReadOnly, outcome));
        }
    }
    assert!(matches!(host.calls.borrow().as_slice(), [
        (a, Access::ReadOnly, Request::Query { sql: first }),
        (b, Access::ReadOnly, Request::Query { sql: second }),
    ] if a == reader && b == writer && first == "SELECT 2" && second == first));
    assert_audit(&log, &expected);
}

#[test]
fn successful_payloads_request_ids_and_audit_shaped_metadata_stay_out_of_audit() {
    let id = "read\u{2063}";
    let host = Host::new(&[id]);
    let mut log = vec![];
    let mut server = host.ready(&mut log, &[(0, Access::ReadOnly)]);
    let mut expected = vec![];
    for mut params in [
        json!({"name":"list_tables","arguments":{"connection_id":id}}),
        query(id, &format!("SELECT '{}'", detail())),
    ] {
        params["_meta"] = json!({
            "timestamp_ms":marker(),"tool":detail(),"connection_id":detail(),"access":"read_write",
            "field":marker(),"reason":marker(),"outcome":marker()
        });
        let frame = json!({"jsonrpc":"2.0","id":marker(),"method":"tools/call","params":params});
        let reply = send(&mut server, &frame.to_string());
        assert_eq!(reply["id"], marker());
        assert_eq!(reply["result"]["isError"], false);
        assert!(reply["result"]["content"][0]["text"].as_str().unwrap().contains(&marker()));
        for outcome in ["executing", "ok"] {
            expected.push(event(params["name"].as_str().unwrap(), id, Access::ReadOnly, outcome));
        }
    }
    assert_eq!(host.calls.borrow().len(), 2);
    assert_audit(&log, &expected);
}

#[test]
fn failure_between_escaped_surrogates_blocks_execution_and_hides_sink_error() {
    #[derive(Default)]
    struct Sink(Vec<u8>);

    impl Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.0.ends_with(br"\udb40") {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, detail()));
            }
            self.0.write(&bytes[..bytes.len().min(1)])
        }

        fn flush(&mut self) -> io::Result<()> {
            panic!("no complete event")
        }
    }

    let id = "write\u{e0100}";
    let host = Host::new(&[id]);
    let mut sink = Sink::default();
    let mut server = host.ready(&mut sink, &[(0, Access::ReadWrite)]);
    let params = query(id, &format!("DELETE FROM t WHERE label='{}'", detail()));
    let frame = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":params});
    let mut out = vec![];
    let err = server.serve(frame.to_string().as_bytes(), &mut out).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
    assert!(err.to_string() == "MCP audit write failed");
    assert!(!format!("{err:?}").contains(&marker()));
    assert!(sink.0.ends_with(br"write\udb40"));
    assert!(!String::from_utf8_lossy(&sink.0).contains(&marker()));
    assert!(out.is_empty());
    assert!(host.calls.borrow().is_empty());
}
