//! Check the distinction between wire names, exact grant keys and logged IDs.
use db_core::{Driver, Grid, Profile, Request, Response, Structure};
use db_mcp::{Access, Executor, Server};
use serde_json::{json, Value};
use std::cell::RefCell;

const INIT: &[u8] = br#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
"#;
const WRITE: &str = "UPDATE items SET qty=2 WHERE id=7";
// All non-ASCII Unicode space separators (Zs).
const SPACES: &str = "\u{a0}\u{1680}\u{2000}\u{2001}\u{2002}\u{2003}\u{2004}\u{2005}\
    \u{2006}\u{2007}\u{2008}\u{2009}\u{200a}\u{202f}\u{205f}\u{3000}";

fn marker() -> String {
    ["fixture", "_private", "_six"].concat()
}

fn assignment(key: &str) -> String {
    ["db=fixture;", key, "=", &marker()].concat()
}

struct Host {
    profiles: Vec<Profile>,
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
        Self { profiles, calls: RefCell::default() }
    }

    fn ready<'a>(&'a self, log: &'a mut Vec<u8>, grants: &[Access]) -> Session<'a> {
        let mut server = Server::new(self, log);
        for (i, &access) in grants.iter().enumerate() {
            server.grant(&self.profiles[i], access).unwrap();
        }
        server.serve(INIT, std::io::sink()).unwrap();
        server
    }
}

impl Executor for &Host {
    fn profiles(&mut self) -> &[Profile] {
        &self.profiles
    }

    fn execute(
        &mut self,
        profile: &Profile,
        access: Access,
        request: Request,
    ) -> db_core::Result<Response> {
        let result = match &request {
            Request::Tables => Err(assignment("sslpassword")),
            Request::Describe { .. } => Ok(Response::Structure(Structure::default())),
            Request::Query { .. } => Ok(Response::Grid(Grid::default())),
            _ => panic!("unexpected request"),
        };
        self.calls.borrow_mut().push((profile.id.clone(), access, request));
        result
    }
}

fn call(server: &mut Session<'_>, params: Value) -> Value {
    let frame = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":params});
    let mut out = vec![];
    server.serve(frame.to_string().as_bytes(), &mut out).unwrap();
    serde_json::from_slice(&out).unwrap()
}

fn query(id: &str, sql: &str) -> Value {
    json!({"name":"run_query","arguments":{"connection_id":id,"sql":sql}})
}

fn describe(id: &str, table: &str, schema: &str) -> Value {
    json!({"name":"describe_table","arguments":{
        "connection_id":id,"table":table,"schema":schema,"view":true
    }})
}

fn denied(code: &str) -> Value {
    json!({"jsonrpc":"2.0","id":1,"result":{
        "isError":true,"content":[{"type":"text","text":code}]
    }})
}

fn invalid_params() -> Value {
    json!({"jsonrpc":"2.0","id":1,"error":{"code":-32602,"message":"Invalid params"}})
}

fn invalid(tool: Option<&str>, reason: &str, field: Option<&str>) -> Value {
    let mut entry = json!({"tool":tool,"access":null,"connection_id":null,
        "outcome":"invalid_params","reason":reason});
    if let Some(field) = field {
        entry["field"] = json!(field);
    }
    entry
}

fn event(tool: &str, id: Option<&str>, access: Option<Access>, outcome: &str) -> Value {
    json!({"tool":tool,"connection_id":id,"access":access,"outcome":outcome})
}

fn check_log(log: &[u8], expected: &[Value]) {
    let raw = std::str::from_utf8(log).unwrap();
    assert!(!raw.contains(&marker()), "fixture value in audit");
    assert!(raw.ends_with('\n'));
    let entries: Vec<_> = raw.lines().map(|line| {
        let mut entry: Value = serde_json::from_str(line).unwrap();
        assert!(entry.as_object_mut().unwrap().remove("timestamp_ms").unwrap().is_u64());
        entry
    }).collect();
    assert_eq!(entries, expected);
}

// These mathematical bold letters normalize to ASCII under NFKC.
fn bold_alias(name: &str) -> String {
    name.chars().map(|ch| {
        if ch.is_ascii_lowercase() {
            char::from_u32(0x1d41a + (ch as u32 - 'a' as u32)).unwrap()
        } else {
            ch
        }
    }).collect()
}

#[test]
fn compatibility_equivalent_tool_names_do_not_dispatch() {
    let host = Host::new(&["open"]);
    let mut log = vec![];
    let mut server = host.ready(&mut log, &[Access::ReadWrite]);
    let mut expected = vec![];
    for mut params in [
        json!({"name":"list_connections"}),
        json!({"name":"list_tables","arguments":{"connection_id":"open"}}),
        describe("open", "items", "public"),
        query("open", WRITE),
    ] {
        let name = params["name"].as_str().unwrap();
        params["name"] = json!(bold_alias(name));
        assert_eq!(call(&mut server, params), invalid_params());
        expected.push(invalid(None, "unknown_tool", None));
    }
    assert!(host.calls.borrow().is_empty());
    check_log(&log, &expected);
}

