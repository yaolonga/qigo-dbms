use crate::{invalid, Cell, ExportOptions, Exporter, ImportSink, Importer, Row};
use std::collections::{hash_map::Entry, HashMap};
use std::fmt::Write as _;
use std::io::{self, BufRead, Write};

/// UTF-8 XML 1.0 tables. The default exporter uses positional `cell` elements.
/// Register the importer explicitly. Both exporters preserve the original header.
/// Export uses character references for CR, DEL and C1 controls so checked
/// text import can recover these values without accepting raw DEL or C1.
/// Both layouts write at most 8192 bytes per request, including generated tags.
/// Import accepts only the five predefined entities and numeric character
/// references. DTDs and namespace bindings are rejected. CDATA is literal.
/// The first EOF ends the import, even when the document is incomplete.
///
/// ```
/// use db_io::{ExportOptions, Registry, Xml};
/// let mut registry = Registry::default();
/// registry.register_importer("xml", Xml);
/// registry.register_exporter("xml", Xml::named());
/// let columns = ["9 id".into(), "9 id".into()];
/// let rows = [[Some("001".into()), None]];
/// let mut bytes = Vec::new();
/// registry.export("xml", &ExportOptions::new(&columns), &rows, &mut bytes)?;
/// let report = registry.import("xml", &mut bytes.as_slice(), None, |names, row| {
///     assert_eq!(names, columns);
///     assert_eq!(row, rows[0]);
///     Ok(())
/// })?;
/// assert_eq!(report.rows, 1);
/// # Ok::<(), std::io::Error>(())
/// ```
pub struct Xml;

#[derive(Clone, Copy)]
struct LimitedXml {
    max_columns: usize,
    max_value_bytes: usize,
    max_record_bytes: usize,
    max_input_bytes: u64,
    named: bool,
}

impl Xml {
    /// Default import bounds, independent of the registry's data row limit.
    pub const DEFAULT_MAX_COLUMNS: usize = 16_384;
    /// Decoded UTF-8 bytes in one column name or value, in either direction.
    pub const DEFAULT_MAX_VALUE_BYTES: usize = 8 * 1024 * 1024;
    /// Decoded UTF-8 bytes in the header or any single row, in either direction.
    pub const DEFAULT_MAX_RECORD_BYTES: usize = 16 * 1024 * 1024;
    /// Raw bytes consumed during import, including comments and markup.
    pub const DEFAULT_MAX_INPUT_BYTES: u64 = 256 * 1024 * 1024;

    const DEFAULT: LimitedXml = LimitedXml {
        max_columns: Self::DEFAULT_MAX_COLUMNS,
        max_value_bytes: Self::DEFAULT_MAX_VALUE_BYTES,
        max_record_bytes: Self::DEFAULT_MAX_RECORD_BYTES,
        max_input_bytes: Self::DEFAULT_MAX_INPUT_BYTES,
        named: false,
    };

    // Historically the default exporters allow wider tables than the importer.
    const EXPORT: LimitedXml = LimitedXml { max_columns: usize::MAX, ..Self::DEFAULT };

    /// Use one unique element name per column, e.g. `c1_9_id` and `c2_9_id`.
    pub fn named() -> impl Exporter {
        LimitedXml { named: true, ..Self::EXPORT }
    }

    /// Reject wider headers or rows, including the first inferred record.
    pub fn with_column_limit(max_columns: usize) -> impl Importer {
        LimitedXml { max_columns, ..Self::DEFAULT }
    }

    /// Set inclusive limits for positional export and either import layout.
    /// Count decoded UTF-8 bytes per name/value and separately per header/row.
    /// If both limits are crossed, report the smaller remaining allowance
    /// (the name/value limit on a tie).
    /// Export checks columns in order, validating XML characters through
    /// the first scalar that would cross a byte limit, just like literal input.
    /// Inferred column names have their own header budget. NULL costs zero.
    /// The raw input limit includes markup, comments and the optional BOM.
    ///
    /// ```
    /// use db_io::{ExportOptions, Registry, Xml};
    /// let xml = Xml::with_limits(2, 3, 4);
    /// let mut registry = Registry::empty();
    /// registry.register_importer("xml", xml);
    /// registry.register_exporter("xml", xml);
    /// let names = ["名".into(), "&".into()];
    /// let rows = [[Some("甲".into()), None]];
    /// let mut bytes = Vec::new();
    /// registry.export("xml", &ExportOptions::new(&names), &rows, &mut bytes)?;
    /// registry.import("xml", &mut bytes.as_slice(), None, |columns, row| {
    ///     assert_eq!(columns, names);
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
        LimitedXml { max_columns, max_value_bytes, max_record_bytes, ..Self::DEFAULT }
    }

    /// As in [`Xml::with_limits`], with a custom byte limit on the consumed
    /// document. A row limit still stops parsing before the unread suffix.
    pub fn with_import_limits(
        max_columns: usize,
        max_value_bytes: usize,
        max_record_bytes: usize,
        max_input_bytes: u64,
    ) -> impl Importer {
        LimitedXml { max_columns, max_value_bytes, max_record_bytes, max_input_bytes, named: false }
    }

    /// Apply the same decoded limits to named export. Generated tags are markup.
    pub fn named_with_limits(
        max_columns: usize,
        max_value_bytes: usize,
        max_record_bytes: usize,
    ) -> impl Exporter {
        LimitedXml { max_columns, max_value_bytes, max_record_bytes, named: true, ..Self::DEFAULT }
    }
}

