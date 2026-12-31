use crate::{invalid, Cell, ExportOptions, Exporter, ImportSink, Importer, Row};
use std::collections::{hash_map::Entry, HashMap};
use std::io::{self, BufRead, Write};

/// Positional columns and rows preserve duplicate labels and empty tables.
/// Import also accepts an array of flat objects with identical sets of keys.
/// Only JSON null becomes None. Numbers and booleans keep their spelling on
/// import, and every non-null cell is exported as a string.
/// Export escapes C0, DEL and C1 controls for checked text re-import.
/// String output is streamed in chunks of at most 8 KiB. Import stops at
/// the first EOF, even if a later read could return newly appended bytes.
/// Quote numbers with leading zeroes, e.g. "001". Bare 001 is invalid JSON.
/// Container depth is fixed by the layout: at most three levels for a
/// positional table and two for an object array. Nested cells and duplicate
/// object keys (after unescaping) are rejected.
pub struct Json;

impl Json {
    pub const DEFAULT_MAX_COLUMNS: usize = 16_384;
    pub const DEFAULT_MAX_VALUE_BYTES: usize = 8 * 1024 * 1024;
    pub const DEFAULT_MAX_RECORD_BYTES: usize = 16 * 1024 * 1024;

    /// Set inclusive limits for one strategy. Byte limits count decoded UTF-8
    /// in each name or value, and in each header or data row separately.
    /// Null costs zero bytes. Both directions check each column before its
    /// contents, in order. If a field exceeds both byte limits, report the
    /// one with fewer bytes left, breaking ties in favor of the value limit.
    /// The registry controls the number of data rows.
    ///
    /// ```
    /// use db_io::{ExportOptions, Json, Registry};
    ///
    /// let mut registry = Registry::default();
    /// let json = Json::with_limits(16, 1024, 4096);
    /// registry.register_importer("json", json);
    /// registry.register_exporter("json", json);
    /// let columns = ["x".into(), "x".into()];
    /// let rows = [[None, Some("001".into())]];
    /// let mut bytes = Vec::new();
    /// registry.export("json", &ExportOptions::new(&columns), &rows, &mut bytes)?;
    /// registry.import("json", &mut bytes.as_slice(), None, |names, row| {
    ///     assert_eq!(names, columns);
    ///     assert_eq!(row, rows[0]);
    ///     Ok(())
    /// })?;
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn with_limits(
        max_columns: usize,
        max_value_bytes: usize,
        max_record_bytes: usize,
    ) -> impl Importer + Exporter + Copy {
        LimitedJson { max_columns, max_value_bytes, max_record_bytes }
    }
}

#[derive(Clone, Copy)]
struct LimitedJson {
    max_columns: usize,
    max_value_bytes: usize,
    max_record_bytes: usize,
}

const DEFAULT: LimitedJson = LimitedJson {
    max_columns: Json::DEFAULT_MAX_COLUMNS,
    max_value_bytes: Json::DEFAULT_MAX_VALUE_BYTES,
    max_record_bytes: Json::DEFAULT_MAX_RECORD_BYTES,
};

const CHUNK_BYTES: usize = 8192;

struct Budget {
    max_value: usize,
    remaining: usize,
}

impl Budget {
    fn available(&self, used: usize) -> usize {
        self.remaining.min(self.max_value.saturating_sub(used))
    }

    // Charge before extending a buffer, including multi-byte Unicode escapes.
    fn take(&mut self, used: usize, bytes: usize) -> Result<(), &'static str> {
        // Report the same boundary whether charging a whole exported field,
        // a batch of ASCII bytes, or a single decoded Unicode scalar.
        let value_left = self.max_value.saturating_sub(used);
        if bytes > value_left.min(self.remaining) {
            return Err(if value_left <= self.remaining {
                "JSON value byte limit exceeded"
            } else {
                "JSON record byte limit exceeded"
            });
        }
        self.remaining -= bytes;
        Ok(())
    }
}

impl LimitedJson {
    fn budget(&self) -> Budget {
        Budget { max_value: self.max_value_bytes, remaining: self.max_record_bytes }
    }

