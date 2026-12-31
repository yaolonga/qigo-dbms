use crate::{ImportReport, Registry, Row};
use std::io::{self, BufRead, Read};

impl Registry {
    /// Import a UTF-8 text stream with inclusive raw byte limits. The input
    /// limit includes line endings. The physical line limit excludes CR and
    /// LF, even inside quoted fields. Both count an initial three-byte BOM.
    ///
    /// The format parser still handles the optional BOM, empty input, escapes
    /// and logical rows. Reject a doubled initial BOM and raw control characters
    /// other than TAB, CR and LF. Use [Registry::import] for binary formats.
    ///
    /// Checks include parser lookahead. An excess byte returns
    /// [io::ErrorKind::InvalidData] without consuming that byte. A row limit
    /// can leave an unchecked suffix. Errors do not roll back delivered rows.
    ///
    /// ```
    /// use db_io::Registry;
    /// let mut input = &b"id\n1\n2\n"[..];
    /// let report = Registry::default().import_text_with_limits(
    ///     "csv", &mut input, Some(1), 5, 2, |_, row| {
    ///         assert_eq!(row, [Some("1".into())]);
    ///         Ok(())
    ///     },
    /// )?;
    /// assert_eq!(report.rows, 1);
    /// assert_eq!(input, b"2\n");
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn import_text_with_limits(
        &self,
        format: &str,
        input: &mut dyn BufRead,
        limit: Option<usize>,
        max_input_bytes: u64,
        max_line_bytes: usize,
        on_row: impl FnMut(&[String], Row) -> io::Result<()>,
    ) -> io::Result<ImportReport> {
        let mut input = Input {
            source: input,
            ready: 0,
            check: TextCheck {
                max_input_bytes,
                max_line_bytes,
                ..TextCheck::default()
            },
        };
        self.import(format, &mut input, limit, on_row)
    }
}

// Keep lookahead in the caller's buffer. A parser may peek repeatedly, consume
// only part of a span, or finish without reading the next delimiter.
struct Input<'a> {
    source: &'a mut dyn BufRead,
    ready: usize,
    check: TextCheck,
}

impl BufRead for Input<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        let buf = self.source.fill_buf()?;
        if self.ready == 0 {
            self.ready = self.check.prefix(buf)?;
        }
        Ok(&buf[..self.ready.min(buf.len())])
    }

    fn consume(&mut self, amount: usize) {
        let amount = amount.min(self.ready);
        self.source.consume(amount);
        self.ready -= amount;
    }
}

impl Read for Input<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        let n = self.fill_buf()?.read(out)?;
        self.consume(n);
        Ok(n)
    }
}

#[derive(Default)]
struct TextCheck {
    max_input_bytes: u64,
    max_line_bytes: usize,
    bytes: u64,
    line_bytes: usize,
    scalar: [u8; 4],
    pending: usize,
    initial_bom: bool,
}

impl TextCheck {
    fn prefix(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() && self.pending != 0 {
            return Err(self.error("truncated UTF-8 sequence"));
        }
        // Bound work even for a slice containing the whole file. Return the
        // valid prefix first so a later error cannot mask a completed row.
        let buf = &buf[..buf.len().min(8192)];
        for (i, &byte) in buf.iter().enumerate() {
            if let Err(error) = self.byte(byte) {
                return if i == 0 { Err(error) } else { Ok(i) };
            }
        }
        Ok(buf.len())
    }

    fn error(&self, reason: impl std::fmt::Display) -> io::Error {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{reason} at input byte {}", self.bytes.saturating_add(1)),
        )
    }

    fn byte(&mut self, byte: u8) -> io::Result<()> {
        if self.bytes == self.max_input_bytes {
            return Err(self.error(format_args!(
                "input byte limit {} exceeded", self.max_input_bytes
            )));
        }
        let newline = matches!(byte, b'\r' | b'\n');
        if !newline && self.line_bytes == self.max_line_bytes {
            return Err(self.error(format_args!(
                "physical line byte limit {} exceeded", self.max_line_bytes
            )));
        }
        if self.pending != 0 || !byte.is_ascii() {
            self.utf8(byte).map_err(|reason| self.error(reason))?;
        } else if byte == 0 {
            return Err(self.error("NUL in text input"));
        } else if byte.is_ascii_control() && !newline && byte != b'\t' {
            return Err(self.error("control character in text input"));
        }
        self.bytes += 1;
        self.line_bytes = if newline { 0 } else { self.line_bytes + 1 };
        Ok(())
    }

    // Retain only an incomplete scalar across buffers. A transport error
    // while waiting for a continuation must propagate unchanged.
    fn utf8(&mut self, byte: u8) -> Result<(), &'static str> {
        self.scalar[self.pending] = byte;
        let len = self.pending + 1;
        match std::str::from_utf8(&self.scalar[..len]) {
            Ok("\u{feff}") => {
                let start = self.bytes + 1 - len as u64;
                if self.initial_bom && start == len as u64 {
                    return Err("duplicate UTF-8 BOM");
                }
                self.initial_bom = start == 0;
            }
            Ok(text) if text.starts_with(char::is_control) => {
                return Err("control character in text input");
            }
            Ok(_) => {}
            Err(e) if e.error_len().is_none() && len < self.scalar.len() => {
                self.pending = len;
                return Ok(());
            }
            Err(_) => return Err("invalid UTF-8 sequence"),
        }
        self.pending = 0;
        Ok(())
    }
}
