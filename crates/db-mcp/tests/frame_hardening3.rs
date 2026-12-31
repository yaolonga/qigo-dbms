//! Byte limits take precedence over JSON parsing and handshake side effects.
use db_core::{Profile, Request, Response};
use db_mcp::{Access, Executor, Server};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read};

const LIMIT: usize = 1024 * 1024;
const PING: &str = r#"{"jsonrpc":"2.0","method":"ping","id":7}"#;

struct NoDatabase;

impl Executor for NoDatabase {
    fn profiles(&mut self) -> &[Profile] {
        panic!("unexpected catalog access")
    }

    fn execute(&mut self, _: &Profile, _: Access, _: Request) -> db_core::Result<Response> {
        panic!("unexpected database request")
    }
}

fn replies(input: impl BufRead) -> Vec<Value> {
    let mut audit = Vec::new();
    let mut output = Vec::new();
    Server::new(NoDatabase, &mut audit)
        .serve(input, &mut output)
        .unwrap();
    assert!(audit.is_empty());
    assert!(output.ends_with(b"\n"));
    std::str::from_utf8(&output)
        .unwrap()
        .split_terminator('\n')
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn parse_error() -> Value {
    json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}})
}

fn oversized() -> Value {
    json!({"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Invalid Request"}})
}

fn pong() -> Value {
    json!({"jsonrpc":"2.0","id":7,"result":{}})
}

#[test]
fn a_length_cannot_split_adjacent_json_values_into_requests() {
    let second = r#"{"jsonrpc":"2.0","method":"ping","id":8}"#;
    for header in [
        format!("Content-Length: {}", PING.len()),
        format!("\tcOnTeNt-LeNgTh \t:  -{} \t", "9".repeat(128)),
        "CONTENT-LENGTH:\t+000\0 42".to_owned(),
    ] {
        // Even the exact length of the first JSON value cannot delimit it.
        let input = format!("{header}\r\n\r\n{PING}{second}\n{PING}\n");
        let expected = [parse_error(), parse_error(), parse_error(), pong()];
        assert_eq!(replies(input.as_bytes()), expected);
        let (head, tail) = input.as_bytes().split_at(header.len() + 4 + PING.len());
        assert_eq!(replies(head.chain(tail)), expected);
    }
}

// The same malformed bytes at the limit must reach the parser. One extra
// padding byte must suppress parsing, even if only the LF exceeds the limit.
fn check_bad_line(prefix: &[u8], padding: u8, suffix: &[u8]) {
    for (size, error) in [(LIMIT, parse_error()), (LIMIT + 1, oversized())] {
        let mut input = prefix.to_vec();
        input.resize(size - suffix.len(), padding);
        input.extend_from_slice(suffix);
        let mut expected = vec![error];
        if suffix.ends_with(b"\n") {
            input.push(b'\n');
            input.extend_from_slice(PING.as_bytes());
            expected.extend([parse_error(), pong()]);
        }
        assert_eq!(replies(input.as_slice()), expected, "coalesced, {size}");
        // Split inside the suffix at the limit, or isolate the excess byte.
        let split = if size == LIMIT {
            size - suffix.len() + 1
        } else {
            LIMIT
        };
        let (head, tail) = input.split_at(split);
        assert_eq!(replies(head.chain(tail)), expected, "split at {split}, {size}");
    }
}

#[test]
fn huge_negative_length_in_an_unterminated_header_is_bounded_by_eof() {
    check_bad_line(b" \tCoNtEnT-LeNgTh \t:  -", b'9', b" \t\r");
}

#[test]
fn whitespace_only_crlf_line_counts_both_bytes_and_preserves_the_next_empty_line() {
    check_bad_line(b"", b'\t', b"\r\n");
}

#[test]
fn truncated_unicode_escape_in_a_request_at_eof_obeys_the_byte_limit() {
    check_bad_line(
        br#"{"jsonrpc":"2.0","method":"ping","id":""#,
        b'x',
        br#"\uD83D\uDE"#,
    );
}

#[test]
fn out_of_range_utf8_at_the_end_of_an_id_cannot_be_replaced_or_echoed() {
    // F4 90 80 80 would encode a scalar above U+10FFFF.
    check_bad_line(
        br#"{"jsonrpc":"2.0","method":"ping","id":""#,
        b'x',
        b"\xf4\x90\x80\x80\"}\n",
    );
}

#[test]
fn only_an_in_budget_notification_can_complete_the_handshake() {
    let init = json!({
        "jsonrpc":"2.0", "id":1, "method":"initialize",
        "params":{"protocolVersion":"2025-11-25", "capabilities":{},
                  "clientInfo":{"name":"fixture","version":"1"}}
    });
    let ack = br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
    let mut input = format!("{init}\n").into_bytes();
    for (size, id) in [(LIMIT + 1, 2), (LIMIT, 3)] {
        input.resize(input.len() + size - ack.len() - 1, b' ');
        input.extend_from_slice(ack);
        input.push(b'\n');
        let list = json!({"jsonrpc":"2.0","method":"tools/list","id":id});
        input.extend_from_slice(format!("{list}\n").as_bytes());
    }
    let expected = replies(input.as_slice());
    assert_eq!(expected.len(), 4);
    assert_eq!(expected[0]["id"], 1);
    assert_eq!(expected[0]["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(expected[1], oversized());
    assert_eq!(
        expected[2],
        json!({"jsonrpc":"2.0","id":2,"error":{"code":-32002,"message":"Server not initialized"}})
    );
    assert_eq!(expected[3]["id"], 3);
    assert!(expected[3]["result"]["tools"].is_array());
    assert_eq!(replies(BufReader::with_capacity(4093, &input[..])), expected);
}
