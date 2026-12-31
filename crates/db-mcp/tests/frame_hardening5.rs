//! Check the bytes on both sides of a rejected stdio frame.
use db_core::{Profile, Request, Response};
use db_mcp::{Access, Executor, Server};
use serde_json::{json, Value};
use std::io::{self, BufRead, Read, Write};

const LIMIT: usize = 1024 * 1024;
const PING: &[u8] = br#"{"jsonrpc":"2.0","method":"ping","id":7}"#;
const OPEN_ID: &[u8] = br#"{"jsonrpc":"2.0","method":"ping","id":""#;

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
    let mut output = Vec::new();
    let mut audit = Vec::new();
    Server::new(NoDatabase, &mut audit)
        .serve(input, &mut output)
        .unwrap();
    assert!(audit.is_empty());
    let text = std::str::from_utf8(&output).unwrap();
    assert!(text.ends_with('\n'));
    text.split_terminator('\n')
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn padded(size: usize, tail: &[u8]) -> Vec<u8> {
    let mut frame = vec![b' '; size - tail.len()];
    frame.extend_from_slice(tail);
    frame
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
fn oversized_initialize_leaves_a_full_budget_and_a_fresh_handshake() {
    let init = br#"{"jsonrpc":"2.0","method":"initialize","id":1,"params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}}"#;
    let exact = padded(LIMIT, &[init.as_slice(), b"\r\n"].concat());
    // One extra space puts CR at the limit. Its LF arrives with the entire retry.
    let first = [&b" "[..], &exact[..LIMIT - 1]].concat();
    let rest = [&b"\n"[..], &exact].concat();
    let initialized = json!({"jsonrpc":"2.0","id":1,"result":{
        "protocolVersion":"2025-11-25",
        "capabilities":{"tools":{"listChanged":false}},
        "serverInfo":{"name":"db-mcp","version":env!("CARGO_PKG_VERSION")}
    }});
    let input = first.as_slice().chain(rest.as_slice());
    assert_eq!(replies(input), [oversized(), initialized]);
}

#[test]
fn dangling_json_escape_cannot_consume_lf_or_the_split_crlf_blank_line() {
    for (size, error) in [(LIMIT, parse_error()), (LIMIT + 1, oversized())] {
        let head = padded(size - 1, &[OPEN_ID, b"cut\\"].concat());
        let input = head
            .as_slice()
            .chain(&b"\n\r"[..])
            .chain(&b"\n"[..])
            .chain(PING);
        assert_eq!(replies(input), [error, parse_error(), pong()]);
    }
}

#[test]
fn utf8_continuations_after_crlf_cannot_complete_the_previous_id() {
    let scalar = "🌊".as_bytes();
    for split in 1..scalar.len() {
        let (start, end) = scalar.split_at(split);
        let tail = [end, b"\"}\n", PING].concat();
        for (size, error) in [(LIMIT, parse_error()), (LIMIT + 1, oversized())] {
            let head = padded(size - 2, &[OPEN_ID, start].concat());
            let input = head
                .as_slice()
                .chain(&b"\r"[..])
                .chain(&b"\n"[..])
                .chain(tail.as_slice());
            assert_eq!(replies(input), [error, parse_error(), pong()]);
        }
    }
}

#[test]
fn truncated_utf8_after_a_complete_object_at_eof_invalidates_the_whole_frame() {
    // The first byte of the unfinished scalar arrives with the complete object.
    for (size, error) in [(LIMIT, parse_error()), (LIMIT + 1, oversized())] {
        let head = padded(size - 2, &[PING, b"\xf0"].concat());
        let input = head.as_slice().chain(&b"\x9f\x8c"[..]);
        assert_eq!(replies(input), [error]);
    }
}

#[test]
fn invalid_utf8_in_a_key_is_distinct_from_an_encoded_replacement_character() {
    let key = br#"{"jsonrpc":"2.0","method":"ping","id":7,"params":{"_meta":{""#;
    let suffix = b"\":0}}}\r\n";
    let valid = padded(LIMIT, &[key.as_slice(), "\u{fffd}".as_bytes(), suffix].concat());
    for (size, error) in [(LIMIT, parse_error()), (LIMIT + 1, oversized())] {
        // ED BF BF would encode a surrogate. A lossy decoder could accept this ping.
        let bad = padded(size, &[key.as_slice(), b"\xed\xbf\xbf", suffix].concat());
        let (head, end) = bad.split_at(size - suffix.len() - 1);
        let input = head.chain(end).chain(valid.as_slice());
        assert_eq!(replies(input), [error, pong()]);
    }
}

#[test]
fn failed_error_flush_stops_exactly_after_each_bad_frame() {
    struct StopOnFlush(Vec<u8>);

    impl Write for StopOnFlush {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
    }

    let mut data = vec![b' '; LIMIT + 1];
    let tail = [PING, b"\r\n"].concat();
    data.extend_from_slice(&tail);
    data.extend_from_slice(b"\r\n\n\x80\n");
    data.extend_from_slice(PING);
    let mut input = data.as_slice();
    let mut audit = Vec::new();
    let mut server = Server::new(NoDatabase, &mut audit);
    for (size, expected) in [
        (LIMIT + 1 + tail.len(), oversized()),
        (2, parse_error()),
        (1, parse_error()),
        (2, parse_error()),
    ] {
        let before = input.len();
        let mut output = StopOnFlush(Vec::new());
        let error = server.serve(&mut input, &mut output).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(before - input.len(), size);
        assert!(output.0.ends_with(b"\n"));
        assert_eq!(serde_json::from_slice::<Value>(&output.0).unwrap(), expected);
    }
    assert!(audit.is_empty());
    assert_eq!(input, PING);
    assert_eq!(replies(input), [pong()]);
}
