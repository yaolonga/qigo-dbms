use crate::{input::Input, invalid, Cell, ExportOptions, Exporter, ImportSink, Importer, Row};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{self, BufRead, Write};

/// UTF-8 XML 1.0 tables. The default exporter uses positional `cell` elements.
/// Register the importer explicitly. Both exporters preserve the original header.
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

struct Named;
struct LimitedXml {
    max_columns: usize,
}

impl Xml {
    /// Default import bound, independent of the registry's data row limit.
    pub const DEFAULT_MAX_COLUMNS: usize = 16_384;

    /// Use one unique element name per column, e.g. `c1_9_id` and `c2_9_id`.
    pub fn named() -> impl Exporter {
        Named
    }

    /// Reject wider headers or rows, including the first inferred record.
    pub fn with_column_limit(max_columns: usize) -> impl Importer {
        LimitedXml { max_columns }
    }
}

impl Exporter for Xml {
    fn begin(&self, options: &ExportOptions<'_>, out: &mut dyn Write) -> io::Result<()> {
        header(options.columns, out)?;
        out.write_all(b"<rows>\n")
    }

    fn write_row(
        &self,
        _: &ExportOptions<'_>,
        _: usize,
        row: &[Cell],
        out: &mut dyn Write,
    ) -> io::Result<()> {
        write_cells(None, row, out)
    }

    fn finish(&self, out: &mut dyn Write) -> io::Result<()> {
        out.write_all(b"</rows></table>\n")
    }
}

impl Exporter for Named {
    fn begin(&self, options: &ExportOptions<'_>, out: &mut dyn Write) -> io::Result<()> {
        header(options.columns, out)?;
        out.write_all(b"<rows format=\"named\">\n")
    }

    fn write_row(
        &self,
        options: &ExportOptions<'_>,
        _: usize,
        row: &[Cell],
        out: &mut dyn Write,
    ) -> io::Result<()> {
        write_cells(Some(options.columns), row, out)
    }

    fn finish(&self, out: &mut dyn Write) -> io::Result<()> {
        Xml.finish(out)
    }
}

fn header(columns: &[String], out: &mut dyn Write) -> io::Result<()> {
    out.write_all(b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<table><columns>")?;
    for name in columns {
        out.write_all(b"<column>")?;
        escaped(out, name)?;
        out.write_all(b"</column>")?;
    }
    out.write_all(b"</columns>")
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
    if columns.is_some_and(|labels| labels.len() != row.len()) {
        return Err(invalid("XML row width differs from header"));
    }
    out.write_all(b"<row>")?;
    let mut name = String::new();
    for (i, cell) in row.iter().enumerate() {
        let tag = if let Some(labels) = columns {
            element_name(&mut name, i, &labels[i]);
            name.as_str()
        } else {
            "cell"
        };
        if let Some(value) = cell {
            write!(out, "<{tag}>")?;
            escaped(out, value)?;
            write!(out, "</{tag}>")?;
        } else {
            write!(out, "<{tag} null=\"true\"/>")?;
        }
    }
    out.write_all(b"</row>\n")
}

fn xml_char(ch: char) -> bool {
    matches!(ch, '\t' | '\n' | '\r' | ' '..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..)
}

fn escaped(out: &mut dyn Write, text: &str) -> io::Result<()> {
    let mut start = 0;
    for (i, ch) in text.char_indices() {
        let entity = match ch {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '"' => "&quot;",
            '\'' => "&apos;",
            // XML normalizes literal CR and CRLF to LF before parsing.
            '\r' => "&#13;",
            _ if !xml_char(ch) => return Err(invalid("forbidden XML 1.0 character")),
            _ => continue,
        };
        out.write_all(&text.as_bytes()[start..i])?;
        out.write_all(entity.as_bytes())?;
        start = i + ch.len_utf8();
    }
    out.write_all(&text.as_bytes()[start..])
}

impl Importer for Xml {
    fn import(&self, input: &mut dyn BufRead, sink: &mut ImportSink<'_>) -> io::Result<()> {
        Self::with_column_limit(Self::DEFAULT_MAX_COLUMNS).import(input, sink)
    }
}

impl Importer for LimitedXml {
    fn import(&self, input: &mut dyn BufRead, sink: &mut ImportSink<'_>) -> io::Result<()> {
        let input = Input::new(input).map_err(|err| match err.kind() {
            io::ErrorKind::UnexpectedEof => invalid("truncated XML UTF-8 prefix"),
            _ => err,
        })?;
        Parser { input, max_columns: self.max_columns }.document(sink)
    }
}

// A fixed-depth table grammar, with no DTD, namespace or external resource support.
// Only a header and the current row need to survive a call to the sink.
struct Parser<'a> {
    input: Input<'a>,
    max_columns: usize,
}

