use crate::{invalid, json::valid_number, Cell, ExportOptions, Exporter};
use std::collections::HashSet;
use std::io::{self, ErrorKind, Write};

/// Both modes require double-quoted identifiers and standard-conforming strings.
pub enum Sql {
    Standard,
    /// Encode line breaks in text using char() for line-oriented SQLite loaders.
    Sqlite,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SqlType {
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

impl Exporter for Sql {
    fn begin(&self, options: &ExportOptions<'_>, _: &mut dyn Write) -> io::Result<()> {
        let sql = config(options)?;
        let mut names = HashSet::new();
        if sql.table.is_empty()
            || sql.table.contains('\0')
            || sql.schema.contains('\0')
            || options.columns.is_empty()
            || options.columns.iter().any(|name| {
                name.is_empty() || name.contains('\0') || !names.insert(name)
            })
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
        let sql = config(options)?;
        // Validate and encode the whole current statement before emitting any of it.
        let mut statement = String::from("INSERT INTO ");
        if !sql.schema.is_empty() {
            quoted(&mut statement, sql.schema, '"');
            statement.push('.');
        }
        quoted(&mut statement, sql.table, '"');
        statement.push_str(" (");
        for (i, column) in options.columns.iter().enumerate() {
            if i > 0 {
                statement.push_str(", ");
            }
            quoted(&mut statement, column, '"');
        }
        statement.push_str(") VALUES (");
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
                        Sql::Standard => quoted(&mut statement, text, '\''),
                        Sql::Sqlite => sqlite_text(&mut statement, text),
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
        statement.push_str(");\n");
        out.write_all(statement.as_bytes())
    }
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
