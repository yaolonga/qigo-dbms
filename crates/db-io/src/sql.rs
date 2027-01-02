use crate::{invalid, json::valid_number, Cell, ExportOptions, Exporter, Importer, ImportSink, Row};
use std::borrow::Cow;
use std::collections::HashSet;
use std::io::{self, BufRead, ErrorKind, Write};

/// INSERT scripts for one table. Register the importer explicitly with the
/// same dialect as the exporter. Import only decodes values, never executes SQL.
///
/// Import accepts one or more `INSERT INTO [schema.]table [(columns)] VALUES`
/// statements with the same target and column list. Without an explicit list,
/// the first tuple determines the width and names `column1`, `column2`, etc.
/// Empty scripts yield no columns. Use an unlimited import to validate the
/// entire script. Completed tuples are delivered before reading the next token.
/// Register [Sql::with_import_limits] to bound columns and statement size.
///
/// ```
/// use db_io::{ExportOptions, Registry, Sql, SqlOptions};
/// let mut registry = Registry::default();
/// registry.register_exporter("sql", Sql::Mysql.batched(100)?);
/// registry.register_importer("sql", Sql::Mysql);
/// let columns = ["select".into()];
/// let mut options = ExportOptions::new(&columns);
/// options.sql = Some(SqlOptions::new("logs"));
/// let rows = [[Some("a'\\b".into())], [None]];
/// let mut script = Vec::new();
/// registry.export("sql", &options, &rows, &mut script)?;
/// let mut decoded = Vec::new();
/// let report = registry.import("sql", &mut script.as_slice(), None, |_, row| {
///     decoded.push(row);
///     Ok(())
/// })?;
/// assert_eq!(report.columns, columns);
/// assert_eq!(decoded, rows);
/// # Ok::<(), std::io::Error>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sql {
    /// Double-quoted identifiers and standard-conforming strings.
    Standard,
    /// Encode line breaks in text using char() for line-oriented SQLite loaders.
    Sqlite,
    /// Backticks and MySQL's default backslash escapes (NO_BACKSLASH_ESCAPES off).
    Mysql,
    /// Explicit E strings for backslashes, independent of standard_conforming_strings.
    Postgres,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SqlType {
    /// Includes date and time text. No parsing, type inference or timezone conversion.
    Text,
    Number,
    Boolean,
    /// Hex digits without delimiters for MySQL and SQLite dump literals.
    Hex,
}

#[derive(Debug, Clone, Copy)]
pub struct SqlOptions<'a> {
    pub schema: &'a str,
    pub table: &'a str,
    /// Empty means all text. Otherwise supply exactly one type per column.
    pub types: &'a [SqlType],
}

impl<'a> SqlOptions<'a> {
    pub fn new(table: &'a str) -> Self {
        Self {
            schema: "",
            table,
            types: &[],
        }
    }
}

fn config<'a>(options: &ExportOptions<'a>) -> io::Result<SqlOptions<'a>> {
    let sql = options.sql
        .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "missing SQL target"))?;
    if !sql.types.is_empty() && sql.types.len() != options.columns.len() {
        return Err(io::Error::new(ErrorKind::InvalidInput, "wrong SQL type count"));
    }
    Ok(sql)
}

struct Batched {
    override_identity: bool,
    dialect: Sql,
    size: usize,
}

impl Sql {
    /// Upper bound for generated multi-row statements, independent of the file limit.
    pub const MAX_BATCH_SIZE: usize = 1_000;

    /// Stream up to `size` rows per INSERT. The default exporter keeps one
    /// statement per row. The batch exporter also emits a one-line comment.
    pub fn batched(self, size: usize) -> io::Result<impl Exporter> {
        self.batch(size, false)
    }

    /// PostgreSQL accepts OVERRIDING SYSTEM VALUE even without identity
    /// columns. Preserve explicit keys when restoring GENERATED ALWAYS.
    pub fn dump_batches(self, size: usize) -> io::Result<impl Exporter> {
        self.batch(size, self == Self::Postgres)
    }