    fn check_record<'a>(
        &self,
        fields: impl Iterator<Item = Option<&'a str>>,
    ) -> io::Result<()> {
        let mut budget = self.budget();
        for (index, field) in fields.enumerate() {
            if index >= self.max_columns {
                return Err(invalid("JSON column limit exceeded"));
            }
            if let Some(text) = field {
                budget.take(0, text.len()).map_err(invalid)?;
            }
        }
        Ok(())
    }
}

impl Exporter for Json {
    fn begin(&self, options: &ExportOptions<'_>, out: &mut dyn Write) -> io::Result<()> {
        DEFAULT.begin(options, out)
    }

    fn write_row(
        &self,
        options: &ExportOptions<'_>,
        index: usize,
        row: &[Cell],
        out: &mut dyn Write,
    ) -> io::Result<()> {
        DEFAULT.write_row(options, index, row, out)
    }

    fn finish(&self, out: &mut dyn Write) -> io::Result<()> {
        DEFAULT.finish(out)
    }
}

impl Exporter for LimitedJson {
    fn begin(&self, options: &ExportOptions<'_>, out: &mut dyn Write) -> io::Result<()> {
        let fields = options.columns.iter().map(|name| Some(name.as_str()));
        self.check_record(fields.clone())?;
        out.write_all(b"{\"columns\":")?;
        write_array(out, fields, false)?;
        out.write_all(b",\"rows\":[")
    }

    fn write_row(
        &self,
        options: &ExportOptions<'_>,
        index: usize,
        row: &[Cell],
        out: &mut dyn Write,
    ) -> io::Result<()> {
        if row.len() != options.columns.len() {
            return Err(invalid("JSON row width differs from header"));
        }
        let fields = row.iter().map(Option::as_deref);
        self.check_record(fields.clone())?;
        write_array(out, fields, index != 0)
    }

    fn finish(&self, out: &mut dyn Write) -> io::Result<()> {
        out.write_all(b"]}\n")
    }
}

fn write_array<'a>(
    out: &mut dyn Write,
    fields: impl ExactSizeIterator<Item = Option<&'a str>>,
    separator: bool,
) -> io::Result<()> {
    if fields.len() == 0 {
        return out.write_all(if separator { b",[]" } else { b"[]" });
    }
    // Share a chunk across fields. Even a zero-byte record can contain
    // thousands of empty names, nulls and separators.
    let mut chunk = Vec::with_capacity(fields.len().saturating_mul(8).clamp(32, CHUNK_BYTES));
    if separator {
        chunk.push(b',');
    }
    chunk.push(b'[');
    for (index, field) in fields.enumerate() {
        // Room for a comma followed by null or an empty string.
        if chunk.len() + 5 > CHUNK_BYTES {
            write_span(out, &mut chunk, &[])?;
        }
        if index != 0 {
            chunk.push(b',');
        }
        let Some(text) = field else {
            chunk.extend_from_slice(b"null");
            continue;
        };
        chunk.push(b'"');
        let mut start = 0;
        for (i, ch) in text.char_indices() {
            // Reserve the longest escape (\uXXXX) and the closing quote.
            if chunk.len() + (i - start) + 7 > CHUNK_BYTES {
                write_span(out, &mut chunk, &text.as_bytes()[start..i])?;
                start = i;
            }
            // The optional text reader also rejects raw DEL and C1 controls.
            if matches!(ch, '"' | '\\') || ch.is_control() {
                chunk.extend_from_slice(&text.as_bytes()[start..i]);
                match ch {
                    '"' | '\\' => chunk.extend_from_slice(&[b'\\', ch as u8]),
                    _ => write!(chunk, "\\u{:04x}", ch as u32)?,
                }
                start = i + ch.len_utf8();
            }
        }
        chunk.extend_from_slice(&text.as_bytes()[start..]);
        chunk.push(b'"');
    }
    if chunk.len() == CHUNK_BYTES {
        write_span(out, &mut chunk, &[])?;
    }
    chunk.push(b']');
    out.write_all(&chunk)
}

