//! Only the audit redactor may inspect a percent-decoded copy of a connection ID.
use db_core::{Driver, Grid, Profile, Request, Response, Structure};
use db_mcp::{Access, Executor, Server};
use serde_json::{json, Value};
use std::cell::RefCell;

const INIT: &[u8] = br#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
"#;
const WRITE: &str = "INSERT INTO items (qty) VALUES (7)";

fn marker() -> String {
    ["fixture", "_private", "_seven"].concat()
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
            Request::Tables => Err(marker()),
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
    assert!(!std::str::from_utf8(&out).unwrap().contains(&marker()));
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

#[test]
fn percent_escaped_tools_and_keys_never_dispatch_or_override_exact_fields() {
    let host = Host::new(&["open"]);
    let mut log = vec![];
    let mut server = host.ready(&mut log, &[Access::ReadWrite]);
    let mut expected = vec![];
    for tool in [
        "list_connections", "list_tables", "describe_table", "run_query",
        "list_keys", "get_key", "delete_key", "expire_key", "run_redis_command",
        "list_databases", "list_collections", "collection_stats", "list_indexes", "find_documents",
    ] {
        let params = json!({"name":tool.replace('_', "%5F"),"arguments":null});
        assert_eq!(call(&mut server, params), invalid_params());
        expected.push(invalid(None, "unknown_tool", None));
    }
    for key in ["name", "arguments", "_meta", "connection_id", "table", "schema", "view", "sql"] {
        let outer = matches!(key, "name" | "arguments" | "_meta");
        let tool = (!outer).then_some(if key == "sql" { "run_query" } else { "describe_table" });
        for keep_original in [false, true] {
            let mut params = if key == "sql" {
                query("open", WRITE)
            } else {
                describe("open", "t", "s")
            };
            params["_meta"] = json!({"access":"read_write"});
            let fields = if outer { &mut params } else { &mut params["arguments"] };
            let alias = format!("%{:02x}{}", key.as_bytes()[0], &key[1..]);
            let fields = fields.as_object_mut().unwrap();
            let value = if keep_original { json!(marker()) } else { fields.remove(key).unwrap() };
            fields.insert(alias, value);
            assert_eq!(call(&mut server, params), invalid_params());
            expected.push(if !keep_original && matches!(key, "name" | "connection_id" | "table" | "sql") {
                invalid(tool, "missing", Some(key))
            } else {
                invalid(tool, "unexpected", None)
            });
        }
    }
    assert!(host.calls.borrow().is_empty());
    check_log(&log, &expected);
}

#[test]
fn percent_triplets_count_as_three_scalars_even_when_they_encode_controls() {
    let id = format!("{}%00", "库".repeat(125));
    let table = format!("{}%0a", "表".repeat(125));
    let schema = format!("{}%0D", "🌱".repeat(125));
    let host = Host::new(&[&id, &format!("{id}x")]);
    let mut log = vec![];
    let ro = Access::default();
    let mut server = host.ready(&mut log, &[ro]);
    assert!(server.grant(&host.profiles[1], Access::ReadWrite).is_err());
    let params = describe(&id, &table, &schema);
    let mut expected = vec![];
    for field in ["connection_id", "table", "schema"] {
        let mut bad = params.clone();
        bad["arguments"][field] = json!(format!("{}x", params["arguments"][field].as_str().unwrap()));
        assert_eq!(call(&mut server, bad), invalid_params());
        expected.push(invalid(Some("describe_table"), "too_long", Some(field)));
    }
    assert_eq!(call(&mut server, params)["result"]["isError"], false);
    assert!(matches!(host.calls.borrow().as_slice(),
        [(actual, Access::ReadOnly, Request::Describe { table: t })]
        if actual == &id && t.name == table && t.schema == schema && t.view));
    expected.extend(["executing", "ok"].map(|outcome| {
        event("describe_table", Some(&id), Some(ro), outcome)
    }));
    check_log(&log, &expected);
}

#[test]
fn audit_equivalent_ids_have_independent_grants_and_write_access() {
    let ids = ["=", "%3d", "%3D"].map(|sep| ["pwd", sep, &marker()].concat());
    let [reader, writer, hidden] = &ids;
    let host = Host::new(&[reader, writer, hidden]);
    let mut log = vec![];
    let ro = Access::default();
    let rw = Access::ReadWrite;
    let mut server = host.ready(&mut log, &[ro, rw]);
    for (id, code) in [(reader, "read_only"), (hidden, "unauthorized")] {
        let mut params = query(id, WRITE);
        params["_meta"] = json!({"connection_id":writer,"access":"read_write"});
        assert_eq!(call(&mut server, params), denied(code));
    }
    assert_eq!(call(&mut server, query(writer, WRITE))["result"]["isError"], false);
    server.grant(&host.profiles[1], ro).unwrap();
    assert_eq!(call(&mut server, query(writer, WRITE)), denied("read_only"));
    assert_eq!(call(&mut server, query(writer, "SELECT 1"))["result"]["isError"], false);
    assert!(matches!(host.calls.borrow().as_slice(), [
        (w, Access::ReadWrite, Request::Query { sql: write }),
        (r, Access::ReadOnly, Request::Query { sql: read }),
    ] if w == writer && r == writer && write == WRITE && read == "SELECT 1"));
    let row = |access, outcome| event("run_query", None, access, outcome);
    check_log(&log, &[
        row(Some(ro), "read_only"), row(None, "unauthorized"),
        row(Some(rw), "executing"), row(Some(rw), "ok"),
        row(Some(ro), "read_only"), row(Some(ro), "executing"), row(Some(ro), "ok"),
    ]);
}

fn check_hidden(id: &str) {
    let host = Host::new(&[id]);
    let mut log = vec![];
    let ro = Access::default();
    let mut server = host.ready(&mut log, &[ro]);
    assert_eq!(call(&mut server, query(id, WRITE)), denied("read_only"));
    let params = json!({"name":"list_tables","arguments":{"connection_id":id}});
    assert_eq!(call(&mut server, params), denied("execution_failed"));
    assert!(matches!(host.calls.borrow().as_slice(),
        [(actual, Access::ReadOnly, Request::Tables)] if actual == id));
    check_log(&log, &[
        event("run_query", None, Some(ro), "read_only"),
        event("list_tables", None, Some(ro), "executing"),
        event("list_tables", None, Some(ro), "execution_failed"),
    ]);
}

#[test]
fn quoted_keys_and_oauth_options_stay_out_of_denials_and_execution_logs() {
    for key in [
        "password", "passwd", "pwd", "pgpassword", "sslpassword", "mysql_pwd",
        "mysql_password", "mysql_root_password", "password1", "password2",
        "password3", "OAuth_Client_Secret",
    ] {
        let (first, rest) = key.split_at(1);
        for quote in ["'", "\""] {
            for sep in ["=", ":"] {
                let id = ["{", quote, first, "\u{200b}", rest, quote, " ", sep, &marker(), "}"].concat();
                check_hidden(&id);
            }
        }
    }
    check_hidden(&["db;", "oAuth_client_secret", "=", &marker()].concat());
}

#[test]
fn one_percent_layer_covers_userinfo_keys_and_separators_after_bad_escapes() {
    for id in [
        ["fixture", "%3a", &marker(), "%40", "fixture.invalid"].concat(),
        ["%zz%ff;", "%70%77%64", "%3D", &marker()].concat(),
        ["db%E2%80%8B", "p%C2%ADwd", "%20%3d", &marker()].concat(),
        ["%7B%22", "oAuth_client_se%63ret", "%22%3A", &marker(), "%7D"].concat(),
        ["db%", "%27", "MYSQL_PWD", "%27", "=", &marker()].concat(),
        ["fixture", ":", &marker(), "%40"].concat(),
    ] {
        check_hidden(&id);
    }
}

#[test]
fn ordinary_ids_keep_original_escapes_and_word_boundaries() {
    for id in [
        "项目%20name%2", "tag%ff%zz%", "team%40east%3a2", &["pwd", ":", "group"].concat(),
        "app_oauth_client_secret%3Dhint", "oauth_client_secret_hint%3Doff",
        "pass%20word%3Dlabel", &["'pwd", "\"", ":", "label"].concat(), "label%253Ateam%2540east",
    ] {
        let host = Host::new(&[id]);
        let mut log = vec![];
        let ro = Access::default();
        let mut server = host.ready(&mut log, &[ro]);
        assert_eq!(call(&mut server, query(id, WRITE)), denied("read_only"));
        check_log(&log, &[event("run_query", Some(id), Some(ro), "read_only")]);
    }
}