    fn batch(self, size: usize, override_identity: bool) -> io::Result<Batched> {
        if !(1..=Self::MAX_BATCH_SIZE).contains(&size) {
            return Err(io::Error::new(ErrorKind::InvalidInput, "invalid SQL batch size"));
        }
        Ok(Batched { dialect: self, size, override_identity })
    }

    /// Restrict explicit or inferred columns and encoded bytes per INSERT.
    /// Both limits are inclusive. Count from the first byte of INSERT through
    /// the semicolon (or EOF), including comments and whitespace within it.
    /// An initial BOM and comments or whitespace between statements are free.
    /// Use an unrestricted row count to check the entire input. A later error
    /// does not roll back tuples already delivered to the callback.
    ///
    /// ```
    /// use db_io::{Registry, Sql};
    /// let mut registry = Registry::empty();
    /// registry.register_importer("sql", Sql::Standard.with_import_limits(2, 1024));
    /// let mut data = &b"INSERT INTO t VALUES (1, NULL);"[..];
    /// let report = registry.import("sql", &mut data, None, |_, row| {
    ///     assert_eq!(row, [Some("1".into()), None]);
    ///     Ok(())
    /// })?;
    /// assert_eq!(report.rows, 1);
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn with_import_limits(
        self,
        max_columns: usize,
        max_statement_bytes: usize,
    ) -> impl Importer + Copy {
        LimitedSql { dialect: self, max_columns, max_statement_bytes }
    }

    fn quote(self) -> u8 {
        if self == Self::Mysql { b'`' } else { b'"' }
    }

    fn valid_columns(self, columns: &[String]) -> bool {
        let mut names = HashSet::with_capacity(columns.len());
        for name in columns {
            let key = match self {
                Self::Mysql => Cow::Owned(name.to_lowercase()),
                Self::Sqlite => Cow::Owned(name.to_ascii_lowercase()),
                Self::Standard | Self::Postgres => Cow::Borrowed(name.as_str()),
            };
            if !valid_name(name) || !names.insert(key) {
                return false;
            }
        }
        !columns.is_empty()
    }
}

fn valid_name(name: &str) -> bool {
    !name.trim().is_empty() && !name.contains('\0')
}

impl Exporter for Sql {
    fn begin(&self, options: &ExportOptions<'_>, _: &mut dyn Write) -> io::Result<()> {
        let sql = config(options)?;
        if !valid_name(sql.table)
            || (!sql.schema.is_empty() && !valid_name(sql.schema))
            || !self.valid_columns(options.columns)
        {
            return Err(io::Error::new(ErrorKind::InvalidInput, "invalid SQL identifiers"));
        }
        Ok(())
    }

    fn write_row(
        &self,
        options: &ExportOptions<'_>,
        _: usize,
        row: &[Cell],
        out: &mut dyn Write,
    ) -> io::Result<()> {
        self.encode_row(options, row, true, false, b"", b";\n", out)
    }
}

impl Exporter for Batched {
    fn begin(&self, options: &ExportOptions<'_>, out: &mut dyn Write) -> io::Result<()> {
        self.dialect.begin(options, out)?;
        // finish() has no row count. Leave this line open until row zero so
        // the final semicolon stays inside the comment for an empty export.
        out.write_all(b"-- SQL INSERT")
    }

    fn write_row(
        &self,
        options: &ExportOptions<'_>,
        index: usize,
        row: &[Cell],
        out: &mut dyn Write,
    ) -> io::Result<()> {
        let first = index % self.size == 0;
        let prefix: &[u8] = match (index, first) {
            (0, _) => b"\n",
            (_, true) => b";\n",
            (_, false) => b",\n",
        };
        self.dialect.encode_row(options, row, first, self.override_identity, prefix, b"", out)
    }

    fn finish(&self, out: &mut dyn Write) -> io::Result<()> {
        out.write_all(b";\n")
    }
}

