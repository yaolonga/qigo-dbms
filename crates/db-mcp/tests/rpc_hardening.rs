//! Exercise the NDJSON boundary, including requests that must never reach tools.
use db_core::{Driver, Profile, Request, Response};
use db_mcp::{Access, Executor, Server};
use serde_json::{json, Value};

const INIT: &str = r#"{"jsonrpc":"2.0","id":"init","method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}}"#;
const READY: &str = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
const PING: &str = r#"{"jsonrpc":"2.0","id":0,"method":"ping"}"#;

fn profile(id: &str) -> Profile {
    Profile {
        id: id.into(),
        name: format!("fixture-{id}"),
        driver: Driver::Postgres,
        host: "fixture.invalid".into(),
        port: 5432,
        user: "fixture_user".into(),
        database: "fixture_db".into(),
        tls: false,
            auth_source: String::new(),
            db_index: 0,
            redis: Default::default(),
            timeout_ms: 0,
    }
}

struct Fake<'a> {
    profiles: [Profile; 2],
    reads: &'a mut usize,
    calls: &'a mut usize,
}

impl Executor for Fake<'_> {
    fn profiles(&mut self) -> &[Profile] {
        *self.reads += 1;
        &self.profiles
    }

    fn execute(
        &mut self,
        profile: &Profile,
        access: Access,
        request: Request,
    ) -> db_core::Result<Response> {
        assert_eq!(profile, &self.profiles[0]);
        assert_eq!(access, Access::ReadOnly);
        *self.calls += 1;
        match request {
            Request::Tables => Ok(Response::Tables(vec![])),
            Request::Query { .. } => Err("fixture_driver_detail".into()),
            Request::Describe { .. } => Ok(Response::Databases(vec!["fixture_wrong_type".into()])),
            _ => panic!("unexpected host operation"),
        }
    }
}

struct Exchange {
    replies: Vec<Value>,
    audit: Vec<Value>,
    refreshes: usize,
    calls: usize,
}

fn frames(bytes: &[u8]) -> Vec<Value> {
    assert!(bytes.is_empty() || bytes.ends_with(b"\n"));
    std::str::from_utf8(bytes).unwrap().lines()
        .map(|line| serde_json::from_str(line).unwrap()).collect()
}

fn exchange(input: &str) -> Exchange {
    let (mut reads, mut calls) = (0, 0);
    let (mut log, mut output) = (Vec::new(), Vec::new());
    let fake = Fake {
        profiles: [profile("open"), profile("hidden")],
        reads: &mut reads,
        calls: &mut calls,
    };
    let mut server = Server::new(fake, &mut log);
    server.grant(&profile("open"), Access::ReadOnly).unwrap();
    server.serve(input.as_bytes(), &mut output).unwrap();
    let mut audit = frames(&log);
    for event in &mut audit {
        assert!(event.as_object_mut().unwrap().remove("timestamp_ms").unwrap().is_u64());
    }
    // Only the initial grant reads the catalog outside tool invocation.
    Exchange { replies: frames(&output), audit, refreshes: reads - 1, calls }
}

fn rpc_only(input: &str) -> Vec<Value> {
    let result = exchange(input);
    assert_eq!(result.refreshes, 0);
    assert_eq!(result.calls, 0);
    assert!(result.audit.is_empty());
    result.replies
}

fn error(id: Value, code: i32) -> Value {
    let message = match code {
        -32700 => "Parse error",
        -32600 => "Invalid Request",
        -32601 => "Method not found",
        -32602 => "Invalid params",
        -32603 => "Internal error",
        -32002 => "Server not initialized",
        _ => panic!("unexpected error code"),
    };
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

fn pong(id: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":{}})
}

#[test]
fn strings_and_integers_round_trip_without_coercion_on_success_and_error() {
    for id in [
        json!(""), json!("0"), json!("null"), json!("栖🌊\n\"\\\0"), json!(0), json!(-1),
        json!(i64::MIN), json!(i64::MAX), json!(u64::MAX),
    ] {
        let input = format!(
            r#"{{"jsonrpc":"2.0","id":{id},"method":"ping"}}
{{"jsonrpc":"2.0","id":{id},"method":"fixture_unknown"}}
{{"jsonrpc":"2.0","id":{id},"method":"ping","params":null}}"#
        );
        assert_eq!(rpc_only(&input), [
            pong(id.clone()), error(id.clone(), -32601), error(id, -32602),
        ]);
    }
}

#[test]
fn explicit_null_and_invalid_ids_never_run_authorized_calls() {
    let mut input = format!("{INIT}\n{READY}\n");
    let ids = [
        "null", "false", "true", "[]", r#"{"fixture_id":1}"#, "-0", "1.5", "1.0", "1e0",
        "-9223372036854775809", "18446744073709551616",
    ];
    let params = json!({"name":"list_tables","arguments":{"connection_id":"open"}});
    for id in ids {
        // Interpolate the raw numeric token so serialization cannot normalize it.
        let request = format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{params}}}"#);
        input.push_str(&request);
        input.push('\n');
    }
    input.push_str(PING);
    let replies = rpc_only(&input);
    assert_eq!(replies.len(), ids.len() + 2);
    assert_eq!(replies[0]["id"], "init");
    assert_eq!(replies[1..=ids.len()], vec![error(Value::Null, -32600); ids.len()]);
    assert_eq!(replies.last().unwrap(), &pong(json!(0)));
}

