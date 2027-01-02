//! Exercise discovery and validation through the public JSON-RPC boundary.
use db_core::{Driver, Grid, Profile, Request, Response, Structure};
use db_mcp::{Access, Executor, Server};
use serde_json::{json, Value};

struct Fake<'a> {
    profiles: Vec<Profile>,
    calls: &'a mut Vec<Request>,
}

impl Executor for Fake<'_> {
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
        assert_eq!(access, Access::ReadOnly);
        let response = match &request {
            Request::Tables => Response::Tables(vec![]),
            Request::Describe { .. } => Response::Structure(Structure::default()),
            Request::Query { .. } => Response::Grid(Grid::default()),
            _ => panic!("unexpected host operation"),
        };
        self.calls.push(request);
        Ok(response)
    }
}

fn profile(id: &str, driver: Driver) -> Profile {
    Profile {
        id: id.into(),
        name: format!("fixture-{id}"),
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
    }
}

struct Exchange {
    reply: Value,
    audit: Vec<Value>,
    calls: Vec<Request>,
}

fn frames(bytes: &[u8]) -> Vec<Value> {
    std::str::from_utf8(bytes).unwrap().lines()
        .map(|line| serde_json::from_str(line).unwrap()).collect()
}

fn exchange(approved: Profile, method: &str, params: Value) -> Exchange {
    let mut calls = Vec::new();
    let mut log = Vec::new();
    let mut output = Vec::new();
    let fake = Fake {
        profiles: vec![approved.clone(), profile("hidden", Driver::Postgres)],
        calls: &mut calls,
    };
    let mut server = Server::new(fake, &mut log);
    server.grant(&approved, Access::ReadOnly).unwrap();
    let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "protocolVersion":"2025-11-25","capabilities":{},
        "clientInfo":{"name":"fixture","version":"1"}
    }});
    let ready = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
    let request = json!({"jsonrpc":"2.0","id":"test","method":method,"params":params});
    let input = format!("{init}\n{ready}\n{request}\n");
    server.serve(input.as_bytes(), &mut output).unwrap();
    let mut replies = frames(&output);
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0]["result"]["protocolVersion"], "2025-11-25");
    let reply = replies.pop().unwrap();
    assert_eq!(reply["id"], "test");
    let mut audit = frames(&log);
    for event in &mut audit {
        assert!(event.as_object_mut().unwrap().remove("timestamp_ms").unwrap().is_u64());
    }
    Exchange { reply, audit, calls }
}

fn call(params: Value) -> Exchange {
    exchange(profile("open", Driver::Postgres), "tools/call", params)
}

fn invalid(params: Value, tool: Option<&str>, reason: &str, field: Option<&str>) {
    let result = call(params);
    assert_eq!(result.reply, json!({"jsonrpc":"2.0","id":"test",
        "error":{"code":-32602,"message":"Invalid params"}}));
    assert!(result.calls.is_empty());
    let mut event = json!({"tool":tool,"connection_id":null,"access":null,
        "outcome":"invalid_params","reason":reason});
    if let Some(field) = field {
        event["field"] = json!(field);
    }
    assert_eq!(result.audit, [event]);
}