struct Tag {
    name: String,
    attrs: Vec<(String, String)>,
    empty: bool,
}

impl Tag {
    fn plain(&self, name: &str) -> io::Result<()> {
        if self.name != name || !self.attrs.is_empty() {
            return Err(invalid("unexpected XML element or attribute"));
        }
        Ok(())
    }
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
            return Err(invalid("missing XML root"));
        }
        let root = self.tag()?;
        let table = root.name == "table";
        let (rows, mut layout) = if table {
            root.plain("table")?;
            if root.empty {
                return Err(invalid("missing XML table header"));
            }
            let columns = self.columns()?;
            let rows = self.child("table")?.ok_or_else(|| invalid("missing XML rows"))?;
            if rows.name != "rows" {
                return Err(invalid("expected XML rows after columns"));
            }
            let layout = match rows.attrs.as_slice() {
                [] => Layout::Positional(columns.len()),
                [(key, value)] if key == "format" && value == "named" => {
                    let mut tags = Vec::with_capacity(columns.len());
                    for (i, label) in columns.iter().enumerate() {
                        let mut tag = String::new();
                        element_name(&mut tag, i, label);
                        tags.push(tag);
                    }
                    Layout::Children(tags)
                }
                _ => return Err(invalid("unknown XML rows format")),
            };
            sink.set_columns(columns)?;
            (rows, layout)
        } else {
            root.plain("rows")?;
            (root, Layout::Infer)
        };

        while !rows.empty && !sink.is_full() {
            let Some(row) = self.child("rows")? else {
                break;
            };
            if row.name != "row" {
                return Err(invalid("expected XML row"));
            }
            let values = if row.attrs.is_empty() {
                self.children(row.empty, &mut layout, sink)?
            } else {
                self.attributes(row, &mut layout, sink)?
            };
            sink.push(values)?;
        }
        if matches!(layout, Layout::Infer) {
            sink.set_columns(Vec::new())?;
        }
        if sink.is_full() {
            return Ok(());
        }
        if table && self.child("table")?.is_some() {
            return Err(invalid("unexpected XML element after rows"));
        }
        if self.markup(false)? {
            return Err(invalid("trailing data after XML root"));
        }
        Ok(())
    }

    fn columns(&mut self) -> io::Result<Vec<String>> {
        let header = self.child("table")?.ok_or_else(|| invalid("missing XML columns"))?;
        header.plain("columns")?;
        let mut columns = Vec::new();
        if header.empty {
            return Ok(columns);
        }
        while let Some(tag) = self.child("columns")? {
            self.check_column(columns.len())?;
            tag.plain("column")?;
            columns.push(self.text(&tag)?);
        }
        Ok(columns)
    }

    fn check_column(&self, index: usize) -> io::Result<()> {
        if index >= self.max_columns {
            return Err(invalid("XML column limit exceeded"));
        }
        Ok(())
    }

    fn children(
        &mut self,
        empty: bool,
        layout: &mut Layout,
        sink: &mut ImportSink<'_>,
    ) -> io::Result<Row> {
        if matches!(layout, Layout::Attributes(_)) {
            return Err(invalid("expected XML row attributes"));
        }
        let mut names = Vec::new();
        let mut row = Vec::new();
        while !empty {
            let Some(tag) = self.child("row")? else {
                break;
            };
            let i = row.len();
            self.check_column(i)?;
            match layout {
                Layout::Infer => names.push(tag.name.clone()),
                Layout::Positional(width) if i < *width && tag.name == "cell" => {}
                Layout::Children(tags) if tags.get(i) == Some(&tag.name) => {}
                _ => return Err(invalid("unexpected XML cell name or position")),
            }
            let null = match tag.attrs.as_slice() {
                [] => false,
                [(key, value)] if key == "null" && value == "true" => true,
                [(key, value)] if key == "null" && value == "false" => false,
                _ => return Err(invalid("invalid XML cell attribute")),
            };
            let text = self.text(&tag)?;
            if null && !text.is_empty() {
                return Err(invalid("XML NULL cell contains text"));
            }
            row.push((!null).then_some(text));
        }
        if matches!(layout, Layout::Infer) {
            *layout = Layout::Children(names.clone());
            sink.set_columns(names)?;
        }
        Ok(row)
    }

    // Attribute order is insignificant. Infer positions once, then require a
    // bijection for every row. A missing attribute cannot stand for NULL.
    fn attributes(
        &mut self,
        row: Tag,
        layout: &mut Layout,
        sink: &mut ImportSink<'_>,
    ) -> io::Result<Row> {
        if !row.empty && self.child("row")?.is_some() {
            return Err(invalid("cannot mix XML row attributes and child elements"));
        }
        if matches!(layout, Layout::Infer) {
            let mut names = Vec::with_capacity(row.attrs.len());
            let mut values = Vec::with_capacity(row.attrs.len());
            let mut positions = HashMap::with_capacity(row.attrs.len());
            for (key, value) in row.attrs {
                if positions.insert(key.clone(), names.len()).is_some() {
                    return Err(invalid("duplicate XML attribute"));
                }
                names.push(key);
                values.push(Some(value));
            }
            *layout = Layout::Attributes(positions);
            sink.set_columns(names)?;
            return Ok(values);
        }
        let Layout::Attributes(positions) = layout else {
            return Err(invalid("unexpected XML row attributes"));
        };
        let mut cells = vec![None; positions.len()];
        for (key, value) in row.attrs {
            let &i = positions.get(&key).ok_or_else(|| invalid("unknown XML attribute"))?;
            if cells[i].replace(value).is_some() {
                return Err(invalid("duplicate XML attribute"));
            }
        }
        if cells.contains(&None) {
            return Err(invalid("missing XML attribute"));
        }
        Ok(cells)
    }
}

