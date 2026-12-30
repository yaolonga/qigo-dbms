use crate::{invalid, Cell, ExportOptions, Exporter, ImportSink, Importer, Row};
use std::collections::HashMap;
use std::io::{self, BufRead, Write};

/// Positional columns and rows preserve duplicate labels and empty tables.
/// Import also accepts an array of flat objects with identical sets of keys.
/// Only JSON null becomes None. Numbers and booleans keep their spelling on
/// import, and every non-null cell is exported as a string.
pub struct Json;

impl Json {
    pub const DEFAULT_MAX_COLUMNS: usize = 16_384;
    pub const DEFAULT_MAX_VALUE_BYTES: usize = 8 * 1024 * 1024;
    pub const DEFAULT_MAX_RECORD_BYTES: usize = 16 * 1024 * 1024;

    /// Set inclusive limits for one strategy. Byte limits count decoded UTF-8
    /// in each name or value, and in each header or data row separately.
    /// Null costs zero bytes. The registry controls the number of data rows.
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

struct Budget {
    max_value: usize,
    remaining: usize,
}

impl Budget {
    // Charge before extending a buffer, including multi-byte Unicode escapes.
    fn take(&mut self, used: usize, bytes: usize) -> Result<(), &'static str> {
        if bytes > self.max_value.saturating_sub(used) {
            return Err("JSON value byte limit exceeded");
        }
        self.remaining = self.remaining.checked_sub(bytes)
            .ok_or("JSON record byte limit exceeded")?;
        Ok(())
    }
}

impl LimitedJson {
    fn budget(&self) -> Budget {
        Budget { max_value: self.max_value_bytes, remaining: self.max_record_bytes }
    }

    fn check_record<'a>(
        &self,
        fields: impl ExactSizeIterator<Item = Option<&'a str>>,
    ) -> io::Result<()> {
        if fields.len() > self.max_columns {
            return Err(invalid("JSON column limit exceeded"));
        }
        let mut budget = self.budget();
        for text in fields.flatten() {
            budget.take(0, text.len()).map_err(invalid)?;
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
        write_array(out, fields)?;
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
        if index != 0 {
            out.write_all(b",")?;
        }
        write_array(out, fields)
    }

    fn finish(&self, out: &mut dyn Write) -> io::Result<()> {
        out.write_all(b"]}\n")
    }
}

fn write_array<'a>(
    out: &mut dyn Write,
    fields: impl Iterator<Item = Option<&'a str>>,
) -> io::Result<()> {
    out.write_all(b"[")?;
    for (index, field) in fields.enumerate() {
        if index != 0 {
            out.write_all(b",")?;
        }
        let Some(text) = field else {
            out.write_all(b"null")?;
            continue;
        };
        out.write_all(b"\"")?;
        let mut start = 0;
        for (i, byte) in text.bytes().enumerate() {
            if matches!(byte, b'"' | b'\\' | 0..=31) {
                out.write_all(&text.as_bytes()[start..i])?;
                match byte {
                    b'"' | b'\\' => out.write_all(&[b'\\', byte])?,
                    _ => write!(out, "\\u{byte:04x}")?,
                }
                start = i + 1;
            }
        }
        out.write_all(&text.as_bytes()[start..])?;
        out.write_all(b"\"")?;
    }
    out.write_all(b"]")
}

impl Importer for Json {
    fn import(&self, input: &mut dyn BufRead, sink: &mut ImportSink<'_>) -> io::Result<()> {
        DEFAULT.import(input, sink)
    }
}

impl Importer for LimitedJson {
    fn import(&self, input: &mut dyn BufRead, sink: &mut ImportSink<'_>) -> io::Result<()> {
        let pos = Position { line: 1, column: 1, row: 0 };
        let mut parser = Parser { input, limits: *self, pos, after_cr: false };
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
}

impl Position {
    fn error(self, message: impl std::fmt::Display) -> io::Error {
        let mut detail = format!("{message} at line {}, column {}", self.line, self.column);
        if self.row != 0 {
            detail.push_str(&format!(", row {}", self.row));
        }
        io::Error::new(io::ErrorKind::InvalidData, detail)
    }
}

struct Parser<'a> {
    input: &'a mut dyn BufRead,
    limits: LimitedJson,
    pos: Position,
    after_cr: bool,
}

