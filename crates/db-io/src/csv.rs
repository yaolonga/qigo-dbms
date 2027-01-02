use crate::{invalid, Cell, ExportOptions, Exporter, ImportSink, Importer, Row};
use std::fmt;
use std::io::{self, BufRead, ErrorKind, Write};

/// UTF-8 CSV with a header. A bare empty field is NULL, so an empty line
/// represents one NULL. All strings, including empty strings, are quoted on export.
/// Quoted `""` is an empty string. Literal `NULL` and whitespace remain text.
/// Only an initial UTF-8 BOM is removed. CR, LF and CRLF terminate records
/// outside quotes and are preserved inside them. Empty and duplicate column
/// names retain their positions. Interrupted reads are retried. The first
/// EOF ends the current import. Errors from row callbacks are never retried.
/// If a buffer ends with a possible initial BOM prefix, probing the next
/// buffer consumes that prefix (up to two bytes) even at zero CSV limits.
/// Exports preflight each record and write at most 8192 bytes per request.
///
/// The default preserves formula-like text. CSV quoting alone does not prevent
/// spreadsheet evaluation. Use [`Csv::spreadsheet`] to prefix risky fields.
///
/// ```
/// use db_io::{Csv, ExportOptions, Registry};
/// let mut registry = Registry::default();
/// registry.register_importer("csv", Csv::with_limits(32, 4096));
/// registry.register_exporter("csv", Csv::spreadsheet());
/// let columns = ["value".into()];
/// let mut bytes = Vec::new();
/// registry.export("csv", &ExportOptions::new(&columns), [[Some("=1+1".into())]], &mut bytes)?;
/// registry.import("csv", &mut bytes.as_slice(), Some(1), |_, row| {
///     assert_eq!(row[0].as_deref(), Some("'=1+1"));
///     Ok(())
/// })?;
/// # Ok::<(), std::io::Error>(())
/// ```
pub struct Csv;

#[derive(Clone, Copy)]
struct CsvOptions {
    max_columns: usize,
    max_field_bytes: usize,
    max_record_bytes: usize,
    protect_formulas: bool,
}

impl Csv {
    pub const DEFAULT_MAX_COLUMNS: usize = 16_384;
    pub const DEFAULT_MAX_RECORD_BYTES: usize = 8 * 1024 * 1024;

    const DEFAULT: CsvOptions = CsvOptions {
        max_columns: Self::DEFAULT_MAX_COLUMNS,
        max_field_bytes: usize::MAX,
        max_record_bytes: Self::DEFAULT_MAX_RECORD_BYTES,
        protect_formulas: false,
    };

    /// Limit each header or data record, independently of the registry's row limit.
    /// Count encoded UTF-8 bytes including quotes, commas and embedded newlines,
    /// excluding the initial BOM and record terminator. Oversize records fail.
    /// Use [`Csv::with_field_limits`] to bound individual decoded fields too.
    pub fn with_limits(
        max_columns: usize,
        max_record_bytes: usize,
    ) -> impl Importer + Exporter + Copy {
        Self::with_field_limits(max_columns, usize::MAX, max_record_bytes)
    }

    /// Also limit the decoded UTF-8 bytes of each column name and value.
    /// A doubled quote counts once, CRLF counts twice, and NULL and empty
    /// strings cost zero field bytes. The encoded record limit still applies.
    /// Both directions report the first limit exceeded in wire order.
    /// The comma before an excess column still counts toward the record.
    /// If the same byte exceeds both byte limits, the record limit wins.
    ///
    /// ```
    /// use db_io::{Csv, Registry};
    /// let mut registry = Registry::empty();
    /// let csv = Csv::with_field_limits(4, 1024, 4096);
    /// registry.register_importer("csv", csv);
    /// registry.register_exporter("csv", csv);
    /// let mut data = &b"a,b\n,\"\"\n"[..];
    /// registry.import("csv", &mut data, None, |_, row| {
    ///     assert_eq!(row, [None, Some(String::new())]);
    ///     Ok(())
    /// })?;
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn with_field_limits(
        max_columns: usize,
        max_field_bytes: usize,
        max_record_bytes: usize,
    ) -> impl Importer + Exporter + Copy {
        CsvOptions {
            max_columns,
            max_field_bytes,
            max_record_bytes,
            ..Self::DEFAULT
        }
    }

