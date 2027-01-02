//! Unicode format characters in tool calls, grant keys and JSON audit records.
use db_core::{Driver, Grid, Profile, Request, Response, Structure};
use db_mcp::{Access, Executor, Server};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};

const INIT: &[u8] = br#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
"#;

// Unicode 16.0 Cf minus Default_Ignorable_Code_Point.
const EXTRA: &str = "\u{600}\u{601}\u{602}\u{603}\u{604}\u{605}\u{6dd}\u{70f}\
    \u{890}\u{891}\u{8e2}\u{fff9}\u{fffa}\u{fffb}\u{110bd}\u{110cd}\
    \u{13430}\u{13431}\u{13432}\u{13433}\u{13434}\u{13435}\u{13436}\u{13437}\
    \u{13438}\u{13439}\u{1343a}\u{1343b}\u{1343c}\u{1343d}\u{1343e}\u{1343f}";

fn marker() -> String {
    ["fixture", "_private", "_five"].concat()
}

fn detail() -> String {
    ["postgres", "://", "fixture", ":", &marker(), "@", "fixture.invalid", "/demo"].concat()
}

struct Host {
    profiles: Vec<Profile>,
    unavailable: Cell<bool>,
    calls: RefCell<Vec<(String, Access, Request)>>,
}

type Session<'a> = Server<&'a Host, &'a mut Vec<u8>>;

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
        Self { profiles, unavailable: Cell::new(false), calls: RefCell::default() }
    }

    fn ready<'a>(&'a self, log: &'a mut Vec<u8>, grants: &[Access]) -> Session<'a> {
        let mut server = Server::new(self, log);
        for (index, &access) in grants.iter().enumerate() {
            server.grant(&self.profiles[index], access).unwrap();
        }
        server.serve(INIT, std::io::sink()).unwrap();
        server
    }
}

impl Executor for &Host {
    fn profiles(&mut self) -> &[Profile] {
        if self.unavailable.get() { &[] } else { &self.profiles }
    }

    fn execute(
        &mut self,
        profile: &Profile,
        access: Access,
        request: Request,
    ) -> db_core::Result<Response> {
        let reply = match &request {
            Request::Describe { .. } => Response::Structure(Structure::default()),
            Request::Query { .. } => Response::Grid(Grid::default()),
            _ => panic!("unexpected execution"),
        };
        self.calls.borrow_mut().push((profile.id.clone(), access, request));
        Ok(reply)
    }
}

fn rpc(server: &mut Session<'_>, method: &str, params: Value) -> Value {
    let frame = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
    let mut out = vec![];
    server.serve(frame.to_string().as_bytes(), &mut out).unwrap();
    serde_json::from_slice(&out).unwrap()
}

fn call(server: &mut Session<'_>, params: Value) -> Value {
    rpc(server, "tools/call", params)
}