fn cases() -> [(&'static str, Value, &'static [&'static str]); 4] {
    [
        ("list_connections", json!({}), &[]),
        ("list_tables", json!({"connection_id":"open"}), &["connection_id"]),
        ("describe_table", json!({
            "connection_id":"open","table":"orders","schema":"public","view":true
        }), &["connection_id","table"]),
        ("run_query", json!({"connection_id":"open","sql":"SELECT 1"}), &["connection_id","sql"]),
    ]
}

#[test]
fn discovery_matches_accepted_fields_required_arguments_and_limits() {
    let result = exchange(profile("open", Driver::Postgres), "tools/list", json!({}));
    assert!(result.calls.is_empty() && result.audit.is_empty());
    let tools = result.reply["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 15);
    for (tool, (name, args, required)) in tools.iter().take(4).zip(cases()) {
        assert_eq!(tool["name"], name);
        let description = tool["description"].as_str().unwrap();
        assert!(!description.trim().is_empty());
        let schema = &tool["inputSchema"];
        assert_eq!(schema["type"], "object");
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(schema["required"], json!(required));
        for key in required {
            assert!(description.contains(key));
        }
        let fields = schema["properties"].as_object().unwrap();
        assert_eq!(fields.len(), args.as_object().unwrap().len());
        for key in args.as_object().unwrap().keys() {
            let spec = &fields[key];
            assert!(!spec["description"].as_str().unwrap().trim().is_empty());
            if key == "view" {
                assert_eq!(spec["type"], "boolean");
                assert_eq!(spec["default"], false);
            } else {
                assert_eq!(spec["type"], "string");
                assert_eq!(spec["maxLength"], if key == "sql" { 65_536 } else { 128 });
                if key != "schema" {
                    assert_eq!(spec["minLength"], 1);
                }
            }
        }
        let ok = call(json!({"name":name,"arguments":args}));
        assert_eq!(ok.reply["result"]["isError"], false);
        assert_eq!(ok.calls.len(), usize::from(name != "list_connections"));
    }
    let schema = tools[2]["inputSchema"]["properties"]["schema"]["description"].as_str().unwrap();
    for driver in ["PostgreSQL", "MySQL", "SQLite"] {
        assert!(schema.contains(driver));
    }
    let sql = &tools[3]["inputSchema"]["properties"]["sql"];
    assert!(sql["description"].as_str().unwrap().contains("65536 个 UTF-8 字节"));
}

#[test]
fn missing_arguments_include_omitted_objects_and_each_required_field() {
    invalid(json!({}), None, "missing", Some("name"));
    for (name, args, required) in cases().into_iter().skip(1) {
        invalid(json!({"name":name}), Some(name), "missing", Some("connection_id"));
        for &key in required {
            let mut partial = args.clone();
            partial.as_object_mut().unwrap().remove(key);
            invalid(json!({"name":name,"arguments":partial}), Some(name), "missing", Some(key));
        }
    }
}

#[test]
fn extra_fields_are_rejected_without_echoing_their_names_or_values() {
    invalid(json!({"name":"list_connections","fixture_extra":"hidden"}), None, "unexpected", None);
    for (name, mut args, _) in cases() {
        args["fixture_extra"] = json!({"connection_id":"hidden"});
        invalid(json!({"name":name,"arguments":args}), Some(name), "unexpected", None);
    }
    // RPC metadata is only allowed on the outer params object.
    invalid(json!({"name":"list_tables","arguments":{"connection_id":"open","_meta":{}}}),
        Some("list_tables"), "unexpected", None);
}

#[test]
fn type_errors_distinguish_explicit_null_from_missing_and_do_not_coerce() {
    for value in [json!(null), json!(true), json!(0), json!([]), json!({"list_tables":null})] {
        invalid(json!({"name":value}), None, "wrong_type", Some("name"));
    }
    for value in [json!(null), json!("{}"), json!([]), json!(0), json!(false)] {
        invalid(json!({"name":"list_connections","arguments":value}),
            None, "wrong_type", Some("arguments"));
    }
    for (name, args, _) in cases() {
        for key in args.as_object().unwrap().keys() {
            let wrong = if key == "view" { json!("true") } else { json!(false) };
            for value in [json!(null), json!(1), json!([]), json!({}), wrong] {
                let mut bad = args.clone();
                bad[key] = value;
                invalid(json!({"name":name,"arguments":bad}), Some(name), "wrong_type", Some(key));
            }
        }
    }
}

#[test]
fn unknown_tool_names_are_never_treated_as_methods_or_logged() {
    for name in ["", "RUN_QUERY", "run_query ", "run_query\0", "fixture_unknown", &"字".repeat(80_000)] {
        invalid(json!({"name":name,"arguments":{"connection_id":"hidden","sql":"DROP TABLE x"}}),
            None, "unknown_tool", None);
    }
    let unknown = exchange(profile("open", Driver::Postgres), "tools/other", json!({}));
    assert_eq!(unknown.reply["error"]["code"], -32601);
    assert!(unknown.audit.is_empty() && unknown.calls.is_empty());
}

#[test]
fn listing_allows_omission_or_empty_object_and_only_exposes_the_grant() {
    for params in [
        json!({"name":"list_connections"}),
        json!({"name":"list_connections","arguments":{},"_meta":{"fixture":"hidden"}}),
    ] {
        let result = call(params);
        assert_eq!(result.reply["result"]["isError"], false);
        let text = result.reply["result"]["content"][0]["text"].as_str().unwrap();
        assert_eq!(serde_json::from_str::<Value>(text).unwrap(), json!([{
            "id":"open","name":"fixture-open","driver":"postgres","access":"read_only"
        }]));
        assert!(result.calls.is_empty());
        assert_eq!(result.audit, [json!({"tool":"list_connections",
            "connection_id":null,"access":null,"outcome":"ok"})]);
    }
}

#[test]
fn identifier_limit_counts_unicode_scalars_and_preserves_input() {
    let id = "连".repeat(128);
    let schema = "库".repeat(128);
    let table = "🦀".repeat(128);
    let args = json!({"connection_id":id,"schema":schema,"table":table,"view":true});
    let result = exchange(profile(&id, Driver::Postgres), "tools/call",
        json!({"name":"describe_table","arguments":args}));
    assert_eq!(result.reply["result"]["isError"], false);
    assert!(matches!(result.calls.as_slice(), [Request::Describe { table: t }]
        if t.name == table && t.schema == schema && t.view));
    for key in ["connection_id", "table", "schema"] {
        let mut bad = args.clone();
        bad[key] = json!(format!("{}字", args[key].as_str().unwrap()));
        invalid(json!({"name":"describe_table","arguments":bad}),
            Some("describe_table"), "too_long", Some(key));
    }
}

#[test]
fn blank_and_control_characters_are_rejected_before_authorization() {
    for key in ["connection_id", "table", "schema"] {
        for value in ["　 ", "x\0", "\nt", "a\u{007f}", "x\u{0085}y"] {
            let mut args = json!({"connection_id":"hidden","schema":"public","table":"orders"});
            args[key] = json!(value);
            invalid(json!({"name":"describe_table","arguments":args}),
                Some("describe_table"), "invalid_value", Some(key));
        }
    }
    for (name, key, args) in [
        ("list_tables", "connection_id", json!({"connection_id":""})),
        ("describe_table", "table", json!({"connection_id":"hidden","table":""})),
    ] {
        invalid(json!({"name":name,"arguments":args}), Some(name), "invalid_value", Some(key));
    }
}

fn query(id: &str, sql: &str) -> Value {
    json!({"name":"run_query","arguments":{"connection_id":id,"sql":sql}})
}

#[test]
fn sql_limit_counts_utf8_bytes_including_whitespace_and_rejects_nul() {
    let mut sql = String::from(" \nSELECT '字'");
    sql.push_str(&" ".repeat(65_536 - sql.len()));
    let result = call(query("open", &sql));
    assert_eq!(result.reply["result"]["isError"], false);
    assert!(matches!(result.calls.as_slice(), [Request::Query { sql: s }] if s == &sql));
    sql.push(' ');
    assert!(sql.chars().count() < 65_536);
    for id in ["open", "hidden", "absent"] {
        invalid(query(id, &sql), Some("run_query"), "too_long", Some("sql"));
        for bad in ["", " \t\n　", "SELECT 1\0", "\0DROP TABLE x"] {
            invalid(query(id, bad), Some("run_query"), "invalid_value", Some("sql"));
        }
    }
}

#[test]
fn schema_is_conditional_and_view_defaults_to_false() {
    for driver in [Driver::Mysql, Driver::Sqlite, Driver::Postgres] {
        for schema in [None, Some(""), Some("public")] {
            let mut args = json!({"connection_id":"open","table":"orders"});
            if let Some(value) = schema {
                args["schema"] = json!(value);
            }
            let result = exchange(profile("open", driver), "tools/call",
                json!({"name":"describe_table","arguments":args}));
            let expected = schema.unwrap_or_default();
            let valid = match driver {
                Driver::Postgres => !expected.is_empty(),
                Driver::Mysql | Driver::Sqlite => expected.is_empty(),
                Driver::Redis | Driver::Mongodb => unreachable!(),
            };
            if valid {
                assert_eq!(result.reply["result"]["isError"], false);
                assert!(matches!(result.calls.as_slice(), [Request::Describe { table }]
                    if table.schema == expected && table.name == "orders" && !table.view));
            } else {
                assert_eq!(result.reply["error"]["code"], -32602);
                assert!(result.calls.is_empty());
                let reason = if driver == Driver::Postgres { "missing" } else { "invalid_value" };
                assert_eq!(result.audit, [json!({"tool":"describe_table","connection_id":"open",
                    "access":"read_only","outcome":"invalid_params","reason":reason,
                    "field":"schema"})]);
            }
        }
    }
}

#[test]
fn hidden_and_absent_connections_are_indistinguishable_before_driver_checks() {
    for id in ["hidden", "absent", "OPEN", " open "] {
        for (tool, args) in [
            ("list_tables", json!({"connection_id":id})),
            ("describe_table", json!({"connection_id":id,"table":"orders"})),
            ("describe_table", json!({"connection_id":id,"table":"orders","schema":"public"})),
            ("run_query", json!({"connection_id":id,"sql":"SELECT 1"})),
            ("run_query", json!({"connection_id":id,"sql":"DROP TABLE fixture_orders"})),
        ] {
            let result = call(json!({"name":tool,"arguments":args}));
            assert_eq!(result.reply, json!({"jsonrpc":"2.0","id":"test","result":{
                "isError":true,"content":[{"type":"text","text":"unauthorized"}]
            }}));
            assert_eq!(result.audit, [json!({"tool":tool,"connection_id":null,
                "access":null,"outcome":"unauthorized"})]);
            assert!(result.calls.is_empty());
        }
    }
}

#[test]
fn malformed_arguments_never_disclose_whether_a_grant_exists() {
    for id in ["open", "hidden", "absent"] {
        invalid(json!({"name":"describe_table","arguments":{"connection_id":id}}),
            Some("describe_table"), "missing", Some("table"));
        invalid(json!({"name":"list_tables","arguments":{"connection_id":id,"database":"fixture"}}),
            Some("list_tables"), "unexpected", None);
        invalid(json!({"name":"run_query","arguments":{"connection_id":id,"sql":false}}),
            Some("run_query"), "wrong_type", Some("sql"));
        invalid(json!({"name":"run_query","arguments":{
            "connection_id":id,"sql":"DROP TABLE fixture_orders","read_only":false
        }}), Some("run_query"), "unexpected", None);
    }
}

#[test]
fn policy_denials_only_follow_successful_validation_and_authorization() {
    for (sql, outcome) in [
        ("DROP TABLE fixture_orders", "destructive_sql"),
        ("UPDATE fixture_orders SET n=1", "read_only"),
        ("SELECT 1; SELECT 2", "multiple_statements"),
    ] {
        let result = call(query("open", sql));
        assert_eq!(result.reply, json!({"jsonrpc":"2.0","id":"test","result":{
            "isError":true,"content":[{"type":"text","text":outcome}]
        }}));
        assert!(result.calls.is_empty());
        assert_eq!(result.audit, [json!({"tool":"run_query","connection_id":"open",
            "access":"read_only","outcome":outcome})]);
    }
}

#[test]
fn even_a_malformed_call_refreshes_grants_and_the_session_recovers() {
    use std::cell::Cell;

    struct ChangingCatalog<'a> {
        approved: Profile,
        available: &'a Cell<bool>,
    }

    impl Executor for ChangingCatalog<'_> {
        fn profiles(&mut self) -> &[Profile] {
            if self.available.get() {
                std::slice::from_ref(&self.approved)
            } else {
                &[]
            }
        }

        fn execute(&mut self, _: &Profile, _: Access, _: Request) -> db_core::Result<Response> {
            panic!("revoked grant must never execute")
        }
    }

    let approved = profile("open", Driver::Postgres);
    let available = Cell::new(true);
    let catalog = ChangingCatalog { approved: approved.clone(), available: &available };
    let mut audit = Vec::new();
    let mut output = Vec::new();
    let mut server = Server::new(catalog, &mut audit);
    server.grant(&approved, Access::ReadOnly).unwrap();
    let init = br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
"#;
    server.serve(&init[..], &mut output).unwrap();
    available.set(false);
    let invalid = br#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"run_query","arguments":{"connection_id":"open"}}}"#;
    server.serve(&invalid[..], &mut output).unwrap();
    available.set(true);
    let input = br#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"list_connections"}}
{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"list_tables","arguments":{"connection_id":"open"}}}
"#;
    server.serve(&input[..], &mut output).unwrap();
    let replies = frames(&output);
    assert_eq!(replies.len(), 4);
    assert_eq!(replies[1]["error"]["code"], -32602);
    assert_eq!(replies[2]["result"]["content"][0]["text"], "[]");
    assert_eq!(replies[3]["result"]["content"][0]["text"], "unauthorized");
    let log = std::str::from_utf8(&audit).unwrap();
    assert_eq!(log.lines().count(), 3);
    assert!(!log.contains("open"));
}