struct Budget {
    max_value: usize,
    remaining: usize,
    value_error: &'static str,
}

impl Budget {
    // Bound reserved XML syntax even when data limits have been raised.
    fn syntax(max_value: usize, value_error: &'static str) -> Self {
        Self { max_value, remaining: usize::MAX, value_error }
    }

    fn remaining_after(&self, used: usize, bytes: usize) -> io::Result<usize> {
        // A whole field on export and a single decoded scalar on import can
        // cross both limits at once. Report the first exhausted allowance.
        let value_left = self.max_value.saturating_sub(used);
        if bytes > value_left.min(self.remaining) {
            return Err(invalid(if value_left <= self.remaining {
                self.value_error
            } else {
                "XML record byte limit exceeded"
            }));
        }
        Ok(self.remaining - bytes)
    }

    fn take(&mut self, used: usize, bytes: usize) -> io::Result<()> {
        self.remaining = self.remaining_after(used, bytes)?;
        Ok(())
    }

    fn push(&mut self, text: &mut String, ch: char) -> io::Result<()> {
        self.take(text.len(), ch.len_utf8())?;
        text.push(ch);
        Ok(())
    }
}

impl LimitedXml {
    fn budget(&self) -> Budget {
        Budget {
            max_value: self.max_value_bytes,
            remaining: self.max_record_bytes,
            value_error: "XML value byte limit exceeded",
        }
    }

    fn check_record<'a>(
        &self,
        fields: impl Iterator<Item = Option<&'a str>>,
    ) -> io::Result<()> {
        let mut budget = self.budget();
        for (i, field) in fields.enumerate() {
            if i >= self.max_columns {
                return Err(invalid("XML column limit exceeded"));
            }
            let Some(value) = field else { continue };
            // A literal is validated before charging its UTF-8 width on import.
            // Include that scalar, but never scan the rest of an overlong field.
            let room = budget.max_value.min(budget.remaining);
            let end = value.ceil_char_boundary(room.saturating_add(1));
            if !value[..end].chars().all(xml_char) {
                return Err(invalid("forbidden XML 1.0 character"));
            }
            budget.take(0, value.len())?;
        }
        Ok(())
    }
}

impl Exporter for Xml {
    fn begin(&self, options: &ExportOptions<'_>, out: &mut dyn Write) -> io::Result<()> {
        Self::EXPORT.begin(options, out)
    }

    fn write_row(
        &self,
        options: &ExportOptions<'_>,
        index: usize,
        row: &[Cell],
        out: &mut dyn Write,
    ) -> io::Result<()> {
        Self::EXPORT.write_row(options, index, row, out)
    }

    fn finish(&self, out: &mut dyn Write) -> io::Result<()> {
        Self::EXPORT.finish(out)
    }
}

impl Exporter for LimitedXml {
    fn begin(&self, options: &ExportOptions<'_>, out: &mut dyn Write) -> io::Result<()> {
        self.check_record(options.columns.iter().map(|name| Some(name.as_str())))?;
        header(options.columns, out)?;
        if self.named {
            out.write_all(b"<rows format=\"named\">\n")
        } else {
            out.write_all(b"<rows>\n")
        }
    }

    fn write_row(
        &self,
        options: &ExportOptions<'_>,
        _: usize,
        row: &[Cell],
        out: &mut dyn Write,
    ) -> io::Result<()> {
        if row.len() != options.columns.len() {
            return Err(invalid("XML row width differs from header"));
        }
        self.check_record(row.iter().map(Option::as_deref))?;
        write_cells(self.named.then_some(options.columns), row, out)
    }

    fn finish(&self, out: &mut dyn Write) -> io::Result<()> {
        out.write_all(b"</rows></table>\n")
    }
}

const CHUNK_BYTES: usize = 8192;

fn header(columns: &[String], out: &mut dyn Write) -> io::Result<()> {
    let mut writer = RecordWriter::new(out);
    writer.append("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<table><columns>")?;
    for name in columns {
        writer.append("<column>")?;
        writer.escaped(name)?;
        writer.append("</column>")?;
    }
    writer.append("</columns>")?;
    writer.drain()
}