fn describe(id: &str) -> Value {
    json!({"name":"describe_table","arguments":{
        "connection_id":id,"table":"orders","schema":"public","view":true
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
    let mut entry = json!({"tool":tool,"access":null,"connection_id":null,
        "outcome":"invalid_params","reason":reason});
    if let Some(field) = field {
        entry["field"] = json!(field);
    }
    entry
}

fn event(tool: &str, id: &str, access: Access, outcome: &str) -> Value {
    json!({"tool":tool,"connection_id":id,"access":access,"outcome":outcome})
}

fn check_log(log: &[u8], expected: &[Value]) {
    let raw = std::str::from_utf8(log).unwrap();
    assert!(!raw.contains(&marker()));
    assert!(raw.ends_with('\n'));
    let entries: Vec<_> = raw.lines().map(|line| {
        let mut entry: Value = serde_json::from_str(line).unwrap();
        assert!(entry.as_object_mut().unwrap().remove("timestamp_ms").unwrap().is_u64());
        entry
    }).collect();
    assert_eq!(entries, expected);
}

#[test]
fn format_only_names_fail_grant_and_all_name_fields_before_authorization() {
    assert_eq!(EXTRA.chars().count(), 32);
    for ch in EXTRA.chars() {
        let name = format!("\u{3000}{ch}\u{e0100} ");
        let host = Host::new(&["open", &name]);
        let mut log = vec![];
        let mut server = host.ready(&mut log, &[Access::ReadWrite]);
        assert!(server.grant(&host.profiles[1], Access::ReadWrite).is_err(), "{ch:?}");
        let mut expected = vec![];
        for field in ["connection_id", "table", "schema"] {
            let mut params = describe("open");
            params["arguments"][field] = json!(name);
            assert_eq!(call(&mut server, params)["error"]["code"], -32602, "{field} {ch:?}");
            expected.push(invalid(Some("describe_table"), "invalid_value", Some(field)));
        }
        check_log(&log, &expected);
        assert!(host.calls.borrow().is_empty());
    }
}

#[test]
fn discovery_describes_format_characters_only_for_identifiers() {
    let host = Host::new(&[]);
    let mut log = vec![];
    let reply = rpc(&mut host.ready(&mut log, &[]), "tools/list", json!({}));
    let mut count = 0;
    for tool in reply["result"]["tools"].as_array().unwrap() {
        for (key, spec) in tool["inputSchema"]["properties"].as_object().unwrap() {
            let identifier = matches!(key.as_str(), "connection_id" | "table" | "schema" | "key" | "database" | "collection");
            assert_eq!(spec["description"].as_str().unwrap().contains("格式字符"), identifier);
            count += usize::from(identifier);
        }
    }
    assert_eq!(count, 28);
    assert!(log.is_empty());
}

#[test]
fn audit_escapes_all_extra_formats_but_not_neighboring_visible_scalars() {
    let id = format!("\u{606}{EXTRA}\u{fffc}\u{13440}");
    let host = Host::new(&[&id]);
    let mut log = vec![];
    let mut server = host.ready(&mut log, &[Access::ReadOnly]);
    assert_eq!(call(&mut server, describe(&id))["result"]["isError"], false);
    let raw = std::str::from_utf8(&log).unwrap();
    assert!(!raw.contains(|ch| EXTRA.contains(ch)));
    for line in raw.lines() {
        assert!(line.contains("\u{606}\\u0600"));
        assert!(line.contains("\\ud80d\\udc3f\u{fffc}\u{13440}"));
    }
    check_log(&log, &["executing", "ok"].map(|outcome| {
        event("describe_table", &id, Access::ReadOnly, outcome)
    }));
}

#[test]
fn blank_method_and_lookalike_tools_have_distinct_errors_and_audits() {
    let host = Host::new(&["open"]);
    let mut log = vec![];
    let mut server = host.ready(&mut log, &[Access::ReadWrite]);
    let write = query("open", "DELETE FROM orders WHERE id=1");
    for (method, code) in [(EXTRA, -32600), ("tools/\u{13430}call", -32601)] {
        assert_eq!(rpc(&mut server, method, write.clone())["error"]["code"], code);
    }
    let mut expected = vec![];
    for name in [
        EXTRA, "list_\u{600}connections", "list_\u{70f}tables",
        "describe_\u{fffa}table", "run_\u{13430}query", r"run\u005fquery",
    ] {
        let mut params = write.clone();
        params["name"] = json!(name);
        assert_eq!(call(&mut server, params), invalid_params());
        expected.push(invalid(None, "unknown_tool", None));
    }
    check_log(&log, &expected);
    assert!(host.calls.borrow().is_empty());
}

#[test]
fn embedded_format_and_nul_keys_cannot_shadow_fields_or_enter_the_audit() {
    let host = Host::new(&["open"]);
    let mut log = vec![];
    let mut server = host.ready(&mut log, &[Access::ReadWrite]);
    let mut expected = vec![];
    for key in ["name", "arguments", "_meta", "connection_id", "schema", "table", "view", "sql"] {
        let outer = matches!(key, "name" | "arguments" | "_meta");
        let aliases = [format!("{}\u{110cd}{}", &key[..1], &key[1..]), format!("{key}\0{}", marker())];
        for alias in aliases {
            let mut params = if key == "sql" {
                query("open", "INSERT INTO orders VALUES (1)")
            } else {
                describe("open")
            };
            params["_meta"] = json!({"field":detail()});
            let tool = (!outer).then_some(if key == "sql" { "run_query" } else { "describe_table" });
            let fields = if outer { &mut params } else { &mut params["arguments"] };
            fields[&alias] = json!(detail());
            assert_eq!(call(&mut server, params), invalid_params());
            expected.push(invalid(tool, "unexpected", None));
        }
    }
    check_log(&log, &expected);
    assert!(host.calls.borrow().is_empty());
}

#[test]
fn format_characters_count_toward_the_limit_without_changing_the_request() {
    let blank = EXTRA.repeat(4);
    let prefix: String = blank.chars().take(127).collect();
    let id = format!("{prefix}库");
    let table = format!("表{prefix}");
    let schema = format!("\u{606}{prefix}");
    let host = Host::new(&[&id, &blank, &format!("{id}\u{600}")]);
    let mut log = vec![];
    let mut server = host.ready(&mut log, &[Access::ReadOnly]);
    for profile in &host.profiles[1..] {
        assert!(server.grant(profile, Access::ReadWrite).is_err());
    }
    let mut params = describe(&id);
    params["arguments"]["table"] = json!(table);
    params["arguments"]["schema"] = json!(schema);
    let mut expected = vec![];
    for field in ["connection_id", "table", "schema"] {
        let exact = params["arguments"][field].as_str().unwrap();
        for (value, reason) in [
            (blank.clone(), "invalid_value"),
            (format!("{blank}\u{600}"), "too_long"),
            (format!("{exact}\u{13430}"), "too_long"),
        ] {
            let mut bad = params.clone();
            bad["arguments"][field] = json!(value);
            assert_eq!(call(&mut server, bad), invalid_params());
            expected.push(invalid(Some("describe_table"), reason, Some(field)));
        }
    }
    assert_eq!(call(&mut server, params)["result"]["isError"], false);
    assert!(matches!(host.calls.borrow().as_slice(),
        [(actual, Access::ReadOnly, Request::Describe { table: t })]
            if actual == &id && t.name == table && t.schema == schema && t.view));
    expected.extend(["executing", "ok"].map(|outcome| {
        event("describe_table", &id, Access::ReadOnly, outcome)
    }));
    check_log(&log, &expected);
}

#[test]
fn a_literal_surrogate_escape_and_the_scalar_have_independent_grants() {
    let reader = "db\u{13430}";
    let writer = r"db\ud80d\udc30";
    let host = Host::new(&[reader, writer, "db"]);
    let mut log = vec![];
    let mut server = host.ready(&mut log, &[Access::default(), Access::ReadWrite]);
    let sql = format!("INSERT INTO orders(label) SELECT '{}'", detail());
    for (id, reason) in [("db", "unauthorized"), (reader, "read_only")] {
        let mut params = query(id, &sql);
        params["_meta"] = json!({"connection_id":writer,"access":"read_write","sql":detail()});
        assert_eq!(call(&mut server, params), denied(reason));
    }
    assert_eq!(call(&mut server, query(writer, &sql))["result"]["isError"], false);
    server.revoke(writer);
    assert_eq!(call(&mut server, query(writer, &sql)), denied("unauthorized"));
    assert_eq!(call(&mut server, query(reader, &sql)), denied("read_only"));
    assert!(matches!(host.calls.borrow().as_slice(),
        [(id, Access::ReadWrite, Request::Query { sql: actual })] if id == writer && actual == &sql));

    let raw = std::str::from_utf8(&log).unwrap();
    assert_eq!(raw.matches(r#""connection_id":"db\ud80d\udc30""#).count(), 2);
    assert_eq!(raw.matches(r#""connection_id":"db\\ud80d\\udc30""#).count(), 2);
    let unauthorized = json!({"tool":"run_query","connection_id":null,
        "access":null,"outcome":"unauthorized"});
    let read_only = event("run_query", reader, Access::ReadOnly, "read_only");
    check_log(&log, &[
        unauthorized.clone(), read_only.clone(),
        event("run_query", writer, Access::ReadWrite, "executing"),
        event("run_query", writer, Access::ReadWrite, "ok"),
        unauthorized, read_only,
    ]);
}

#[test]
fn catalog_outage_during_an_unknown_tool_removes_all_grants_until_reapproval() {
    let ids = ["db\u{600}", "db\u{601}"];
    let host = Host::new(&ids);
    let mut log = vec![];
    let mut server = host.ready(&mut log, &[Access::ReadWrite, Access::ReadOnly]);
    host.unavailable.set(true);
    let mut bad = query(ids[0], "SELECT 1");
    bad["name"] = json!(format!("run_query\u{600}{}", detail()));
    assert_eq!(call(&mut server, bad), invalid_params());
    host.unavailable.set(false);
    let list = call(&mut server, json!({"name":"list_connections"}));
    assert_eq!(list["result"]["content"][0]["text"], "[]");
    let mut expected = vec![
        invalid(None, "unknown_tool", None),
        json!({"tool":"list_connections","connection_id":null,"access":null,"outcome":"ok"}),
    ];
    for id in ids {
        let mut params = describe(id);
        params["arguments"]["schema"] = json!("");
        params["arguments"]["table"] = json!(detail());
        assert_eq!(call(&mut server, params), denied("unauthorized"));
        expected.push(json!({"tool":"describe_table","connection_id":null,
            "access":null,"outcome":"unauthorized"}));
    }
    server.grant(&host.profiles[0], Access::default()).unwrap();
    let write = query(ids[0], "DELETE FROM orders WHERE id=1");
    assert_eq!(call(&mut server, write), denied("read_only"));
    expected.push(event("run_query", ids[0], Access::ReadOnly, "read_only"));
    // Quoted SQL literals do not use the identifier blankness check.
    let sql = format!("SELECT '{EXTRA}'");
    assert_eq!(call(&mut server, query(ids[0], &sql))["result"]["isError"], false);
    expected.extend(["executing", "ok"].map(|outcome| {
        event("run_query", ids[0], Access::ReadOnly, outcome)
    }));
    assert!(matches!(host.calls.borrow().as_slice(),
        [(id, Access::ReadOnly, Request::Query { sql: actual })] if id == ids[0] && actual == &sql));
    check_log(&log, &expected);
}

#[test]
fn accidentally_approved_connection_details_stay_out_of_every_audit_stage() {
    let mut ids = vec![
        detail(),
        ["fixture", ":", &marker(), "@", "fixture.invalid"].concat(),
        ["db;Pass", "\u{600}", "WORD", " = ", &marker()].concat(),
        ["db?", "pWd", "=", &marker()].concat(),
        ["db ", "--PG", "PASSword", "=", &marker()].concat(),
    ];
    for option in ["passwd", "MYSQL_PWD", "password1", "password2", "password3"] {
        ids.push(["db=fixture,", option, "=", &marker()].concat());
    }
    for id in ids {
        let host = Host::new(&[&id]);
        let mut log = vec![];
        let mut server = host.ready(&mut log, &[Access::default()]);
        let mut missing = describe(&id);
        missing["arguments"]["schema"] = json!("");
        assert_eq!(call(&mut server, missing), invalid_params());
        let write = query(&id, "DELETE FROM orders WHERE id=1");
        assert_eq!(call(&mut server, write), denied("read_only"));
        assert_eq!(call(&mut server, query(&id, "SELECT 1"))["result"]["isError"], false);
        assert!(matches!(host.calls.borrow().as_slice(),
            [(actual, Access::ReadOnly, Request::Query { .. })] if actual == &id));
        check_log(&log, &[
            json!({"tool":"describe_table","connection_id":null,"access":"read_only",
                "outcome":"invalid_params","reason":"missing","field":"schema"}),
            json!({"tool":"run_query","connection_id":null,"access":"read_only","outcome":"read_only"}),
            json!({"tool":"run_query","connection_id":null,"access":"read_only","outcome":"executing"}),
            json!({"tool":"run_query","connection_id":null,"access":"read_only","outcome":"ok"}),
        ]);
    }
}

#[test]
fn ordinary_punctuation_and_password_key_substrings_keep_the_audited_id() {
    for id in [
        ["team", "@east:2"].concat(),
        ["team", ":west"].concat(),
        ["not", "password", "=v2"].concat(),
        ["password", "_hint", "=off"].concat(),
        ["标签", "_PwD", "=\u{600}Team"].concat(),
        ["p", "wd"].concat(),
    ] {
        let host = Host::new(&[&id]);
        let mut log = vec![];
        let mut server = host.ready(&mut log, &[Access::ReadOnly]);
        let write = query(&id, "DELETE FROM orders WHERE id=1");
        assert_eq!(call(&mut server, write), denied("read_only"));
        check_log(&log, &[event("run_query", &id, Access::ReadOnly, "read_only")]);
    }
}