fn write_span(out: &mut dyn Write, chunk: &mut Vec<u8>, plain: &[u8]) -> io::Result<()> {
    if chunk.is_empty() {
        return out.write_all(plain);
    }
    chunk.extend_from_slice(plain);
    out.write_all(chunk)?;
    chunk.clear();
    Ok(())
}

impl Importer for Json {
    fn import(&self, input: &mut dyn BufRead, sink: &mut ImportSink<'_>) -> io::Result<()> {
        DEFAULT.import(input, sink)
    }
}

impl Importer for LimitedJson {
    fn import(&self, input: &mut dyn BufRead, sink: &mut ImportSink<'_>) -> io::Result<()> {
        let pos = Position { line: 1, column: 1, row: 0, after_cr: false };
        let mut parser = Parser { input, limits: *self, pos, eof: false };
        // Probe with fill_buf rather than read_exact so an incomplete BOM and
        // a reader returning UnexpectedEof remain distinguishable.
        if parser.eat(0xef)? {
            if !parser.eat(0xbb)? || !parser.eat(0xbf)? {
                return Err(pos.error("invalid JSON UTF-8 prefix"));
            }
            parser.pos = pos;
        }
        parser.document(sink)
    }
}

// Locations point to the next byte, excluding an optional leading BOM.
// Only parser errors get this context. Reader and callback errors pass through.
#[derive(Clone, Copy)]
struct Position {
    line: u64,
    column: u64,
    row: usize,
    after_cr: bool,
}

impl Position {
    fn advance(&mut self, byte: u8) {
        match byte {
            b'\n' if self.after_cr => {}
            b'\n' | b'\r' => {
                self.line += 1;
                self.column = 1;
            }
            _ => self.column += 1,
        }
        self.after_cr = byte == b'\r';
    }

    fn error(self, message: impl std::fmt::Display) -> io::Error {
        let mut detail = format!("{message} at line {}, column {}", self.line, self.column);
        if self.row != 0 {
            detail.push_str(&format!(", row {}", self.row));
        }
        io::Error::new(io::ErrorKind::InvalidData, detail)
    }
}

struct Parser<'a, R: ?Sized> {
    input: &'a mut R,
    limits: LimitedJson,
    pos: Position,
    eof: bool,
}