// The ordinal prevents collisions even for duplicate labels or identical
// substitutions. Only the header is used to recover the original spelling.
fn element_name(name: &mut String, index: usize, label: &str) {
    name.clear();
    write!(name, "c{}_", index + 1).expect("writing to a String cannot fail");
    name.extend(label.chars().map(|ch| match ch {
        'A'..='Z' | 'a'..='z' | '0'..='9' | '_' | '-' | '.' | '\u{4e00}'..='\u{9fa5}' => ch,
        _ => '_',
    }));
}

fn write_cells(columns: Option<&[String]>, row: &[Cell], out: &mut dyn Write) -> io::Result<()> {
    let mut writer = RecordWriter::new(out);
    writer.append("<row>")?;
    let mut name = String::new();
    for (i, cell) in row.iter().enumerate() {
        let tag = if let Some(labels) = columns {
            element_name(&mut name, i, &labels[i]);
            name.as_str()
        } else {
            "cell"
        };
        writer.append("<")?;
        writer.append(tag)?;
        if let Some(value) = cell {
            writer.append(">")?;
            writer.escaped(value)?;
            writer.append("</")?;
            writer.append(tag)?;
            writer.append(">")?;
        } else {
            writer.append(" null=\"true\"/>")?;
        }
    }
    writer.append("</row>\n")?;
    writer.drain()
}

fn xml_char(ch: char) -> bool {
    matches!(ch, '\t' | '\n' | '\r' | ' '..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..)
}

fn write_chunks(out: &mut dyn Write, mut text: &str) -> io::Result<()> {
    while text.len() > CHUNK_BYTES {
        let (chunk, rest) = text.split_at(text.floor_char_boundary(CHUNK_BYTES));
        out.write_all(chunk.as_bytes())?;
        text = rest;
    }
    out.write_all(text.as_bytes())
}

// Batch markup and short fields together, but always drain before returning
// a completed header or row. Never flush the caller's writer or retry on drop.
struct RecordWriter<'a> {
    out: &'a mut dyn Write,
    pending: String,
}

impl<'a> RecordWriter<'a> {
    fn new(out: &'a mut dyn Write) -> Self {
        Self { out, pending: String::new() }
    }

    fn drain(&mut self) -> io::Result<()> {
        self.out.write_all(self.pending.as_bytes())?;
        self.pending.clear();
        Ok(())
    }

    fn append(&mut self, text: &str) -> io::Result<()> {
        if text.len() > CHUNK_BYTES - self.pending.len() {
            self.drain()?;
            if text.len() >= CHUNK_BYTES {
                return write_chunks(self.out, text);
            }
        }
        self.pending.push_str(text);
        Ok(())
    }

    fn escaped(&mut self, text: &str) -> io::Result<()> {
        let mut start = 0;
        for (i, ch) in text.char_indices() {
            let entity = match ch {
                '&' => Some("&amp;"),
                '<' => Some("&lt;"),
                '>' => Some("&gt;"),
                '"' => Some("&quot;"),
                '\'' => Some("&apos;"),
                // XML normalizes literal CR and CRLF to LF before parsing.
                '\r' | '\u{7f}'..='\u{9f}' => None,
                _ => continue,
            };
            self.append(&text[start..i])?;
            if let Some(entity) = entity {
                self.append(entity)?;
            } else {
                // The longest numeric replacement is "&#159;".
                if self.pending.len() > CHUNK_BYTES - 6 {
                    self.drain()?;
                }
                write!(self.pending, "&#{};", ch as u32).expect("writing to a String cannot fail");
            }
            start = i + ch.len_utf8();
        }
        self.append(&text[start..])
    }
}

impl Importer for Xml {
    fn import(&self, input: &mut dyn BufRead, sink: &mut ImportSink<'_>) -> io::Result<()> {
        Self::DEFAULT.import(input, sink)
    }
}

impl Importer for LimitedXml {
    fn import(&self, input: &mut dyn BufRead, sink: &mut ImportSink<'_>) -> io::Result<()> {
        let mut parser = Parser {
            input,
            limits: *self,
            remaining: self.max_input_bytes,
            eof: false,
        };
        if parser.peek()? == Some(0xef) {
            parser.expect(b"\xef\xbb\xbf")?;
        }
        parser.document(sink)
    }
}

// Fixed depth: table / rows / row / cell, or table / columns / column.
// Match fixed and previously inferred names in place. Only the initial
// header and the current record need storage proportional to their data.
struct Parser<'a> {
    input: &'a mut dyn BufRead,
    limits: LimitedXml,
    remaining: u64,
    eof: bool,
}