impl Parser<'_> {
    fn peek(&mut self) -> io::Result<Option<u8>> {
        Ok(self.input.fill_buf()?.first().copied())
    }

    fn advance(&mut self, byte: u8) {
        self.input.consume(1);
        match byte {
            b'\n' if self.after_cr => {}
            b'\n' | b'\r' => {
                self.pos.line += 1;
                self.pos.column = 1;
            }
            _ => self.pos.column += 1,
        }
        self.after_cr = byte == b'\r';
    }

    fn byte(&mut self) -> io::Result<u8> {
        let byte = self.peek()?.ok_or_else(|| self.pos.error("unexpected end of JSON"))?;
        self.advance(byte);
        Ok(byte)
    }

    fn space(&mut self) -> io::Result<()> {
        while let Some(byte @ (b' ' | b'\t' | b'\r' | b'\n')) = self.peek()? {
            self.advance(byte);
        }
        Ok(())
    }

    fn eat(&mut self, byte: u8) -> io::Result<bool> {
        if self.peek()? == Some(byte) {
            self.advance(byte);
            return Ok(true);
        }
        Ok(false)
    }

    fn expect(&mut self, byte: u8) -> io::Result<()> {
        self.space()?;
        if !self.eat(byte)? {
            return Err(self.pos.error(format_args!("expected '{}' in JSON", char::from(byte))));
        }
        Ok(())
    }

    fn member(&mut self, name: &str) -> io::Result<()> {
        self.space()?;
        let start = self.pos;
        self.expect(b'"')?;
        // Match the fixed envelope without allocating or using the cell budget.
        for expected in name.chars().map(Some).chain([None]) {
            if self.string_char()? != expected {
                return Err(start.error(format_args!("expected JSON member '{name}'")));
            }
        }
        self.expect(b':')
    }

    fn document(&mut self, sink: &mut ImportSink<'_>) -> io::Result<()> {
        self.space()?;
        let width = if self.eat(b'{')? {
            self.member("columns")?;
            let columns = self.array(None, Self::string)?;
            let width = columns.len();
            sink.set_columns(columns)?;
            self.expect(b',')?;
            self.member("rows")?;
            self.expect(b'[')?;
            Some(width)
        } else if self.eat(b'[')? {
            None
        } else {
            return Err(self.pos.error("expected a JSON table or array of objects"));
        };

        let mut positions = HashMap::new();
        while !sink.is_full() {
            self.space()?;
            if self.eat(b']')? {
                break;
            }
            if self.pos.row != 0 {
                self.expect(b',')?;
            }
            self.pos.row += 1;
            let row = match width {
                Some(width) => self.array(Some(width), Self::scalar)?,
                None => self.object(sink, &mut positions)?,
            };
            sink.push(row)?;
        }
        if width.is_none() && self.pos.row == 0 {
            sink.set_columns(Vec::new())?;
        }
        if !sink.is_full() {
            self.pos.row = 0;
            if width.is_some() {
                self.expect(b'}')?;
            }
            self.space()?;
            if self.peek()?.is_some() {
                return Err(self.pos.error("trailing data after JSON table"));
            }
        }
        Ok(())
    }

    fn array<T>(
        &mut self,
        width: Option<usize>,
        read: fn(&mut Self, &mut Budget) -> io::Result<T>,
    ) -> io::Result<Vec<T>> {
        self.expect(b'[')?;
        let mut budget = self.limits.budget();
        let mut fields = Vec::new();
        loop {
            self.space()?;
            if self.peek()? == Some(b']') {
                if let Some(expected) = width {
                    if fields.len() != expected {
                        return Err(self.pos.error(format_args!(
                            "expected {expected} JSON cells, got {}", fields.len()
                        )));
                    }
                }
                self.advance(b']');
                return Ok(fields);
            }
            if !fields.is_empty() {
                self.expect(b',')?;
                self.space()?;
            }
            if fields.len() >= self.limits.max_columns {
                return Err(self.pos.error("JSON column limit exceeded"));
            }
            if width == Some(fields.len()) {
                return Err(self.pos.error("JSON row exceeds header width"));
            }
            fields.push(read(self, &mut budget)?);
        }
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
        loop {
            self.space()?;
            if self.peek()? == Some(b'}') {
                break;
            }
            if count != 0 {
                self.expect(b',')?;
                self.space()?;
            }
            if count >= self.limits.max_columns {
                return Err(self.pos.error("JSON column limit exceeded"));
            }
            let start = self.pos;
            let key = self.string(&mut keys)?;
            let index = if first {
                if positions.insert(key.clone(), count).is_some() {
                    return Err(start.error("duplicate JSON key"));
                }
                names.push(key);
                slots.push(None);
                count
            } else {
                *positions.get(&key).ok_or_else(|| start.error("unknown JSON key"))?
            };
            if slots[index].is_some() {
                return Err(start.error("duplicate JSON key"));
            }
            self.expect(b':')?;
            self.space()?;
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
        let start = self.pos;
        match self.peek()? {
            Some(b'"') => return self.string(budget).map(Some),
            Some(b'[' | b'{') => return Err(start.error("nested JSON cell")),
            Some(b'n') => {
                for byte in b"null" {
                    if !self.eat(*byte)? {
                        return Err(self.pos.error("invalid JSON null"));
                    }
                }
                return Ok(None);
            }
            _ => {}
        }
        let mut token = Vec::new();
        while let Some(byte) = self.peek()? {
            if matches!(byte, b',' | b']' | b'}' | b' ' | b'\t' | b'\n' | b'\r') {
                break;
            }
            budget.take(token.len(), 1).map_err(|msg| self.pos.error(msg))?;
            self.advance(byte);
            token.push(byte);
        }
        if token != b"true" && token != b"false" && !valid_number(&token) {
            return Err(start.error("invalid JSON scalar"));
        }
        String::from_utf8(token).map(Some).map_err(|_| start.error("invalid JSON UTF-8"))
    }

    fn string(&mut self, budget: &mut Budget) -> io::Result<String> {
        self.expect(b'"')?;
        let mut value = String::new();
        loop {
            let at = self.pos;
            let Some(ch) = self.string_char()? else {
                return Ok(value);
            };
            budget.take(value.len(), ch.len_utf8()).map_err(|msg| at.error(msg))?;
            value.push(ch);
        }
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

    // Validate raw sequences at their original position, even after escapes.
    fn utf8(&mut self, first: u8, at: Position) -> io::Result<char> {
        let len = match first {
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => return Err(at.error("invalid JSON UTF-8")),
        };
        let mut bytes = [first; 4];
        for byte in &mut bytes[1..len] {
            *byte = self.byte()?;
            if *byte & 0xc0 != 0x80 {
                return Err(at.error("invalid JSON UTF-8"));
            }
        }
        std::str::from_utf8(&bytes[..len])
            .ok()
            .and_then(|s| s.chars().next())
            .ok_or_else(|| at.error("invalid JSON UTF-8"))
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
                let mut code = self.hex4()?;
                if (0xd800..=0xdbff).contains(&code) {
                    if !self.eat(b'\\')? || !self.eat(b'u')? {
                        return Err(self.pos.error("missing JSON low surrogate"));
                    }
                    let low_at = self.pos;
                    let low = self.hex4()?;
                    if !(0xdc00..=0xdfff).contains(&low) {
                        return Err(low_at.error("invalid JSON low surrogate"));
                    }
                    code = 0x10000 + ((code - 0xd800) << 10) + low - 0xdc00;
                }
                char::from_u32(code).ok_or_else(|| at.error("invalid JSON Unicode"))
            }
            _ => Err(at.error("invalid JSON escape")),
        }
    }

    fn hex4(&mut self) -> io::Result<u32> {
        let mut value = 0;
        for _ in 0..4 {
            let at = self.pos;
            let digit = char::from(self.byte()?).to_digit(16)
                .ok_or_else(|| at.error("invalid JSON Unicode escape"))?;
            value = value * 16 + digit;
        }
        Ok(value)
    }
}

// Validate syntax without rounding, overflow or accepting non-finite constants.
// Also used to whitelist unquoted numeric literals for SQL.
pub(crate) fn valid_number(bytes: &[u8]) -> bool {
    let mut bytes = bytes.strip_prefix(b"-").unwrap_or(bytes);
    fn digits(bytes: &[u8]) -> &[u8] {
        let n = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
        &bytes[n..]
    }
    bytes = match bytes.first() {
        Some(b'0') => &bytes[1..],
        Some(b'1'..=b'9') => digits(bytes),
        _ => return false,
    };
    if let Some(fraction) = bytes.strip_prefix(b".") {
        bytes = digits(fraction);
        if bytes.len() == fraction.len() {
            return false;
        }
    }
    if let Some((b'e' | b'E', exponent)) = bytes.split_first() {
        let exponent = match exponent {
            [b'+' | b'-', rest @ ..] => rest,
            _ => exponent,
        };
        return !exponent.is_empty() && digits(exponent).is_empty();
    }
    bytes.is_empty()
}