impl Sql {
    fn encode_row(
        self,
        options: &ExportOptions<'_>,
        row: &[Cell],
        first: bool,
        override_identity: bool,
        prefix: &[u8],
        suffix: &[u8],
        out: &mut dyn Write,
    ) -> io::Result<()> {
        let sql = config(options)?;
        if row.is_empty() || row.len() != options.columns.len() {
            return Err(invalid("SQL row width differs from header"));
        }
        // Check every cell before emitting even the separator of a batch.
        let column_type = |i| sql.types.get(i).copied().unwrap_or(SqlType::Text);
        for (i, cell) in row.iter().enumerate() {
            let Some(text) = cell else { continue };
            match column_type(i) {
                SqlType::Text if text.contains('\0') => return Err(invalid("NUL in SQL string")),
                SqlType::Number if !valid_number(text.as_bytes()) => {
                    return Err(invalid("invalid SQL number"));
                }
                SqlType::Hex if !matches!(self, Sql::Sqlite | Sql::Mysql)
                    || text.len() % 2 != 0 || !text.bytes().all(|b| b.is_ascii_hexdigit()) => {
                    return Err(invalid("invalid SQL binary literal"));
                }
                SqlType::Boolean => {
                    boolean_literal(text)?;
                }
                _ => {}
            }
        }

        let mut writer = RowWriter { out, pending: Vec::new(), dialect: self };
        writer.put(prefix)?;
        if first {
            let quote = self.quote();
            writer.put(b"INSERT INTO ")?;
            if !sql.schema.is_empty() {
                writer.quoted(sql.schema, quote)?;
                writer.put(b".")?;
            }
            writer.quoted(sql.table, quote)?;
            writer.put(b" (")?;
            for (i, column) in options.columns.iter().enumerate() {
                if i > 0 {
                    writer.put(b", ")?;
                }
                writer.quoted(column, quote)?;
            }
            writer.put(if override_identity { b") OVERRIDING SYSTEM VALUE VALUES " } else { b") VALUES " })?;
        }
        writer.put(b"(")?;
        for (i, cell) in row.iter().enumerate() {
            if i > 0 {
                writer.put(b", ")?;
            }
            let Some(text) = cell else {
                writer.put(b"NULL")?;
                continue;
            };
            match column_type(i) {
                SqlType::Text => writer.quoted(text, b'\'')?,
                SqlType::Number => writer.put(text.as_bytes())?,
                SqlType::Boolean => writer.put(boolean_literal(text)?)?,
                SqlType::Hex => {
                    writer.put(b"X'")?;
                    writer.put(text.as_bytes())?;
                    writer.put(b"'")?;
                }
            }
        }
        writer.put(b")")?;
        writer.put(suffix)?;
        writer.drain()
    }
}

fn boolean_literal(text: &str) -> io::Result<&'static [u8]> {
    match text {
        "1" | "t" | "T" => Ok(b"TRUE"),
        "0" | "f" | "F" => Ok(b"FALSE"),
        _ if text.eq_ignore_ascii_case("true") => Ok(b"TRUE"),
        _ if text.eq_ignore_ascii_case("false") => Ok(b"FALSE"),
        _ => Err(invalid("invalid SQL boolean")),
    }
}

// Bound scratch space even when escaping greatly expands a single cell.
// Only drain explicitly, never retry a failed write on drop or flush the caller.
struct RowWriter<'a> {
    out: &'a mut dyn Write,
    pending: Vec<u8>,
    dialect: Sql,
}

