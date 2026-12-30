use crate::{
    input::Input, invalid, json::valid_number, Cell, ExportOptions, Exporter, Importer, ImportSink,
    Row,
};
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
    options.sql.ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "missing SQL target"))
}

struct Batched {
    dialect: Sql,
    size: usize,
}

impl Sql {
    /// Upper bound for generated multi-row statements, independent of the file limit.
    pub const MAX_BATCH_SIZE: usize = 1_000;

    /// Stream up to `size` rows per INSERT. The default exporter keeps one
    /// statement per row. The batch exporter also emits a one-line comment.
    pub fn batched(self, size: usize) -> io::Result<impl Exporter> {
        if !(1..=Self::MAX_BATCH_SIZE).contains(&size) {
            return Err(io::Error::new(ErrorKind::InvalidInput, "invalid SQL batch size"));
        }
        Ok(Batched { dialect: self, size })
    }

    fn quote(self) -> char {
        if self == Self::Mysql { '`' } else { '"' }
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
        if !sql.types.is_empty() && sql.types.len() != options.columns.len() {
            return Err(io::Error::new(ErrorKind::InvalidInput, "wrong SQL type count"));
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
        let mut statement = self.encode_row(options, row, true)?;
        statement.push_str(";\n");
        out.write_all(statement.as_bytes())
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
        let encoded = self.dialect.encode_row(options, row, first)?;
        out.write_all(match (index, first) {
            (0, _) => b"\n",
            (_, true) => b";\n",
            (_, false) => b",\n",
        })?;
        out.write_all(encoded.as_bytes())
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
    ) -> io::Result<String> {
        let sql = config(options)?;
        let mut statement = String::new();
        if first {
            statement.push_str("INSERT INTO ");
            if !sql.schema.is_empty() {
                quoted(&mut statement, sql.schema, self.quote());
                statement.push('.');
            }
            quoted(&mut statement, sql.table, self.quote());
            statement.push_str(" (");
            for (i, column) in options.columns.iter().enumerate() {
                if i > 0 {
                    statement.push_str(", ");
                }
                quoted(&mut statement, column, self.quote());
            }
            statement.push_str(") VALUES ");
        }
        statement.push('(');
        for (i, cell) in row.iter().enumerate() {
            if i > 0 {
                statement.push_str(", ");
            }
            let Some(text) = cell else {
                statement.push_str("NULL");
                continue;
            };
            match sql.types.get(i).copied().unwrap_or(SqlType::Text) {
                SqlType::Text => {
                    if text.contains('\0') {
                        return Err(invalid("NUL in SQL string"));
                    }
                    match self {
                        Sql::Sqlite => sqlite_text(&mut statement, text),
                        Sql::Mysql => escaped_text(&mut statement, text, self),
                        Sql::Postgres if text.contains('\\') => {
                            statement.push('E');
                            escaped_text(&mut statement, text, self);
                        }
                        Sql::Standard | Sql::Postgres => quoted(&mut statement, text, '\''),
                    }
                }
                SqlType::Number if valid_number(text.as_bytes()) => statement.push_str(text),
                SqlType::Number => return Err(invalid("invalid SQL number")),
                SqlType::Boolean => {
                    let literal = match text.as_str() {
                        "1" | "t" | "T" => "TRUE",
                        "0" | "f" | "F" => "FALSE",
                        _ if text.eq_ignore_ascii_case("true") => "TRUE",
                        _ if text.eq_ignore_ascii_case("false") => "FALSE",
                        _ => return Err(invalid("invalid SQL boolean")),
                    };
                    statement.push_str(literal);
                }
            }
        }
        statement.push(')');
        Ok(statement)
    }
}

fn escaped_text(out: &mut String, text: &str, dialect: Sql) {
    out.push('\'');
    for ch in text.chars() {
        match ch {
            '\'' => out.push_str("''"),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x08' => out.push_str("\\b"),
            '\x1a' if dialect == Sql::Mysql => out.push_str("\\Z"),
            _ => out.push(ch),
        }
    }
    out.push('\'');
}

// The SQLite shell normalizes CRLF when it reads a script one line at a time.
fn sqlite_text(out: &mut String, text: &str) {
    let mut start = 0;
    for (i, newline) in text.match_indices(['\r', '\n']) {
        quoted(out, &text[start..i], '\'');
        out.push_str(if newline == "\r" {
            " || char(13) || "
        } else {
            " || char(10) || "
        });
        start = i + 1;
    }
    quoted(out, &text[start..], '\'');
}

fn quoted(out: &mut String, text: &str, delimiter: char) {
    out.push(delimiter);
    for ch in text.chars() {
        if ch == delimiter {
            out.push(ch);
        }
        out.push(ch);
    }
    out.push(delimiter);
}

impl Importer for Sql {
    fn import(&self, input: &mut dyn BufRead, sink: &mut ImportSink<'_>) -> io::Result<()> {
        let input = Input::new(input).map_err(|err| match err.kind() {
            ErrorKind::UnexpectedEof => invalid("truncated SQL UTF-8 prefix"),
            _ => err,
        })?;
        Parser { input, dialect: *self }.script(sink)
    }
}

// Only INSERT INTO [schema.]table [(columns)] VALUES (literals), ... is data.
// Keep the first header and the current tuple, never a list of statements.
struct Parser<'a> {
    input: Input<'a>,
    dialect: Sql,
}

