//! Bounded NDJSON input. A frame includes its newline, when present.
use std::io::{self, BufRead, Read};

const MAX_LINE: usize = 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Frame {
    Eof,
    Oversized,
    Message,
}

pub(crate) fn read(input: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<Frame> {
    line.clear();
    let len = input
        .by_ref()
        .take(MAX_LINE as u64 + 1)
        .read_until(b'\n', line)?;
    if len == 0 {
        return Ok(Frame::Eof);
    }
    if len > MAX_LINE {
        // Never parse an oversized frame's tail as another request.
        if line.last() != Some(&b'\n') {
            input.skip_until(b'\n')?;
        }
        return Ok(Frame::Oversized);
    }
    Ok(Frame::Message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufReader;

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
            let mut bytes = Vec::new();
            assert_eq!(read(&mut stream, &mut bytes).unwrap(), expected);
            assert!(bytes.len() <= MAX_LINE + 1);
            assert_eq!(read(&mut stream, &mut bytes).unwrap(), Frame::Message);
            assert_eq!(bytes, b"next\n");
            assert_eq!(read(&mut stream, &mut bytes).unwrap(), Frame::Eof);
        }
    }
}