enum Layout {
    Infer,
    Positional(usize),
    Children(Vec<String>),
    Attributes(HashMap<String, usize>),
}

impl Parser<'_> {
    fn document(&mut self, sink: &mut ImportSink<'_>) -> io::Result<()> {
        if !self.markup(true)? {
            return Err(invalid("unexpected end of XML before root"));
        }
        let table = self.peek()? == Some(b't');
        let mut layout = if table {
            self.expect(b"table")?;
            if self.end_tag()? {
                return Err(invalid("missing XML table header"));
            }
            let columns = self.columns()?;
            if !self.child("table")? {
                return Err(invalid("missing XML rows"));
            }
            self.expect(b"rows")?;
            let layout = if self.has_attribute()? {
                self.expect(b"format")?;
                self.keyword(&["named"], "unknown XML rows format")?;
                let mut tags = Vec::with_capacity(columns.len());
                for (i, label) in columns.iter().enumerate() {
                    let mut tag = String::new();
                    element_name(&mut tag, i, label);
                    tags.push(tag);
                }
                Layout::Children(tags)
            } else {
                Layout::Positional(columns.len())
            };
            sink.set_columns(columns)?;
            layout
        } else {
            self.expect(b"rows")?;
            Layout::Infer
        };

        let empty = self.end_tag()?;
        while !empty && !sink.is_full() && self.child("rows")? {
            self.expect(b"row")?;
            let values = if self.has_attribute()? {
                self.attributes(&mut layout, sink)?
            } else {
                self.children(&mut layout, sink)?
            };
            sink.push(values)?;
        }
        if matches!(layout, Layout::Infer) {
            sink.set_columns(Vec::new())?;
        }
        if sink.is_full() {
            return Ok(());
        }
        if table && self.child("table")? {
            return Err(invalid("unexpected XML element after rows"));
        }
        if self.markup(false)? {
            return Err(invalid("trailing data after XML root"));
        }
        Ok(())
    }

    fn columns(&mut self) -> io::Result<Vec<String>> {
        if !self.child("table")? {
            return Err(invalid("missing XML columns"));
        }
        self.expect(b"columns")?;
        let empty = self.end_tag()?;
        let mut columns = Vec::new();
        let mut budget = self.limits.budget();
        while !empty && self.child("columns")? {
            self.expect(b"column")?;
            let opened = self.eat(b'>')?;
            self.check_column(columns.len())?;
            let empty = !opened && self.end_tag()?;
            columns.push(self.text("column", empty, &mut budget)?);
        }
        Ok(columns)
    }

    fn check_column(&self, index: usize) -> io::Result<()> {
        if index >= self.limits.max_columns {
            return Err(invalid("XML column limit exceeded"));
        }
        Ok(())
    }

    fn children(&mut self, layout: &mut Layout, sink: &mut ImportSink<'_>) -> io::Result<Row> {
        if matches!(layout, Layout::Attributes(_)) {
            return Err(invalid("expected XML row attributes"));
        }
        let empty = self.end_tag()?;
        let mut names = Vec::new();
        let mut name_budget = self.limits.budget();
        let mut values = self.limits.budget();
        let mut row = Vec::new();
        while !empty && self.child("row")? {
            let i = row.len();
            let name = match &*layout {
                Layout::Infer => {
                    names.push(self.name(&mut name_budget)?);
                    names[i].as_str()
                }
                Layout::Positional(_) => {
                    self.expect(b"cell")?;
                    "cell"
                }
                Layout::Children(tags) => {
                    let tag = tags.get(i).ok_or_else(|| invalid("extra XML cell"))?;
                    self.expect(tag.as_bytes())?;
                    tag.as_str()
                }
                Layout::Attributes(_) => unreachable!(),
            };
            // Finish a plain opening tag, but check width before scanning
            // whitespace or a null attribute with a padded reference.
            let opened = self.eat(b'>')?;
            self.check_column(i)?;
            if matches!(&*layout, Layout::Positional(width) if i >= *width) {
                return Err(invalid("extra XML cell"));
            }
            let null = if !opened && self.has_attribute()? {
                self.expect(b"null")?;
                self.keyword(&["true", "false"], "invalid XML cell attribute")? == "true"
            } else {
                false
            };
            let empty = !opened && self.end_tag()?;
            if null {
                // Comments and empty CDATA are allowed, but no character data.
                let mut no_text = Budget::syntax(0, "XML NULL cell contains text");
                self.text(name, empty, &mut no_text)?;
                row.push(None);
            } else {
                row.push(Some(self.text(name, empty, &mut values)?));
            }
        }
        if matches!(layout, Layout::Infer) {
            *layout = Layout::Children(names.clone());
            sink.set_columns(names)?;
        }
        Ok(row)
    }

    // Check a key before consuming its value, including on the first row.
    // A missing attribute cannot stand for NULL. Empty text still occupies a slot.
    fn attributes(&mut self, layout: &mut Layout, sink: &mut ImportSink<'_>) -> io::Result<Row> {
        let mut names = Vec::new();
        let mut positions = HashMap::new();
        let mut cells = match layout {
            Layout::Infer => Vec::new(),
            Layout::Attributes(map) => vec![None; map.len()],
            _ => return Err(invalid("unexpected XML row attributes")),
        };
        let mut keys = self.limits.budget();
        let mut values = self.limits.budget();
        let mut count = 0;
        loop {
            self.check_column(count)?;
            // Once every inferred slot is filled, no further key can fit.
            // Leave even a partial or very long excess name unread.
            if matches!(layout, Layout::Attributes(_)) && count == cells.len() {
                return Err(invalid("extra XML attribute"));
            }
            let key = self.name(&mut keys)?;
            if key == "xmlns" {
                return Err(invalid("XML namespaces are unsupported"));
            }
            let index = if let Layout::Attributes(map) = layout {
                *map.get(&key).ok_or_else(|| invalid("unknown XML attribute"))?
            } else {
                let Entry::Vacant(entry) = positions.entry(key) else {
                    return Err(invalid("duplicate XML attribute"));
                };
                names.push(entry.key().clone());
                entry.insert(count);
                cells.push(None);
                count
            };
            if cells[index].is_some() {
                return Err(invalid("duplicate XML attribute"));
            }
            cells[index] = Some(self.attribute(&mut values, false)?);
            count += 1;
            if !self.has_attribute()? {
                break;
            }
        }
        if count != cells.len() {
            return Err(invalid("missing XML attribute"));
        }
        if !self.end_tag()? && self.child("row")? {
            return Err(invalid("cannot mix XML row attributes and child elements"));
        }
        if matches!(layout, Layout::Infer) {
            *layout = Layout::Attributes(positions);
            sink.set_columns(names)?;
        }
        Ok(cells)
    }
}

