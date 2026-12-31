//! LF-delimited JSON-RPC. Count bytes including CR/LF, and leave UTF-8 and
//! JSON validation to the RPC parser once the whole frame is available.
//! A Content-Length line is just another input line. Its value never
//! controls allocation or the boundary of a subsequent message.
use std::io::{self, BufRead};

const MAX_LINE: usize = 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Frame {
    Eof,
    Oversized,
    Message,
}

impl Frame {
    // Return the number of bytes scanned within budget. In Oversized state
    // the caller drains from that offset, including any LF just past the limit.
    fn read_prefix(&mut self, line: &mut Vec<u8>, chunk: &[u8]) -> io::Result<usize> {
        if *self == Self::Oversized {
            return Ok(0);
        }
        let remaining = MAX_LINE - line.len();
        let mut scan = &chunk[..remaining.min(chunk.len())];
        let count = scan.skip_until(b'\n')?;
        let part = &chunk[..count];
        if count < chunk.len() && !part.ends_with(b"\n") {
            // A further byte is already available and no LF fits. Drop the
            // prefix before searching even a very large tail in this buffer.
            line.clear();
            *self = Self::Oversized;
            return Ok(count);
        }

        // Prevent uneven chunks from doubling a capacity over half the limit.
        let needed = line.len() + part.len();
        if needed > MAX_LINE / 2 && needed > line.capacity() {
            line.reserve_exact(MAX_LINE - line.len());
        }
        line.extend_from_slice(part);
        *self = Self::Message;
        Ok(count)
    }
}

