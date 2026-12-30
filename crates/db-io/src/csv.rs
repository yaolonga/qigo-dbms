use crate::{input::Input, invalid, Cell, ExportOptions, Exporter, ImportSink, Importer, Row};
use std::io::{self, BufRead, ErrorKind, Write};

/// UTF-8 CSV with a header. A bare empty field is NULL, so an empty line
/// represents one NULL. All strings, including empty strings, are quoted on export.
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
    max_record_bytes: usize,
    protect_formulas: bool,
}

impl Csv {
    pub const DEFAULT_MAX_COLUMNS: usize = 16_384;
    pub const DEFAULT_MAX_RECORD_BYTES: usize = 8 * 1024 * 1024;

    const DEFAULT: CsvOptions = CsvOptions {
        max_columns: Self::DEFAULT_MAX_COLUMNS,
        max_record_bytes: Self::DEFAULT_MAX_RECORD_BYTES,
        protect_formulas: false,
    };

    /// Limit each header or data record, independently of the registry's row limit.
    /// Count encoded UTF-8 bytes including quotes, commas and embedded newlines,
    /// excluding the initial BOM and record terminator. Oversize records fail.
    pub fn with_limits(
        max_columns: usize,
        max_record_bytes: usize,
    ) -> impl Importer + Exporter + Copy {
        CsvOptions {
            max_columns,
            max_record_bytes,
            ..Self::DEFAULT
        }
    }

    /// Prefix header and data strings starting with `=`, `+`, `-` or `@` (even
    /// after whitespace or U+FEFF) with an apostrophe. This also changes negative
    /// numbers. The importer retains the prefix to avoid corrupting literal text.
    pub fn spreadsheet() -> impl Exporter {
        CsvOptions {
            protect_formulas: true,
            ..Self::DEFAULT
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
            self.record(out, names, None)?;
        }
        Ok(())
    }

    fn write_row(
        &self,
        _: &ExportOptions<'_>,
        index: usize,
        row: &[Cell],
        out: &mut dyn Write,
    ) -> io::Result<()> {
        if row.is_empty() {
            return Err(invalid("CSV cannot represent a zero-width data row"));
        }
        self.record(out, row.iter().map(Option::as_deref), Some(index))
    }
}

impl CsvOptions {
    fn prefix(&self, text: &str) -> bool {
        self.protect_formulas
            && text
                .trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
                .starts_with(['=', '+', '-', '@'])
    }

    fn record<'a>(
        &self,
        out: &mut dyn Write,
        fields: impl ExactSizeIterator<Item = Option<&'a str>> + Clone,
        index: Option<usize>,
    ) -> io::Result<()> {
        // Preflight borrowed fields so a limit error never writes part of a record.
        let location = || match index {
            None => "header".to_owned(),
            Some(i) => format!("row {}", i.saturating_add(1)),
        };
        if fields.len() > self.max_columns {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                format!("CSV {} exceeds column limit {}", location(), self.max_columns),
            ));
        }
        let too_long = || {
            io::Error::new(
                ErrorKind::InvalidData,
                format!("CSV {} exceeds {} bytes", location(), self.max_record_bytes),
            )
        };
        let commas = fields.len().saturating_sub(1);
        let mut left = self.max_record_bytes.checked_sub(commas).ok_or_else(too_long)?;
        for text in fields.clone().flatten() {
            left = left.checked_sub(text.len()).ok_or_else(too_long)?;
            let extra = 2 + usize::from(self.prefix(text)) + text.matches('"').count();
            left = left.checked_sub(extra).ok_or_else(too_long)?;
        }

        for (index, field) in fields.enumerate() {
            if index != 0 {
                out.write_all(b",")?;
            }
            if let Some(text) = field {
                out.write_all(b"\"")?;
                if self.prefix(text) {
                    out.write_all(b"'")?;
                }
                for (i, part) in text.split('"').enumerate() {
                    if i != 0 {
                        out.write_all(b"\"\"")?;
                    }
                    out.write_all(part.as_bytes())?;
                }
                out.write_all(b"\"")?;
            }
        }
        out.write_all(b"\r\n")
    }
}

