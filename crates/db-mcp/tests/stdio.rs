use serde_json::Value;
use std::{
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn disconnected_binary_has_no_grants_and_separates_stdout_from_audit() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_db-mcp"))
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let input = br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/list"}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"list_connections"}}
{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"list_tables","arguments":{"connection_id":"untrusted"}}}
{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"describe_table","arguments":{"connection_id":"untrusted","table":"fixture_table"}}}
{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"run_query","arguments":{"connection_id":"untrusted","sql":"SELECT 'fixture_literal'"}}}
{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"run_query","arguments":{"connection_id":"untrusted","sql":"DROP TABLE fixture_table"}}}
"#;
    child.stdin.take().unwrap().write_all(input).unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    let stdout = String::from_utf8(result.stdout).unwrap();
    let stderr = String::from_utf8(result.stderr).unwrap();
    let replies: Vec<Value> = stdout
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 7);
    for (index, reply) in replies.iter().enumerate() {
        assert_eq!(reply["jsonrpc"], "2.0");
        assert_eq!(reply["id"], index + 1);
    }
    assert_eq!(replies[0]["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(replies[0]["result"]["serverInfo"]["name"], "db-mcp");
    let tools = replies[1]["result"]["tools"].as_array().unwrap();
    let names: Vec<_> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        [
            "list_connections", "list_tables", "describe_table", "run_query",
            "list_keys", "get_key", "delete_key", "expire_key", "run_redis_command",
            "list_databases", "list_collections", "collection_stats", "list_indexes", "find_documents", "aggregate",
        ]
    );
    assert_eq!(replies[2]["result"]["isError"], false);
    assert_eq!(replies[2]["result"]["content"][0]["text"], "[]");

    // Both SELECT and DROP must stop at authorization, before SQL inspection.
    for reply in &replies[3..] {
        assert_eq!(reply["result"]["isError"], true);
        assert_eq!(reply["result"]["content"][0]["text"], "unauthorized");
    }
    for marker in ["untrusted", "fixture_", "SELECT", "DROP"] {
        assert!(!stdout.contains(marker) && !stderr.contains(marker));
    }
    let events: Vec<Value> = stderr
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(events.len(), 5);
    for (event, name) in events
        .iter()
        .zip(names.into_iter().take(4).chain(std::iter::once("run_query")))
    {
        assert_eq!(event["tool"], name);
        assert_eq!(event["connection_id"], Value::Null);
        assert_eq!(event["access"], Value::Null);
    }
    assert_eq!(events[0]["outcome"], "ok");
    assert!(events[1..].iter().all(|e| e["outcome"] == "unauthorized"));
}