#[test]
fn malformed_envelopes_and_incoming_responses_never_dispatch() {
    let input = r#"{"id":"fixture_bad_json",
{"jsonrpc":"2.0","method":"ping","id":1e999}
null
[{"jsonrpc":"2.0","id":1,"method":"ping"}]
{"method":"ping","id":2}
{"jsonrpc":2,"method":"ping","id":3}
{"jsonrpc":"2.0","id":4,"result":{"fixture_data":1}}
{"jsonrpc":"2.0","id":5,"error":{"message":"fixture_error"}}
{"jsonrpc":"2.0","id":6,"method":"ping","result":null}
{"jsonrpc":"2.0","id":7,"method":"ping","error":null}
{"jsonrpc":"2.0","id":8,"method":[]}
{"jsonrpc":"2.0","method":null}
{"jsonrpc":"1.0","method":"ping"}
"#;
    let mut expected = vec![
        error(Value::Null, -32700), error(Value::Null, -32700),
        error(Value::Null, -32600), error(Value::Null, -32600),
    ];
    expected.extend((2..=8).map(|id| error(json!(id), -32600)));
    expected.extend([error(Value::Null, -32600), error(Value::Null, -32600), pong(json!(0))]);
    assert_eq!(rpc_only(&format!("{input}{PING}")), expected);
}

#[test]
fn unknown_methods_are_exact_and_bounded_by_decoded_unicode_scalars() {
    for method in ["Ping", "ping ", "tools/call/extra", "notifications/initialized",
        &"x".repeat(127), &"x".repeat(128), &"🌊".repeat(128)] {
        let request = json!({"jsonrpc":"2.0","id":"r","method":method});
        assert_eq!(rpc_only(&request.to_string()), [error(json!("r"), -32601)]);
    }
    for method in ["", " \u{3000}", "ping\n", "tools/call\0", &"x".repeat(129),
        &"🌊".repeat(129), &"x".repeat(1024 * 1024 - 100)] {
        let request = json!({"jsonrpc":"2.0","id":9,"method":method}).to_string();
        assert!(request.len() < 1024 * 1024);
        let input = format!("{request}\n{PING}");
        assert_eq!(rpc_only(&input), [error(json!(9), -32600), pong(json!(0))]);
    }
}

#[test]
fn escaped_names_are_checked_after_decoding_and_before_params_or_notifications() {
    let at_limit = r"\u0061".repeat(128);
    let over_limit = format!(r"{at_limit}\u0061");
    let input = format!(
        r#"{{"jsonrpc":"2.0","method":"{at_limit}"}}
{{"jsonrpc":"2.0","id":1,"method":"{at_limit}"}}
{{"jsonrpc":"2.0","method":"{over_limit}"}}
{{"jsonrpc":"2.0","id":2,"method":"{over_limit}","params":false}}
{PING}"#
    );
    assert_eq!(rpc_only(&input), [
        error(json!(1), -32601), error(Value::Null, -32600), error(json!(2), -32600),
        pong(json!(0)),
    ]);
}

#[test]
fn invalid_params_and_metadata_stop_before_phase_checks_or_tool_dispatch() {
    let mut input = String::new();
    let mut expected = Vec::new();
    for method in ["ping", "initialize", "tools/list", "tools/call", "fixture_unknown"] {
        for bad in [json!(null), json!(false), json!(1), json!("fixture"), json!([])] {
            for params in [bad.clone(), json!({"_meta":bad})] {
                let id = expected.len();
                let request = json!({"jsonrpc":"2.0","method":method,"id":id,"params":params});
                let notification = json!({"jsonrpc":"2.0","method":method,"params":params});
                input.push_str(&format!("{request}\n{notification}\n"));
                expected.push(error(json!(id), -32602));
            }
        }
    }
    assert_eq!(rpc_only(&input), expected);
    let ready = format!("{INIT}\n{READY}\n{input}");
    assert_eq!(rpc_only(&ready)[1..], expected);
}