#[test]
fn compatibility_equivalent_keys_cannot_supply_or_repair_parameters() {
    let host = Host::new(&["open"]);
    let mut log = vec![];
    let mut server = host.ready(&mut log, &[Access::ReadWrite]);
    let mut expected = vec![];
    for key in ["name", "arguments", "_meta", "connection_id", "table", "schema", "view", "sql"] {
        let outer = matches!(key, "name" | "arguments" | "_meta");
        let tool = if key == "sql" { "run_query" } else { "describe_table" };
        let audited = (!outer).then_some(tool);
        for wrong_type in [false, true] {
            // A malformed canonical _meta fails earlier in RPC, outside the tool layer.
            if wrong_type && key == "_meta" {
                continue;
            }
            let mut params = if key == "sql" {
                query("open", WRITE)
            } else {
                describe("open", &marker(), "public")
            };
            params["_meta"] = json!({"access":"read_write","field":marker()});
            let fields = if outer { &mut params } else { &mut params["arguments"] };
            let fields = fields.as_object_mut().unwrap();
            let value = fields.remove(key).unwrap();
            fields.insert(bold_alias(key), value);
            let error = if wrong_type {
                fields.insert(key.into(), Value::Null);
                invalid(audited, "wrong_type", Some(key))
            } else if matches!(key, "name" | "connection_id" | "table" | "sql") {
                invalid(audited, "missing", Some(key))
            } else {
                invalid(audited, "unexpected", None)
            };
            assert_eq!(call(&mut server, params), invalid_params());
            expected.push(error);
        }
    }
    assert!(host.calls.borrow().is_empty());
    check_log(&log, &expected);
}

#[test]
fn space_padded_ids_tables_and_schemas_use_the_untrimmed_scalar_limit() {
    let blank = SPACES.repeat(8);
    assert_eq!(blank.chars().count(), 128);
    let id = blank.replacen('\u{2007}', "库", 1);
    let table = blank.replacen('\u{2009}', "表", 1);
    let schema = blank.replacen('\u{202f}', "🌱", 1);
    let host = Host::new(&[&id, &blank, &format!("{id}\u{a0}"), id.trim()]);
    let mut log = vec![];
    let mut server = host.ready(&mut log, &[Access::default()]);
    for profile in &host.profiles[1..=2] {
        assert!(server.grant(profile, Access::ReadWrite).is_err());
    }
    let mut expected = vec![];
    let params = describe(&id, &table, &schema);
    for field in ["connection_id", "table", "schema"] {
        let exact = params["arguments"][field].as_str().unwrap();
        for (value, reason) in [
            (blank.clone(), "invalid_value"),
            (format!("{blank}\u{205f}"), "too_long"),
            (format!("{exact}\u{a0}"), "too_long"),
        ] {
            let mut bad = params.clone();
            bad["arguments"][field] = json!(value);
            assert_eq!(call(&mut server, bad), invalid_params());
            expected.push(invalid(Some("describe_table"), reason, Some(field)));
        }
    }
    assert_eq!(call(&mut server, describe(id.trim(), &table, &schema)), denied("unauthorized"));
    expected.push(event("describe_table", None, None, "unauthorized"));
    assert_eq!(call(&mut server, params)["result"]["isError"], false);
    assert!(matches!(host.calls.borrow().as_slice(),
        [(actual, Access::ReadOnly, Request::Describe { table: t })]
            if actual == &id && t.name == table && t.schema == schema && t.view));
    expected.extend(["executing", "ok"].map(|outcome| {
        event("describe_table", Some(&id), Some(Access::ReadOnly), outcome)
    }));
    check_log(&log, &expected);
}

#[test]
fn redacted_grants_differing_only_at_scalar_128_are_independent() {
    let mut prefix = assignment("MYSQL_ROOT_PASSWORD");
    prefix.push_str(&"界".repeat(127 - prefix.chars().count()));
    let reader = format!("{prefix} ");
    let writer = format!("{prefix}\u{a0}");
    let hidden = format!("{prefix}\u{202f}");
    let host = Host::new(&[&reader, &writer, &hidden]);
    let mut log = vec![];
    let mut server = host.ready(&mut log, &[Access::default(), Access::ReadWrite]);
    let list = call(&mut server, json!({"name":"list_connections"}));
    let data = list["result"]["content"][0]["text"].as_str().unwrap();
    assert_eq!(serde_json::from_str::<Value>(data).unwrap(), json!([
        {"id":reader,"name":"fixture","driver":"postgres","access":"read_only"},
        {"id":writer,"name":"fixture","driver":"postgres","access":"read_write"}
    ]));
    for (id, code) in [(&hidden, "unauthorized"), (&reader, "read_only")] {
        let mut params = query(id, WRITE);
        params["_meta"] = json!({"connection_id":writer,"access":"read_write"});
        assert_eq!(call(&mut server, params), denied(code));
    }
    assert_eq!(call(&mut server, query(&writer, WRITE))["result"]["isError"], false);
    server.revoke(&writer);
    assert_eq!(call(&mut server, query(&writer, WRITE)), denied("unauthorized"));
    assert_eq!(call(&mut server, query(&reader, "SELECT 1"))["result"]["isError"], false);
    server.grant(&host.profiles[1], Access::default()).unwrap();
    assert_eq!(call(&mut server, query(&writer, WRITE)), denied("read_only"));
    assert!(matches!(host.calls.borrow().as_slice(), [
        (w, Access::ReadWrite, Request::Query { sql: write }),
        (r, Access::ReadOnly, Request::Query { sql: read }),
    ] if w == &writer && write == WRITE && r == &reader && read == "SELECT 1"));
    let query_event = |access, outcome| event("run_query", None, access, outcome);
    let ro = Some(Access::ReadOnly);
    let rw = Some(Access::ReadWrite);
    check_log(&log, &[
        event("list_connections", None, None, "ok"),
        query_event(None, "unauthorized"),
        query_event(ro, "read_only"),
        query_event(rw, "executing"),
        query_event(rw, "ok"),
        query_event(None, "unauthorized"),
        query_event(ro, "executing"),
        query_event(ro, "ok"),
        query_event(ro, "read_only"),
    ]);
}

