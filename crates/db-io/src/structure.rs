//! Exchange one table's metadata through the existing format strategies.
//! [headers()], [column()] and [index()] are the original unchecked eight-field
//! builders. Use [Structure] for checked import and export. Index definitions,
//! types and default text are data only, never executed as SQL.
//!
//! The extended layout appends `has_default` and `default`. A column with
//! `has_default=true` distinguishes a NULL cell from empty or literal text.
//! When false the value must be NULL. Indexes leave both fields NULL.
//! A valid header alone represents an empty structure. Indexes require columns.
//! Column and index names are compared verbatim in separate namespaces.
//!
//! ```
//! use db_io::{structure::{self, Structure}, Registry};
//! let table = Structure::from_rows(&structure::headers(), [
//!     structure::column("id", "integer", false, 2, true),
//!     structure::column("tenant", "text", false, 1, false),
//!     structure::index("by_id", true, "tenant, id"),
//! ])?;
//! let registry = Registry::default();
//! let mut bytes = Vec::new();
//! table.export(&registry, "json", None, &mut bytes)?;
//! let decoded = Structure::import(&registry, "json", &mut bytes.as_slice())?;
//! assert_eq!(decoded.keys()[0].name, "tenant");
//! assert_eq!(decoded, table);
//! # Ok::<(), std::io::Error>(())
//! ```

use crate::{check_width, Cell, ExportOptions, Registry, Row, SqlOptions, SqlType};
use std::collections::HashMap;
use std::io::{self, BufRead, ErrorKind, Read, Write};

const FIELDS: [&str; 8] = [
    "kind", "name", "data_type", "nullable", "pk", "read_only", "unique", "definition",
];
const DEFAULT_FIELDS: [&str; 2] = ["has_default", "default"];

/// Maximum number of column records, independent of the format's row width.
pub const MAX_COLUMNS: usize = 16_384;
/// Maximum number of index records, counted separately from columns.
pub const MAX_INDEXES: usize = 16_384;
/// UTF-8 bytes per column or index name. Never truncate a name.
pub const MAX_IDENTIFIER_BYTES: usize = 256;
/// Aggregate UTF-8 payload in names, types, default text and index definitions.
pub const MAX_TEXT_BYTES: usize = 16 * 1024 * 1024;

pub fn headers() -> [String; 8] {
    FIELDS.map(String::from)
}

/// Preserve the one-based primary-key position, including zero for non-key columns.
pub fn column(name: &str, data_type: &str, nullable: bool, pk: usize, read_only: bool) -> Row {
    vec![
        Some("column".into()),
        Some(name.into()),
        Some(data_type.into()),
        Some(nullable.to_string()),
        Some(pk.to_string()),
        Some(read_only.to_string()),
        None,
        None,
    ]
}

pub fn index(name: &str, unique: bool, definition: &str) -> Row {
    vec![
        Some("index".into()),
        Some(name.into()),
        None,
        None,
        None,
        None,
        Some(unique.to_string()),
        Some(definition.into()),
    ]
}

/// The source catalog may omit default metadata altogether.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DefaultValue {
    Null,
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    /// Native catalog text, including an empty string for an undeclared type.
    /// Preserve spelling and whitespace. Only TAB, CR and LF may be controls.
    pub data_type: String,
    pub nullable: bool,
    /// Zero for non-key columns, otherwise a one-based key position.
    pub pk: usize,
    pub read_only: bool,
    /// None means unspecified. An explicit NULL is Some(DefaultValue::Null).
    pub default: Option<DefaultValue>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Index {
    pub name: String,
    pub unique: bool,
    pub definition: String,
}

/// Catalog order is independent of primary-key order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Structure {
    pub columns: Vec<Column>,
    pub indexes: Vec<Index>,
}

impl Structure {
    /// Return the key columns in primary-key order without reordering the table.
    pub fn keys(&self) -> Vec<&Column> {
        let mut keys: Vec<_> = self.columns.iter().filter(|c| c.pk != 0).collect();
        keys.sort_by_key(|c| c.pk);
        keys
    }