#[test]
fn only_a_valid_initialized_notification_completes_the_handshake() {
    let mut init_notification: Value = serde_json::from_str(INIT).unwrap();
    init_notification.as_object_mut().unwrap().remove("id");
    let messages = r#"{"jsonrpc":"2.0","id":"request","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":null,"method":"notifications/initialized"}
{"jsonrpc":"2.0","method":"notifications/initialized","params":null}
{"jsonrpc":"2.0","method":"notifications/initialized","params":{"_meta":[]}}
{"jsonrpc":"2.0","method":"notifications/initialized","params":{"extra":true}}
{"jsonrpc":"2.0","method":"tools/list","id":2}
{"jsonrpc":"2.0","method":"notifications/initialized","params":{"_meta":{"fixture":true}}}
{"jsonrpc":"2.0","method":"tools/list","id":3,"params":{"_meta":{}}}"#;
    let early = r#"{"jsonrpc":"2.0","method":"tools/call","id":1}"#;
    let input = format!("{init_notification}\n{READY}\n{early}\n{INIT}\n{messages}\n{INIT}");
    let replies = rpc_only(&input);
    assert_eq!(replies.len(), 7);
    assert_eq!(replies[0], error(json!(1), -32002));
    assert_eq!(replies[1]["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(replies[2], error(json!("request"), -32601));
    assert_eq!(replies[3], error(Value::Null, -32600));
    assert_eq!(replies[4], error(json!(2), -32002));
    assert_eq!(replies[5]["id"], 3);
    assert_eq!(replies[5]["result"]["tools"].as_array().unwrap().len(), 15);
    assert_eq!(replies[6], error(json!("init"), -32600));
}

#[test]
fn malformed_initialize_fields_do_not_advance_the_session() {
    let mut input = String::new();
    let mut expected = Vec::new();
    for (field, value) in [
        ("/params/protocolVersion", json!(123)),
        ("/params/protocolVersion", json!("  ")),
        ("/params/capabilities", json!([])),
        ("/params/clientInfo", json!(null)),
        ("/params/clientInfo/name", json!("")),
        ("/params/clientInfo/version", json!({})),
    ] {
        let mut request: Value = serde_json::from_str(INIT).unwrap();
        *request.pointer_mut(field).unwrap() = value;
        input.push_str(&format!("{request}\n"));
        expected.push(error(json!("init"), -32602));
    }
    input.push_str(INIT);
    let mut replies = rpc_only(&input);
    assert_eq!(replies.pop().unwrap()["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(replies, expected);
}

#[test]
fn empty_params_are_method_specific_and_only_object_metadata_is_removed() {
    let messages = r#"{"jsonrpc":"2.0","method":"ping","id":1,"params":{}}
{"jsonrpc":"2.0","method":"ping","id":2,"params":{"_meta":{"fixture":"ignored"}}}
{"jsonrpc":"2.0","method":"ping","id":3,"params":{"_meta":{},"extra":1}}
{"jsonrpc":"2.0","method":"tools/list","id":4,"params":{"cursor":"fixture"}}
{"jsonrpc":"2.0","method":"tools/call","id":5}
{"jsonrpc":"2.0","method":"tools/call","id":6,"params":{"_meta":{"name":"list_connections"}}}"#;
    let result = exchange(&format!("{INIT}\n{READY}\n{messages}"));
    assert_eq!(result.replies[1..], [
        pong(json!(1)), pong(json!(2)), error(json!(3), -32602), error(json!(4), -32602),
        error(json!(5), -32602), error(json!(6), -32602),
    ]);
    assert_eq!((result.refreshes, result.calls), (2, 0));
    let missing = json!({"tool":null,"connection_id":null,"access":null,
        "outcome":"invalid_params","reason":"missing","field":"name"});
    assert_eq!(result.audit, [missing.clone(), missing]);
}

fn tool_result(id: Value, text: &str, failed: bool) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":{
        "content":[{"type":"text","text":text}],"isError":failed
    }})
}