impl RowWriter<'_> {
    fn drain(&mut self) -> io::Result<()> {
        self.out.write_all(&self.pending)?;
        self.pending.clear();
        Ok(())
    }

    fn put(&mut self, mut bytes: &[u8]) -> io::Result<()> {
        const CHUNK: usize = 8192;
        if bytes.len() > CHUNK - self.pending.len() {
            self.drain()?;
            while bytes.len() >= CHUNK {
                self.out.write_all(&bytes[..CHUNK])?;
                bytes = &bytes[CHUNK..];
            }
        }
        self.pending.extend_from_slice(bytes);
        Ok(())
    }

    fn quoted(&mut self, text: &str, quote: u8) -> io::Result<()> {
        let string = quote == b'\'';
        let pg_escape = string && self.dialect == Sql::Postgres && text.contains('\\');
        let mysql = string && self.dialect == Sql::Mysql;
        let sqlite = string && self.dialect == Sql::Sqlite;
        let escapes = pg_escape || mysql;
        if pg_escape {
            self.put(b"E")?;
        }
        self.put(&[quote])?;
        let mut start = 0;
        let bytes = text.as_bytes();
        for (i, &byte) in bytes.iter().enumerate() {
            let replacement: &[u8] = match byte {
                b if b == quote => &[quote, quote],
                b'\\' if escapes => b"\\\\",
                b'\n' if escapes => b"\\n",
                b'\r' if escapes => b"\\r",
                b'\t' if escapes => b"\\t",
                8 if escapes => b"\\b",
                26 if mysql => b"\\Z",
                // Line-oriented SQLite loaders may normalize raw CRLF.
                b'\r' if sqlite => b"' || char(13) || '",
                b'\n' if sqlite => b"' || char(10) || '",
                _ => continue,
            };
            if start < i {
                self.put(&bytes[start..i])?;
            }
            self.put(replacement)?;
            start = i + 1;
        }
        self.put(&bytes[start..])?;
        self.put(&[quote])
    }
}

impl Importer for Sql {
    fn import(&self, input: &mut dyn BufRead, sink: &mut ImportSink<'_>) -> io::Result<()> {
        self.with_import_limits(usize::MAX, usize::MAX).import(input, sink)
    }
}

#[derive(Clone, Copy)]
struct LimitedSql {
    dialect: Sql,
    max_columns: usize,
    max_statement_bytes: usize,
}

impl Importer for LimitedSql {
    fn import(&self, input: &mut dyn BufRead, sink: &mut ImportSink<'_>) -> io::Result<()> {
        let mut parser = Parser {
            input,
            dialect: self.dialect,
            max_columns: self.max_columns,
            max_statement_bytes: self.max_statement_bytes,
            remaining: usize::MAX,
            offset: 0,
        };
        // The first token can only start with ASCII. Probe the optional BOM
        // without mapping a reader's own UnexpectedEof to a syntax error.
        if parser.eat(0xef)? && (!parser.eat(0xbb)? || !parser.eat(0xbf)?) {
            return Err(parser.error("invalid SQL UTF-8 prefix"));
        }
        parser.script(sink)
    }
}

// Only INSERT INTO [schema.]table [(columns)] VALUES (literals), ... is data.
// Keep the first header and the current tuple, never a list of statements.
struct Parser<'a> {
    input: &'a mut dyn BufRead,
    dialect: Sql,
    max_columns: usize,
    max_statement_bytes: usize,
    remaining: usize,
    offset: u64,
}

#[derive(PartialEq)]
struct Header {
    schema: Option<String>,
    table: String,
    columns: Option<Vec<String>>,
}