    /// Decode existing metadata rows. Positions in errors count data rows from one.
    pub fn from_rows(names: &[String], rows: impl IntoIterator<Item = Row>) -> io::Result<Self> {
        check_header(names)?;
        let mut decoder = Decoder::default();
        for row in rows {
            check_width(names, &row, decoder.len())?;
            decoder.push(row)?;
        }
        decoder.finish()
    }

    /// Read the complete input. A row limit would silently accept a partial schema.
    pub fn import(
        registry: &Registry,
        format: &str,
        input: &mut dyn BufRead,
    ) -> io::Result<Self> {
        let mut decoder = Decoder::default();
        // Take tracks bytes consumed through both Read and BufRead. Some
        // strategies provide no location of their own on a syntax error.
        let mut counted = Read::take(input, u64::MAX);
        let mut rejected = None;
        let result = registry.import(format, &mut counted, None, |names, row| {
            // An importer can catch a callback error and continue. Never resume
            // a failed decoder or return the rows that happened to pass.
            if rejected.is_none() {
                rejected = decoder.push_imported(names, row).err();
            }
            match &rejected {
                Some(err) => Err(io::Error::new(err.kind(), err.to_string())),
                None => Ok(()),
            }
        });
        let result = result.and_then(|report| rejected.map_or(Ok(report), Err));
        let report = result.map_err(|err| {
            if err.kind() != ErrorKind::InvalidData {
                return err;
            }
            let consumed = u64::MAX - counted.limit();
            io::Error::new(err.kind(), format!("{err} (consumed {consumed} bytes)"))
        })?;
        if report.rows == 0 {
            check_header(&report.columns)?;
        }
        decoder.finish()
    }

    /// Validate the whole schema before starting the exporter. Pass a SQL target
    /// for INSERT scripts. Columns precede indexes, preserving order within each.
    /// Only tables with explicit defaults need two extra fields.
    /// SQL requires at least one record. Keep text fields as SQL text to avoid
    /// converting a literal such as "0" into a boolean.
    pub fn export(
        &self,
        registry: &Registry,
        format: &str,
        sql: Option<SqlOptions<'_>>,
        out: &mut dyn Write,
    ) -> io::Result<usize> {
        let mut checks = Checks::default();
        for (i, c) in self.columns.iter().enumerate() {
            checks.column(i + 1, c)?;
        }
        for (i, idx) in self.indexes.iter().enumerate() {
            checks.index(self.columns.len() + i + 1, idx)?;
        }
        checks.finish()?;

        let extended = self.columns.iter().any(|c| c.default.is_some());
        let mut names = Vec::from(headers());
        if extended {
            names.extend(DEFAULT_FIELDS.map(String::from));
        }
        if let Some(target) = sql {
            self.check_sql(&names, target)?;
        }
        let mut options = ExportOptions::new(&names);
        options.sql = sql;
        let columns = self.columns.iter().map(|c| {
            let mut row = column(&c.name, &c.data_type, c.nullable, c.pk, c.read_only);
            if extended {
                row.push(Some(c.default.is_some().to_string()));
                row.push(match &c.default {
                    Some(DefaultValue::Text(value)) => Some(value.clone()),
                    _ => None,
                });
            }
            row
        });
        let indexes = self.indexes.iter().map(|idx| {
            let mut row = index(&idx.name, idx.unique, &idx.definition);
            row.resize(names.len(), None);
            row
        });
        registry.export(format, &options, columns.chain(indexes), out)
    }

    fn check_sql(&self, names: &[String], target: SqlOptions<'_>) -> io::Result<()> {
        if self.columns.is_empty() {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "SQL INSERT cannot preserve a header without structure records",
            ));
        }
        for (name, ty) in names.iter().zip(target.types) {
            match (name.as_str(), ty) {
                (_, SqlType::Text) | ("pk", SqlType::Number) => {}
                ("nullable" | "read_only" | "unique" | "has_default", SqlType::Boolean) => {}
                _ => {
                    return Err(io::Error::new(
                        ErrorKind::InvalidInput,
                        format!("incompatible SQL type for structure field {name}"),
                    ));
                }
            }
        }
        Ok(())
    }
}