#[derive(PartialEq)]
struct Header {
    schema: Option<String>,
    table: String,
    columns: Option<Vec<String>>,
}

impl Parser<'_> {
    fn script(&mut self, sink: &mut ImportSink<'_>) -> io::Result<()> {
        let Some(first) = self.next_token()? else {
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
            match self.next_token()? {
                Some(b',') => continue,
                Some(b';') => {
                    let Some(first) = self.next_token()? else { break };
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
        if first == self.dialect.quote() as u8 {
            let name = self.delimited(first, false)?;
            if !valid_name(&name) {
                return Err(invalid("empty SQL identifier"));
            }
            return Ok(name);
        }
        let mut bytes = vec![first];
        while self.input.peek()?.is_some_and(word_byte) {
            bytes.push(self.input.byte()?);
        }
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
            b'e' | b'E' if self.dialect == Sql::Postgres && self.input.eat(b'\'')? => {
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
        while let Some(byte) = self.input.peek()? {
            match byte {
                b'0'..=b'9' | b'.' | b'e' | b'E' => {}
                b'+' | b'-' if matches!(bytes.last(), Some(b'e' | b'E')) => {}
                _ => break,
            }
            bytes.push(self.input.byte()?);
        }
        if !valid_number(&bytes) {
            return Err(invalid("invalid SQL number"));
        }
        utf8(bytes)
    }

    // The only expression accepted is the exact form emitted by sqlite_text.
    fn sqlite_newline(&mut self, text: &mut String) -> io::Result<()> {
        if !self.input.eat(b'|')? {
            return Err(invalid("expected SQLite concatenation"));
        }
        let first = self.token()?;
        self.keyword(first, "char")?;
        if self.token()? != b'(' || self.token()? != b'1' {
            return Err(invalid("expected SQLite newline"));
        }
        text.push(match self.input.byte()? {
            b'0' => '\n',
            b'3' => '\r',
            _ => return Err(invalid("expected SQLite newline")),
        });
        if self.token()? != b')'
            || self.token()? != b'|'
            || !self.input.eat(b'|')?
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
            let byte = self.input.next()?.ok_or_else(|| invalid("unterminated SQL quote"))?;
            if byte == quote {
                if !self.input.eat(quote)? {
                    return utf8(bytes);
                }
                bytes.push(quote);
            } else if byte == b'\\' && escapes {
                bytes.push(match self.input.byte()? {
                    b @ (b'\\' | b'\'' | b'"') => b,
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'b' => 8,
                    b'Z' if self.dialect == Sql::Mysql => 26,
                    b'f' if self.dialect == Sql::Postgres => 12,
                    _ => return Err(invalid("invalid or unsupported SQL escape")),
                });
            } else if byte == 0 {
                return Err(invalid("NUL in SQL string or identifier"));
            } else {
                bytes.push(byte);
            }
        }
    }

    fn keyword(&mut self, first: u8, word: &str) -> io::Result<()> {
        let error = || io::Error::new(ErrorKind::InvalidData, format!("expected SQL {word}"));
        if !first.eq_ignore_ascii_case(&word.as_bytes()[0]) {
            return Err(error());
        }
        for byte in &word.as_bytes()[1..] {
            if !self.input.byte()?.eq_ignore_ascii_case(byte) {
                return Err(error());
            }
        }
        if self.input.peek()?.is_some_and(word_byte) {
            return Err(error());
        }
        Ok(())
    }

    fn token(&mut self) -> io::Result<u8> {
        self.next_token()?.ok_or_else(|| invalid("incomplete SQL INSERT"))
    }

    // Consume only the first byte of the next token. A single '-' can also
    // start a number, including when the two bytes straddle buffer boundaries.
    fn next_token(&mut self) -> io::Result<Option<u8>> {
        while let Some(byte) = self.input.next()? {
            match byte {
                b if b.is_ascii_whitespace() => continue,
                b'-' if self.input.eat(b'-')? => {
                    if self.dialect == Sql::Mysql
                        && self.input.peek()?.is_some_and(|b| !b.is_ascii_whitespace())
                    {
                        return Err(invalid("expected whitespace after MySQL --"));
                    }
                    self.comment(false)?;
                }
                b'#' if self.dialect == Sql::Mysql => self.comment(false)?,
                b'/' if self.input.eat(b'*')? => {
                    if self.input.peek()? == Some(b'!') {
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
        while let Some(byte) = self.input.next()? {
            match byte {
                0 => return Err(invalid("NUL in SQL comment")),
                b'\n' | b'\r' if !block => return Ok(()),
                b'*' if block && self.input.eat(b'/')? => return Ok(()),
                b'/' if block && self.input.eat(b'*')? => {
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
                        *next = self.input.byte()?;
                    }
                    std::str::from_utf8(&ch[..len]).map_err(|_| invalid("invalid SQL UTF-8"))?;
                }
            }
        }
        if block {
            return Err(invalid("unterminated SQL block comment"));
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