#[test]
fn only_the_request_can_run_the_authorized_tool() {
    let params = json!({"name":"list_tables","arguments":{"connection_id":"open"},
        "_meta":{"connection_id":"hidden","fixture":true}});
    let notification = json!({"jsonrpc":"2.0","method":"tools/call","params":params});
    let request = json!({"jsonrpc":"2.0","method":"tools/call","params":params,"id":""});
    let other = r#"{"jsonrpc":"2.0","method":"fixture_unknown"}
{"jsonrpc":"2.0","method":"ping"}
{"jsonrpc":"2.0","method":"tools/list"}
{"jsonrpc":"2.0","method":"tools/call","params":{"name":"fixture_unknown"}}"#;
    let input = format!("{INIT}\n{READY}\n{notification}\n{other}\n{request}\n{notification}\n{PING}");
    let result = exchange(&input);
    assert_eq!(result.replies[1..], [tool_result(json!(""), "[]", false), pong(json!(0))]);
    assert_eq!((result.refreshes, result.calls), (1, 1));
    assert_eq!(result.audit, ["executing", "ok"].map(|outcome| json!({
        "tool":"list_tables","connection_id":"open","access":"read_only","outcome":outcome
    })));
}

#[test]
fn hidden_and_absent_connections_are_indistinguishable_before_schema_and_sql_checks() {
    for id in ["hidden", "fixture_absent"] {
        let mut input = format!("{INIT}\n{READY}\n");
        let mut expected = Vec::new();
        let mut audit = Vec::new();
        for (name, arguments) in [
            ("list_tables", json!({"connection_id":id})),
            ("describe_table", json!({"connection_id":id,"table":"fixture_table"})),
            ("run_query", json!({"connection_id":id,"sql":"SELECT 'fixture_literal'"})),
            ("run_query", json!({"connection_id":id,"sql":"DROP TABLE fixture_table"})),
        ] {
            let request_id = json!(expected.len());
            let request = json!({"jsonrpc":"2.0","id":request_id,"method":"tools/call",
                "params":{"name":name,"arguments":arguments,"_meta":{"fixture":id}}});
            input.push_str(&format!("{request}\n"));
            expected.push(tool_result(request_id, "unauthorized", true));
            audit.push(json!({"tool":name,"connection_id":null,"access":null,
                "outcome":"unauthorized"}));
        }
        let result = exchange(&input);
        assert_eq!(result.replies[1..], expected);
        assert_eq!(result.audit, audit);
        assert_eq!((result.refreshes, result.calls), (4, 0));
    }
}

#[test]
fn unknown_methods_unknown_tools_and_bad_arguments_have_distinct_audit_boundaries() {
    let messages = r#"{"jsonrpc":"2.0","id":1,"method":"fixture_method","params":{"connection_id":"hidden"}}
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"fixture_tool","arguments":{"connection_id":"hidden"}}}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"run_query","arguments":{"connection_id":"hidden","sql":[]}}}"#;
    let result = exchange(&format!("{INIT}\n{READY}\n{messages}"));
    assert_eq!(result.replies[1..], [
        error(json!(1), -32601), error(json!(2), -32602), error(json!(3), -32602),
    ]);
    assert_eq!((result.refreshes, result.calls), (2, 0));
    assert_eq!(result.audit, [
        json!({"tool":null,"connection_id":null,"access":null,"outcome":"invalid_params",
            "reason":"unknown_tool"}),
        json!({"tool":"run_query","connection_id":null,"access":null,"outcome":"invalid_params",
            "reason":"wrong_type","field":"sql"}),
    ]);
}

#[test]
fn execution_and_internal_errors_never_include_driver_details_or_mismatched_data() {
    let messages = r#"{"jsonrpc":"2.0","id":"q","method":"tools/call","params":{"name":"run_query","arguments":{"connection_id":"open","sql":"SELECT 'fixture_literal'"}}}
{"jsonrpc":"2.0","id":"d","method":"tools/call","params":{"name":"describe_table","arguments":{"connection_id":"open","table":"fixture_table","schema":"fixture_schema"}}}"#;
    let result = exchange(&format!("{INIT}\n{READY}\n{messages}\n{PING}"));
    assert_eq!(result.replies[1..], [
        tool_result(json!("q"), "execution_failed", true),
        error(json!("d"), -32603),
        pong(json!(0)),
    ]);
    assert_eq!((result.refreshes, result.calls), (2, 2));
    let expected = [
        ("run_query", "executing"),
        ("run_query", "execution_failed"),
        ("describe_table", "executing"),
        ("describe_table", "internal_error"),
    ];
    assert_eq!(result.audit, expected.map(|(tool, outcome)| json!({
        "tool":tool,"connection_id":"open","access":"read_only","outcome":outcome
    })));
}
