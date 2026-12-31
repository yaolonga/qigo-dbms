//! Exercise the real NDJSON reader, dispatcher and response writer in memory.
use db_core::{Profile, Request, Response};
use db_mcp::{Access, Executor, Server};
use serde_json::{json, Value};
use std::io::{self, BufRead, BufReader, Read, Write};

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

// Accept a single byte per write, including in the middle of a UTF-8 sequence.
#[derive(Default)]
struct ReplySink {
    pending: Vec<u8>,
    frames: Vec<Value>,
}

impl Write for ReplySink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let count = buf.len().min(1);
        self.pending.extend_from_slice(&buf[..count]);
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        if !self.pending.is_empty() {
            let line = self.pending.strip_suffix(b"\n").expect("missing final LF");
            assert!(!line.contains(&b'\n'), "multiple lines in one reply");
            self.frames.push(serde_json::from_slice(line)?);
            self.pending.clear();
        }
        Ok(())
    }
}

fn replies(input: impl BufRead) -> Vec<Value> {
    let mut audit = Vec::new();
    let mut output = ReplySink::default();
    Server::new(NoDatabase, &mut audit)
        .serve(input, &mut output)
        .unwrap();
    assert!(audit.is_empty());
    assert!(output.pending.is_empty(), "unflushed reply");
    output.frames
}

fn pong(id: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":{}})
}

fn parse_error() -> Value {
    json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}})
}

fn invalid(id: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32600,"message":"Invalid Request"}})
}

#[test]
fn every_split_and_coalesced_input_preserve_unicode_escapes_and_reply_order() {
    let id = "栖🌊\r\n\"\\";
    let first = json!({"jsonrpc":"2.0","method":"ping","id":id});
    let notification = r#"{"jsonrpc":"2.0","method":"ping"}"#;
    let input = format!("{first}\r\n{notification}\n{PING}");
    let bytes = input.as_bytes();
    let expected = [pong(json!(id)), pong(json!(7))];
    assert_eq!(replies(bytes), expected);
    assert_eq!(replies(BufReader::with_capacity(1, bytes)), expected);
    for offset in 1..bytes.len() {
        let (head, tail) = bytes.split_at(offset);
        assert_eq!(replies(head.chain(tail)), expected, "split at byte {offset}");
    }
}

#[test]
fn only_lf_or_eof_ends_a_frame_even_after_a_complete_json_value() {
    for separator in ["", " ", "\r"] {
        let tail = format!("{separator}{PING}\n{PING}\n");
        let input = PING.as_bytes().chain(tail.as_bytes());
        assert_eq!(replies(input), [parse_error(), pong(json!(7))]);
    }
}

#[test]
fn empty_lines_are_parse_errors_but_empty_input_has_no_reply() {
    assert!(replies(&b""[..]).is_empty());
    let input = format!("\n\r\n \t\r\n{PING}\n\t ");
    assert_eq!(
        replies(input.as_bytes()),
        [
            parse_error(),
            parse_error(),
            parse_error(),
            pong(json!(7)),
            parse_error()
        ]
    );
    assert_eq!(replies(format!("{PING}\n").as_bytes()), [pong(json!(7))]);
}

#[test]
fn malformed_prefix_only_invalidates_its_own_line() {
    for prefix in ["!", "\0", "\u{feff}", "Content-Length: 40", " \t{broken"] {
        let input = format!("{PING}\n{prefix}{PING}\r\n{PING}");
        assert_eq!(
            replies(input.as_bytes()),
            [pong(json!(7)), parse_error(), pong(json!(7))],
            "prefix {prefix:?}"
        );
    }
}

#[test]
fn invalid_rpc_envelopes_report_the_decoded_id_and_recover() {
    let input = br#"{"jsonrpc":"1.0","id":17,"method":"ping"}
{"jsonrpc":"2.0","id":"bad","method":42}
[]
""
"#;
    assert_eq!(
        replies(input.as_slice().chain(PING.as_bytes())),
        [
            invalid(json!(17)),
            invalid(json!("bad")),
            invalid(Value::Null),
            invalid(Value::Null),
            pong(json!(7))
        ]
    );
}

#[test]
fn invalid_utf8_in_an_id_is_never_replaced_or_echoed() {
    for bad in [&b"\xff"[..], b"\x80", b"\xc0\xaf", b"\xed\xa0\x80", b"\xe2\x82"] {
        let mut input = br#"{"jsonrpc":"2.0","method":"ping","id":"fixture"#.to_vec();
        input.extend_from_slice(bad);
        input.extend_from_slice(b"\"}\n");
        input.extend_from_slice(PING.as_bytes());
        let stream = BufReader::with_capacity(1, input.as_slice());
        assert_eq!(replies(stream), [parse_error(), pong(json!(7))], "{bad:?}");
    }
}

#[test]
fn truncated_json_or_utf8_at_eof_produces_one_final_error() {
    for tail in [&b"{\"id\":"[..], b"\"\xf0\x9f"] {
        let start = format!("{PING}\n");
        assert_eq!(
            replies(start.as_bytes().chain(tail)),
            [pong(json!(7)), parse_error()]
        );
    }
}

#[test]
fn limit_counts_utf8_bytes_and_the_entire_line_ending() {
    let ping = r#"{"jsonrpc":"2.0","method":"ping","id":"栖"}"#;
    for ending in ["\n", "\r\n", ""] {
        for size in [LIMIT - 1, LIMIT, LIMIT + 1] {
            let mut input = ping.as_bytes().to_vec();
            input.resize(size - ending.len(), b' ');
            input.extend_from_slice(ending.as_bytes());
            let mut expected = vec![if size <= LIMIT {
                pong(json!("栖"))
            } else {
                invalid(Value::Null)
            }];
            if !ending.is_empty() {
                input.extend_from_slice(PING.as_bytes());
                expected.push(pong(json!(7)));
            }
            let stream = BufReader::with_capacity(1024, input.as_slice());
            assert_eq!(replies(stream), expected, "size {size}, ending {ending:?}");
        }
    }
}

#[test]
fn consecutive_oversized_frames_discard_valid_looking_tails_through_lf() {
    let mut input = vec![b' '; LIMIT];
    input.extend_from_slice(PING.as_bytes());
    input.push(b'\n');
    input.resize(input.len() + 3 * LIMIT, 0xff);
    input.extend_from_slice(PING.as_bytes());
    input.extend_from_slice(b"\r\n");
    input.extend_from_slice(PING.as_bytes());
    let stream = BufReader::with_capacity(513, input.as_slice());
    assert_eq!(
        replies(stream),
        [invalid(Value::Null), invalid(Value::Null), pong(json!(7))]
    );
}

#[test]
fn failed_reply_write_stops_before_consuming_the_next_request() {
    let input = format!("{PING}\n{PING}\n");
    let mut stream = input.as_bytes();
    let mut output = [0u8; 2];
    let error = Server::new(NoDatabase, io::sink())
        .serve(&mut stream, &mut output[..])
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WriteZero);
    assert_eq!(stream, format!("{PING}\n").as_bytes());
}