    /// Prefix header and data strings starting with `=`, `+`, `-`, `@` or their
    /// fullwidth or small forms with an apostrophe. Look past leading whitespace,
    /// controls and Unicode default ignorables without changing the original text.
    /// This also changes negative numbers. The importer retains the prefix.
    /// Spreadsheet behavior varies; import untrusted files as text.
    pub fn spreadsheet() -> impl Exporter {
        Self::spreadsheet_with_limits(
            Self::DEFAULT.max_columns,
            Self::DEFAULT.max_field_bytes,
            Self::DEFAULT.max_record_bytes,
        )
    }

    /// Apply [`Csv::spreadsheet`] protection with [`Csv::with_field_limits`]
    /// budgets. An added apostrophe costs one decoded field byte and one
    /// encoded record byte, so the same limits can be used to read the result.
    ///
    /// ```
    /// use db_io::{Csv, ExportOptions, Registry};
    /// let mut registry = Registry::empty();
    /// registry.register_exporter("csv", Csv::spreadsheet_with_limits(1, 5, 7));
    /// registry.register_importer("csv", Csv::with_field_limits(1, 5, 7));
    /// let columns = ["h".into()];
    /// let mut bytes = Vec::new();
    /// registry.export("csv", &ExportOptions::new(&columns), [[Some("＝1".into())]], &mut bytes)?;
    /// let report = registry.import("csv", &mut bytes.as_slice(), None, |_, row| {
    ///     assert_eq!(row[0].as_deref(), Some("'＝1"));
    ///     Ok(())
    /// })?;
    /// assert_eq!(report.rows, 1);
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn spreadsheet_with_limits(
        max_columns: usize,
        max_field_bytes: usize,
        max_record_bytes: usize,
    ) -> impl Exporter {
        CsvOptions {
            max_columns,
            max_field_bytes,
            max_record_bytes,
            protect_formulas: true,
        }
    }
}

impl Exporter for Csv {
    fn begin(&self, options: &ExportOptions<'_>, out: &mut dyn Write) -> io::Result<()> {
        Self::DEFAULT.begin(options, out)
    }

    fn write_row(
        &self,
        options: &ExportOptions<'_>,
        index: usize,
        row: &[Cell],
        out: &mut dyn Write,
    ) -> io::Result<()> {
        Self::DEFAULT.write_row(options, index, row, out)
    }
}

impl Exporter for CsvOptions {
    fn begin(&self, options: &ExportOptions<'_>, out: &mut dyn Write) -> io::Result<()> {
        if !options.columns.is_empty() {
            let names = options.columns.iter().map(|name| Some(name.as_str()));
            self.record(out, names, Record::Header)?;
        }
        Ok(())
    }

    fn write_row(
        &self,
        options: &ExportOptions<'_>,
        index: usize,
        row: &[Cell],
        out: &mut dyn Write,
    ) -> io::Result<()> {
        let record = Record::Row(index.saturating_add(1));
        // Exporter is public, so callers can also write rows without Registry.
        if row.len() != options.columns.len() {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                record.width_error(options.columns.len(), row.len()),
            ));
        }
        if row.is_empty() {
            return Err(invalid("CSV cannot represent a zero-width data row"));
        }
        self.record(out, row.iter().map(Option::as_deref), record)
    }
}

