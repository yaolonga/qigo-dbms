use super::*;
use db_core::{Driver, Grid, Structure, Table, MAX_ROWS};
use serde_json::{json, Value};

const INIT: &str = r#"{"jsonrpc":"2.0","id":"hello","method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}}"#;
const READY: &str = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;

fn profile(id: &str) -> Profile {
    Profile {
        id: id.into(),
        name: format!("demo-{id}"),
        driver: Driver::Postgres,
        host: "fixture.invalid".into(),
        port: 5432,
        user: "fixture_user".into(),
        database: "fixture_db".into(),
        tls: true,
            auth_source: String::new(),
            db_index: 0,
            redis: Default::default(),
            timeout_ms: 0,
    }
}

#[derive(Default)]
struct Fake {
    profiles: Vec<Profile>,
    calls: Vec<(Profile, Access, Request)>,
    next: Option<db_core::Result<Response>>,
}

impl Executor for Fake {
    fn profiles(&mut self) -> &[Profile] {
        &self.profiles
    }

    fn execute(
        &mut self,
        profile: &Profile,
        access: Access,
        request: Request,
    ) -> db_core::Result<Response> {
        let response = match &request {
            Request::Tables => Response::Tables(vec![Table {
                schema: "public".into(),
                name: "orders".into(),
                view: true,
            }]),
            Request::Describe { .. } => Response::Structure(Structure::default()),
            Request::Query { .. } => Response::Grid(Grid {
                columns: vec!["id".into(), "id".into()],
                rows: vec![vec![Some("9223372036854775807".into()), None]],
                ..Grid::default()
            }),
            Request::Databases => Response::Databases(vec!["shop".into()]),
            Request::Mongo { operation, .. } => match operation {
                db_core::MongoOperation::Collections => Response::MongoCollections(vec![]),
                db_core::MongoOperation::Stats { .. } => Response::MongoStats(Default::default()),
                db_core::MongoOperation::Indexes { .. } => Response::MongoIndexes(vec![]),
                _ => Response::MongoDocuments(db_core::MongoPage {
                    documents: (0..3).map(|n| db_core::MongoDocument {
                        value: json!({"n": n}), truncated: false,
                    }).collect(),
                    has_more: false,
                }),
            },
            Request::RedisScan {cursor,..}=>Response::RedisKeys(db_core::RedisKeyPage{cursor:cursor.clone(),keys:vec![]}),
            _ => panic!("unexpected request"),
        };
        self.calls.push((profile.clone(), access, request));
        self.next.take().unwrap_or(Ok(response))
    }
}

type TestServer = Server<Fake, Vec<u8>>;

fn new_server() -> TestServer {
    Server::new(Fake {
        profiles: vec![profile("open"), profile("hidden")],
        ..Fake::default()
    }, Vec::new())
}

fn exchange<W: Write>(server: &mut Server<Fake, W>, input: &str) -> Vec<Value> {
    let mut output = Vec::new();
    server.serve(input.as_bytes(), &mut output).unwrap();
    String::from_utf8(output).unwrap().lines()
        .map(|line| serde_json::from_str(line).unwrap()).collect()
}

fn ready(access: Access) -> TestServer {
    let mut server = new_server();
    server.grant(&profile("open"), access).unwrap();
    assert_eq!(exchange(&mut server, &format!("{INIT}\n{READY}\n")).len(), 1);
    server
}

fn tool_call(name: &str, args: Value) -> String {
    json!({"jsonrpc":"2.0","id":7,"method":"tools/call",
        "params":{"name":name,"arguments":args}}).to_string()
}

fn call(server: &mut TestServer, name: &str, args: Value) -> Value {
    let replies = exchange(server, &tool_call(name, args));
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0]["id"], 7);
    replies.into_iter().next().unwrap()
}