fn error(message: impl std::fmt::Display) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, format!("structure {message}"))
}

fn at(row: usize, field: &str, reason: impl std::fmt::Display) -> io::Error {
    error(format_args!("row {row}, field {field}: {reason}"))
}

fn check_header(names: &[String]) -> io::Result<()> {
    let expected = FIELDS.into_iter().chain(DEFAULT_FIELDS);
    if names.len() != FIELDS.len() && names.len() != FIELDS.len() + DEFAULT_FIELDS.len() {
        // Point to the first divergence, even if a missing field shifted
        // later names. Never echo an untrusted header in the diagnostic.
        let mismatch = expected
            .enumerate()
            .find(|(i, field)| names.get(*i).map(String::as_str) != Some(*field));
        let detail = match mismatch {
            Some((i, field)) => format!("field {}: expected {field}", i + 1),
            None => format!("unexpected field {}", FIELDS.len() + DEFAULT_FIELDS.len() + 1),
        };
        return Err(error(format_args!(
            "header: expected 8 or 10 fields, got {} ({detail})", names.len()
        )));
    }
    for (i, (actual, field)) in names.iter().zip(expected).enumerate() {
        if actual != field {
            return Err(error(format_args!("header field {}: expected {field}", i + 1)));
        }
    }
    Ok(())
}

// A structure represents a single catalog object. Unlike result-set labels,
// names must be unique within each namespace. No dialect-specific case folding.
#[derive(Default)]
struct Checks {
    columns: HashMap<String, usize>,
    indexes: HashMap<String, usize>,
    key_rows: HashMap<usize, usize>,
    text_bytes: usize,
}

impl Checks {
    fn name(
        row: usize,
        name: &str,
        names: &mut HashMap<String, usize>,
        kind: &str,
        limit: usize,
    ) -> io::Result<()> {
        if names.len() >= limit {
            return Err(at(row, "kind", format_args!("{kind} limit {limit} exceeded")));
        }
        if name.len() > MAX_IDENTIFIER_BYTES {
            return Err(at(row, "name", format_args!("exceeds {MAX_IDENTIFIER_BYTES} UTF-8 bytes")));
        }
        if name.trim().is_empty() || name.contains('\0') {
            return Err(at(row, "name", "blank or NUL-containing identifier"));
        }
        if let Some(previous) = names.insert(name.to_owned(), row) {
            return Err(at(row, "name", format_args!("duplicate {kind} name from row {previous}")));
        }
        Ok(())
    }

    fn charge(&mut self, row: usize, field: &str, text: &str) -> io::Result<()> {
        if text.len() > MAX_TEXT_BYTES - self.text_bytes {
            return Err(at(row, field, format_args!("text limit {MAX_TEXT_BYTES} bytes exceeded")));
        }
        self.text_bytes += text.len();
        Ok(())
    }

    fn column(&mut self, row: usize, c: &Column) -> io::Result<()> {
        Self::name(row, &c.name, &mut self.columns, "column", MAX_COLUMNS)?;
        self.charge(row, "name", &c.name)?;
        self.charge(row, "data_type", &c.data_type)?;
        // Check decoded text, including controls introduced by format escapes.
        // Do not parse dialect-specific type syntax or substitute a display type.
        let invalid_control = |&ch: &char| ch.is_control() && !matches!(ch, '\t' | '\r' | '\n');
        if let Some(ch) = c.data_type.chars().find(invalid_control) {
            return Err(at(
                row,
                "data_type",
                format_args!("unexpected control character U+{:04X}", ch as u32),
            ));
        }
        if let Some(DefaultValue::Text(value)) = &c.default {
            self.charge(row, "default", value)?;
        }
        if c.pk > MAX_COLUMNS {
            return Err(at(row, "pk", "position exceeds column limit"));
        }
        if c.pk != 0 {
            if let Some(previous) = self.key_rows.insert(c.pk, row) {
                return Err(at(row, "pk", format_args!("duplicate position from row {previous}")));
            }
        }
        Ok(())
    }