// A spreadsheet may discard these characters before interpreting a cell.
// The ranges below are Default_Ignorable_Code_Point (Unicode 16.0).
// Skip them only for detection. The apostrophe precedes the original text.
fn formula_padding(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(
            c,
            '\u{00ad}'
                | '\u{034f}'
                | '\u{061c}'
                | '\u{115f}'..='\u{1160}'
                | '\u{17b4}'..='\u{17b5}'
                | '\u{180b}'..='\u{180f}'
                | '\u{200b}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{3164}'
                | '\u{fe00}'..='\u{fe0f}'
                | '\u{feff}'
                | '\u{ffa0}'
                | '\u{fff0}'..='\u{fff8}'
                | '\u{1bca0}'..='\u{1bca3}'
                | '\u{1d173}'..='\u{1d17a}'
                | '\u{e0000}'..='\u{e0fff}'
        )
}

impl CsvOptions {
    fn prefix(&self, text: &str) -> bool {
        self.protect_formulas
            && text
                .trim_start_matches(formula_padding)
                .starts_with([
                    '=', '+', '-', '@', '＝', '＋', '－', '＠',
                    '\u{fe66}', '\u{fe62}', '\u{fe63}', '\u{fe6b}',
                ])
    }

    fn record<'a>(
        &self,
        out: &mut dyn Write,
        fields: impl Iterator<Item = Option<&'a str>> + Clone,
        record: Record,
    ) -> io::Result<()> {
        // Preflight borrowed fields so a limit error never writes part of a record.
        let too_long = || {
            io::Error::new(
                ErrorKind::InvalidData,
                format!("CSV {record} exceeds {} bytes", self.max_record_bytes),
            )
        };
        let mut left = self.max_record_bytes;
        let first_excess = self.max_field_bytes.saturating_add(1);
        for (index, field) in fields.clone().enumerate() {
            if index != 0 {
                left = left.checked_sub(1).ok_or_else(too_long)?;
            }
            // read_record checks the next column only after read_field
            // has charged the preceding comma, even for a trailing NULL.
            if index == self.max_columns {
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    format!("CSV {record} exceeds column limit {}", self.max_columns),
                ));
            }
            let Some(text) = field else { continue };
            left = left.checked_sub(1).ok_or_else(too_long)?; // opening quote

            // As in read_field, charge the record through the first excess
            // decoded byte, including both halves if that byte is a quote.
            let probe = text.len().min(first_excess);
            if probe > left {
                return Err(too_long());
            }
            // A later operator cannot affect the result. If all bytes so
            // far are padding, they cost exactly as much as an apostrophe
            // followed by one fewer byte of padding.
            let prefix = usize::from(self.prefix(&text[..text.floor_char_boundary(probe)]));
            let decoded = probe.saturating_add(prefix).min(first_excess);
            // A partial UTF-8 scalar costs bytes but cannot contain an ASCII quote.
            let end = text.floor_char_boundary(decoded - prefix);
            let escapes = text[..end].matches('"').count();
            left = left
                .checked_sub(decoded)
                .and_then(|n| n.checked_sub(escapes))
                .ok_or_else(too_long)?;
            if decoded > self.max_field_bytes {
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    format!(
                        "CSV {record} field {} exceeds {} bytes",
                        index + 1, self.max_field_bytes
                    ),
                ));
            }
            left = left.checked_sub(1).ok_or_else(too_long)?; // closing quote
        }

        let size = (self.max_record_bytes - left).saturating_add(2); // include CRLF
        let mut writer = RecordWriter {
            out,
            pending: Vec::with_capacity(size.min(WRITE_CHUNK)),
        };
        for (index, field) in fields.enumerate() {
            if index != 0 {
                writer.put(",")?;
            }
            if let Some(text) = field {
                writer.put(if self.prefix(text) { "\"'" } else { "\"" })?;
                writer.escaped(text)?;
                writer.put("\"")?;
            }
        }
        writer.put("\r\n")?;
        writer.drain()
    }
}

const WRITE_CHUNK: usize = 8192;

// Share one bounded buffer across columns, including separators and quotes.
// Drain explicitly so a failed write cannot be retried on drop.
struct RecordWriter<'a> {
    out: &'a mut dyn Write,
    pending: Vec<u8>,
}