// Markup is consumed only on demand. In particular, reading a closing tag
// never peeks beyond '>', so a limit or a failed callback leaves the suffix.
impl Parser<'_> {
    // All scans share one raw limit and the same first EOF. At the exact
    // limit distinguish true EOF from hidden input or a transport error.
    fn buffer(&mut self) -> io::Result<&[u8]> {
        if self.eof {
            return Ok(&[]);
        }
        let buf = self.input.fill_buf()?;
        self.eof = buf.is_empty();
        if self.remaining == 0 && !self.eof {
            return Err(invalid("XML input byte limit exceeded"));
        }
        let raw = usize::try_from(self.remaining).unwrap_or(usize::MAX);
        Ok(&buf[..buf.len().min(raw)])
    }

    fn peek(&mut self) -> io::Result<Option<u8>> {
        Ok(self.buffer()?.first().copied())
    }

    fn advance(&mut self, count: usize) {
        self.input.consume(count);
        self.remaining -= count as u64;
    }

    // Use peek() where the document may end. When matching a token we need
    // another byte even if it is a different one. Preserve reader errors.
    fn required(&mut self) -> io::Result<u8> {
        self.peek()?.ok_or_else(|| invalid("unexpected end of XML"))
    }

    fn eat(&mut self, byte: u8) -> io::Result<bool> {
        if self.required()? != byte {
            return Ok(false);
        }
        self.advance(1);
        Ok(true)
    }

    fn byte(&mut self) -> io::Result<u8> {
        let byte = self.required()?;
        self.advance(1);
        Ok(byte)
    }

    fn expect(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.expect_bytes(bytes, "malformed XML markup")
    }

    fn expect_bytes(&mut self, mut bytes: &[u8], error: &'static str) -> io::Result<()> {
        while !bytes.is_empty() {
            let buf = self.buffer()?;
            if buf.is_empty() {
                return Err(invalid("unexpected end of XML"));
            }
            let n = bytes.len().min(buf.len());
            if buf[..n] != bytes[..n] {
                // Even for a long generated tag, leave the mismatch unread.
                let matched = buf.iter().zip(bytes).take_while(|(a, b)| a == b).count();
                if matched != 0 {
                    self.advance(matched);
                }
                return Err(invalid(error));
            }
            self.advance(n);
            bytes = &bytes[n..];
        }
        Ok(())
    }

    fn skip_while(&mut self, accept: impl Fn(u8) -> bool) -> io::Result<bool> {
        let start = self.remaining;
        loop {
            let buf = self.buffer()?;
            let n = buf.iter().take_while(|&&b| accept(b)).count();
            if n == 0 {
                break;
            }
            let full = n == buf.len();
            self.advance(n);
            if !full {
                break;
            }
        }
        Ok(self.remaining != start)
    }

    fn space(&mut self) -> io::Result<bool> {
        self.skip_while(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
    }

    // Skip whitespace and comments. Return just after '<', or false at EOF.
    fn markup(&mut self, mut first: bool) -> io::Result<bool> {
        loop {
            if self.space()? {
                first = false;
            }
            if self.peek()?.is_none() {
                return Ok(false);
            }
            self.expect(b"<")?;
            if first && self.eat(b'?')? {
                self.declaration()?;
            } else if self.eat(b'!')? {
                self.comment()?;
            } else {
                return Ok(true);
            }
            first = false;
        }
    }

    fn declaration(&mut self) -> io::Result<()> {
        self.expect(b"xml")?;
        // The longest declaration key is "standalone". No entity expansion.
        let mut budget = Budget::syntax(10, "invalid XML declaration");
        let mut keys = Vec::new();
        while self.has_attribute()? {
            if keys.len() >= 3 {
                return Err(invalid("invalid XML declaration"));
            }
            let key = self.name(&mut budget)?;
            if keys.contains(&key) {
                return Err(invalid("duplicate XML attribute"));
            }
            // Reject a misplaced key before reading its assignment. Check a
            // complete value before looking for the next key or closing marker.
            let mut value = || self.attribute(&mut budget, true);
            match (keys.last().map(String::as_str), key.as_str()) {
                (None, "version") => {
                    if value()? != "1.0" {
                        return Err(invalid("expected XML version 1.0"));
                    }
                }
                (Some("version"), "encoding") => {
                    if !value()?.eq_ignore_ascii_case("utf-8") {
                        return Err(invalid("expected UTF-8 XML encoding"));
                    }
                }
                (Some("version" | "encoding"), "standalone") => {
                    if !matches!(value()?.as_str(), "yes" | "no") {
                        return Err(invalid("invalid XML declaration"));
                    }
                }
                _ => return Err(invalid("invalid XML declaration")),
            }
            keys.push(key);
        }
        self.expect(b"?>")?;
        if keys.is_empty() {
            return Err(invalid("expected XML version 1.0"));
        }
        Ok(())
    }

    fn comment(&mut self) -> io::Result<()> {
        // After "<!" never scan a DTD or its subset, even to skip it.
        self.expect_bytes(
            b"--",
            "unsupported XML declaration (including DTD) or misplaced CDATA",
        )?;
        loop {
            let n = plain_prefix(self.buffer()?, |ch| ch != '-' && xml_char(ch)).len();
            if n != 0 {
                self.advance(n);
                continue;
            }
            let byte = self.byte()?;
            if byte == b'-' && self.eat(b'-')? {
                return self.expect(b">");
            }
            self.literal(byte)?;
        }
    }

    // Leave the opening name for the caller, or consume the exact closing tag.
    fn child(&mut self, parent: &str) -> io::Result<bool> {
        if !self.markup(false)? {
            return Err(invalid("unexpected end of XML inside element"));
        }
        if self.eat(b'/')? {
            self.close(parent)?;
            return Ok(false);
        }
        Ok(true)
    }

    fn close(&mut self, name: &str) -> io::Result<()> {
        self.expect(name.as_bytes())?;
        self.space()?;
        self.expect(b">")
    }

    fn end_tag(&mut self) -> io::Result<bool> {
        self.space()?;
        let empty = self.eat(b'/')?;
        self.expect(b">")?;
        Ok(empty)
    }

    fn has_attribute(&mut self) -> io::Result<bool> {
        let separated = self.space()?;
        let next = self.required()?;
        Ok(separated && !matches!(next, b'/' | b'>' | b'?'))
    }

    fn name(&mut self, budget: &mut Budget) -> io::Result<String> {
        let mut name = String::new();
        loop {
            if !name.is_empty() {
                self.plain_run(&mut name, budget, name_char)?;
            }
            let byte = self.required()?;
            if byte == b':' {
                return Err(invalid("XML namespaces are unsupported"));
            }
            if byte.is_ascii() && !name_char(char::from(byte)) {
                break;
            }
            self.advance(1);
            let ch = self.literal(byte)?;
            if !name_char(ch) || (name.is_empty() && !name_start(ch)) {
                return Err(invalid("invalid XML name"));
            }
            budget.push(&mut name, ch)?;
        }
        if name.is_empty() {
            return Err(invalid("expected XML name"));
        }
        Ok(name)
    }

    // "named", "true" and "false" are syntax, independent of data limits.
    // Match decoded scalars as they arrive. No keyword is a prefix of another.
    fn keyword(&mut self, choices: &[&str], error: &'static str) -> io::Result<String> {
        let quote = self.attribute_quote()?;
        let mut budget = Budget::syntax(5, error);
        let mut value = String::new();
        loop {
            let byte = self.byte()?;
            let ch = if byte == b'&' {
                self.reference(&budget, value.len())?
            } else {
                self.literal(byte)?
            };
            budget.push(&mut value, ch)?;
            if !choices.iter().any(|word| word.starts_with(&value)) {
                return Err(invalid(error));
            }
            if choices.contains(&value.as_str()) {
                self.expect_bytes(&[quote], error)?;
                return Ok(value);
            }
        }
    }

    fn attribute_quote(&mut self) -> io::Result<u8> {
        self.space()?;
        self.expect(b"=")?;
        self.space()?;
        let quote = self.byte()?;
        if !matches!(quote, b'\'' | b'"') {
            return Err(invalid("expected quoted XML attribute"));
        }
        Ok(quote)
    }

    fn attribute(&mut self, budget: &mut Budget, declaration: bool) -> io::Result<String> {
        let quote = self.attribute_quote()?;
        let mut value = String::new();
        loop {
            self.plain_run(&mut value, budget, |ch| {
                xml_char(ch)
                    && ch != char::from(quote)
                    && !matches!(ch, '&' | '<' | '\t' | '\r' | '\n')
            })?;
            let byte = self.byte()?;
            if byte == quote {
                return Ok(value);
            }
            match byte {
                b'&' if !declaration => {
                    let ch = self.reference(budget, value.len())?;
                    budget.push(&mut value, ch)?;
                }
                b'<' | b'&' => return Err(invalid("invalid XML attribute text")),
                _ => self.push_literal(&mut value, budget, byte, true)?,
            }
        }
    }
}