// Markup is consumed only on demand. In particular, reading a closing tag
// never peeks beyond '>', so a limit or a failed callback leaves the suffix.
impl Parser<'_> {
    fn expect(&mut self, bytes: &[u8]) -> io::Result<()> {
        for &byte in bytes {
            if self.input.byte()? != byte {
                return Err(invalid("malformed XML markup"));
            }
        }
        Ok(())
    }

    fn space(&mut self) -> io::Result<bool> {
        let mut any = false;
        while matches!(self.input.peek()?, Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.input.next()?;
            any = true;
        }
        Ok(any)
    }

    // Skip whitespace and comments. Return just after '<', or false at EOF.
    fn markup(&mut self, mut first: bool) -> io::Result<bool> {
        loop {
            if self.space()? {
                first = false;
            }
            if self.input.peek()?.is_none() {
                return Ok(false);
            }
            self.expect(b"<")?;
            if first && self.input.eat(b'?')? {
                self.declaration()?;
            } else if self.input.eat(b'!')? {
                self.comment()?;
            } else {
                return Ok(true);
            }
            first = false;
        }
    }

    fn declaration(&mut self) -> io::Result<()> {
        self.expect(b"xml")?;
        let attrs = self.pairs(3, true)?;
        self.expect(b"?>")?;
        let mut attrs = attrs.iter().map(|(k, v)| (k.as_str(), v.as_str()));
        if attrs.next() != Some(("version", "1.0")) {
            return Err(invalid("expected XML version 1.0"));
        }
        let mut next = attrs.next();
        if let Some(("encoding", encoding)) = next {
            if !encoding.eq_ignore_ascii_case("utf-8") {
                return Err(invalid("expected UTF-8 XML encoding"));
            }
            next = attrs.next();
        }
        if matches!(next, Some(("standalone", "yes" | "no"))) {
            next = attrs.next();
        }
        if next.is_some() {
            return Err(invalid("invalid XML declaration"));
        }
        Ok(())
    }

    fn comment(&mut self) -> io::Result<()> {
        if !self.input.eat(b'-')? {
            return Err(invalid("unsupported XML declaration or misplaced CDATA"));
        }
        self.expect(b"-")?;
        loop {
            let byte = self.input.byte()?;
            if byte == b'-' && self.input.eat(b'-')? {
                return self.expect(b">");
            }
            self.literal(byte)?;
        }
    }

    fn child(&mut self, parent: &str) -> io::Result<Option<Tag>> {
        if !self.markup(false)? {
            return Err(invalid("unclosed XML element"));
        }
        if self.input.eat(b'/')? {
            self.close(parent)?;
            return Ok(None);
        }
        self.tag().map(Some)
    }

    fn close(&mut self, name: &str) -> io::Result<()> {
        if self.name()? != name {
            return Err(invalid("mismatched XML closing tag"));
        }
        self.space()?;
        self.expect(b">")
    }

    fn tag(&mut self) -> io::Result<Tag> {
        let name = self.name()?;
        let limit = if name == "row" { self.max_columns } else { 1 };
        let attrs = self.pairs(limit, false)?;
        let empty = self.input.eat(b'/')?;
        self.expect(b">")?;
        Ok(Tag { name, attrs, empty })
    }

    fn name(&mut self) -> io::Result<String> {
        let mut name = String::new();
        while let Some(byte) = self.input.peek()? {
            if byte.is_ascii() && !(byte.is_ascii_alphanumeric() || b"_.-".contains(&byte)) {
                break;
            }
            self.input.next()?;
            let ch = self.literal(byte)?;
            let continuation = matches!(ch,
                '-' | '.' | '0'..='9' | '\u{b7}' | '\u{300}'..='\u{36f}' | '\u{203f}'..='\u{2040}'
            );
            if !name_start(ch) && (name.is_empty() || !continuation) {
                return Err(invalid("invalid XML name"));
            }
            name.push(ch);
        }
        if name.is_empty() {
            return Err(invalid("expected XML name"));
        }
        Ok(name)
    }

    fn pairs(&mut self, limit: usize, declaration: bool) -> io::Result<Vec<(String, String)>> {
        let mut attrs = Vec::new();
        while self.space()? && !matches!(self.input.peek()?, Some(b'/' | b'>' | b'?')) {
            if attrs.len() >= limit {
                return Err(invalid("XML attribute or column limit exceeded"));
            }
            let key = self.name()?;
            if key == "xmlns" {
                return Err(invalid("XML namespaces are unsupported"));
            }
            self.space()?;
            self.expect(b"=")?;
            self.space()?;
            let quote = self.input.byte()?;
            if !matches!(quote, b'\'' | b'"') {
                return Err(invalid("expected quoted XML attribute"));
            }
            let mut value = String::new();
            loop {
                let byte = self.input.byte()?;
                if byte == quote {
                    break;
                }
                match byte {
                    b'&' if !declaration => value.push(self.reference()?),
                    b'<' | b'&' => return Err(invalid("invalid XML attribute text")),
                    _ => match self.literal(byte)? {
                        '\t' | '\n' => value.push(' '),
                        ch => value.push(ch),
                    },
                }
            }
            attrs.push((key, value));
        }
        Ok(attrs)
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

impl Parser<'_> {
    fn text(&mut self, tag: &Tag) -> io::Result<String> {
        let mut text = String::new();
        if tag.empty {
            return Ok(text);
        }
        let mut brackets = 0u8;
        loop {
            let byte = self.input.byte()?;
            match byte {
                b'<' if self.input.eat(b'/')? => {
                    self.close(&tag.name)?;
                    return Ok(text);
                }
                b'<' if self.input.eat(b'!')? => {
                    if self.input.eat(b'[')? {
                        self.cdata(&mut text)?;
                    } else {
                        self.comment()?;
                    }
                }
                b'<' => return Err(invalid("nested element in XML text")),
                b'&' => text.push(self.reference()?),
                b'>' if brackets >= 2 => return Err(invalid("unexpected ]]> in XML text")),
                _ => text.push(self.literal(byte)?),
            }
            brackets = if byte == b']' { brackets.saturating_add(1) } else { 0 };
        }
    }

    fn cdata(&mut self, text: &mut String) -> io::Result<()> {
        self.expect(b"CDATA[")?;
        let start = text.len();
        while let Some(byte) = self.input.next()? {
            text.push(self.literal(byte)?);
            if text.len() - start >= 3 && text.ends_with("]]>") {
                text.truncate(text.len() - 3);
                return Ok(());
            }
        }
        Err(invalid("unterminated XML CDATA section"))
    }

    // Decode one literal scalar, normalizing line endings before references are
    // expanded. This keeps &#13; distinct from a physical CR or CRLF.
    fn literal(&mut self, byte: u8) -> io::Result<char> {
        let ch = match byte {
            b'\r' => {
                self.input.eat(b'\n')?;
                '\n'
            }
            0..=127 => char::from(byte),
            _ => {
                let mut bytes = [byte; 4];
                let len = byte.leading_ones() as usize;
                if !(2..=4).contains(&len) {
                    return Err(invalid("invalid UTF-8 in XML"));
                }
                for slot in &mut bytes[1..len] {
                    *slot = self.input.byte()?;
                }
                std::str::from_utf8(&bytes[..len])
                    .ok()
                    .and_then(|s| s.chars().next())
                    .ok_or_else(|| invalid("invalid UTF-8 in XML"))?
            }
        };
        if !xml_char(ch) {
            return Err(invalid("forbidden XML 1.0 character"));
        }
        Ok(ch)
    }

    fn reference(&mut self) -> io::Result<char> {
        if self.input.eat(b'#')? {
            let radix = if self.input.eat(b'x')? { 16 } else { 10 };
            let mut value = 0u32;
            while !self.input.eat(b';')? {
                let digit = char::from(self.input.byte()?)
                    .to_digit(radix)
                    .ok_or_else(|| invalid("invalid XML character reference"))?;
                value = value
                    .checked_mul(radix)
                    .and_then(|n| n.checked_add(digit))
                    .ok_or_else(|| invalid("XML character reference overflow"))?;
            }
            return char::from_u32(value)
                .filter(|&ch| xml_char(ch))
                .ok_or_else(|| invalid("illegal XML character reference"));
        }
        // The five predefined names have at most four ASCII bytes.
        let mut name = [0; 4];
        let mut n = 0;
        while !self.input.eat(b';')? {
            if n == name.len() {
                return Err(invalid("unknown XML entity"));
            }
            name[n] = self.input.byte()?;
            n += 1;
        }
        match &name[..n] {
            b"amp" => Ok('&'),
            b"lt" => Ok('<'),
            b"gt" => Ok('>'),
            b"quot" => Ok('"'),
            b"apos" => Ok('\''),
            _ => Err(invalid("unknown XML entity")),
        }
    }
}