impl<R: BufRead + ?Sized> Parser<'_, R> {
    // Lookahead and bulk copies must agree on the end of this document,
    // even if the underlying file grows after the first empty buffer.
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.eof {
            return Ok(&[]);
        }
        let bytes = self.input.fill_buf()?;
        self.eof = bytes.is_empty();
        Ok(bytes)
    }

    fn peek(&mut self) -> io::Result<Option<u8>> {
        Ok(self.fill_buf()?.first().copied())
    }

    fn advance(&mut self, byte: u8) {
        self.input.consume(1);
        self.pos.advance(byte);
    }

    // Both bare scalars and unescaped string spans exclude CR and LF.
    fn advance_inline(&mut self, bytes: usize) {
        if bytes != 0 {
            self.input.consume(bytes);
            self.pos.column += bytes as u64;
            self.pos.after_cr = false;
        }
    }

    // Require a byte before deciding which syntax or limit check applies.
    // Transport errors from fill_buf must still pass through unchanged.
    fn required(&mut self) -> io::Result<u8> {
        self.peek()?.ok_or_else(|| self.pos.error("unexpected end of JSON"))
    }

    fn byte(&mut self) -> io::Result<u8> {
        let byte = self.required()?;
        self.advance(byte);
        Ok(byte)
    }

    // Leave the first non-space byte in the reader. Return it directly so
    // checking for a closer or separator does not need another fill_buf.
    fn skip_space(&mut self) -> io::Result<Option<u8>> {
        loop {
            let mut pos = self.pos;
            let buf = self.fill_buf()?;
            let mut n = 0;
            for &byte in buf {
                if !matches!(byte, b' ' | b'\t' | b'\r' | b'\n') {
                    break;
                }
                pos.advance(byte);
                n += 1;
            }
            let next = buf.get(n).copied();
            if n != 0 {
                self.input.consume(n);
                self.pos = pos;
            }
            if next.is_some() || n == 0 {
                return Ok(next);
            }
        }
    }

    fn next_token(&mut self) -> io::Result<u8> {
        self.skip_space()?.ok_or_else(|| self.pos.error("unexpected end of JSON"))
    }

    fn eat(&mut self, byte: u8) -> io::Result<bool> {
        if self.peek()? == Some(byte) {
            self.advance(byte);
            return Ok(true);
        }
        Ok(false)
    }

    fn expect(&mut self, byte: u8) -> io::Result<Position> {
        if self.next_token()? != byte {
            return Err(self.pos.error(format_args!("expected '{}' in JSON", char::from(byte))));
        }
        let at = self.pos;
        self.advance(byte);
        Ok(at)
    }

    // None means both fixed members have already been read. Recognize only
    // those two names, even when escaped, without buffering arbitrary keys.
    fn member(&mut self, expected: Option<&str>) -> io::Result<()> {
        let start = self.expect(b'"')?;
        let unexpected = || match expected {
            Some(name) => start.error(format_args!("expected JSON member '{name}'")),
            None => start.error("unexpected JSON table member"),
        };
        let name = match self.string_char()? {
            Some('c') => "columns",
            // At the first member, even a complete "rows" cannot be valid
            // or a duplicate. Do not request the rest of that key.
            Some('r') if expected != Some("columns") => "rows",
            _ => return Err(unexpected()),
        };
        for ch in name.chars().skip(1) {
            if self.string_char()? != Some(ch) {
                return Err(unexpected());
            }
        }
        // Only a literal quote can end the name. An extra escape already
        // rules out the fixed member, even if the escape itself is truncated.
        if self.required()? != b'"' {
            return Err(unexpected());
        }
        self.advance(b'"');
        match expected {
            Some(want) if want == name => self.expect(b':').map(|_| ()),
            _ => Err(start.error("duplicate JSON key")),
        }
    }

    fn document(&mut self, sink: &mut ImportSink<'_>) -> io::Result<()> {
        let width = match self.next_token()? {
            b'{' => {
                self.advance(b'{');
                self.member(Some("columns"))?;
                let columns = self.array(None, Self::string)?;
                let width = columns.len();
                sink.set_columns(columns)?;
                self.expect(b',')?;
                self.member(Some("rows"))?;
                self.expect(b'[')?;
                Some(width)
            }
            b'[' => {
                self.advance(b'[');
                None
            }
            _ => return Err(self.pos.error("expected a JSON table or array of objects")),
        };

        let mut positions = HashMap::new();
        let mut rows = 0;
        while !sink.is_full() {
            // Until the first row starts or a comma commits us to the next
            // one, a missing closing bracket belongs to the outer array.
            if self.next_token()? == b']' {
                self.advance(b']');
                break;
            }
            if rows != 0 {
                self.expect(b',')?;
            }
            rows += 1;
            self.pos.row = rows;
            let row = match width {
                Some(width) => self.array(Some(width), Self::scalar)?,
                None => self.object(sink, &mut positions)?,
            };
            sink.push(row)?;
            self.pos.row = 0;
        }
        if width.is_none() && rows == 0 {
            sink.set_columns(Vec::new())?;
        }
        if !sink.is_full() {
            if width.is_some() {
                if self.next_token()? == b',' {
                    self.advance(b',');
                    self.member(None)?;
                }
                self.expect(b'}')?;
            }
            if self.skip_space()?.is_some() {
                return Err(self.pos.error("trailing data after JSON table"));
            }
        }
        Ok(())
    }

    fn field_start(&mut self, count: usize, closer: u8) -> io::Result<bool> {
        let mut byte = self.next_token()?;
        if byte == closer {
            return Ok(false);
        }
        if count != 0 {
            if byte != b',' {
                return Err(self.pos.error("expected ',' in JSON"));
            }
            self.advance(byte);
            byte = self.next_token()?;
        }
        // An empty field (including a trailing comma) consumes no column.
        if matches!(byte, b',' | b':' | b']' | b'}') {
            return Err(self.pos.error("unexpected JSON delimiter"));
        }
        if count >= self.limits.max_columns {
            return Err(self.pos.error("JSON column limit exceeded"));
        }
        Ok(true)
    }

    fn array<T>(
        &mut self,
        width: Option<usize>,
        read: fn(&mut Self, &mut Budget) -> io::Result<T>,
    ) -> io::Result<Vec<T>> {
        self.expect(b'[')?;
        let mut budget = self.limits.budget();
        let mut fields = Vec::new();
        while self.field_start(fields.len(), b']')? {
            if width == Some(fields.len()) {
                return Err(self.pos.error("JSON row exceeds header width"));
            }
            fields.push(read(self, &mut budget)?);
        }
        if let Some(expected) = width {
            if fields.len() != expected {
                return Err(self.pos.error(format_args!(
                    "expected {expected} JSON cells, got {}", fields.len()
                )));
            }
        }
        self.advance(b']');
        Ok(fields)
    }

    // Resolve each key before reading its value. A filled slot may contain null.
    fn object(
        &mut self,
        sink: &mut ImportSink<'_>,
        positions: &mut HashMap<String, usize>,
    ) -> io::Result<Row> {
        self.expect(b'{')?;
        let first = self.pos.row == 1;
        let mut names = Vec::new();
        let mut slots = vec![None; positions.len()];
        let mut keys = self.limits.budget();
        let mut values = self.limits.budget();
        let mut count = 0;
        while self.field_start(count, b'}')? {
            let start = self.pos;
            let key = self.string(&mut keys)?;
            let index = if first {
                let Entry::Vacant(entry) = positions.entry(key) else {
                    return Err(start.error("duplicate JSON key"));
                };
                names.push(entry.key().clone());
                entry.insert(count);
                slots.push(None);
                count
            } else {
                *positions.get(&key).ok_or_else(|| start.error("unknown JSON key"))?
            };
            if slots[index].is_some() {
                return Err(start.error("duplicate JSON key"));
            }
            self.expect(b':')?;
            slots[index] = Some(self.scalar(&mut values)?);
            count += 1;
        }
        let row = slots.into_iter().collect::<Option<Row>>()
            .ok_or_else(|| self.pos.error("missing JSON key"))?;
        self.advance(b'}');
        if first {
            sink.set_columns(names)?;
        }
        Ok(row)
    }

    fn scalar(&mut self, budget: &mut Budget) -> io::Result<Cell> {
        let byte = self.next_token()?;
        let start = self.pos;
        let invalid = || start.error("invalid JSON scalar");
        let keyword = match byte {
            b'"' => return self.string(budget).map(Some),
            b'[' | b'{' => return Err(start.error("nested JSON cell")),
            b'n' => Some("null"),
            b't' => Some("true"),
            b'f' => Some("false"),
            _ => None,
        };
        let is_null = keyword == Some("null");
        let mut state = Number::Start;
        let mut number = Vec::new();
        let mut len = 0;
        loop {
            // Inspect one byte beyond the budget. A delimiter may finish the
            // scalar for free, and a bad continuation is a syntax error.
            let available = if is_null { CHUNK_BYTES } else { budget.available(len) };
            let buf = self.fill_buf()?;
            if buf.is_empty() {
                return Err(self.pos.error("unexpected end of JSON"));
            }
            let bytes = &buf[..buf.len().min(CHUNK_BYTES).min(available.saturating_add(1))];
            let matched = match keyword {
                Some(word) => word.as_bytes()[len..]
                    .iter()
                    .zip(bytes)
                    .take_while(|(a, b)| a == b)
                    .count(),
                None => state.prefix(bytes),
            };
            let end = bytes.get(matched).copied();
            if !is_null {
                if let Err(msg) = budget.take(len, matched) {
                    // Only the accepted prefix belongs to this read.
                    self.advance_inline(available);
                    return Err(self.pos.error(msg));
                }
            }
            if keyword.is_none() {
                number.extend_from_slice(&bytes[..matched]);
            }
            self.advance_inline(matched);
            len += matched;
            if let Some(byte) = end {
                let complete = keyword.map_or(state.complete(), |word| len == word.len());
                if !complete || !scalar_end(byte) {
                    return Err(invalid());
                }
                return match keyword {
                    Some("null") => Ok(None),
                    Some(word) => Ok(Some(word.to_owned())),
                    None => String::from_utf8(number).map(Some).map_err(|_| invalid()),
                };
            }
        }
    }

    fn string(&mut self, budget: &mut Budget) -> io::Result<String> {
        self.expect(b'"')?;
        let mut value = String::new();
        loop {
            // The longest encoded scalar is a pair of \uXXXX escapes. With
            // that much buffered we can use the same decoder on a borrowed
            // slice without mistaking a chunk boundary for the end of input.
            const MAX_ENCODED: usize = 12;
            let (pos, limits) = (self.pos, self.limits);
            let buf = self.fill_buf()?;
            let n = buf.len().min(CHUNK_BYTES);
            let finished = if n < MAX_ENCODED {
                self.string_part(&mut value, budget)?
            } else {
                let mut bytes = &buf[..n];
                let mut chunk = Parser { input: &mut bytes, limits, pos, eof: false };
                let result = loop {
                    match chunk.string_part(&mut value, budget) {
                        Ok(false) if chunk.input.len() >= MAX_ENCODED => continue,
                        result => break result,
                    }
                };
                // Commit only what was parsed, including on a malformed
                // escape or a byte limit error. Leave the suffix untouched.
                let used = n - chunk.input.len();
                self.pos = chunk.pos;
                self.input.consume(used);
                result?
            };
            if finished {
                return Ok(value);
            }
        }
    }

    // Read a single scalar and any following plain span, or the closing quote.
    fn string_part(&mut self, value: &mut String, budget: &mut Budget) -> io::Result<bool> {
        let at = self.pos;
        let Some(ch) = self.string_char()? else {
            return Ok(true);
        };
        budget.take(value.len(), ch.len_utf8()).map_err(|msg| at.error(msg))?;
        value.push(ch);
        self.copy_plain(value, budget)?;
        Ok(false)
    }

    // Only commit a valid UTF-8 prefix. A split, malformed or over-budget
    // scalar still goes through string_char for the usual errors and offsets.
    fn copy_plain(&mut self, text: &mut String, budget: &mut Budget) -> io::Result<()> {
        let available = budget.available(text.len());
        if available == 0 {
            return Ok(());
        }
        let at = self.pos;
        let buf = self.fill_buf()?;
        // A slice reader can expose the whole file, even after a bad byte.
        let bytes = &buf[..buf.len().min(available).min(CHUNK_BYTES)];
        let end = bytes.iter()
            .position(|&b| matches!(b, 0..=31 | b'"' | b'\\'))
            .unwrap_or(bytes.len());
        let chunk = bytes[..end].utf8_chunks().next().map_or("", |part| part.valid());
        let n = chunk.len();
        if n != 0 {
            budget.take(text.len(), n).map_err(|msg| at.error(msg))?;
            text.push_str(chunk);
            self.advance_inline(n);
        }
        Ok(())
    }

    fn string_char(&mut self) -> io::Result<Option<char>> {
        let at = self.pos;
        match self.byte()? {
            b'"' => Ok(None),
            0..=31 => Err(at.error("unescaped control in JSON string")),
            b'\\' => self.escape().map(Some),
            byte @ 32..=127 => Ok(Some(char::from(byte))),
            byte => self.utf8(byte, at).map(Some),
        }
    }

    // Ask for another byte only while this prefix can still form a scalar.
    // E.g. ED A0 already encodes a surrogate, even if the third byte is absent.
    fn utf8(&mut self, first: u8, at: Position) -> io::Result<char> {
        let invalid = || at.error("invalid JSON UTF-8");
        let mut bytes = [first; 4];
        let mut len = 1;
        loop {
            match std::str::from_utf8(&bytes[..len]) {
                Ok(text) => return text.chars().next().ok_or_else(invalid),
                Err(e) if e.error_len().is_none() && len < bytes.len() => {
                    bytes[len] = self.byte()?;
                    len += 1;
                }
                Err(_) => return Err(invalid()),
            }
        }
    }

    fn escape(&mut self) -> io::Result<char> {
        let at = self.pos;
        match self.byte()? {
            b @ (b'"' | b'/' | b'\\') => Ok(char::from(b)),
            b'b' => Ok('\x08'),
            b'f' => Ok('\x0c'),
            b'n' => Ok('\n'),
            b'r' => Ok('\r'),
            b't' => Ok('\t'),
            b'u' => {
                let prefix = self.hex_byte()?;
                if (0xdc..=0xdf).contains(&prefix) {
                    return Err(at.error("invalid JSON Unicode"));
                }
                let mut code = (prefix << 8) | self.hex_byte()?;
                if (0xd8..=0xdb).contains(&prefix) {
                    code = 0x10000 + ((code - 0xd800) << 10) + self.low_surrogate_bits()?;
                }
                char::from_u32(code).ok_or_else(|| at.error("invalid JSON Unicode"))
            }
            _ => Err(at.error("invalid JSON escape")),
        }
    }

    // A low surrogate must start with DC..DF. Check each digit as soon as
    // possible, then return the ten payload bits of the UTF-16 code unit.
    fn low_surrogate_bits(&mut self) -> io::Result<u32> {
        for byte in [b'\\', b'u'] {
            if self.required()? != byte {
                return Err(self.pos.error("missing JSON low surrogate"));
            }
            self.advance(byte);
        }
        let at = self.pos;
        let invalid = || at.error("invalid JSON low surrogate");
        if self.hex_digit()? != 0xd {
            return Err(invalid());
        }
        let bits = self.hex_digit()?.checked_sub(0xc).ok_or_else(invalid)?;
        Ok((bits << 8) | self.hex_byte()?)
    }

    fn hex_byte(&mut self) -> io::Result<u32> {
        Ok((self.hex_digit()? << 4) | self.hex_digit()?)
    }

    fn hex_digit(&mut self) -> io::Result<u32> {
        let at = self.pos;
        char::from(self.byte()?).to_digit(16)
            .ok_or_else(|| at.error("invalid JSON Unicode escape"))
    }
}

