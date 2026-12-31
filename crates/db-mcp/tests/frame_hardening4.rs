//! Check frame boundaries after the handshake, where dispatch is observable.
use db_core::{Profile, Request, Response};
use db_mcp::{Access, Executor, Server};
use serde_json::{json, Value};
use std::io::{self, BufRead, BufReader, Read};

const LIMIT: usize = 1024 * 1024;
const HANDSHAKE: &[u8] = br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
"#;

struct EmptyCatalog<'a>(&'a mut usize);

impl Executor for EmptyCatalog<'_> {
    fn profiles(&mut self) -> &[Profile] {
        *self.0 += 1;
        &[]
    }

    fn execute(&mut self, _: &Profile, _: Access, _: Request) -> db_core::Result<Response> {
        panic!("unexpected database request")
    }
}

fn lines(bytes: &[u8]) -> Vec<Value> {
    assert!(bytes.is_empty() || bytes.ends_with(b"\n"));
    std::str::from_utf8(bytes)
        .unwrap()
        .split_terminator('\n')
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn check(input: impl BufRead, expected: &[Value], calls: usize) {
    let mut refreshes = 0;
    let mut audit = Vec::new();
    let mut output = Vec::new();
    Server::new(EmptyCatalog(&mut refreshes), &mut audit)
        .serve(HANDSHAKE.chain(input), &mut output)
        .unwrap();
    let replies = lines(&output);
    assert_eq!(replies[0]["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(&replies[1..], expected);
    assert_eq!(refreshes, calls);
    let entries = lines(&audit);
    assert_eq!(entries.len(), calls);
    for entry in entries {
        assert_eq!(entry["tool"], "list_connections");
        assert_eq!(entry["outcome"], "ok");
    }
}

fn call(id: u32) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"list_connections"}
    }))
    .unwrap()
}

fn listed(id: impl Into<Value>) -> Value {
    let id = id.into();
    json!({
        "jsonrpc":"2.0","id":id,
        "result":{"content":[{"type":"text","text":"[]"}],"isError":false}
    })
}

fn parse_error() -> Value {
    json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}})
}

fn oversized() -> Value {
    json!({"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Invalid Request"}})
}

#[test]
fn last_byte_decides_whether_a_truncated_call_can_run_at_eof() {
    let mut prefix = call(2);
    assert_eq!(prefix.pop(), Some(b'}'));
    prefix.resize(LIMIT - 1, b' ');
    let head = prefix.as_slice();
    check(head.chain(&b"}"[..]), &[listed(2)], 1);
    check(head.chain(&b"\r"[..]), &[parse_error()], 0);
    check(head.chain(&b"\r}"[..]), &[oversized()], 0);
    // A complete JSON object at the limit still has to wait for LF or EOF.
    check(head.chain(&b"}"[..]).chain(&b"\n"[..]), &[oversized()], 0);
}

#[test]
fn unexpected_eof_does_not_finalize_a_pending_call_or_its_drain() {
    struct Truncated;

    impl Read for Truncated {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::ErrorKind::UnexpectedEof.into())
        }
    }

    let mut pending = call(2);
    pending.resize(LIMIT + 1, b' ');
    for size in [LIMIT, LIMIT + 1] {
        let input = HANDSHAKE
            .chain(&pending[..size])
            .chain(BufReader::new(Truncated));
        let mut refreshes = 0;
        let mut audit = Vec::new();
        let mut output = Vec::new();
        let error = Server::new(EmptyCatalog(&mut refreshes), &mut audit)
            .serve(input, &mut output)
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        let replies = lines(&output);
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0]["result"]["protocolVersion"], "2025-11-25");
        assert_eq!(refreshes, 0);
        assert!(audit.is_empty());
    }
}

#[test]
fn bare_cr_can_separate_tokens_but_crlf_cannot_join_a_truncated_call() {
    let request = call(2);
    let (open, rest) = request.split_at(1);
    check(open.chain(&b"\r"[..]).chain(rest), &[listed(2)], 1);
    // The two fragments would form a valid call if the empty line were skipped
    // and the parser were allowed to read across physical lines.
    let input = [open, b"\r\n\r\n", rest, b"\r\n", &call(3)].concat();
    let expected = [parse_error(), parse_error(), parse_error(), listed(3)];
    check(input.as_slice(), &expected, 1);
    check(BufReader::with_capacity(1, input.as_slice()), &expected, 1);
}

#[test]
fn draining_discards_both_a_complete_prefix_and_a_call_after_bare_cr() {
    let mut first = call(2);
    first.resize(LIMIT, b' ');
    let mut tail = call(3);
    tail.push(b'\r');
    let mut next = b"\n\r\n\n".to_vec();
    let end = next.len() + LIMIT;
    next.extend(call(4));
    next.resize(end - 2, b' ');
    next.extend_from_slice(b"\r\n");
    let expected = [oversized(), parse_error(), parse_error(), listed(4)];
    // The excess byte, a valid-looking tail and its terminating LF arrive
    // separately. Only the next physical request may reach the catalog.
    let input = first
        .as_slice()
        .chain(&b"\r"[..])
        .chain(tail.as_slice())
        .chain(next.as_slice());
    check(input, &expected, 1);
    first.push(b'\r');
    first.extend(tail);
    first.extend(next);
    check(first.as_slice(), &expected, 1);
}

fn crlf_call_with_raw_id(id: &[u8], size: usize) -> Vec<u8> {
    let prefix = br#"{"jsonrpc":"2.0","method":"tools/call","params":{"name":"list_connections"},"id":""#;
    let suffix = b"\"}\r\n";
    let mut input = vec![b' '; size - prefix.len() - id.len() - suffix.len()];
    input.extend_from_slice(prefix);
    input.extend_from_slice(id);
    input.extend_from_slice(suffix);
    assert_eq!(input.len(), size);
    input
}

#[test]
fn overlong_utf8_encodings_of_lf_never_delimit_or_dispatch_a_call() {
    for bytes in [&b"\xc0\x8a"[..], b"\xe0\x80\x8a", b"\xf0\x80\x80\x8a"] {
        for (size, error) in [(LIMIT, parse_error()), (LIMIT + 1, oversized())] {
            let mut input = crlf_call_with_raw_id(bytes, size);
            input.extend(call(3));
            // Split before the last continuation byte, ahead of the closing quote.
            let (head, tail) = input.split_at(size - b"\"}\r\n".len() - 1);
            check(head.chain(tail), &[error, listed(3)], 1);
        }
    }
}

#[test]
fn unicode_line_separators_inside_an_id_are_data_even_at_the_limit() {
    let id = "\u{85}\u{2028}\u{2029}";
    let input = crlf_call_with_raw_id(id.as_bytes(), LIMIT);
    let (head, lf) = input.split_at(LIMIT - 1);
    check(head.chain(lf), &[listed(id)], 1);
    check(head.chain(&b"\r"[..]).chain(lf), &[oversized()], 0);
}