fn data(reply: Value) -> Value {
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

fn denied(reply: Value, reason: &str) {
    assert_eq!(reply["result"]["isError"], true, "{reply}");
    assert_eq!(reply["result"]["content"][0]["text"], reason);
}

#[test]
fn handshake_version_negotiation_and_notification_order() {
    let mut server = new_server();
    let list = r#"{"jsonrpc":"2.0","method":"tools/list","id":2}"#;
    let replies = exchange(&mut server, &format!(
        "{READY}\n{list}\n{INIT}\n{list}\n{READY}\n{list}\n{INIT}"
    ));
    assert_eq!(replies.len(), 5);
    assert_eq!(replies[0]["error"]["code"], -32002);
    assert_eq!(replies[1]["id"], "hello");
    assert_eq!(replies[1]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(replies[2]["error"]["code"], -32002);
    let tools = replies[3]["result"]["tools"].as_array().unwrap();
    let names: Vec<_> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, [
        "list_connections", "list_tables", "describe_table", "run_query",
        "list_keys", "get_key", "delete_key", "expire_key", "run_redis_command",
        "list_databases", "list_collections", "collection_stats", "list_indexes", "find_documents", "aggregate",
    ]);
    assert!(tools.iter().all(|t| t["inputSchema"]["additionalProperties"] == false));
    assert_eq!(tools[3]["inputSchema"]["required"], json!(["connection_id","sql"]));
    assert_eq!(replies[4]["error"]["code"], -32600);
    let fallback = exchange(&mut new_server(), &INIT.replace("2025-06-18", "unknown"));
    assert_eq!(fallback[0]["result"]["protocolVersion"], "2025-11-25");
}

#[test]
fn rpc_errors_keep_request_ids_and_stream_recovers() {
    let input = r#"{broken
[]
{"jsonrpc":"2.0","method":"ping","id":null}
{"jsonrpc":"1.0","method":"ping","id":12}
{"jsonrpc":"2.0","method":"other","id":"r"}
{"jsonrpc":"2.0","method":"initialize","params":{},"id":2}
{"jsonrpc":"2.0","method":"ping","params":[],"id":3}
{"jsonrpc":"2.0","method":"ping","id":1.2}
{"jsonrpc":"2.0","method":"ping","id":{}}
{"jsonrpc":"2.0","method":"ping","id":0}
"#;
    let replies = exchange(&mut new_server(), input);
    assert_eq!(replies.len(), 10);
    let codes = [-32700, -32600, -32600, -32600, -32601, -32602, -32602, -32600, -32600];
    for (reply, code) in replies.iter().zip(codes) {
        assert_eq!(reply["error"]["code"], code);
    }
    assert_eq!(replies[0]["id"], Value::Null);
    assert_eq!(replies[3]["id"], 12);
    assert_eq!(replies[4]["id"], "r");
    assert_eq!(replies[9], json!({"jsonrpc":"2.0","result":{},"id":0}));
}

#[test]
fn notifications_do_not_run_tools_or_emit_replies() {
    let mut server = ready(Access::ReadWrite);
    let input = r#"{"jsonrpc":"2.0","method":"tools/call","params":{"name":"run_query","arguments":{"connection_id":"open","sql":"DELETE FROM t WHERE id=1"}}}
{"jsonrpc":"2.0","method":"unknown"}
{"jsonrpc":"2.0","method":"ping"}
"#;
    assert!(exchange(&mut server, input).is_empty());
    assert!(server.executor.calls.is_empty());
}

#[test]
fn oversized_frames_are_drained_and_invalid_utf8_is_recoverable() {
    let mut server = ready(Access::ReadOnly);
    let mut input = vec![b' '; 1024 * 1024 + 10];
    input.extend_from_slice(tool_call("list_tables", json!({"connection_id":"open"})).as_bytes());
    input.extend_from_slice(b"\n\xff\n");
    input.extend_from_slice(br#"{"jsonrpc":"2.0","id":9,"method":"ping"}"#);
    let mut output = Vec::new();
    server.serve(&input[..], &mut output).unwrap();
    let replies: Vec<Value> = String::from_utf8(output).unwrap().lines()
        .map(|line| serde_json::from_str(line).unwrap()).collect();
    assert_eq!(replies.len(), 3);
    assert_eq!(replies[0]["error"]["code"], -32600);
    assert_eq!(replies[1]["error"]["code"], -32700);
    assert_eq!(replies[2]["result"], json!({}));
    assert!(server.executor.calls.is_empty());
}

#[test]
fn every_tool_checks_arguments_and_rejects_unknown_controls() {
    let mut server = ready(Access::ReadOnly);
    for (name, arguments) in [
        ("unknown", json!({})),
        ("list_connections", json!({"extra":true})),
        ("list_connections", json!(null)),
        ("list_connections", json!([])),
        ("list_tables", json!(null)),
        ("list_tables", json!({"connection_id":"  "})),
        ("list_tables", json!({"connection_id":"open","database":"other"})),
        ("list_tables", json!({"connection_id":"x".repeat(129)})),
        ("describe_table", json!({"connection_id":"open","table":"x"})),
        ("describe_table", json!({"connection_id":"open","schema":"public","table":"a\n"})),
        ("describe_table", json!({"connection_id":"open","schema":" ","table":"x"})),
        ("describe_table", json!({"connection_id":"open","schema":"public","table":"x","view":1})),
        ("run_query", json!({"sql":"SELECT 1"})),
        ("run_query", json!({"connection_id":1,"sql":"SELECT 1"})),
        ("run_query", json!({"connection_id":"open","sql":null})),
        ("run_query", json!({"connection_id":"open","sql":"\t"})),
        ("run_query", json!({"connection_id":"open","sql":"a\0b"})),
        ("run_query", json!({"connection_id":"open","sql":"字".repeat(22_000)})),
        ("run_query", json!({"connection_id":"open","sql":"SELECT 1","read_only":false})),
        ("run_query", json!({"connection_id":"open","sql":"SELECT 1","password":"fixture"})),
    ] {
        let reply = call(&mut server, name, arguments);
        assert_eq!(reply["error"]["code"], -32602, "{name} {reply}");
    }
    assert!(server.executor.calls.is_empty());
}

#[test]
fn names_count_characters_and_queries_count_utf8_bytes() {
    let mut server = ready(Access::ReadOnly);
    let id = "连".repeat(128);
    let approved = profile(&id);
    server.executor.profiles.push(approved.clone());
    server.grant(&approved, Access::ReadOnly).unwrap();

    let describe = |table: &str| json!({
        "connection_id": id, "schema": "public", "table": table
    });
    let table = "表".repeat(128);
    let reply = call(&mut server, "describe_table", describe(&table));
    assert_eq!(data(reply)["columns"], json!([]));
    let too_long = call(&mut server, "describe_table", describe(&(table + "名")));
    assert_eq!(too_long["error"]["code"], -32602);

    let mut sql = String::from("SELECT '字'");
    sql.push_str(&" ".repeat(65_536 - sql.len()));
    let query = |sql: &str| json!({"connection_id": id, "sql": sql});
    let reply = call(&mut server, "run_query", query(&sql));
    assert_eq!(reply["result"]["isError"], false);
    sql.push(' ');
    let too_long = call(&mut server, "run_query", query(&sql));
    assert_eq!(too_long["error"]["code"], -32602);
    assert_eq!(server.executor.calls.len(), 2);
}

#[test]
fn whitelist_filters_listing_and_blocks_all_unauthorized_requests() {
    let mut server = ready(Access::default());
    let listed = data(call(&mut server, "list_connections", json!({})));
    assert_eq!(listed, json!([{"id":"open","name":"demo-open","driver":"postgres","access":"read_only"}]));
    for id in ["hidden", "missing", "OPEN"] {
        for (tool, args) in [
            ("list_tables", json!({"connection_id":id})),
            ("describe_table", json!({"connection_id":id,"schema":"public","table":"x"})),
            ("run_query", json!({"connection_id":id,"sql":"SELECT 1"})),
        ] {
            denied(call(&mut server, tool, args), "unauthorized");
        }
    }
    assert!(server.executor.calls.is_empty());
    let audit = String::from_utf8(server.audit).unwrap();
    assert!(!audit.contains("hidden") && !audit.contains("missing"));
}

#[test]
fn changed_profile_is_removed_before_dispatch() {
    let mut server = ready(Access::ReadWrite);
    server.executor.profiles[0].host = "other.invalid".into();
    denied(call(&mut server, "list_tables", json!({"connection_id":"open"})), "unauthorized");
    server.executor.profiles[0] = profile("open");
    assert_eq!(data(call(&mut server, "list_connections", json!({}))), json!([]));
    assert!(server.executor.calls.is_empty());
}

#[test]
fn edits_deletions_and_duplicate_ids_permanently_revoke_snapshots() {
    for change in 0..10 {
        let mut server = new_server();
        server.grant(&profile("open"), Access::ReadWrite).unwrap();
        server.grant(&profile("hidden"), Access::ReadOnly).unwrap();
        let profiles = &mut server.executor.profiles;
        match change {
            0 => profiles[0].host = "new.invalid".into(),
            1 => profiles[0].driver = Driver::Mysql,
            2 => profiles[0].port += 1,
            3 => profiles[0].user.push('x'),
            4 => profiles[0].database.push('x'),
            5 => profiles[0].tls = false,
            6 => profiles[0].name.push('x'),
            7 => profiles.clear(),
            8 => profiles.push(profile("open")),
            _ => server.revoke("open"),
        }
        server.refresh_grants();
        assert!(!server.grants.contains_key("open"));
        assert_eq!(server.grants.contains_key("hidden"), change != 7);
        server.executor.profiles = vec![profile("open")];
        server.refresh_grants();
        assert!(server.grants.is_empty());
        assert!(server.executor.calls.is_empty());
        server.grant(&profile("open"), Access::ReadOnly).unwrap();
        assert_eq!(server.grants["open"].access, Access::ReadOnly);
    }
}

#[test]
fn grants_refuse_invalid_stale_and_ambiguous_profiles() {
    let mut server = new_server();
    server.grant(&profile("open"), Access::ReadWrite).unwrap();
    let mut approved = profile("open");
    approved.host = "old.invalid".into();
    assert!(server.grant(&approved, Access::ReadWrite).is_err());
    assert!(server.grants.is_empty());
    assert!(server.grant(&profile("missing"), Access::ReadOnly).is_err());
    server.executor.profiles.push(profile("open"));
    assert!(server.grant(&profile("open"), Access::ReadOnly).is_err());
    let invalid = profile("  ");
    server.executor.profiles.push(invalid.clone());
    assert!(server.grant(&invalid, Access::ReadOnly).is_err());
    assert!(server.grants.is_empty());
}

#[test]
fn authorized_tools_preserve_core_requests_grid_and_view_metadata() {
    let mut server = ready(Access::ReadOnly);
    let tables = data(call(&mut server, "list_tables", json!({"connection_id":"open"})));
    assert_eq!(tables[0]["name"], "orders");
    let structure = data(call(&mut server, "describe_table", json!({
        "connection_id":"open","schema":"public","table":"orders","view":true
    })));
    assert_eq!(structure, json!({"columns":[],"indexes":[]}));
    let result = data(call(&mut server, "run_query", json!({
        "connection_id":"open","sql":"SELECT 1"
    })));
    assert_eq!(result["rows"][0], json!(["9223372036854775807",null]));
    assert_eq!(result["columns"], json!(["id","id"]));
    let calls = &server.executor.calls;
    assert_eq!(calls.len(), 3);
    assert!(calls.iter().all(|(p,a,_)| p == &profile("open") && *a == Access::ReadOnly));
    assert!(matches!(&calls[0].2, Request::Tables));
    assert!(matches!(&calls[1].2, Request::Describe { table }
        if table.schema == "public" && table.name == "orders" && table.view));
    assert!(matches!(&calls[2].2, Request::Query { sql } if sql == "SELECT 1"));
}

#[test]
fn only_postgres_accepts_a_nonempty_schema() {
    for driver in [Driver::Sqlite, Driver::Mysql] {
        let mut server = ready(Access::ReadOnly);
        let mut approved = profile("local");
        approved.driver = driver;
        server.executor.profiles.push(approved.clone());
        server.grant(&approved, Access::ReadOnly).unwrap();
        let reply = call(&mut server, "describe_table", json!({
            "connection_id":"local","schema":"public","table":"events"
        }));
        assert_eq!(reply["error"]["code"], -32602);
        let reply = call(&mut server, "describe_table", json!({
            "connection_id":"local","table":"events"
        }));
        assert_eq!(data(reply)["columns"], json!([]));
        assert_eq!(server.executor.calls.len(), 1);
    }
}

#[test]
fn policy_is_per_connection_and_runs_before_the_executor() {
    let mut server = ready(Access::ReadOnly);
    server.grant(&profile("hidden"), Access::ReadWrite).unwrap();
    let cases = [
        ("open","UPDATE t SET x=1 WHERE id=1","read_only"),
        ("hidden","DROP TABLE t","destructive_sql"),
        ("hidden","truncate t","destructive_sql"),
        ("hidden","delete from t","missing_where"),
        ("hidden","update t set x=1","missing_where"),
        ("hidden","UPDATE t SET x=(SELECT x FROM u WHERE id=1)","missing_where"),
        ("hidden","DELETE FROM t /* WHERE id=1 */","missing_where"),
        ("hidden","select 1; select 2","multiple_statements"),
        ("hidden","CALL p()","unsupported_sql"),
    ];
    for (id, sql, reason) in cases {
        denied(call(&mut server, "run_query", json!({"connection_id":id,"sql":sql})), reason);
    }
    assert!(server.executor.calls.is_empty());
    let log = std::str::from_utf8(&server.audit).unwrap();
    assert_eq!(log.lines().count(), cases.len());
    for (line, (id, _, reason)) in log.lines().zip(cases) {
        let event: Value = serde_json::from_str(line).unwrap();
        assert_eq!(event["connection_id"], id);
        assert_eq!(event["outcome"], reason);
    }
    let reply = call(&mut server, "run_query", json!({
        "connection_id":"hidden","sql":"UPDATE t SET x=1 WHERE id=1"
    }));
    assert_eq!(reply["result"]["isError"], false);
    assert_eq!(server.executor.calls.len(), 1);
    assert_eq!(server.executor.calls[0].1, Access::ReadWrite);
}

#[test]
fn executor_errors_and_audit_never_echo_untrusted_values() {
    let mut server = ready(Access::ReadOnly);
    let query = json!({"connection_id":"open","sql":"SELECT 'fixture_literal'"});
    server.executor.next = Some(Err("fixture_driver_detail".into()));
    let error = call(&mut server, "run_query", query.clone());
    denied(error.clone(), "execution_failed");
    assert!(!error.to_string().contains("fixture_"));
    let _ = data(call(&mut server, "run_query", query));
    let _ = call(&mut server, "fixture_method", json!({"password":"fixture_password"}));
    let _ = call(&mut server, "run_query", json!({"connection_id":"open","sql":"DROP TABLE fixture_table"}));
    let log = String::from_utf8(server.audit).unwrap();
    for forbidden in ["fixture", "9223372036854775807", "password", "SELECT", "demo-open"] {
        assert!(!log.contains(forbidden), "{forbidden}");
    }
    let events: Vec<Value> = log.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    assert_eq!(events.len(), 6);
    assert!(events.iter().all(|e| e["timestamp_ms"].is_u64()));
    assert_eq!(events[0]["tool"], "run_query");
    assert_eq!(events[0]["connection_id"], "open");
    assert_eq!(events[0]["outcome"], "executing");
    assert_eq!(events[1]["outcome"], "execution_failed");
    assert_eq!(events[3]["outcome"], "ok");
    assert_eq!(events[4]["outcome"], "invalid_params");
    assert_eq!(events[5]["outcome"], "destructive_sql");
}

#[test]
fn wrong_response_type_fails_closed_and_grid_is_bounded() {
    let mut server = ready(Access::ReadOnly);
    let args = json!({"connection_id":"open","sql":"SELECT 1"});
    server.executor.next = Some(Ok(Response::Databases(vec!["private".into()])));
    let reply = call(&mut server, "run_query", args.clone());
    assert_eq!(reply["error"]["code"], -32603);
    assert!(!reply.to_string().contains("private"));
    server.executor.next = Some(Ok(Response::Grid(Grid {
        rows: vec![vec![None]; MAX_ROWS + 1],
        ..Grid::default()
    })));
    let grid = data(call(&mut server, "run_query", args));
    assert_eq!(grid["rows"].as_array().unwrap().len(), MAX_ROWS);
    assert_eq!(grid["truncated"], true);
}

#[test]
fn failed_audit_sink_blocks_execution() {
    let mut sink = [0u8; 0];
    let mut server = Server::new(new_server().executor, &mut sink[..]);
    server.grant(&profile("open"), Access::ReadWrite).unwrap();
    let call = tool_call("run_query", json!({
        "connection_id":"open","sql":"DELETE FROM t WHERE id=2"
    }));
    let input = format!("{INIT}\n{READY}\n{call}\n");
    assert!(server.serve(input.as_bytes(), Vec::new()).is_err());
    assert!(server.executor.calls.is_empty());
}

fn mongo_server(access: Access) -> TestServer {
    let mut server = ready(access);
    let mut p = profile("docs");
    p.driver = Driver::Mongodb;
    p.auth_source = "admin".into();
    server.executor.profiles.push(p.clone());
    server.grant(&p, access).unwrap();
    server
}

#[test]
fn mongo_discovery_routes_catalog_and_limits_host_results_read_only() {
    let mut server = mongo_server(Access::ReadWrite);
    let granted = data(call(&mut server, "list_connections", json!({})));
    let docs = granted.as_array().unwrap().iter().find(|g| g["id"] == "docs").unwrap();
    assert_eq!(docs["access"], "read_only");
    let args = json!({"connection_id":"docs","database":"shop","collection":"orders"});
    assert_eq!(data(call(&mut server, "list_databases", json!({"connection_id":"docs"}))), json!(["shop"]));
    data(call(&mut server, "list_collections", json!({"connection_id":"docs","database":"shop"})));
    data(call(&mut server, "collection_stats", args.clone()));
    data(call(&mut server, "list_indexes", args.clone()));
    for tool in ["find_documents", "aggregate"] {
        let mut query = args.clone();
        query["limit"] = json!(2);
        query["skip"] = json!(10);
        if tool == "aggregate" {
            query["pipeline"] = json!([{"$match":{"private":"marker"}}]);
        } else {
            query["filter"] = json!({"private":"marker"});
            query["sort"] = json!({"z":1,"a":-1});
            query["projection"] = json!({"_id":0});
        }
        let result = data(call(&mut server, tool, query));
        assert_eq!(result["documents"].as_array().unwrap().len(), 2);
        assert_eq!(result["has_more"], true);
    }
    assert_eq!(server.executor.calls.len(), 6);
    assert!(server.executor.calls.iter().all(|(p, access, _)| p.id == "docs" && *access == Access::ReadOnly));
    let log = String::from_utf8(server.audit).unwrap();
    assert_eq!(log.matches("executing").count(), 6);
    assert_eq!(log.matches("read_only").count(), 12);
    assert!(!log.contains("marker") && !log.contains("orders"));
}

#[test]
fn mongo_policy_applies_after_authorization_and_audits_denials() {
    for access in [Access::ReadOnly, Access::ReadWrite] {
        let mut server = mongo_server(access);
        let mut args = json!({"connection_id":"hidden","database":"shop","collection":"orders",
            "pipeline":[{"$out":"private_marker"}]});
        denied(call(&mut server, "aggregate", args.clone()), "unauthorized");
        args["connection_id"] = json!("docs");
        denied(call(&mut server, "aggregate", args.clone()), "dangerous_mongodb_operation");
        args["pipeline"] = json!([{"$lookup":{"pipeline":[{"$merge":"private_marker"}]}}]);
        denied(call(&mut server, "aggregate", args), "dangerous_mongodb_operation");
        denied(call(&mut server, "find_documents", json!({"connection_id":"docs","database":"shop",
            "collection":"orders","filter":{"$where":"private_marker"}})), "dangerous_mongodb_operation");
        assert!(server.executor.calls.is_empty());
        let log = String::from_utf8(server.audit).unwrap();
        assert_eq!(log.matches("dangerous_mongodb_operation").count(), 3);
        assert!(!log.contains("private_marker") && !log.contains("executing"));
    }
}

#[test]
fn mongo_rejects_invalid_parameters_cross_driver_and_changed_auth_source() {
    let mut server = mongo_server(Access::ReadOnly);
    for (tool, args) in [
        ("list_databases", json!({"connection_id":"open"})),
        ("run_query", json!({"connection_id":"docs","sql":"SELECT 1"})),
        ("find_documents", json!({"connection_id":"docs","database":"shop","collection":"t","limit":101})),
        ("find_documents", json!({"connection_id":"docs","database":"shop","collection":"t","filter":null})),
        ("aggregate", json!({"connection_id":"docs","database":"shop","collection":"t","pipeline":{}})),
    ] {
        assert_eq!(call(&mut server, tool, args)["error"]["code"], -32602);
    }
    server.executor.profiles.last_mut().unwrap().auth_source = "shop".into();
    denied(call(&mut server, "list_databases", json!({"connection_id":"docs"})), "unauthorized");
    assert!(server.executor.calls.is_empty());
}

#[test]
fn redis_deployment_snapshot_cursor_permissions_and_audit() {
    use db_core::RedisMode;
    for mode in [
        RedisMode::Cluster { nodes: vec!["node:7000".into()] },
        RedisMode::Sentinel { nodes: vec!["node:26379".into()], master: "cache".into() },
    ] {
        let mut server = ready(Access::ReadOnly);
        let mut p = profile("open");
        p.driver = Driver::Redis;
        p.redis = mode;
        server.executor.profiles[0] = p.clone();
        server.grant(&p, Access::ReadOnly).unwrap();
        let args = json!({"connection_id":"open","cursor":"node:7000|18446744073709551615"});
        assert_eq!(data(call(&mut server, "list_keys", args.clone()))["cursor"], args["cursor"]);
        assert_eq!(server.executor.calls[0].0, p);
        denied(call(&mut server,"delete_key",json!({"connection_id":"open","key":"private-key"})), "read_only");
        denied(call(&mut server,"run_redis_command",json!({"connection_id":"open","command":"KEYS *"})), "dangerous_redis_command");
        server.executor.profiles[0].redis = RedisMode::Standalone;
        denied(call(&mut server,"list_keys",args),"unauthorized");
        assert_eq!(server.executor.calls.len(),1);
        let audit = String::from_utf8(server.audit).unwrap();
        assert!(audit.contains("executing"));
        assert!(!audit.contains("private-key") && !audit.contains("node:") && !audit.contains("KEYS *"));
    }
}