impl Importer for Csv {
    fn import(&self, input: &mut dyn BufRead, sink: &mut ImportSink<'_>) -> io::Result<()> {
        Self::DEFAULT.import(input, sink)
    }
}

impl Importer for CsvOptions {
    fn import(&self, input: &mut dyn BufRead, sink: &mut ImportSink<'_>) -> io::Result<()> {
        let mut input = Input::new(input).map_err(|err| match err.kind() {
            ErrorKind::UnexpectedEof => at_line(1, "truncated UTF-8 prefix"),
            _ => err,
        })?;
        let mut line = 1;
        let header = self.read_record(&mut input, &mut line)?.unwrap_or_default();
        let width = header.len();
        sink.set_columns(header.into_iter().map(Option::unwrap_or_default).collect())?;
        let mut number = 0usize;
        while !sink.is_full() {
            let start = line;
            let Some(row) = self.read_record(&mut input, &mut line)? else {
                break;
            };
            number += 1;
            // Give width errors the physical start line without wrapping errors
            // from the user callback, which may also return InvalidData.
            if row.len() != width {
                return Err(at_line(
                    start,
                    format_args!("row {number}: expected {width} cells, got {}", row.len()),
                ));
            }
            sink.push(row)?;
        }
        Ok(())
    }
}

fn at_line(line: u64, message: impl std::fmt::Display) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, format!("CSV line {line}: {message}"))
}

#[derive(Clone, Copy, PartialEq)]
enum Field {
    Start,
    Bare,
    Quoted,
    Closed,
}

impl CsvOptions {
    fn read_record(&self, input: &mut Input<'_>, line: &mut u64) -> io::Result<Option<Row>> {
        if input.peek()?.is_none() {
            return Ok(None);
        }
        let mut row = Vec::new();
        let mut field = Vec::new();
        let mut state = Field::Start;
        let mut left = self.max_record_bytes;
        loop {
            // Check before reading the first byte of an excess field, even at EOF.
            if state == Field::Start && row.len() >= self.max_columns {
                return Err(at_line(
                    *line,
                    format_args!("column limit {} exceeded", self.max_columns),
                ));
            }
            let next = input.next()?;
            let end = state != Field::Quoted && matches!(next, Some(b'\r' | b'\n') | None);
            if !end && next.is_some() {
                left = left.checked_sub(1).ok_or_else(|| {
                    at_line(*line, format_args!("record exceeds {} bytes", self.max_record_bytes))
                })?;
            }

            match (state, next) {
                (Field::Quoted, None) => return Err(at_line(*line, "unterminated CSV quote")),
                (Field::Quoted, Some(b'"')) => state = Field::Closed,
                (Field::Quoted, Some(byte)) => {
                    if byte == b'\r' || (byte == b'\n' && field.last() != Some(&b'\r')) {
                        *line += 1;
                    }
                    field.push(byte);
                }
                (_, Some(b',' | b'\r' | b'\n') | None) => {
                    let cell = if state == Field::Start {
                        None
                    } else {
                        let bytes = std::mem::take(&mut field);
                        Some(String::from_utf8(bytes).map_err(|_| at_line(*line, "invalid UTF-8"))?)
                    };
                    row.push(cell);
                    if end {
                        if next == Some(b'\r') {
                            input.eat(b'\n')?;
                        }
                        *line += 1;
                        return Ok(Some(row));
                    }
                    state = Field::Start;
                }
                (Field::Start, Some(b'"')) => state = Field::Quoted,
                (Field::Closed, Some(b'"')) => {
                    field.push(b'"');
                    state = Field::Quoted;
                }
                (Field::Closed, _) => {
                    return Err(at_line(*line, "unexpected character after CSV quote"));
                }
                (Field::Bare, Some(b'"')) => {
                    return Err(at_line(*line, "quote inside unquoted CSV field"));
                }
                (_, Some(byte)) => {
                    field.push(byte);
                    state = Field::Bare;
                }
            }
        }
    }
}