    fn index(&mut self, row: usize, idx: &Index) -> io::Result<()> {
        Self::name(row, &idx.name, &mut self.indexes, "index", MAX_INDEXES)?;
        self.charge(row, "name", &idx.name)?;
        self.charge(row, "definition", &idx.definition)
    }

    fn finish(self) -> io::Result<()> {
        if self.columns.is_empty() && !self.indexes.is_empty() {
            return Err(at(1, "kind", "index without columns"));
        }
        // K distinct positive positions are contiguous iff none exceeds K.
        // Never allocate a vector sized by a position from the input.
        let count = self.key_rows.len();
        let out_of_range = self.key_rows.iter()
            .filter_map(|(&pk, &row)| (pk > count).then_some(row))
            .min();
        if let Some(row) = out_of_range {
            return Err(at(row, "pk", format_args!("expected contiguous positions 1..={count}")));
        }
        Ok(())
    }
}

#[derive(Default)]
struct Decoder {
    table: Structure,
    checks: Checks,
}

impl Decoder {
    fn len(&self) -> usize {
        self.table.columns.len() + self.table.indexes.len()
    }

    fn push_imported(&mut self, names: &[String], row: Row) -> io::Result<()> {
        if self.len() == 0 {
            check_header(names)?;
        }
        // ImportSink already checked the width against this header.
        self.push(row)
    }

    // Both entry points verify the header and row width before indexing.
    fn push(&mut self, mut row: Row) -> io::Result<()> {
        let n = self.len() + 1;
        let required = |field| at(n, field, "unexpected NULL");
        let boolean = |field, value: &Cell| match value.as_deref() {
            Some("true") => Ok(true),
            Some("false") => Ok(false),
            _ => Err(at(n, field, "expected true or false")),
        };
        let reserved = |field, value: &Cell| {
            if value.is_some() {
                Err(at(n, field, "expected NULL"))
            } else {
                Ok(())
            }
        };
        match row[0].as_deref() {
            Some("column") => {
                let bad_pk = || at(n, "pk", "expected a non-negative decimal position");
                let pk = row[4].as_deref().ok_or_else(bad_pk)?;
                if pk.starts_with('+') || (pk.len() > 1 && pk.starts_with('0')) {
                    return Err(bad_pk());
                }
                let pk = pk.parse::<usize>().map_err(|_| bad_pk())?;
                reserved("unique", &row[6])?;
                reserved("definition", &row[7])?;
                let default = if row.len() == FIELDS.len() {
                    None
                } else if boolean("has_default", &row[8])? {
                    Some(match row[9].take() {
                        Some(text) => DefaultValue::Text(text),
                        None => DefaultValue::Null,
                    })
                } else {
                    reserved("default", &row[9])?;
                    None
                };
                let c = Column {
                    name: row[1].take().ok_or_else(|| required("name"))?,
                    data_type: row[2].take().ok_or_else(|| required("data_type"))?,
                    nullable: boolean("nullable", &row[3])?,
                    pk,
                    read_only: boolean("read_only", &row[5])?,
                    default,
                };
                self.checks.column(n, &c)?;
                self.table.columns.push(c);
            }
            Some("index") => {
                for i in 2..=5 {
                    reserved(FIELDS[i], &row[i])?;
                }
                if row.len() > FIELDS.len() {
                    reserved("has_default", &row[8])?;
                    reserved("default", &row[9])?;
                }
                let idx = Index {
                    name: row[1].take().ok_or_else(|| required("name"))?,
                    unique: boolean("unique", &row[6])?,
                    definition: row[7].take().ok_or_else(|| required("definition"))?,
                };
                self.checks.index(n, &idx)?;
                self.table.indexes.push(idx);
            }
            _ => return Err(at(n, "kind", "expected column or index")),
        }
        Ok(())
    }

    fn finish(self) -> io::Result<Structure> {
        self.checks.finish()?;
        Ok(self.table)
    }
}