/// Only a complete, in-budget message leaves bytes in `line`.
pub(crate) fn read(input: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<Frame> {
    line.clear();
    read_line(input, line).inspect_err(|_| line.clear())
}

fn read_line(input: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<Frame> {
    // What to return if the next fill reaches EOF. Once over budget, drain
    // with the same interruptible loop, without counting an unbounded tail.
    let mut frame = Frame::Eof;
    loop {
        let chunk = match input.fill_buf() {
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if chunk.is_empty() {
            return Ok(frame);
        }

        let mut count = frame.read_prefix(line, chunk)?;
        if frame == Frame::Oversized {
            count += (&chunk[count..]).skip_until(b'\n')?;
        }
        let complete = chunk[..count].ends_with(b"\n");
        input.consume(count);
        if complete {
            return Ok(frame);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, ErrorKind, Read};

    #[test]
    fn eof_and_final_unterminated_frame_are_distinct() {
        let mut stream = &b"first\r\nsecond"[..];
        let mut bytes = Vec::new();
        assert_eq!(read(&mut stream, &mut bytes).unwrap(), Frame::Message);
        assert_eq!(bytes, b"first\r\n");
        assert_eq!(read(&mut stream, &mut bytes).unwrap(), Frame::Message);
        assert_eq!(bytes, b"second");
        assert_eq!(read(&mut stream, &mut bytes).unwrap(), Frame::Eof);
        assert!(bytes.is_empty());
    }

    #[test]
    fn limit_includes_newline_and_oversize_does_not_swallow_next_line() {
        for (size, expected) in [
            (MAX_LINE - 1, Frame::Message),
            (MAX_LINE, Frame::Oversized),
            (MAX_LINE * 2, Frame::Oversized),
        ] {
            let mut data = vec![b'x'; size];
            data.extend_from_slice(b"\nnext\n");
            let mut stream = BufReader::with_capacity(513, &data[..]);
            let mut bytes = Vec::with_capacity(MAX_LINE);
            let capacity = bytes.capacity();
            assert_eq!(read(&mut stream, &mut bytes).unwrap(), expected);
            assert_eq!(bytes.capacity(), capacity);
            if expected == Frame::Message {
                assert_eq!(bytes, &data[..=size]);
            } else {
                assert!(bytes.is_empty(), "discarded prefix left in the buffer");
            }
            assert_eq!(read(&mut stream, &mut bytes).unwrap(), Frame::Message);
            assert_eq!(bytes, b"next\n");
            assert_eq!(read(&mut stream, &mut bytes).unwrap(), Frame::Eof);
        }
    }

    #[test]
    fn uneven_chunks_of_a_huge_header_keep_the_reused_buffer_within_budget() {
        let mut data = b"Content-Length: ".to_vec();
        data.resize(MAX_LINE + 1, b'9');
        data.extend_from_slice(b"\r\nnext\n");
        for split in [MAX_LINE / 3, MAX_LINE / 2 + 1, MAX_LINE - 1] {
            let (head, tail) = data.split_at(split);
            let mut stream = head.chain(tail);
            let mut bytes = Vec::new();
            assert_eq!(read(&mut stream, &mut bytes).unwrap(), Frame::Oversized);
            assert!(bytes.is_empty());
            assert!(
                bytes.capacity() <= MAX_LINE,
                "retained {} bytes after split at {split}",
                bytes.capacity()
            );
            assert_eq!(read(&mut stream, &mut bytes).unwrap(), Frame::Message);
            assert_eq!(bytes, b"next\n");
        }
    }

    #[test]
    fn chunk_proving_overflow_does_not_grow_the_line_buffer() {
        let mut data = b"Content-Length: -".to_vec();
        data.resize(MAX_LINE + 1, b'9');
        data.extend_from_slice(b"\n\nnext\n");
        // The middle case still needs to drain the LF from another chunk.
        for (split, end) in [(0, data.len()), (32, MAX_LINE + 1), (MAX_LINE / 2, data.len())] {
            let (head, tail) = data[..end].split_at(split);
            let mut stream = head.chain(tail).chain(&data[end..]);
            let mut bytes = Vec::with_capacity(split);
            let capacity = bytes.capacity();
            assert_eq!(read(&mut stream, &mut bytes).unwrap(), Frame::Oversized);
            assert!(bytes.is_empty());
            assert_eq!(bytes.capacity(), capacity, "split at {split}");
            assert_eq!(read(&mut stream, &mut bytes).unwrap(), Frame::Message);
            assert_eq!(bytes, b"\n");
            assert_eq!(read(&mut stream, &mut bytes).unwrap(), Frame::Message);
            assert_eq!(bytes, b"next\n");
        }
    }

    #[test]
    fn eof_at_half_the_limit_needs_no_second_allocation() {
        let data = vec![b'x'; MAX_LINE / 2];
        let mut stream = data.as_slice();
        let mut bytes = Vec::with_capacity(data.len());
        let capacity = bytes.capacity();
        assert_eq!(read(&mut stream, &mut bytes).unwrap(), Frame::Message);
        assert_eq!(bytes, data);
        assert_eq!(bytes.capacity(), capacity);
    }

    #[test]
    fn unterminated_limit_is_inclusive_only_at_eof() {
        let mut bytes = Vec::new();
        for size in [MAX_LINE, MAX_LINE + 1] {
            let data = vec![b'x'; size];
            let mut stream = &data[..];
            let frame = read(&mut stream, &mut bytes).unwrap();
            if size == MAX_LINE {
                assert_eq!(frame, Frame::Message);
                assert_eq!(bytes, data);
            } else {
                assert_eq!(frame, Frame::Oversized);
                assert!(bytes.is_empty());
            }
            assert_eq!(read(&mut stream, &mut bytes).unwrap(), Frame::Eof);
        }
    }

    #[test]
    fn bad_prefix_offsets_are_local_to_the_current_frame() {
        let input = b"{}\n \t!fixture\r\n  \xff\n{}\n";
        let mut stream = BufReader::with_capacity(1, &input[..]);
        let mut bytes = Vec::new();
        assert_eq!(read(&mut stream, &mut bytes).unwrap(), Frame::Message);
        assert_eq!(bytes, b"{}\n");
        assert_eq!(read(&mut stream, &mut bytes).unwrap(), Frame::Message);
        let syntax = serde_json::from_slice::<serde_json::Value>(&bytes).unwrap_err();
        assert_eq!((syntax.line(), syntax.column()), (1, 3));
        assert_eq!(read(&mut stream, &mut bytes).unwrap(), Frame::Message);
        assert_eq!(std::str::from_utf8(&bytes).unwrap_err().valid_up_to(), 2);
        assert_eq!(read(&mut stream, &mut bytes).unwrap(), Frame::Message);
        assert_eq!(bytes, b"{}\n");
    }

    struct FailOnce(Option<ErrorKind>);

    impl Read for FailOnce {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            match self.0.take() {
                Some(kind) => Err(kind.into()),
                None => Ok(0),
            }
        }
    }

    #[test]
    fn interruptions_during_read_and_drain_do_not_split_the_frame() {
        let source = (&b"fi"[..])
            .chain(FailOnce(Some(ErrorKind::Interrupted)))
            .chain(&b"rst\n"[..])
            .chain(io::repeat(b'x').take(MAX_LINE as u64 + 7))
            .chain(FailOnce(Some(ErrorKind::Interrupted)))
            .chain(&b"tail\nnext\n"[..]);
        let mut stream = BufReader::new(source);
        let mut bytes = Vec::new();
        assert_eq!(read(&mut stream, &mut bytes).unwrap(), Frame::Message);
        assert_eq!(bytes, b"first\n");
        assert_eq!(read(&mut stream, &mut bytes).unwrap(), Frame::Oversized);
        assert!(bytes.is_empty());
        assert_eq!(read(&mut stream, &mut bytes).unwrap(), Frame::Message);
        assert_eq!(bytes, b"next\n");
    }

    #[test]
    fn overflow_clears_the_prefix_before_drain_and_keeps_the_buffer_reusable() {
        let mut bytes = Vec::new();
        let mut frame = Frame::Eof;
        let prefix = vec![b' '; MAX_LINE - 1];
        assert_eq!(frame.read_prefix(&mut bytes, &prefix).unwrap(), prefix.len());
        assert_eq!(frame.read_prefix(&mut bytes, b"\r").unwrap(), 1);
        assert_eq!(frame, Frame::Message);
        assert_eq!(bytes.len(), MAX_LINE);
        let capacity = bytes.capacity();

        for part in [&b"\xff"[..], b"{}", b"\r", b"\n"] {
            assert_eq!(frame.read_prefix(&mut bytes, part).unwrap(), 0);
            assert_eq!(frame, Frame::Oversized);
            assert!(bytes.is_empty());
            assert_eq!(bytes.capacity(), capacity);
        }

        let mut next = &b"{}\r\n"[..];
        assert_eq!(read(&mut next, &mut bytes).unwrap(), Frame::Message);
        assert_eq!(bytes, b"{}\r\n");
        assert_eq!(bytes.capacity(), capacity);
    }

    #[test]
    fn prefix_scan_stops_at_the_budget_before_draining_a_coalesced_tail() {
        let mut bytes = vec![b' '; MAX_LINE - 2];
        let capacity = bytes.capacity();
        let mut frame = Frame::Message;
        let chunk = b"\xf0\x9f\x8c\x8a\r\n\r\nnext\n";
        let scanned = frame.read_prefix(&mut bytes, chunk).unwrap();
        assert_eq!(scanned, 2);
        assert_eq!(frame, Frame::Oversized);
        assert!(bytes.is_empty());
        assert_eq!(bytes.capacity(), capacity);

        // A CRLF fitting the same budget must win over the trailing bytes.
        bytes.resize(MAX_LINE - 2, b' ');
        let mut frame = Frame::Message;
        assert_eq!(frame.read_prefix(&mut bytes, &chunk[4..]).unwrap(), 2);
        assert_eq!(frame, Frame::Message);
        assert_eq!(bytes.len(), MAX_LINE);
        assert!(bytes.ends_with(b"\r\n"));
    }

    #[test]
    fn overflow_without_a_buffered_prefix_survives_interruptions_until_eof_or_lf() {
        let huge = vec![b'x'; MAX_LINE + 1];
        for ending in [&b""[..], b"\nnext\n"] {
            let interrupted = || BufReader::new(FailOnce(Some(ErrorKind::Interrupted)));
            let mut stream = huge
                .as_slice()
                .chain(interrupted())
                .chain(&b"\xf0\x9f\r"[..])
                .chain(interrupted())
                .chain(ending);
            let mut bytes = Vec::new();
            assert_eq!(read(&mut stream, &mut bytes).unwrap(), Frame::Oversized);
            assert_eq!(bytes.capacity(), 0, "tail must stay out of the line buffer");
            if !ending.is_empty() {
                assert_eq!(read(&mut stream, &mut bytes).unwrap(), Frame::Message);
                assert_eq!(bytes, b"next\n");
            }
            assert_eq!(read(&mut stream, &mut bytes).unwrap(), Frame::Eof);
            assert!(bytes.is_empty());
        }
    }

    #[test]
    fn line_ending_at_or_past_the_limit_does_not_probe_the_next_frame() {
        for (size, expected) in [
            (MAX_LINE / 2, Frame::Message),
            (MAX_LINE, Frame::Message),
            (MAX_LINE + 1, Frame::Oversized),
        ] {
            let mut data = vec![b'x'; size - 1];
            data.push(b'\n');
            let reset = FailOnce(Some(ErrorKind::ConnectionReset));
            let mut stream = BufReader::new(data.as_slice().chain(reset));
            let mut bytes = Vec::new();
            assert_eq!(read(&mut stream, &mut bytes).unwrap(), expected);
            if expected == Frame::Message {
                assert_eq!(bytes, data);
            } else {
                assert!(bytes.is_empty());
            }
            let error = read(&mut stream, &mut bytes).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::ConnectionReset);
            assert!(bytes.is_empty());
        }
    }

    #[test]
    fn read_and_drain_errors_propagate_without_exposing_a_partial_frame() {
        for size in [7, MAX_LINE / 2, MAX_LINE / 2 + 1, MAX_LINE, MAX_LINE + 50] {
            let reset = FailOnce(Some(ErrorKind::ConnectionReset));
            let source = io::repeat(b'x').take(size as u64).chain(reset);
            let mut stream = BufReader::new(source);
            let mut bytes = Vec::new();
            let error = read(&mut stream, &mut bytes).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::ConnectionReset);
            assert!(bytes.is_empty(), "partial frame after {size} bytes");
        }
    }
}