// XML 1.0 (Fifth Edition) NameStartChar, excluding namespace separators.
fn name_start(ch: char) -> bool {
    matches!(ch, 'A'..='Z' | '_' | 'a'..='z' | '\u{c0}'..='\u{d6}' | '\u{d8}'..='\u{f6}'
        | '\u{f8}'..='\u{2ff}' | '\u{370}'..='\u{37d}' | '\u{37f}'..='\u{1fff}'
        | '\u{200c}'..='\u{200d}' | '\u{2070}'..='\u{218f}' | '\u{2c00}'..='\u{2fef}'
        | '\u{3001}'..='\u{d7ff}' | '\u{f900}'..='\u{fdcf}' | '\u{fdf0}'..='\u{fffd}'
        | '\u{10000}'..='\u{effff}')
}

fn name_char(ch: char) -> bool {
    name_start(ch) || matches!(ch,
        '-' | '.' | '0'..='9' | '\u{b7}' | '\u{300}'..='\u{36f}' | '\u{203f}'..='\u{2040}'
    )
}

// A slice reader can expose the entire document. Limit lookahead to one
// chunk and stop at the first ASCII delimiter before validating UTF-8.
// Keep incomplete, invalid and forbidden scalars for the normal literal path.
fn plain_prefix(buf: &[u8], accept: impl Fn(char) -> bool) -> &str {
    let buf = &buf[..buf.len().min(CHUNK_BYTES)];
    let end = buf
        .iter()
        .position(|&b| b.is_ascii() && !accept(char::from(b)))
        .unwrap_or(buf.len());
    let bytes = &buf[..end];
    if bytes.is_ascii() {
        return std::str::from_utf8(bytes).expect("ASCII is UTF-8");
    }
    let Some(chunk) = bytes.utf8_chunks().next() else { return "" };
    let text = chunk.valid();
    let stop = text.find(|ch: char| !ch.is_ascii() && !accept(ch)).unwrap_or(text.len());
    &text[..stop]
}

