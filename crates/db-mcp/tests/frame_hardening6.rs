//! Exercise the transition from a bounded prefix scan to draining the same input block.
use db_core::{Profile, Request, Response};
use db_mcp::{Access, Executor, Server};
use serde_json::{json, Value};
use std::io::{self, BufRead, BufReader, Read};

const LIMIT: usize = 1024 * 1024;
const PING: &[u8] = br#"{"jsonrpc":"2.0","method":"ping","id":7}"#;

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
    assert!(output.ends_with(b"\n"));
    std::str::from_utf8(&output)
        .unwrap()
        .split_terminator('\n')
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn padded(size: usize, tail: &[u8]) -> Vec<u8> {
    let mut bytes = vec![b' '; size - tail.len()];
    bytes.extend_from_slice(tail);
    bytes
}

fn parse_error() -> Value {
    json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}})
}

fn oversized() -> Value {
    json!({"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Invalid Request"}})
}

fn pong(id: u32) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":{}})
}

#[test]
fn one_block_finishes_a_full_frame_then_contains_an_overflow_and_a_full_eof_frame() {
    let head = padded(LIMIT - 2, PING);
    let middle = br#"{"jsonrpc":"2.0","method":"ping","id":8}"#;
    let last = br#"{"jsonrpc":"2.0","method":"ping","id":9}"#;
    let mut block = b"\r\n".to_vec();
    block.extend(padded(LIMIT - 1, middle));
    block.extend_from_slice(b"\r\n");
    block.extend(padded(LIMIT - 1, last));
    block.push(b'\r');
    let input = head.as_slice().chain(block.as_slice());
    assert_eq!(replies(input), [pong(7), oversized(), pong(9)]);
}

#[test]
fn budget_inside_a_scalar_drains_past_a_bare_cr_without_losing_the_next_lf() {
    let scalar = "🌊".as_bytes();
    let open = br#"{"jsonrpc":"2.0","method":"ping","id":""#;
    for remaining in 1..scalar.len() {
        let head = padded(LIMIT - remaining, open);
        // The limit cuts the scalar inside the borrowed block, not at a read boundary.
        let block = [scalar, b"\"}\r", PING, b"\r\n\n", PING].concat();
        let input = head.as_slice().chain(block.as_slice());
        assert_eq!(replies(input), [oversized(), parse_error(), pong(7)]);
    }
}

#[test]
fn truncated_exponent_at_bounded_eof_leaves_its_completion_unread() {
    let cut = br#"{"jsonrpc":"2.0","method":"ping","id":1e-"#;
    for (size, error) in [(LIMIT, parse_error()), (LIMIT + 1, oversized())] {
        let mut data = padded(size, cut);
        let rest = [b"2}\r\n".as_slice(), PING].concat();
        data.extend_from_slice(&rest);
        let mut input = data.as_slice();
        assert_eq!(replies((&mut input).take(size as u64)), [error]);
        assert_eq!(input, rest);
        assert_eq!(replies(input), [parse_error(), pong(7)]);
    }
}

#[test]
fn only_well_formed_utf8_notifications_are_silent() {
    let open = br#"{"jsonrpc":"2.0","method":""#;
    // E0 9F BF is overlong. E0 A0 80 is the first legal three-byte encoding.
    let bad = [open.as_slice(), b"\xe0\x9f\xbf\"}\r\n"].concat();
    let good = [open.as_slice(), b"\xe0\xa0\x80\"}\r\n", PING].concat();
    for (size, error) in [(LIMIT, parse_error()), (LIMIT + 1, oversized())] {
        let frame = padded(size, &bad);
        let (head, tail) = frame.split_at(size - b"\x9f\xbf\"}\r\n".len());
        let block = [tail, &good].concat();
        assert_eq!(replies(head.chain(block.as_slice())), [error, pong(7)]);
    }
}

#[test]
fn interrupted_crlf_does_not_absorb_blank_lines_or_a_final_lone_cr() {
    struct Interrupts(u8);

    impl Read for Interrupts {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            if self.0 == 0 {
                return Ok(0);
            }
            self.0 -= 1;
            Err(io::ErrorKind::Interrupted.into())
        }
    }

    for (size, first) in [(LIMIT, pong(7)), (LIMIT + 1, oversized())] {
        let mut head = padded(size - 2, PING);
        head.push(b'\r');
        let input = head
            .as_slice()
            .chain(BufReader::new(Interrupts(2)))
            .chain(&b"\n\n\r"[..])
            .chain(BufReader::new(Interrupts(2)))
            .chain(&b"\n"[..])
            .chain(PING)
            .chain(&b"\n\r"[..]);
        assert_eq!(
            replies(input),
            [first, parse_error(), parse_error(), pong(7), parse_error()]
        );
    }
}