fn scalar_end(byte: u8) -> bool {
    matches!(byte, b',' | b']' | b'}' | b' ' | b'\t' | b'\n' | b'\r')
}

// Share the grammar with SQL and xlsx. JSON checks each byte before
// buffering it, without converting the mantissa or exponent to a machine type.
#[derive(Clone, Copy)]
enum Number {
    Start,
    Minus,
    Zero,
    Integer,
    Point,
    Fraction,
    Exponent,
    ExponentSign,
    ExponentDigits,
}

impl Number {
    // Leave the first non-matching byte for the delimiter or error check.
    fn prefix(&mut self, bytes: &[u8]) -> usize {
        let mut n = 0;
        while let Some(&byte) = bytes.get(n) {
            let Some(next) = self.next(byte) else { break };
            *self = next;
            n += 1;
            // A leading zero must take a separate transition.
            if matches!(next, Self::Integer | Self::Fraction | Self::ExponentDigits) {
                n += bytes[n..].iter().take_while(|b| b.is_ascii_digit()).count();
            }
        }
        n
    }

    fn next(self, byte: u8) -> Option<Self> {
        use Number::*;
        Some(match (self, byte) {
            (Start, b'-') => Minus,
            (Start | Minus, b'0') => Zero,
            (Start | Minus, b'1'..=b'9') | (Integer, b'0'..=b'9') => Integer,
            (Zero | Integer, b'.') => Point,
            (Point | Fraction, b'0'..=b'9') => Fraction,
            (Zero | Integer | Fraction, b'e' | b'E') => Exponent,
            (Exponent, b'+' | b'-') => ExponentSign,
            (Exponent | ExponentSign | ExponentDigits, b'0'..=b'9') => ExponentDigits,
            _ => return None,
        })
    }

    fn complete(self) -> bool {
        matches!(self, Self::Zero | Self::Integer | Self::Fraction | Self::ExponentDigits)
    }
}

pub(crate) fn valid_number(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .copied()
        .try_fold(Number::Start, Number::next)
        .is_some_and(Number::complete)
}