impl Parser<'_> {
    // Only copy complete scalars that fit. At a split boundary the scalar
    // path still decides between an I/O error, truncation and either limit.
    fn plain_run(
        &mut self,
        text: &mut String,
        budget: &mut Budget,
        accept: impl Fn(char) -> bool,
    ) -> io::Result<()> {
        let room = budget.max_value.saturating_sub(text.len()).min(budget.remaining);
        if room == 0 {
            return Ok(());
        }
        let buf = self.buffer()?;
        let buf = &buf[..buf.len().min(room)];
        let plain = plain_prefix(buf, accept);
        let count = plain.len();
        if count != 0 {
            budget.take(text.len(), count)?;
            text.push_str(plain);
            self.advance(count);
        }
        Ok(())
    }

    fn text(&mut self, name: &str, empty: bool, budget: &mut Budget) -> io::Result<String> {
        let mut text = String::new();
        if empty {
            return Ok(text);
        }
        let mut brackets = 0u8;
        loop {
            if brackets == 0 {
                self.plain_run(&mut text, budget, |ch| {
                    xml_char(ch) && !matches!(ch, '&' | '<' | ']' | '\r')
                })?;
            }
            let byte = self.byte()?;
            match byte {
                b'<' if self.eat(b'/')? => {
                    self.close(name)?;
                    return Ok(text);
                }
                b'<' if self.eat(b'!')? => {
                    if self.eat(b'[')? {
                        self.cdata(&mut text, budget)?;
                    } else {
                        self.comment()?;
                    }
                }
                b'<' => return Err(invalid("nested element in XML text")),
                b'&' => {
                    let ch = self.reference(budget, text.len())?;
                    budget.push(&mut text, ch)?;
                }
                b'>' if brackets >= 2 => return Err(invalid("unexpected ]]> in XML text")),
                _ => self.push_literal(&mut text, budget, byte, false)?,
            }
            brackets = if byte == b']' { brackets.saturating_add(1) } else { 0 };
        }
    }

    fn cdata(&mut self, text: &mut String, budget: &mut Budget) -> io::Result<()> {
        self.expect(b"CDATA[")?;
        // Hold at most the two brackets that might belong to the delimiter.
        // Never append "]]>" to a value, even temporarily at its byte limit.
        let mut pending = 0;
        loop {
            if pending == 0 {
                self.plain_run(text, budget, |ch| xml_char(ch) && !matches!(ch, ']' | '\r'))?;
            }
            match self.byte()? {
                b']' if pending < 2 => pending += 1,
                b']' => budget.push(text, ']')?,
                b'>' if pending == 2 => return Ok(()),
                byte => {
                    for _ in 0..pending {
                        budget.push(text, ']')?;
                    }
                    pending = 0;
                    self.push_literal(text, budget, byte, false)?;
                }
            }
        }
    }

    // A physical CR already costs one decoded byte. Only look for an optional
    // LF once that byte fits. References bypass whitespace normalization.
    fn push_literal(
        &mut self,
        text: &mut String,
        budget: &mut Budget,
        byte: u8,
        attribute: bool,
    ) -> io::Result<()> {
        let ch = match self.literal(byte)? {
            '\t' | '\r' | '\n' if attribute => ' ',
            '\r' => '\n',
            ch => ch,
        };
        budget.push(text, ch)?;
        if byte == b'\r' {
            self.eat(b'\n')?;
        }
        Ok(())
    }

    fn literal(&mut self, byte: u8) -> io::Result<char> {
        let ch = match byte {
            0..=127 => char::from(byte),
            _ => {
                let mut bytes = [byte; 4];
                // Only request more input if this prefix can still be valid.
                // A later read failure must not hide an impossible prefix.
                let mut len = 1;
                loop {
                    match std::str::from_utf8(&bytes[..len]) {
                        Ok(text) => break text.chars().next().expect("nonempty UTF-8"),
                        Err(e) if e.error_len().is_none() && len < bytes.len() => {
                            bytes[len] = self.byte()?;
                            len += 1;
                        }
                        Err(_) => return Err(invalid("invalid UTF-8 in XML")),
                    }
                }
            }
        };
        if !xml_char(ch) {
            return Err(invalid("forbidden XML 1.0 character"));
        }
        Ok(ch)
    }

    fn reference(&mut self, budget: &Budget, used: usize) -> io::Result<char> {
        // Even a reference with arbitrarily many leading zeroes produces at
        // least one byte. Charge the actual UTF-8 width only at the final push.
        budget.remaining_after(used, 1)?;
        if self.eat(b'#')? {
            let radix = if self.eat(b'x')? { 16 } else { 10 };
            // Leading zeroes can span many buffers without changing the value.
            self.skip_while(|b| b == b'0')?;
            let mut value = 0u32;
            while !self.eat(b';')? {
                let digit = char::from(self.byte()?)
                    .to_digit(radix)
                    .ok_or_else(|| invalid("invalid XML character reference"))?;
                value = value
                    .checked_mul(radix)
                    .and_then(|n| n.checked_add(digit))
                    .filter(|&n| n <= char::MAX as u32)
                    .ok_or_else(|| invalid("XML character reference out of range"))?;
            }
            return char::from_u32(value)
                .filter(|&ch| xml_char(ch))
                .ok_or_else(|| invalid("illegal XML character reference"));
        }
        // Reject at the first impossible prefix. The result is one scalar,
        // never input to the reference parser, even when it is '&'.
        let (rest, ch) = match self.byte()? {
            b'a' if self.eat(b'm')? => ("p;", '&'),
            b'a' => ("pos;", '\''),
            b'l' => ("t;", '<'),
            b'g' => ("t;", '>'),
            b'q' => ("uot;", '"'),
            _ => return Err(invalid("unknown XML entity")),
        };
        self.expect_bytes(rest.as_bytes(), "unknown XML entity")?;
        Ok(ch)
    }
}
