//! Wrap a frame between the two slices of a BufRead ring buffer.
use db_core::{Profile, Request, Response};
use db_mcp::{Access, Executor, Server};
use serde_json::{json, Value};
use std::collections::VecDeque;

const LIMIT: usize = 1024 * 1024;
const OPEN: &[u8] = br#"{"jsonrpc":"2.0","method":"ping","id":""#;

struct NoDatabase;

impl Executor for NoDatabase {
    fn profiles(&mut self) -> &[Profile] {
        panic!("unexpected catalog access")
    }

    fn execute(&mut self, _: &Profile, _: Access, _: Request) -> db_core::Result<Response> {
        panic!("unexpected database request")
    }
}

// Pad the first frame to size. Split it at head|tail, then queue the rest.
fn check(size: usize, head: &[u8], tail: &[u8], rest: &[u8], expected: &[Value]) {
    let mut input = VecDeque::with_capacity(size + rest.len());
    let first_len = size - tail.len();
    // Fill to the last slot, then free space at the front for the second slice.
    input.resize(input.capacity() - OPEN.len() - head.len(), b' ');
    input.extend(OPEN);
    input.extend(head);
    input.drain(..input.capacity() - first_len);
    input.extend(tail);
    input.extend(rest);
    assert_eq!(input.as_slices().0.len(), first_len);
    assert_eq!(input.len(), size + rest.len());

    let mut output = Vec::new();
    let mut audit = Vec::new();
    Server::new(NoDatabase, &mut audit)
        .serve(&mut input, &mut output)
        .unwrap();
    assert!(input.is_empty() && audit.is_empty());
    assert!(output.ends_with(b"\n"));
    let replies: Vec<Value> = output
        .split_inclusive(|&b| b == b'\n')
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect();
    assert_eq!(replies, expected);
}

fn parse_error() -> Value {
    json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}})
}

fn oversized() -> Value {
    json!({"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Invalid Request"}})
}

#[test]
fn wrapped_crlf_preserves_blank_lines_and_an_escaped_line_break_in_the_next_id() {
    let rest = [b"\r\n\n".as_slice(), OPEN, br#"a\r\nb"}"#].concat();
    let pong = json!({"jsonrpc":"2.0","id":"ok","result":{}});
    for (size, first) in [(LIMIT, pong), (LIMIT + 1, oversized())] {
        let last = json!({"jsonrpc":"2.0","id":"a\r\nb","result":{}});
        let replies = [first, parse_error(), parse_error(), last];
        check(size, b"ok\"}\r", b"\n", &rest, &replies);
    }
}

#[test]
fn wrapped_cesu8_is_invalid_but_a_json_surrogate_pair_is_valid() {
    let rest = [OPEN, br#"\uD83D\uDE00"}"#].concat();
    for (size, first) in [(LIMIT, parse_error()), (LIMIT + 1, oversized())] {
        let last = json!({"jsonrpc":"2.0","id":"😀","result":{}});
        check(size, b"\xed\xa0\xbd", b"\xed\xb8\x80\"}\r\n", &rest, &[first, last]);
    }
}

#[test]
fn eof_after_a_wrapped_high_surrogate_does_not_complete_the_id() {
    check(LIMIT, br#"\uD8"#, b"3D", b"", &[parse_error()]);
    check(LIMIT + 1, br#"\uD8"#, b"3D", b"", &[oversized()]);
}
