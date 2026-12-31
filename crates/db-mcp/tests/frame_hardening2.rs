//! Header-shaped bytes must never switch the stdio transport away from NDJSON.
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

fn pong(id: impl Into<Value>) -> Value {
    let id = id.into();
    json!({"jsonrpc":"2.0","id":id,"result":{}})
}

#[test]
fn declared_length_never_consumes_the_blank_line_or_body() {
    let actual = PING.len().to_string();
    for value in [
        "",
        "0",
        "-1",
        "+7",
        "1.5",
        "1e6",
        "4x",
        "7, 8",
        &actual,
        "1048577",
        "18446744073709551615",
        "18446744073709551616",
    ] {
        let input = format!("Content-Length: {value}\r\n\r\n{PING}\n");
        assert_eq!(
            replies(input.as_bytes()),
            [parse_error(), parse_error(), pong(7)],
            "declared length {value:?}"
        );
    }
}

#[test]
fn mixed_case_whitespace_and_conflicting_headers_remain_independent_lines() {
    let id = "Content-Length: 0";
    let body = json!({"jsonrpc":"2.0","method":"ping","id":id});
    let input = format!(
        "content-length:0\r\nCONTENT-LENGTH:\t99 \t\r\n \tcOnTeNt-LeNgTh \t:  1\n\
         \r\n\t {body} \t\r\n{PING}"
    );
    let expected = [
        parse_error(),
        parse_error(),
        parse_error(),
        parse_error(),
        pong(id),
        pong(7),
    ];
    assert_eq!(replies(input.as_bytes()), expected);
    assert_eq!(
        replies(BufReader::with_capacity(1, input.as_bytes())),
        expected
    );
}

#[test]
fn only_physical_header_size_including_crlf_selects_the_error() {
    for size in [LIMIT, LIMIT + 1] {
        let mut header = b"Content-Length: ".to_vec();
        header.resize(size - 2, b'9');
        header.extend_from_slice(b"\r\n");
        let next = format!("\r\n{PING}\n");
        let error = if size == LIMIT {
            parse_error()
        } else {
            oversized()
        };
        assert_eq!(
            replies(header.as_slice().chain(next.as_bytes())),
            [error, parse_error(), pong(7)],
            "{size} bytes"
        );
    }
}

#[test]
fn second_read_preserves_split_utf8_and_crlf_after_a_bad_header() {
    let mut input = b"Content-Length: -1\n".to_vec();
    // End each first read on the first byte of 栖, then on CR.
    let split = input.len() + LIMIT / 2;
    input.extend_from_slice(br#"{"jsonrpc":"2.0","method":"ping","id":"#);
    input.resize(split - 2, b' ');
    input.extend_from_slice("\"栖\"}\n".as_bytes());
    let split = input.len() + LIMIT / 2;
    input.extend_from_slice(PING.as_bytes());
    input.resize(split - 1, b' ');
    input.extend_from_slice(b"\r\n");
    assert_eq!(
        replies(input.as_slice()),
        [parse_error(), pong("栖"), pong(7)]
    );
}

#[test]
fn truncated_header_or_body_at_eof_never_waits_for_declared_bytes() {
    for tail in [
        &b"Content-Len"[..],
        b"Content-Length: 99999999999999999999\r",
        b"Content-Length: \xf0\x9f",
    ] {
        assert_eq!(replies(tail), [parse_error()]);
    }
    let header = &b"Content-Length: 999\r\n\r\n"[..];
    assert_eq!(replies(header), [parse_error(), parse_error()]);
    let partial = br#"{"jsonrpc":"2.0","id":4,"method":"pi"#.as_slice();
    assert_eq!(
        replies(header.chain(partial)),
        [parse_error(), parse_error(), parse_error()]
    );
    assert_eq!(
        replies(header.chain(PING.as_bytes())),
        [parse_error(), parse_error(), pong(7)]
    );
}

#[test]
fn utf8_cannot_span_a_header_boundary_in_coalesced_input() {
    let mut input = format!("{PING}\n").into_bytes();
    input.extend_from_slice(b"Content-Length: \xe2\x82\n\xac\n\n");
    input.extend_from_slice(br#"{"jsonrpc":"2.0","method":"ping"}"#);
    input.extend_from_slice(b"\nContent-Length: 0\r\n\r\n");
    input.extend_from_slice(br#"{"jsonrpc":"2.0","method":"ping","id":8}"#);
    assert_eq!(
        replies(input.as_slice()),
        [
            pong(7),
            parse_error(),
            parse_error(),
            parse_error(),
            parse_error(),
            parse_error(),
            pong(8),
        ]
    );
}

#[test]
fn invalid_utf8_in_ignored_metadata_rejects_only_the_body_line() {
    let mut input = b"Content-Length: 0\n\n".to_vec();
    input.extend_from_slice(
        br#"{"jsonrpc":"2.0","method":"ping","id":9,"params":{"_meta":{"note":""#,
    );
    input.extend_from_slice(b"\xff\"}}}\n");
    input.extend_from_slice(PING.as_bytes());
    assert_eq!(
        replies(BufReader::with_capacity(1, input.as_slice())),
        [parse_error(), parse_error(), parse_error(), pong(7)]
    );
}