impl Parser<'_> {
    // One-based physical byte offsets include an optional BOM.
    fn error(&self, message: &str) -> io::Error {
        io::Error::new(ErrorKind::InvalidData, format!("{message} at byte {}", self.offset + 1))
    }

    fn peek(&mut self) -> io::Result<Option<u8>> {
        Ok(self.input.fill_buf()?.first().copied())
    }

    fn consume(&mut self, count: usize) -> io::Result<()> {
        self.remaining = self.remaining.checked_sub(count)
            .ok_or_else(|| self.error("SQL statement byte limit exceeded"))?;
        self.input.consume(count);
        self.offset += count as u64;
        Ok(())
    }

    fn next(&mut self) -> io::Result<Option<u8>> {
        let byte = self.peek()?;
        if byte.is_some() {
            self.consume(1)?;
        }
        Ok(byte)
    }

    fn byte(&mut self) -> io::Result<u8> {
        self.next()?.ok_or_else(|| self.error("unexpected end of SQL"))
    }

    fn eat(&mut self, byte: u8) -> io::Result<bool> {
        if self.peek()? != Some(byte) {
            return Ok(false);
        }
        self.consume(1)?;
        Ok(true)
    }

    // Copy long runs directly from the current buffer. Neither lookahead nor
    // allocation for the token should run past the statement's byte budget.
    fn take_while(&mut self, bytes: &mut Vec<u8>, accept: impl Fn(u8) -> bool) -> io::Result<()> {
        loop {
            let buf = self.input.fill_buf()?;
            if buf.is_empty() {
                return Ok(());
            }
            if self.remaining == 0 {
                return Err(self.error("SQL statement byte limit exceeded"));
            }
            let buf = &buf[..buf.len().min(self.remaining)];
            let count = buf.iter().position(|&b| !accept(b)).unwrap_or(buf.len());
            let at_end = count == buf.len();
            bytes.extend_from_slice(&buf[..count]);
            self.consume(count)?;
            if !at_end {
                return Ok(());
            }
        }
    }

    fn script(&mut self, sink: &mut ImportSink<'_>) -> io::Result<()> {
        let Some(first) = self.next_token(true)? else {
            return sink.set_columns(Vec::new());
        };
        let header = self.header(first)?;
        let mut width = header.columns.as_ref().map(Vec::len);
        if let Some(columns) = &header.columns {
            // All later headers must match this one exactly, so only build
            // the set of unique column names once for the entire script.
            if !self.dialect.valid_columns(columns) {
                return Err(invalid("invalid or duplicate SQL columns"));
            }
            sink.set_columns(columns.clone())?;
        } else if sink.is_full() {
            return sink.set_columns(Vec::new());
        }

        while !sink.is_full() {
            let row = self.row(width)?;
            if width.is_none() {
                sink.set_columns((1..=row.len()).map(|i| format!("column{i}")).collect())?;
                width = Some(row.len());
            }
            sink.push(row)?;
            // Don't request even the next comma until the consumer is ready.
            if sink.is_full() {
                break;
            }
            match self.next_token(false)? {
                Some(b',') => continue,
                Some(b';') => {
                    let Some(first) = self.next_token(true)? else { break };
                    if self.header(first)? != header {
                        return Err(invalid("SQL target or column list changed"));
                    }
                }
                None => break,
                _ => return Err(invalid("expected comma or semicolon after SQL row")),
            }
        }
        Ok(())
    }

    fn header(&mut self, first: u8) -> io::Result<Header> {
        self.keyword(first, "INSERT")?;
        let into = self.token()?;
        self.keyword(into, "INTO")?;
        let mut table = self.identifier()?;
        let mut next = self.token()?;
        let schema = if next == b'.' {
            let schema = table;
            table = self.identifier()?;
            next = self.token()?;
            Some(schema)
        } else {
            None
        };
        let columns = if next == b'(' {
            let mut names = Vec::new();
            loop {
                if names.len() == self.max_columns {
                    return Err(self.error("SQL column limit exceeded"));
                }
                names.push(self.identifier()?);
                match self.token()? {
                    b',' => continue,
                    b')' => break,
                    _ => return Err(invalid("expected comma or closing parenthesis in SQL header")),
                }
            }
            next = self.token()?;
            Some(names)
        } else {
            None
        };
        self.keyword(next, "VALUES")?;
        Ok(Header { schema, table, columns })
    }

    fn identifier(&mut self) -> io::Result<String> {
        let first = self.token()?;
        if first == self.dialect.quote() {
            let name = self.delimited(first, false)?;
            if !valid_name(&name) {
                return Err(invalid("empty SQL identifier"));
            }
            return Ok(name);
        }
        let mut bytes = vec![first];
        self.take_while(&mut bytes, word_byte)?;
        let mut name = utf8(bytes)?;
        if !name.starts_with(|c: char| c == '_' || c.is_alphabetic())
            || !name.chars().all(|c| c == '_' || c == '$' || c.is_alphanumeric())
        {
            return Err(invalid("expected SQL identifier"));
        }
        if self.dialect == Sql::Postgres {
            name.make_ascii_lowercase();
        }
        Ok(name)
    }

    fn row(&mut self, width: Option<usize>) -> io::Result<Row> {
        if self.token()? != b'(' {
            return Err(invalid("expected opening parenthesis for SQL row"));
        }
        let mut row = Vec::new();
        loop {
            if width == Some(row.len()) {
                return Err(invalid("too many values in SQL row"));
            }
            if row.len() == self.max_columns {
                return Err(self.error("SQL column limit exceeded"));
            }
            let first = self.token()?;
            let mut value = self.literal(first)?;
            let mut separator = self.token()?;
            if let (Sql::Sqlite, b'\'', Some(text)) = (self.dialect, first, &mut value) {
                while separator == b'|' {
                    self.sqlite_newline(text)?;
                    separator = self.token()?;
                }
            }
            row.push(value);
            match separator {
                b',' => continue,
                b')' => return Ok(row),
                _ => return Err(invalid("expected comma or closing parenthesis in SQL row")),
            }
        }
    }

    fn literal(&mut self, first: u8) -> io::Result<Cell> {
        match first {
            b'\'' => self.delimited(b'\'', self.dialect == Sql::Mysql).map(Some),
            b'e' | b'E' if self.dialect == Sql::Postgres && self.eat(b'\'')? => {
                self.delimited(b'\'', true).map(Some)
            }
            b'n' | b'N' => {
                self.keyword(first, "NULL")?;
                Ok(None)
            }
            b't' | b'T' => {
                self.keyword(first, "TRUE")?;
                Ok(Some("true".into()))
            }
            b'f' | b'F' => {
                self.keyword(first, "FALSE")?;
                Ok(Some("false".into()))
            }
            b'-' | b'0'..=b'9' => self.number(first).map(Some),
            _ => Err(invalid("expected SQL literal")),
        }
    }

    fn number(&mut self, first: u8) -> io::Result<String> {
        let mut bytes = vec![first];
        let digit = |b: u8| b.is_ascii_digit();
        // Scan at most one integer, fraction and exponent. Do not accumulate
        // an unbounded run of malformed punctuation or leading zeroes.
        if first == b'-' {
            if !self.peek()?.is_some_and(digit) {
                return Err(self.error("expected digit in SQL number"));
            }
            bytes.push(self.byte()?);
        }
        if bytes.last() != Some(&b'0') {
            self.take_while(&mut bytes, digit)?;
        }
        if self.eat(b'.')? {
            if !self.peek()?.is_some_and(digit) {
                return Err(self.error("expected digit after SQL decimal point"));
            }
            bytes.push(b'.');
            self.take_while(&mut bytes, digit)?;
        }
        if matches!(self.peek()?, Some(b'e' | b'E')) {
            bytes.push(self.byte()?);
            if matches!(self.peek()?, Some(b'+' | b'-')) {
                bytes.push(self.byte()?);
            }
            self.take_while(&mut bytes, digit)?;
        }
        if !valid_number(&bytes) {
            return Err(self.error("invalid SQL number"));
        }
        utf8(bytes)
    }

    // The only expression accepted is the SQLite newline form emitted by RowWriter.
    fn sqlite_newline(&mut self, text: &mut String) -> io::Result<()> {
        if !self.eat(b'|')? {
            return Err(invalid("expected SQLite concatenation"));
        }
        let first = self.token()?;
        self.keyword(first, "char")?;
        if self.token()? != b'(' || self.token()? != b'1' {
            return Err(invalid("expected SQLite newline"));
        }
        text.push(match self.byte()? {
            b'0' => '\n',
            b'3' => '\r',
            _ => return Err(invalid("expected SQLite newline")),
        });
        if self.token()? != b')'
            || self.token()? != b'|'
            || !self.eat(b'|')?
            || self.token()? != b'\''
        {
            return Err(invalid("incomplete SQLite newline concatenation"));
        }
        text.push_str(&self.delimited(b'\'', false)?);
        Ok(())
    }

    fn delimited(&mut self, quote: u8, escapes: bool) -> io::Result<String> {
        let mut bytes = Vec::new();
        loop {
            self.take_while(&mut bytes, |b| b != quote && b != 0 && (!escapes || b != b'\\'))?;
            let byte = self.next()?.ok_or_else(|| self.error("unterminated SQL quote"))?;
            if byte == quote {
                if !self.eat(quote)? {
                    return utf8(bytes);
                }
                bytes.push(quote);
            } else if byte == b'\\' && escapes {
                bytes.push(match self.byte()? {
                    b @ (b'\\' | b'\'' | b'"') => b,
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'b' => 8,
                    b'Z' if self.dialect == Sql::Mysql => 26,
                    b'f' if self.dialect == Sql::Postgres => 12,
                    _ => return Err(invalid("invalid or unsupported SQL escape")),
                });
            } else {
                return Err(invalid("NUL in SQL string or identifier"));
            }
        }
    }

    fn keyword(&mut self, first: u8, word: &str) -> io::Result<()> {
        let error = || io::Error::new(ErrorKind::InvalidData, format!("expected SQL {word}"));
        if !first.eq_ignore_ascii_case(&word.as_bytes()[0]) {
            return Err(error());
        }
        for byte in &word.as_bytes()[1..] {
            if !self.byte()?.eq_ignore_ascii_case(byte) {
                return Err(error());
            }
        }
        if self.peek()?.is_some_and(word_byte) {
            return Err(error());
        }
        Ok(())
    }

    fn token(&mut self) -> io::Result<u8> {
        self.next_token(false)?.ok_or_else(|| self.error("incomplete SQL INSERT"))
    }

    // Consume only the first byte of the next token. A single '-' can also
    // start a number, including when the two bytes straddle buffer boundaries.
    fn next_token(&mut self, start_statement: bool) -> io::Result<Option<u8>> {
        if start_statement {
            self.remaining = usize::MAX;
        }
        while let Some(byte) = self.peek()? {
            // Start charging before consuming even the first byte of INSERT.
            if start_statement && byte.eq_ignore_ascii_case(&b'I') {
                self.remaining = self.max_statement_bytes;
            }
            self.consume(1)?;
            match byte {
                b if b.is_ascii_whitespace() => continue,
                b'-' if self.eat(b'-')? => {
                    if self.dialect == Sql::Mysql
                        && !self.peek()?.is_some_and(|b| b.is_ascii_whitespace())
                    {
                        return Err(invalid("expected whitespace after MySQL --"));
                    }
                    self.comment(false)?;
                }
                b'#' if self.dialect == Sql::Mysql => self.comment(false)?,
                b'/' if self.eat(b'*')? => {
                    // MySQL /*! ... */ and MariaDB /*M! ... */ can contain SQL.
                    self.eat(b'M')?;
                    if self.peek()? == Some(b'!') {
                        return Err(invalid("executable SQL comments are unsupported"));
                    }
                    self.comment(true)?;
                }
                _ => return Ok(Some(byte)),
            }
        }
        Ok(None)
    }

    fn comment(&mut self, block: bool) -> io::Result<()> {
        while let Some(byte) = self.next()? {
            match byte {
                0 => return Err(invalid("NUL in SQL comment")),
                b'\n' | b'\r' if !block => return Ok(()),
                b'*' if block && self.eat(b'/')? => return Ok(()),
                b'/' if block && self.eat(b'*')? => {
                    return Err(invalid("nested SQL comments are unsupported"));
                }
                1..=127 => {}
                _ => {
                    // Validate UTF-8 without buffering a potentially huge comment.
                    let len = match byte {
                        0xc2..=0xdf => 2,
                        0xe0..=0xef => 3,
                        0xf0..=0xf4 => 4,
                        _ => return Err(invalid("invalid SQL UTF-8")),
                    };
                    let mut ch = [byte; 4];
                    for next in &mut ch[1..len] {
                        *next = self.byte()?;
                    }
                    std::str::from_utf8(&ch[..len]).map_err(|_| invalid("invalid SQL UTF-8"))?;
                }
            }
        }
        if block {
            return Err(self.error("unterminated SQL block comment"));
        }
        Ok(())
    }
}

fn word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$' | 128..=255)
}

fn utf8(bytes: Vec<u8>) -> io::Result<String> {
    String::from_utf8(bytes).map_err(|_| invalid("invalid SQL UTF-8"))
}