impl RecordWriter<'_> {
    fn drain(&mut self) -> io::Result<()> {
        self.out.write_all(&self.pending)?;
        self.pending.clear();
        Ok(())
    }

    fn put(&mut self, mut text: &str) -> io::Result<()> {
        if text.len() > WRITE_CHUNK - self.pending.len() {
            self.drain()?;
            // Borrow long runs directly without splitting a scalar.
            while text.len() >= WRITE_CHUNK {
                let (chunk, rest) = text.split_at(text.floor_char_boundary(WRITE_CHUNK));
                self.out.write_all(chunk.as_bytes())?;
                text = rest;
            }
        }
        self.pending.extend_from_slice(text.as_bytes());
        Ok(())
    }

    fn escaped(&mut self, mut text: &str) -> io::Result<()> {
        while let Some((plain, rest)) = text.split_once('"') {
            self.put(plain)?;
            self.put("\"\"")?;
            text = rest;
        }
        self.put(text)
    }
}

impl Importer for Csv {
    fn import(&self, input: &mut dyn BufRead, sink: &mut ImportSink<'_>) -> io::Result<()> {
        Self::DEFAULT.import(input, sink)
    }
}

impl Importer for CsvOptions {
    fn import(&self, input: &mut dyn BufRead, sink: &mut ImportSink<'_>) -> io::Result<()> {
        let mut input = CsvInput::new(input)?;
        let mut line = 1;
        let header = self.read_record(&mut input, &mut line, Record::Header)?.unwrap_or_default();
        let width = header.len();
        sink.set_columns(header.into_iter().map(Option::unwrap_or_default).collect())?;
        let mut number = 0usize;
        while !sink.is_full() {
            let start = line;
            number += 1;
            let record = Record::Row(number);
            let Some(row) = self.read_record(&mut input, &mut line, record)? else {
                break;
            };
            // Give width errors the physical start line without wrapping errors
            // from the user callback, which may also return InvalidData.
            if row.len() != width && !sink.variable_width {
                return Err(at_line(start, record.width_error(width, row.len())));
            }
            sink.push(row)?;
        }
        Ok(())
    }
}

// A BOM probe, final field or lone CR may already have observed EOF. Do not
// poll the source again when checking for another field or record.
struct CsvInput<'a> {
    source: &'a mut dyn BufRead,
    prefix: &'static [u8],
    eof: bool,
}

impl<'a> CsvInput<'a> {
    fn new(source: &'a mut dyn BufRead) -> io::Result<Self> {
        const BOM: &[u8] = b"\xef\xbb\xbf";
        let mut input = Self {
            source,
            prefix: &[],
            eof: false,
        };
        let mut matched = 0;
        while matched < BOM.len() {
            // Leave lookalikes in the reader for the normal column and byte
            // limits. Only a matching prefix at a buffer boundary requires
            // consuming bytes before we know whether this is a BOM.
            let n = input.with_buf(|buf| {
                let n = buf.len().min(BOM.len() - matched);
                if BOM[matched..].starts_with(&buf[..n]) {
                    n
                } else {
                    0
                }
            })?;
            if n == 0 {
                input.prefix = &BOM[..matched];
                break;
            }
            input.source.consume(n);
            matched += n;
        }
        Ok(input)
    }

    // Keep the borrow inside a successful attempt. Retrying a refill must
    // neither replay parser work nor advance the underlying reader.
    fn with_buf<T>(&mut self, inspect: impl FnOnce(&[u8]) -> T) -> io::Result<T> {
        if !self.prefix.is_empty() || self.eof {
            return Ok(inspect(self.prefix));
        }
        loop {
            match self.source.fill_buf() {
                Ok(bytes) => {
                    self.eof = bytes.is_empty();
                    return Ok(inspect(bytes));
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
    }

    fn consume(&mut self, n: usize) {
        if self.prefix.is_empty() {
            self.source.consume(n);
        } else {
            self.prefix = &self.prefix[n..];
        }
    }
}

fn at_line(line: u64, message: impl fmt::Display) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, format!("CSV line {line}: {message}"))
}

#[derive(Clone, Copy)]
enum Record {
    Header,
    Row(usize),
}

impl fmt::Display for Record {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Header => f.write_str("header"),
            Self::Row(number) => write!(f, "row {number}"),
        }
    }
}

