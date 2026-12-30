//! Streaming table interchange using the positional cell model from db-core.
//!
//! ```
//! use db_io::{ExportOptions, Registry};
//!
//! let registry = Registry::default();
//! let columns = vec!["id".into(), "note".into()];
//! let rows = vec![vec![Some("001".into()), None]];
//! let mut data = Vec::new();
//! registry.export("csv", &ExportOptions::new(&columns), &rows, &mut data)?;
//! let report = registry.import("csv", &mut data.as_slice(), None, |names, row| {
//!     assert_eq!(names, columns);
//!     assert_eq!(row, rows[0]);
//!     Ok(())
//! })?;
//! assert_eq!(report.rows, 1);
//! # Ok::<(), std::io::Error>(())
//! ```

mod csv;
mod input;
mod json;
mod sql;
pub mod structure;
mod xlsx;
mod xml;

pub use csv::Csv;
pub use json::Json;
pub use sql::{Sql, SqlOptions, SqlType};
pub use xlsx::Xlsx;
pub use xml::Xml;

use std::collections::HashMap;
use std::io::{self, BufRead, ErrorKind, Write};

/// Same alias as `db_core::Cell`. Grid rows can be passed without conversion.
pub type Cell = Option<String>;
pub type Row = Vec<Cell>;

#[derive(Debug, Clone, Copy)]
pub struct ExportOptions<'a> {
    pub columns: &'a [String],
    /// A limit of zero writes the format's empty table, without polling the iterator.
    pub limit: Option<usize>,
    /// Required only for INSERT scripts.
    pub sql: Option<SqlOptions<'a>>,
}

impl<'a> ExportOptions<'a> {
    pub fn new(columns: &'a [String]) -> Self {
        Self {
            columns,
            limit: None,
            sql: None,
        }
    }
}

/// A strategy is reusable across exports. The registry handles limits and widths.
pub trait Exporter: Send + Sync {
    fn begin(&self, _options: &ExportOptions<'_>, _out: &mut dyn Write) -> io::Result<()> {
        Ok(())
    }

    /// `index` starts at zero and counts data rows only.
    fn write_row(
        &self,
        options: &ExportOptions<'_>,
        index: usize,
        row: &[Cell],
        out: &mut dyn Write,
    ) -> io::Result<()>;

    fn finish(&self, _out: &mut dyn Write) -> io::Result<()> {
        Ok(())
    }
}

pub trait Importer: Send + Sync {
    /// Set columns once, then check `sink.is_full()` before reading each row.
    fn import(&self, input: &mut dyn BufRead, sink: &mut ImportSink<'_>) -> io::Result<()>;
}

#[derive(Debug, PartialEq, Eq)]
pub struct ImportReport {
    pub columns: Vec<String>,
    pub rows: usize,
}

type Callback<'a> = dyn FnMut(&[String], Row) -> io::Result<()> + 'a;

/// Shared validation and backpressure for built-in and third-party parsers.
pub struct ImportSink<'a> {
    columns: Option<Vec<String>>,
    rows: usize,
    limit: Option<usize>,
    callback: &'a mut Callback<'a>,
}

impl ImportSink<'_> {
    pub fn set_columns(&mut self, columns: Vec<String>) -> io::Result<()> {
        if self.columns.is_some() {
            return Err(invalid("duplicate header"));
        }
        self.columns = Some(columns);
        Ok(())
    }

    pub fn is_full(&self) -> bool {
        self.limit == Some(self.rows)
    }

    pub fn push(&mut self, row: Row) -> io::Result<()> {
        if self.is_full() {
            return Err(invalid("row limit exceeded"));
        }
        let columns = self
            .columns
            .as_deref()
            .ok_or_else(|| invalid("missing header"))?;
        check_width(columns, &row, self.rows)?;
        (self.callback)(columns, row)?;
        self.rows += 1;
        Ok(())
    }
}

pub struct Registry {
    exporters: HashMap<String, Box<dyn Exporter>>,
    importers: HashMap<String, Box<dyn Importer>>,
}

impl Default for Registry {
    fn default() -> Self {
        let mut registry = Self::empty();
        registry.register_exporter("csv", Csv);
        registry.register_exporter("json", Json);
        registry.register_exporter("sql", Sql::Standard);
        registry.register_exporter("xml", Xml);
        registry.register_exporter("xlsx", Xlsx);
        registry.register_importer("csv", Csv);
        registry.register_importer("json", Json);
        registry.register_importer("xlsx", Xlsx);
        registry
    }
}

impl Registry {
    pub fn empty() -> Self {
        Self {
            exporters: HashMap::new(),
            importers: HashMap::new(),
        }
    }

    /// Replaces the previous strategy for this format and direction, if any.
    pub fn register_exporter(&mut self, format: &str, exporter: impl Exporter + 'static) {
        self.exporters.insert(key(format), Box::new(exporter));
    }

    pub fn register_importer(&mut self, format: &str, importer: impl Importer + 'static) {
        self.importers.insert(key(format), Box::new(importer));
    }

    /// Accepts both borrowed Grid rows and lazy iterators of owned rows.
    pub fn export<R: AsRef<[Cell]>>(
        &self,
        format: &str,
        options: &ExportOptions<'_>,
        rows: impl IntoIterator<Item = R>,
        out: &mut dyn Write,
    ) -> io::Result<usize> {
        self.try_export(format, options, rows.into_iter().map(Ok), out)
    }

    /// Propagates a fallible row source's first error without finishing the file.
    pub fn try_export<R: AsRef<[Cell]>>(
        &self,
        format: &str,
        options: &ExportOptions<'_>,
        rows: impl IntoIterator<Item = io::Result<R>>,
        out: &mut dyn Write,
    ) -> io::Result<usize> {
        let exporter = self.exporters.get(&key(format)).ok_or_else(unsupported)?;
        exporter.begin(options, out)?;
        let mut count = 0;
        for row in rows.into_iter().take(options.limit.unwrap_or(usize::MAX)) {
            let row = row?;
            let cells = row.as_ref();
            check_width(options.columns, cells, count)?;
            exporter.write_row(options, count, cells, out)?;
            count += 1;
        }
        exporter.finish(out)?;
        Ok(count)
    }

    /// Stops at the limit without validating the remaining input. Callback errors
    /// abort immediately. Previously delivered rows are not rolled back.
    pub fn import(
        &self,
        format: &str,
        input: &mut dyn BufRead,
        limit: Option<usize>,
        mut on_row: impl FnMut(&[String], Row) -> io::Result<()>,
    ) -> io::Result<ImportReport> {
        let importer = self.importers.get(&key(format)).ok_or_else(unsupported)?;
        let mut sink = ImportSink {
            columns: None,
            rows: 0,
            limit,
            callback: &mut on_row,
        };
        importer.import(input, &mut sink)?;
        Ok(ImportReport {
            columns: sink.columns.ok_or_else(|| invalid("missing header"))?,
            rows: sink.rows,
        })
    }
}

fn key(format: &str) -> String {
    format.trim().trim_start_matches('.').to_ascii_lowercase()
}

fn unsupported() -> io::Error {
    io::Error::new(ErrorKind::Unsupported, "unsupported format or direction")
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message)
}

fn check_width(columns: &[String], row: &[Cell], index: usize) -> io::Result<()> {
    if row.len() != columns.len() {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            format!(
                "row {}: expected {} cells, got {}",
                index + 1,
                columns.len(),
                row.len()
            ),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