#[test]
fn driver_password_options_are_hidden_on_schema_and_execution_errors() {
    for key in ["sSLPassword", "MySQL_PassWord", "MYSQL_ROOT_PASSWORD"] {
        let id = assignment(key);
        let host = Host::new(&[&id]);
        let mut log = vec![];
        let mut server = host.ready(&mut log, &[Access::default()]);
        assert_eq!(call(&mut server, describe(&id, &marker(), "")), invalid_params());
        let tables = json!({"name":"list_tables","arguments":{"connection_id":id}});
        assert_eq!(call(&mut server, tables), denied("execution_failed"));
        assert!(matches!(host.calls.borrow().as_slice(),
            [(actual, Access::ReadOnly, Request::Tables)] if actual == &id));
        check_log(&log, &[
            json!({"tool":"describe_table","connection_id":null,"access":"read_only",
                "outcome":"invalid_params","reason":"missing","field":"schema"}),
            event("list_tables", None, Some(Access::ReadOnly), "executing"),
            event("list_tables", None, Some(Access::ReadOnly), "execution_failed"),
        ]);
    }
}

#[test]
fn invisible_option_boundary_survives_another_format_character_inside_the_key() {
    for key in [
        "password", "passwd", "pwd", "PGPASSWORD", "MYSQL_PWD", "password1", "password2",
        "password3", "sslpassword", "MYSQL_PASSWORD", "MYSQL_ROOT_PASSWORD",
    ] {
        let (first, rest) = key.split_at(1);
        for boundary in ["\u{200b}", "\u{13430}", "\u{3164}"] {
            let id = ["db=fixture", boundary, first, "\u{600}", rest, "\u{2009}\u{ad}=",
                &marker(), "&mode=demo"].concat();
            let host = Host::new(&[&id]);
            let mut log = vec![];
            let mut server = host.ready(&mut log, &[Access::default()]);
            assert_eq!(call(&mut server, query(&id, WRITE)), denied("read_only"));
            assert!(host.calls.borrow().is_empty());
            check_log(&log, &[event("run_query", None, Some(Access::ReadOnly), "read_only")]);
        }
    }
}

#[test]
fn real_spaces_inside_words_and_longer_option_names_keep_the_audited_id() {
    for key in [
        "app_sslpassword", "前缀mysql_password", "2MYSQL_ROOT_PASSWORD", "mysql_password_hint",
        "app_p\u{200b}wd", "pass word", "sslpass\u{2009}word", "password4",
    ] {
        let id = [key, "=", "public"].concat();
        let host = Host::new(&[&id]);
        let mut log = vec![];
        let mut server = host.ready(&mut log, &[Access::default()]);
        assert_eq!(call(&mut server, query(&id, WRITE)), denied("read_only"));
        check_log(&log, &[event("run_query", Some(&id), Some(Access::ReadOnly), "read_only")]);
    }
}

#[test]
fn non_ascii_spaces_are_distinct_from_plain_spaces_and_literal_escapes_in_raw_audit() {
    let id = format!("组 {SPACES}\\u00a0");
    let host = Host::new(&[&id]);
    let mut log = vec![];
    let mut server = host.ready(&mut log, &[Access::default()]);
    assert_eq!(call(&mut server, query(&id, "SELECT 1"))["result"]["isError"], false);
    let raw = std::str::from_utf8(&log).unwrap();
    assert!(!raw.contains(|ch| SPACES.contains(ch)));
    let escaped: String = SPACES.chars().map(|ch| format!("\\u{:04x}", ch as u32)).collect();
    assert_eq!(raw.matches(&format!("组 {escaped}\\\\u00a0")).count(), 2);
    check_log(&log, &["executing", "ok"].map(|outcome| {
        event("run_query", Some(&id), Some(Access::ReadOnly), outcome)
    }));
}