impl Record {
    fn width_error(self, expected: usize, actual: usize) -> String {
        let (kind, field) = if actual < expected {
            ("missing", actual + 1)
        } else {
            ("extra", expected + 1)
        };
        format!("{self}: expected {expected} cells, got {actual} ({kind} field {field})")
    }

    fn error(self, line: u64, field: usize, message: impl fmt::Display) -> io::Error {
        at_line(line, format_args!("{message} ({self}, field {field})"))
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Field {
    Start,
    Bare,
    Quoted,
    Closed,
}

// These bytes are illegal even inside a multibyte sequence. In particular,
// stop at FE/FF in UTF-16/32 BOMs before a later quote masks the error.
fn invalid_utf8_byte(byte: u8) -> bool {
    matches!(byte, 0xc0 | 0xc1 | 0xf5..=0xff)
}

fn line_breaks(bytes: &[u8], mut after_cr: bool) -> u64 {
    let mut count = 0;
    for &byte in bytes {
        if byte == b'\r' || (byte == b'\n' && !after_cr) {
            count += 1;
        }
        after_cr = byte == b'\r';
    }
    count
}

// The caller bounds bytes by the remaining record budget. Decode only
// complete pairs here. A lone quote (including one at a buffer or budget
// boundary) must still pass through Field::Closed before the next byte.
fn copy_quoted(bytes: &[u8], field: &mut Vec<u8>, limit: usize) -> usize {
    let mut used = 0;
    while used < bytes.len() && field.len() < limit {
        let rest = &bytes[used..];
        let available = rest.len().min(limit - field.len());
        let n = rest[..available]
            .iter()
            .position(|&b| b == b'"' || invalid_utf8_byte(b))
            .unwrap_or(available);
        field.extend_from_slice(&rest[..n]);
        used += n;
        if n == available || !rest[n..].starts_with(b"\"\"") {
            break;
        }
        field.push(b'"');
        used += 2;
    }
    used
}

fn copy_bare(bytes: &[u8], field: &mut Vec<u8>, limit: usize) -> usize {
    let available = bytes.len().min(limit - field.len());
    let n = bytes[..available]
        .iter()
        .position(|&b| matches!(b, b'"' | b',' | b'\r' | b'\n') || invalid_utf8_byte(b))
        .unwrap_or(available);
    if n != 0 {
        field.extend_from_slice(&bytes[..n]);
    }
    n
}

impl CsvOptions {
    fn read_record(
        &self,
        input: &mut CsvInput<'_>,
        line: &mut u64,
        record: Record,
    ) -> io::Result<Option<Row>> {
        if input.with_buf(|buf| buf.is_empty())? {
            return Ok(None);
        }
        let start = *line;
        let mut row = Vec::new();
        let mut left = self.max_record_bytes;
        loop {
            let column = row.len() + 1;
            // Check before reading the first byte of an excess field, even at EOF.
            if column > self.max_columns {
                return Err(record.error(
                    start,
                    column,
                    format_args!("column limit {} exceeded", self.max_columns),
                ));
            }
            let (cell, end) = self.read_field(input, line, record, column, &mut left)?;
            row.push(cell);
            if end {
                return Ok(Some(row));
            }
        }
    }

    // Consume one field and its delimiter. Charge commas to the record budget
    // and return true for a record terminator or EOF.
    fn read_field(
        &self,
        input: &mut CsvInput<'_>,
        line: &mut u64,
        record: Record,
        column: usize,
        left: &mut usize,
    ) -> io::Result<(Cell, bool)> {
        let start = *line;
        let encoding_error = |bytes: &[u8], error: std::str::Utf8Error| {
            let valid = &bytes[..error.valid_up_to()];
            record.error(start + line_breaks(valid, false), column, "invalid UTF-8")
        };
        let decode = |bytes| {
            String::from_utf8(bytes).map_err(|err| encoding_error(err.as_bytes(), err.utf8_error()))
        };
        let check_before_limit = |bytes: &[u8], state: Field| {
            // A byte budget can split a valid scalar. A quote already read
            // after it, however, rules out any further continuation bytes.
            if let Err(error) = std::str::from_utf8(bytes) {
                if error.error_len().is_some() || state == Field::Closed {
                    return Err(encoding_error(bytes, error));
                }
            }
            Ok(())
        };
        let mut field = Vec::new();
        let mut state = Field::Start;
        loop {
            let quoted = state == Field::Quoted;
            // Copy runs within both budgets. Leave the first delimiter,
            // illegal byte or excess byte for the checks below.
            let (next, used) = input.with_buf(|buf| {
                let bytes = &buf[..buf.len().min(*left)];
                let used = match state {
                    Field::Quoted => {
                        let after_cr = field.last() == Some(&b'\r');
                        let n = copy_quoted(bytes, &mut field, self.max_field_bytes);
                        *line += line_breaks(&bytes[..n], after_cr);
                        n
                    }
                    Field::Start | Field::Bare => copy_bare(bytes, &mut field, self.max_field_bytes),
                    Field::Closed => 0,
                };
                (buf.first().copied(), used)
            })?;
            if used != 0 {
                if !quoted {
                    state = Field::Bare;
                }
                input.consume(used);
                *left -= used;
                continue;
            }
            let end = !quoted && matches!(next, Some(b'\r' | b'\n') | None);
            if !end && next.is_some() && *left == 0 {
                input.consume(1);
                check_before_limit(&field, state)?;
                return Err(record.error(
                    *line,
                    column,
                    format_args!("record exceeds {} bytes", self.max_record_bytes),
                ));
            }

            if end || (!quoted && next == Some(b',')) {
                if next.is_some() {
                    input.consume(1);
                }
                let cell = if state == Field::Start {
                    None
                } else {
                    Some(decode(field)?)
                };
                if end {
                    if next == Some(b'\r') && input.with_buf(|buf| buf.starts_with(b"\n"))? {
                        input.consume(1);
                    }
                    *line += 1;
                } else {
                    *left -= 1;
                }
                return Ok((cell, end));
            }

            let Some(byte) = next else {
                decode(field)?;
                return Err(record.error(*line, column, "unterminated CSV quote"));
            };
            match (state, byte) {
                (Field::Start, b'"') => state = Field::Quoted,
                (Field::Quoted, b'"') => state = Field::Closed,
                (Field::Bare, b'"') => {
                    input.consume(1);
                    decode(field)?;
                    return Err(record.error(*line, column, "quote inside unquoted CSV field"));
                }
                (Field::Closed, b) if b != b'"' => {
                    input.consume(1);
                    decode(field)?;
                    return Err(record.error(*line, column, "unexpected character after CSV quote"));
                }
                _ if field.len() == self.max_field_bytes => {
                    input.consume(1);
                    check_before_limit(&field, state)?;
                    return Err(record.error(
                        *line,
                        column,
                        format_args!("field exceeds {} bytes", self.max_field_bytes),
                    ));
                }
                (Field::Closed, _) => {
                    field.push(b'"'); // second half of a doubled quote
                    state = Field::Quoted;
                }
                _ => {
                    debug_assert!(invalid_utf8_byte(byte));
                    input.consume(1);
                    decode(field)?; // An earlier invalid sequence takes precedence.
                    return Err(record.error(*line, column, "invalid UTF-8"));
                }
            }
            input.consume(1);
            *left -= 1;
        }
    }
}
