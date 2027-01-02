use crate::{invalid, json, Cell, ExportOptions, Exporter, ImportSink, Importer, Row};
use std::cell::RefCell;
use std::io::{self, BufRead, ErrorKind, Read, Write};

const MAX_COLUMNS: usize = 16_384;
const MAX_ROWS: usize = 1_048_576;
const MAX_CELL_UNITS: usize = 32_767;
const XML_BLOCK_BYTES: usize = 8192;

const CONTENT_TYPES: &[u8] = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#;
const ROOT_RELS: &[u8] = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#;
const WORKBOOK: &[u8] = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets></workbook>"#;
const WORKBOOK_RELS: &[u8] = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#;
const SHEET_START: &[u8] = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1">"#;
const SHEET_END: &[u8] = b"</sheetData></worksheet>";

/// Reads and writes uncompressed XLSX workbooks using xl/worksheets/sheet1.xml.
///
/// Export streams rows using a ZIP data descriptor. Import buffers a bounded
/// ZIP to locate the central directory, then delivers worksheet rows one at a time.
/// Headers, values, formula bodies and individual phonetic runs each allow
/// 32,767 UTF-16 code units. Phonetic annotations are not displayed values.
/// String values decode SpreadsheetML `_xHHHH_` escapes once. Export protects
/// literal escape patterns. XML-forbidden characters remain invalid.
/// Missing cells are NULL. Import uses cached results without evaluating formulas.
/// Text and CDATA are decoded in bounded spans after ZIP and UTF-8 validation.
/// Numeric and boolean caches are checked across XML fragments and retain their spelling.
/// Export keeps dates and numbers outside the spreadsheet precision or exponent
/// limits as inline text. No date style or floating-point conversion is applied.
pub struct Xlsx;

impl Exporter for Xlsx {
    fn begin(&self, options: &ExportOptions<'_>, out: &mut dyn Write) -> io::Result<()> {
        ARCHIVE.with(|slot| {
            let mut slot = slot.borrow_mut();
            // A previous source may have stopped without calling finish.
            *slot = None;
            *slot = Some(Archive::begin(options.columns, out)?);
            Ok(())
        })
    }

    fn write_row(
        &self,
        _: &ExportOptions<'_>,
        index: usize,
        row: &[Cell],
        out: &mut dyn Write,
    ) -> io::Result<()> {
        ARCHIVE.with(|slot| {
            let mut slot = slot.borrow_mut();
            let archive = slot
                .as_mut()
                .ok_or_else(|| invalid_input("xlsx export has not begun"))?;
            let result = archive.write_row(index, row, out);
            if result.is_err() {
                // The caller cannot use a partially written ZIP. Dropping state
                // also permits a subsequent export after a row or writer error.
                *slot = None;
            }
            result
        })
    }

    fn finish(&self, out: &mut dyn Write) -> io::Result<()> {
        ARCHIVE.with(|slot| {
            let mut slot = slot.borrow_mut();
            let Some(mut archive) = slot.take() else {
                return Err(invalid_input("xlsx export has not begun"));
            };
            archive.finish(out)
        })
    }
}

struct Archive {
    entries: Vec<Entry>,
    columns: usize,
    last_row: usize,
    worksheet: usize,
    offset: u64,
    sheet_size: u64,
    sheet_crc: u32,
    pending: Vec<u8>,
}

struct Entry {
    name: &'static str,
    crc: u32,
    size: u32,
    offset: u32,
    descriptor: bool,
}

impl Archive {
    fn begin(columns: &[String], out: &mut dyn Write) -> io::Result<Self> {
        // Reject an unrepresentable header before writing or polling any rows.
        if columns.is_empty() {
            return Err(unsupported("xlsx requires at least one column"));
        }
        if columns.len() > MAX_COLUMNS {
            return Err(invalid_input("xlsx has more than 16,384 columns"));
        }
        for name in columns {
            validate_cell(name)?;
        }
        let mut archive = Self {
            entries: Vec::with_capacity(5),
            columns: columns.len(),
            last_row: 1,
            worksheet: 0,
            offset: 0,
            sheet_size: 0,
            sheet_crc: !0,
            pending: Vec::with_capacity(XML_BLOCK_BYTES),
        };
        archive.add_static("[Content_Types].xml", CONTENT_TYPES, out)?;
        archive.add_static("_rels/.rels", ROOT_RELS, out)?;
        archive.add_static("xl/workbook.xml", WORKBOOK, out)?;
        archive.add_static("xl/_rels/workbook.xml.rels", WORKBOOK_RELS, out)?;
        archive.start_worksheet(out)?;
        archive.sheet_bytes(SHEET_START, out)?;
        for (column, name) in columns.iter().enumerate() {
            write_text_cell(&mut archive, out, column, 1, name)?;
        }
        archive.sheet_bytes(b"</row>", out)?;
        archive.drain_sheet(out)?;
        Ok(archive)
    }

    fn add_static(
        &mut self,
        name: &'static str,
        data: &[u8],
        out: &mut dyn Write,
    ) -> io::Result<()> {
        let crc = crc32(data);
        let size = u32::try_from(data.len()).map_err(|_| invalid_input("xlsx ZIP entry is too large"))?;
        let offset = zip_offset(self.offset)?;
        write_local_header(out, name, 0, crc, size, size)?;
        self.offset += local_header_len(name) as u64;
        self.raw(data, out)?;
        self.entries.push(Entry {
            name,
            crc,
            size,
            offset,
            descriptor: false,
        });
        Ok(())
    }

    fn start_worksheet(&mut self, out: &mut dyn Write) -> io::Result<()> {
        let name = "xl/worksheets/sheet1.xml";
        let offset = zip_offset(self.offset)?;
        write_local_header(out, name, 0x0008, 0, 0, 0)?;
        self.offset += local_header_len(name) as u64;
        self.worksheet = self.entries.len();
        self.entries.push(Entry {
            name,
            crc: 0,
            size: 0,
            offset,
            descriptor: true,
        });
        Ok(())
    }

    fn raw(&mut self, bytes: &[u8], out: &mut dyn Write) -> io::Result<()> {
        out.write_all(bytes)?;
        self.offset = self
            .offset
            .checked_add(bytes.len() as u64)
            .ok_or_else(|| invalid_input("xlsx ZIP offset overflow"))?;
        Ok(())
    }

    // Coalesce small XML escapes and split long fields. Drain at row boundaries
    // so a write failure still stops the source before it yields another row.
    fn sheet_bytes(&mut self, mut bytes: &[u8], out: &mut dyn Write) -> io::Result<()> {
        let next = self
            .sheet_size
            .checked_add(bytes.len() as u64)
            .ok_or_else(|| invalid_input("xlsx worksheet is too large"))?;
        if next > u32::MAX as u64 {
            return Err(invalid_input("xlsx worksheet exceeds ZIP32 size"));
        }
        self.sheet_size = next;
        while !bytes.is_empty() {
            let count = bytes.len().min(XML_BLOCK_BYTES - self.pending.len());
            self.pending.extend_from_slice(&bytes[..count]);
            bytes = &bytes[count..];
            if self.pending.len() == XML_BLOCK_BYTES {
                self.drain_sheet(out)?;
            }
        }
        Ok(())
    }

    fn drain_sheet(&mut self, out: &mut dyn Write) -> io::Result<()> {
        out.write_all(&self.pending)?;
        self.offset += self.pending.len() as u64;
        self.sheet_crc = crc32_update(self.sheet_crc, &self.pending);
        self.pending.clear();
        Ok(())
    }

    fn write_row(&mut self, index: usize, row: &[Cell], out: &mut dyn Write) -> io::Result<()> {
        let row_number = index
            .checked_add(2)
            .filter(|number| *number <= MAX_ROWS)
            .ok_or_else(|| invalid_input("xlsx has more than 1,048,576 rows"))?;
        // Direct Exporter callers may leave gaps, but repeated or decreasing
        // row numbers would make the worksheet unreadable on import.
        if row_number <= self.last_row {
            return Err(invalid_input("non-increasing xlsx row index"));
        }
        if row.len() > MAX_COLUMNS {
            return Err(invalid_input("xlsx has more than 16,384 columns"));
        }
        if row.len() != self.columns {
            return Err(invalid("xlsx row width differs from header"));
        }
        // A validation failure must not leave the start of this row in the ZIP.
        for value in row.iter().flatten() {
            validate_cell(value)?;
        }

        let open = format!("<row r=\"{row_number}\">");
        self.sheet_bytes(open.as_bytes(), out)?;
        for (column, cell) in row.iter().enumerate() {
            match cell {
                None => write_null_cell(self, out, column, row_number)?,
                Some(value) if spreadsheet_number(value) => {
                    write_number_cell(self, out, column, row_number, value)?
                }
                Some(value) => write_text_cell(self, out, column, row_number, value)?,
            }
        }
        self.sheet_bytes(b"</row>", out)?;
        self.drain_sheet(out)?;
        self.last_row = row_number;
        Ok(())
    }

    fn finish(&mut self, out: &mut dyn Write) -> io::Result<()> {
        self.sheet_bytes(SHEET_END, out)?;
        self.drain_sheet(out)?;
        let crc = !self.sheet_crc;
        let size = u32::try_from(self.sheet_size).map_err(|_| invalid_input("xlsx worksheet is too large"))?;
        self.entries[self.worksheet].crc = crc;
        self.entries[self.worksheet].size = size;
        self.raw(&0x0807_4b50u32.to_le_bytes(), out)?;
        self.raw(&crc.to_le_bytes(), out)?;
        self.raw(&size.to_le_bytes(), out)?;
        self.raw(&size.to_le_bytes(), out)?;

        let central_offset = self.offset;
        for index in 0..self.entries.len() {
            let (name, crc, size, offset, descriptor) = {
                let entry = &self.entries[index];
                (entry.name, entry.crc, entry.size, entry.offset, entry.descriptor)
            };
            let mut header = Vec::with_capacity(46 + name.len());
            header.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            header.extend_from_slice(&20u16.to_le_bytes()); // made by
            header.extend_from_slice(&20u16.to_le_bytes()); // needed
            header.extend_from_slice(&(if descriptor { 0x0008u16 } else { 0 }).to_le_bytes());
            header.extend_from_slice(&0u16.to_le_bytes()); // stored
            header.extend_from_slice(&0u16.to_le_bytes()); // time
            header.extend_from_slice(&0u16.to_le_bytes()); // date
            header.extend_from_slice(&crc.to_le_bytes());
            header.extend_from_slice(&size.to_le_bytes());
            header.extend_from_slice(&size.to_le_bytes());
            header.extend_from_slice(&(name.len() as u16).to_le_bytes());
            header.extend_from_slice(&0u16.to_le_bytes()); // extra length
            header.extend_from_slice(&0u16.to_le_bytes()); // comment length
            header.extend_from_slice(&0u16.to_le_bytes()); // disk
            header.extend_from_slice(&0u16.to_le_bytes()); // internal attributes
            header.extend_from_slice(&0u32.to_le_bytes()); // external attributes
            header.extend_from_slice(&offset.to_le_bytes());
            header.extend_from_slice(name.as_bytes());
            self.raw(&header, out)?;
        }
        let central_size = self
            .offset
            .checked_sub(central_offset)
            .ok_or_else(|| invalid_input("xlsx central directory underflow"))?;
        let central_size = u32::try_from(central_size)
            .map_err(|_| invalid_input("xlsx central directory is too large"))?;
        let central_offset = u32::try_from(central_offset)
            .map_err(|_| invalid_input("xlsx ZIP exceeds ZIP32 offsets"))?;
        let count = u16::try_from(self.entries.len()).map_err(|_| invalid_input("too many XLSX entries"))?;
        let mut end = Vec::with_capacity(22);
        end.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        end.extend_from_slice(&0u16.to_le_bytes()); // disk
        end.extend_from_slice(&0u16.to_le_bytes()); // central disk
        end.extend_from_slice(&count.to_le_bytes());
        end.extend_from_slice(&count.to_le_bytes());
        end.extend_from_slice(&central_size.to_le_bytes());
        end.extend_from_slice(&central_offset.to_le_bytes());
        end.extend_from_slice(&0u16.to_le_bytes()); // comment length
        self.raw(&end, out)
    }
}

fn write_null_cell(archive: &mut Archive, out: &mut dyn Write, column: usize, row: usize) -> io::Result<()> {
    let reference = cell_reference(column, row);
    let tag = format!("<c r=\"{reference}\"/>");
    archive.sheet_bytes(tag.as_bytes(), out)
}

fn write_number_cell(
    archive: &mut Archive,
    out: &mut dyn Write,
    column: usize,
    row: usize,
    value: &str,
) -> io::Result<()> {
    let reference = cell_reference(column, row);
    let prefix = format!("<c r=\"{reference}\"><v>");
    archive.sheet_bytes(prefix.as_bytes(), out)?;
    archive.sheet_bytes(value.as_bytes(), out)?;
    archive.sheet_bytes(b"</v></c>", out)
}

fn write_text_cell(
    archive: &mut Archive,
    out: &mut dyn Write,
    column: usize,
    row: usize,
    value: &str,
) -> io::Result<()> {
    let reference = cell_reference(column, row);
    let prefix = format!(
        "<c r=\"{reference}\" t=\"inlineStr\"><is><t xml:space=\"preserve\">"
    );
    archive.sheet_bytes(prefix.as_bytes(), out)?;
    write_escaped_xml(archive, out, value)?;
    archive.sheet_bytes(b"</t></is></c>", out)
}

// Preserve high-precision identifiers and decimals as text. Count the digits
// from the first nonzero through the end of the mantissa, including trailing
// zeros. Check the normalized decimal exponent without rounding through f64.
fn spreadsheet_number(value: &str) -> bool {
    if !json::valid_number(value.as_bytes()) {
        return false;
    }
    let unsigned = value.strip_prefix('-').unwrap_or(value);
    let (mantissa, exponent) = match unsigned.split_once(['e', 'E']) {
        Some((mantissa, exp)) => {
            let Ok(exponent) = exp.parse::<i32>() else {
                return false;
            };
            (mantissa, i64::from(exponent))
        }
        None => (unsigned, 0),
    };
    let point = mantissa.find('.').unwrap_or(mantissa.len());
    let mut digits = mantissa.bytes().filter(|&b| b != b'.');
    let Some(first) = digits.position(|b| b != b'0') else {
        return (-307..=307).contains(&exponent);
    };
    let power = exponent + point as i64 - first as i64 - 1;
    let significant_digits = 1 + digits.take(15).count();
    (-307..=307).contains(&power) && significant_digits <= 15
}

// Check the part that fits first. Otherwise a later overflow could mask an
// invalid token in the same span, depending on where the XML was split.
fn accept_cell_text(
    remaining: &mut usize,
    text: &str,
    accept: impl FnOnce(&str) -> io::Result<()>,
) -> io::Result<()> {
    if text.len() <= *remaining && text.is_ascii() {
        *remaining -= text.len();
    } else {
        for (index, ch) in text.char_indices() {
            let Some(left) = remaining.checked_sub(ch.len_utf16()) else {
                accept(&text[..index])?;
                return Err(invalid("xlsx cell exceeds 32,767 UTF-16 code units"));
            };
            *remaining = left;
        }
    }
    accept(text)
}

fn validate_cell(value: &str) -> io::Result<()> {
    // A UTF-8 byte count is an upper bound on the number of UTF-16 units.
    if value.len() <= MAX_CELL_UNITS {
        return validate_xml_text(value);
    }
    let mut remaining = MAX_CELL_UNITS;
    accept_cell_text(&mut remaining, value, validate_xml_text)
}

fn validate_xml_text(value: &str) -> io::Result<()> {
    if value.chars().any(|ch| !is_xml_char(ch)) {
        return Err(invalid("xlsx text contains an XML 1.0 control character"));
    }
    Ok(())
}

// SpreadsheetML ST_Xstring uses a lowercase x and four hex digits per
// UTF-16 unit. Partial matches are ordinary text, including a lone '_'.
fn escape_byte(position: usize, byte: u8) -> bool {
    match position {
        0 | 6 => byte == b'_',
        1 => byte == b'x',
        2..=5 => byte.is_ascii_hexdigit(),
        _ => false,
    }
}

fn starts_escape(text: &str) -> bool {
    text.as_bytes().get(..7).is_some_and(|prefix| {
        prefix.iter().enumerate().all(|(i, &b)| escape_byte(i, b))
    })
}

fn write_escaped_xml(archive: &mut Archive, out: &mut dyn Write, value: &str) -> io::Result<()> {
    let mut start = 0;
    for (index, ch) in value.char_indices() {
        let replacement = match ch {
            '&' => Some("&amp;"),
            '<' => Some("&lt;"),
            '>' => Some("&gt;"),
            '"' => Some("&quot;"),
            '\'' => Some("&apos;"),
            '\r' => Some("&#13;"),
            // Protect the initial underscore only. The final underscore
            // can itself start another escape in the original string.
            '_' if starts_escape(&value[index..]) => Some("_x005F_"),
            _ => None,
        };
        if let Some(replacement) = replacement {
            archive.sheet_bytes(value.as_bytes().get(start..index).unwrap_or_default(), out)?;
            archive.sheet_bytes(replacement.as_bytes(), out)?;
            start = index + ch.len_utf8();
        }
    }
    archive.sheet_bytes(value.as_bytes().get(start..).unwrap_or_default(), out)
}

fn is_xml_char(ch: char) -> bool {
    matches!(ch, '\u{9}' | '\u{A}' | '\u{D}' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..='\u{10FFFF}')
}

fn cell_reference(column: usize, row: usize) -> String {
    let mut number = column + 1;
    let mut letters = [0u8; 3];
    let mut length = 0;
    while number != 0 {
        number -= 1;
        letters[2 - length] = b'A' + (number % 26) as u8;
        number /= 26;
        length += 1;
    }
    let mut reference = String::with_capacity(length + 7);
    reference.push_str(std::str::from_utf8(&letters[3 - length..]).expect("ASCII column letters"));
    reference.push_str(&row.to_string());
    reference
}

fn local_header_len(name: &str) -> usize {
    30 + name.len()
}

fn write_local_header(
    out: &mut dyn Write,
    name: &str,
    flags: u16,
    crc: u32,
    compressed_size: u32,
    size: u32,
) -> io::Result<()> {
    let name_len = u16::try_from(name.len()).map_err(|_| invalid_input("xlsx ZIP name is too long"))?;
    let mut header = Vec::with_capacity(30 + name.len());
    header.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
    header.extend_from_slice(&20u16.to_le_bytes());
    header.extend_from_slice(&flags.to_le_bytes());
    header.extend_from_slice(&0u16.to_le_bytes());
    header.extend_from_slice(&0u16.to_le_bytes());
    header.extend_from_slice(&0u16.to_le_bytes());
    header.extend_from_slice(&crc.to_le_bytes());
    header.extend_from_slice(&compressed_size.to_le_bytes());
    header.extend_from_slice(&size.to_le_bytes());
    header.extend_from_slice(&name_len.to_le_bytes());
    header.extend_from_slice(&0u16.to_le_bytes());
    header.extend_from_slice(name.as_bytes());
    out.write_all(&header)
}

fn zip_offset(offset: u64) -> io::Result<u32> {
    u32::try_from(offset).map_err(|_| invalid_input("xlsx ZIP exceeds ZIP32 offsets"))
}

fn crc32(data: &[u8]) -> u32 {
    !crc32_update(!0, data)
}

fn crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    crc
}

thread_local! {
    static ARCHIVE: RefCell<Option<Archive>> = const { RefCell::new(None) };
}

fn invalid_input(message: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, message)
}

// The central directory follows the data, and sharedStrings can occur after
// sheet1. BufRead does not provide Seek, so bound the whole input before parsing.
const MAX_ZIP_BYTES: usize = 64 * 1024 * 1024;
const MAX_ZIP_ENTRIES: usize = 4096;
const MAX_SHARED_STRINGS: usize = 1_048_576;
const MAX_SHARED_BYTES: usize = 64 * 1024 * 1024;
const MAX_DATA_CELLS: usize = 16 * 1024 * 1024;

// Match read_to_end's retry behavior for the probes on either side of it.
fn peek_zip(input: &mut dyn BufRead) -> io::Result<(Option<u8>, Option<u8>)> {
    loop {
        match input.fill_buf() {
            Ok(buf) => return Ok((buf.first().copied(), buf.get(1).copied())),
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
}

impl Xlsx {
    /// Opt in to ordinary Excel ZIP compression. Cap the combined expanded
    /// bytes of every entry, including parts the worksheet reader ignores.
    pub fn with_deflate() -> impl Importer {
        WorkbookReader { deflate: true }
    }
}

impl Importer for Xlsx {
    fn import(&self, input: &mut dyn BufRead, sink: &mut ImportSink<'_>) -> io::Result<()> {
        WorkbookReader { deflate: false }.import(input, sink)
    }
}

struct WorkbookReader { deflate: bool }

impl Importer for WorkbookReader {
    fn import(&self, input: &mut dyn BufRead, sink: &mut ImportSink<'_>) -> io::Result<()> {
        let mut bytes = Vec::new();
        let not_zip = || unsupported("xlsx requires a ZIP archive");
        match peek_zip(input)? {
            (None, _) => return Err(invalid("empty xlsx ZIP input")),
            (Some(b'P'), Some(b'K')) => {}
            (Some(b'P'), None) => {
                // Only consume P if the second byte is in another buffer.
                input.consume(1);
                match peek_zip(input)?.0 {
                    Some(b'K') => bytes.push(b'P'),
                    None => return Err(invalid("truncated xlsx ZIP signature")),
                    _ => return Err(not_zip()),
                }
            }
            _ => return Err(not_zip()),
        }
        let remaining = MAX_ZIP_BYTES - bytes.len();
        input.take(remaining as u64).read_to_end(&mut bytes)?;
        if bytes.len() == MAX_ZIP_BYTES && peek_zip(input)?.0.is_some() {
            return Err(invalid("xlsx ZIP exceeds 64 MiB"));
        }
        let parts = zip::read(&bytes, self.deflate)?;
        let shared = match parts.shared {
            Some(xml) => read_shared_strings(&xml)?,
            None => Vec::new(),
        };
        read_worksheet(&parts.sheet, &shared, sink)
    }
}

fn unsupported(message: &'static str) -> io::Error {
    io::Error::new(ErrorKind::Unsupported, message)
}

mod zip {
    use super::{crc32, invalid, io, unsupported, MAX_ZIP_ENTRIES};
    use std::collections::HashSet;
    use std::borrow::Cow;

    pub(super) struct Parts<'a> {
        pub sheet: Cow<'a, [u8]>,
        pub shared: Option<Cow<'a, [u8]>>,
    }

    // All field offsets below are relative to a checked, fixed-size header.
    fn u16_at(header: &[u8], offset: usize) -> u16 {
        u16::from_le_bytes([header[offset], header[offset + 1]])
    }

    fn u32_at(header: &[u8], offset: usize) -> u32 {
        u32::from_le_bytes(header[offset..offset + 4].try_into().unwrap())
    }

    fn take<'a>(bytes: &mut &'a [u8], count: usize) -> io::Result<&'a [u8]> {
        let (field, rest) = bytes
            .split_at_checked(count)
            .ok_or_else(|| invalid("truncated xlsx ZIP entry"))?;
        *bytes = rest;
        Ok(field)
    }

    fn check_method(method: u16, deflate: bool) -> io::Result<()> {
        match method {
            0 => Ok(()),
            8 if deflate => Ok(()),
            8 => Err(unsupported("xlsx ZIP deflate is unsupported (stored entries only)")),
            _ => Err(unsupported("unsupported xlsx ZIP compression method")),
        }
    }

    // An extra field is a sequence of (id, length, payload) records. A
    // subrecord must fit inside the declared extra area, even for unknown ids.
    fn check_extra(mut extra: &[u8]) -> io::Result<()> {
        while !extra.is_empty() {
            let header = take(&mut extra, 4)
                .map_err(|_| invalid("truncated xlsx ZIP extra field header"))?;
            take(&mut extra, u16_at(header, 2) as usize)
                .map_err(|_| invalid("truncated xlsx ZIP extra field data"))?;
            if u16_at(header, 0) == 1 {
                return Err(unsupported("xlsx ZIP64 extra field is unsupported"));
            }
        }
        Ok(())
    }

    struct Record<'a> {
        offset: usize,
        name: &'a [u8],
        // Version needed, flags, method and DOS modification time/date.
        metadata: &'a [u8],
        // CRC32, compressed and uncompressed lengths, in on-disk order.
        fields: &'a [u8],
    }

    fn central_record<'a>(directory: &mut &'a [u8], deflate: bool) -> io::Result<Record<'a>> {
        let header = take(directory, 46)?;
        if !header.starts_with(b"PK\x01\x02") {
            return Err(invalid("invalid xlsx ZIP central directory signature"));
        }
        let method = u16_at(header, 10);
        check_method(method, deflate)?;
        let flags = u16_at(header, 8);
        let allowed = if method == 8 { 0x080e } else { 0x0808 };
        if flags & !allowed != 0 || u16_at(header, 34) != 0 {
            return Err(unsupported("unsupported xlsx ZIP flags, encryption or split archive"));
        }
        let name = take(directory, u16_at(header, 28) as usize)?;
        check_extra(take(directory, u16_at(header, 30) as usize)?)?;
        let comment = take(directory, u16_at(header, 32) as usize)?;
        if name.is_empty() || name.contains(&0) || (method == 0 && u32_at(header, 20) != u32_at(header, 24)) {
            return Err(invalid("invalid stored xlsx ZIP name or size"));
        }
        // Interpret external attributes only for known creator systems.
        let is_directory = name.ends_with(b"/")
            || match header[5] {
                0 | 10 => header[38] & 0x10 != 0, // DOS or Windows NTFS
                3 => u16_at(header, 40) & 0xf000 == 0x4000, // Unix S_IFDIR
                _ => false,
            };
        if is_directory && u32_at(header, 24) != 0 {
            return Err(invalid("xlsx ZIP directory entry contains data"));
        }
        // Bit 11 declares UTF-8 for both the file name and the entry comment.
        if flags & 0x0800 != 0
            && (std::str::from_utf8(name).is_err() || std::str::from_utf8(comment).is_err())
        {
            return Err(invalid("invalid UTF-8 xlsx ZIP entry name or comment"));
        }
        Ok(Record {
            offset: u32_at(header, 42) as usize,
            name,
            metadata: &header[6..16],
            fields: &header[16..28],
        })
    }

    fn local_data<'a>(local: &mut &'a [u8], entry: &Record<'_>, deflate: bool) -> io::Result<Cow<'a, [u8]>> {
        let header = take(local, 30)?;
        if !header.starts_with(b"PK\x03\x04") {
            return Err(invalid("invalid xlsx ZIP local signature"));
        }
        check_method(u16_at(header, 8), deflate)?;
        let name = take(local, u16_at(header, 26) as usize)?;
        check_extra(take(local, u16_at(header, 28) as usize)?)?;
        if name != entry.name || &header[4..14] != entry.metadata {
            return Err(invalid("xlsx ZIP local and central headers disagree"));
        }
        let descriptor = u16_at(header, 6) & 8 != 0;
        if &header[14..26] != entry.fields && !(descriptor && header[14..26] == [0; 12]) {
            return Err(invalid("xlsx ZIP local CRC or size mismatch"));
        }
        let data = take(local, u32_at(entry.fields, 4) as usize)?;
        if descriptor {
            // The signature is optional. The CRC itself can equal the signature.
            if !local.starts_with(entry.fields) && local.starts_with(b"PK\x07\x08") {
                take(local, 4)?;
            }
            if take(local, 12)? != entry.fields {
                return Err(invalid("xlsx ZIP data descriptor mismatch"));
            }
        }
        let data = if u16_at(header, 8) == 8 {
            use flate2::{Decompress, FlushDecompress, Status};
            let size = u32_at(entry.fields, 8) as usize;
            let mut decoder = Decompress::new(false);
            let mut output = vec![0; size + 1];
            let status = decoder.decompress(data, &mut output, FlushDecompress::Finish)
                .map_err(|_| invalid("invalid xlsx deflate stream"))?;
            if status != Status::StreamEnd || decoder.total_in() != data.len() as u64
                || decoder.total_out() != size as u64 {
                return Err(invalid("xlsx deflate length mismatch"));
            }
            output.truncate(size);
            Cow::Owned(output)
        } else {
            Cow::Borrowed(data)
        };
        if crc32(&data) != u32_at(entry.fields, 0) {
            return Err(invalid("xlsx ZIP CRC32 mismatch"));
        }
        Ok(data)
    }

    // A comment may itself end with an apparent end record. Check fixed
    // fields only during the scan, then parse the central directory once.
    fn directory(bytes: &[u8]) -> io::Result<(usize, usize, &[u8])> {
        let mut error = None;
        let earliest = bytes.len().saturating_sub(22 + u16::MAX as usize);
        for end in (earliest..bytes.len()).rev() {
            let tail = &bytes[end..];
            if tail.len() < 22 || !tail.starts_with(b"PK\x05\x06")
                || tail.len() != 22 + u16_at(tail, 20) as usize
            {
                continue;
            }
            let count = u16_at(tail, 10) as usize;
            let start = u32_at(tail, 16) as usize;
            let size = u32_at(tail, 12) as usize;
            if u32_at(tail, 4) != 0 || count == u16::MAX as usize {
                error.get_or_insert_with(|| unsupported("split or ZIP64 xlsx archive is unsupported"));
            } else if count > MAX_ZIP_ENTRIES || count != u16_at(tail, 8) as usize {
                error.get_or_insert_with(|| invalid("invalid or excessive xlsx ZIP entry count"));
            } else if end.checked_sub(start) != Some(size) || (count == 0 && end != 0) {
                error.get_or_insert_with(|| invalid("invalid xlsx ZIP central directory bounds"));
            } else if count > 0
                && (start < count * 31
                    || size < count * 47
                    || !bytes[start..end].starts_with(b"PK\x01\x02"))
            {
                // A nonempty name takes at least one byte beyond each
                // 30-byte local and 46-byte central header. A comment can
                // mimic the end record even with consistent offsets.
                error.get_or_insert_with(|| invalid("invalid xlsx ZIP directory range or signature"));
            } else {
                return Ok((count, start, &bytes[start..end]));
            }
        }
        Err(error.unwrap_or_else(|| invalid("missing or truncated xlsx ZIP end record")))
    }

    pub(super) fn read(bytes: &[u8], deflate: bool) -> io::Result<Parts<'_>> {
        let (count, start, mut directory) = directory(bytes)?;
        let mut expanded = 128 * 1024 * 1024usize;
        let mut records = Vec::with_capacity(count);
        let mut names = HashSet::new();
        for _ in 0..count {
            let entry = central_record(&mut directory, deflate)?;
            if deflate {
                expanded = expanded.checked_sub(u32_at(entry.fields, 8) as usize)
                    .ok_or_else(|| invalid("expanded xlsx exceeds 128 MiB"))?;
            }
            if !names.insert(entry.name) {
                return Err(invalid("duplicate xlsx ZIP entry"));
            }
            records.push(entry);
        }
        if !directory.is_empty() {
            return Err(invalid("unexpected xlsx ZIP central directory data"));
        }

        // Walk the local entries exactly once. Never find boundaries by looking
        // for signatures inside arbitrary XML, or re-read overlapping ranges.
        records.sort_unstable_by_key(|record| record.offset);
        let mut local = &bytes[..start];
        let mut sheet = None;
        let mut shared = None;
        for entry in records {
            if entry.offset != start - local.len() {
                return Err(invalid("invalid xlsx ZIP local entry offset"));
            }
            let data = local_data(&mut local, &entry, deflate)?;
            match entry.name {
                b"xl/worksheets/sheet1.xml" => sheet = Some(data),
                b"xl/sharedStrings.xml" => shared = Some(data),
                _ => {}
            }
        }
        if !local.is_empty() {
            return Err(invalid("unexpected data before xlsx ZIP central directory"));
        }
        Ok(Parts {
            sheet: sheet.ok_or_else(|| invalid("missing xl/worksheets/sheet1.xml"))?,
            shared,
        })
    }
}

// Pull just enough UTF-8 XML for the current row. Element matching uses the
// full qualified name, while worksheet code works with local names.
mod xml {
    use super::{
        accept_cell_text, escape_byte, invalid, io, is_xml_char, validate_xml_text,
        MAX_CELL_UNITS, XML_BLOCK_BYTES,
    };
    use std::borrow::Cow;

    // A single displayed string can span multiple <r> runs, CDATA sections
    // and text events. Charge only newly decoded text, before appending it.
    pub(super) struct CellText {
        pub value: String,
        remaining: usize,
    }

    impl CellText {
        pub fn new() -> Self {
            Self {
                value: String::new(),
                remaining: MAX_CELL_UNITS,
            }
        }

        fn append(&mut self, text: &str) -> io::Result<()> {
            accept_cell_text(&mut self.remaining, text, |part| {
                self.value.push_str(part);
                Ok(())
            })
        }
    }

    pub(super) struct Tag<'a> {
        pub name: &'a str,
        attributes: Vec<(&'a str, Cow<'a, str>)>,
    }

    impl Tag<'_> {
        pub fn attr(&self, name: &str) -> Option<&str> {
            self.attributes.iter().find(|(key, _)| *key == name)
                .map(|(_, value)| value.as_ref())
        }
    }

    pub(super) struct Reader<'a> {
        rest: &'a str,
        stack: Vec<&'a str>,
        empty: bool,
    }

    pub(super) fn space(c: char) -> bool {
        matches!(c, ' ' | '\t' | '\r' | '\n')
    }

    // XML 1.0 (fifth edition), NameStartChar without ':'. A qualified
    // name permits one colon between two independently valid parts.
    fn name_start(ch: char) -> bool {
        matches!(ch,
            'A'..='Z' | '_' | 'a'..='z' | '\u{c0}'..='\u{d6}' | '\u{d8}'..='\u{f6}'
            | '\u{f8}'..='\u{2ff}' | '\u{370}'..='\u{37d}' | '\u{37f}'..='\u{1fff}'
            | '\u{200c}'..='\u{200d}' | '\u{2070}'..='\u{218f}' | '\u{2c00}'..='\u{2fef}'
            | '\u{3001}'..='\u{d7ff}' | '\u{f900}'..='\u{fdcf}' | '\u{fdf0}'..='\u{fffd}'
            | '\u{10000}'..='\u{effff}'
        )
    }

    fn name_char(ch: char) -> bool {
        name_start(ch)
            || matches!(ch, '-' | '.' | '0'..='9' | '·' | '\u{300}'..='\u{36f}' | '\u{203f}'..='\u{2040}')
    }

    impl<'a> Reader<'a> {
        pub fn open(bytes: &'a [u8], root: &str) -> io::Result<Self> {
            let text = std::str::from_utf8(bytes).map_err(|_| invalid("invalid xlsx XML UTF-8"))?;
            let mut xml = Self {
                rest: text.strip_prefix('\u{feff}').unwrap_or(text),
                stack: Vec::new(),
                empty: false,
            };
            if let Some(rest) = xml.rest.strip_prefix("<?xml").filter(|s| s.starts_with(space)) {
                xml.rest = rest;
                xml.declaration()?;
            }
            if xml.child()?.is_none_or(|tag| tag.name != root) {
                return Err(invalid("missing or unexpected xlsx XML root"));
            }
            Ok(xml)
        }

        pub fn finish(mut self) -> io::Result<()> {
            if !self.stack.is_empty() || self.child()?.is_some() {
                return Err(invalid("unexpected trailing xlsx XML"));
            }
            Ok(())
        }

        // Read one direct child, or consume the parent's closing tag.
        pub fn child(&mut self) -> io::Result<Option<Tag<'a>>> {
            self.next_tag(|text| {
                if !text.chars().all(space) {
                    return Err(invalid("unexpected text in xlsx XML"));
                }
                Ok(())
            })
        }

        // In worksheets, rows, cells and shared string tables, the optional
        // extension list is the last child. Its contents are not sheet data.
        pub fn child_before_extensions(&mut self, parent: &str) -> io::Result<Option<Tag<'a>>> {
            let child = self.child()?;
            if child.as_ref().is_some_and(|tag| tag.name == "extLst") {
                self.skip()?;
                if self.child()?.is_some() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("unexpected element after xlsx {parent} extensions"),
                    ));
                }
                return Ok(None);
            }
            Ok(child)
        }

        pub fn skip(&mut self) -> io::Result<()> {
            let depth = self.stack.len();
            while self.stack.len() >= depth {
                self.next_tag(|_| Ok(()))?;
            }
            Ok(())
        }

        // Bound decoded fields that need no retained copy of the full text.
        pub fn bounded_text(
            &mut self,
            nested_error: &'static str,
            mut emit: impl FnMut(&str) -> io::Result<()>,
        ) -> io::Result<()> {
            let mut remaining = MAX_CELL_UNITS;
            let child = self.next_tag(|text| accept_cell_text(&mut remaining, text, &mut emit))?;
            if child.is_some() {
                return Err(invalid(nested_error));
            }
            Ok(())
        }

        // Decode each ST_Xstring independently after XML decoding. Carry
        // only an incomplete ASCII escape and a possible high surrogate
        // between text spans. Never scan the emitted text a second time.
        pub fn string_text(
            &mut self,
            nested_error: &'static str,
            mut emit: impl FnMut(&str) -> io::Result<()>,
        ) -> io::Result<()> {
            let mut prefix = String::new();
            let mut high = None;
            let unpaired = || invalid("unpaired xlsx string surrogate");
            let child = self.next_tag(|mut text| {
                while let Some(&byte) = text.as_bytes().first() {
                    if !escape_byte(prefix.len(), byte) {
                        if high.is_some() {
                            return Err(unpaired());
                        }
                        if !prefix.is_empty() {
                            emit(&prefix)?;
                            prefix.clear();
                        }
                        // Leave a mismatched '_' for the next candidate.
                        let end = text.find('_').unwrap_or(text.len());
                        emit(&text[..end])?;
                        text = &text[end..];
                        continue;
                    }
                    prefix.push(char::from(byte));
                    text = &text[1..]; // Matched bytes are always ASCII.
                    if prefix.len() == 7 {
                        let unit = u16::from_str_radix(&prefix[2..6], 16)
                            .map_err(|_| invalid("invalid xlsx string escape"))?;
                        prefix.clear();
                        if high.is_none() && (0xd800..=0xdbff).contains(&unit) {
                            high = Some(unit);
                            continue;
                        }
                        let units = high.take().into_iter().chain([unit]);
                        let ch = char::decode_utf16(units)
                            .next()
                            .and_then(Result::ok)
                            .ok_or_else(unpaired)?;
                        if !is_xml_char(ch) {
                            return Err(invalid("xlsx escape contains an XML 1.0 control character"));
                        }
                        emit(ch.encode_utf8(&mut [0; 4]))?;
                    }
                }
                Ok(())
            })?;
            if child.is_some() {
                return Err(invalid(nested_error));
            }
            if high.is_some() {
                return Err(unpaired());
            }
            emit(&prefix)
        }

        pub fn append_string(&mut self, cell: &mut CellText) -> io::Result<()> {
            self.string_text("nested markup in xlsx XML value", |text| cell.append(text))
        }

        fn eat(&mut self, prefix: &str) -> bool {
            if let Some(rest) = self.rest.strip_prefix(prefix) {
                self.rest = rest;
                true
            } else {
                false
            }
        }

        fn until(&mut self, delimiter: &str) -> io::Result<&'a str> {
            let (value, rest) = self.rest.split_once(delimiter)
                .ok_or_else(|| invalid("unterminated xlsx XML markup"))?;
            self.rest = rest;
            validate_xml_text(value)?;
            Ok(value)
        }

        fn name_part(&mut self) -> io::Result<()> {
            if !self.rest.starts_with(name_start) {
                return Err(invalid("invalid xlsx XML name"));
            }
            self.rest = self.rest.trim_start_matches(name_char);
            Ok(())
        }

        fn name(&mut self) -> io::Result<&'a str> {
            let start = self.rest;
            self.name_part()?;
            if self.eat(":") {
                self.name_part()?;
                if self.rest.starts_with(':') {
                    return Err(invalid("invalid xlsx XML name"));
                }
            }
            Ok(&start[..start.len() - self.rest.len()])
        }

        fn attribute(&mut self) -> io::Result<(&'a str, &'a str)> {
            let key = self.name()?;
            self.rest = self.rest.trim_start_matches(space);
            if !self.eat("=") {
                return Err(invalid("missing xlsx XML attribute value"));
            }
            self.rest = self.rest.trim_start_matches(space);
            let raw = if self.eat("\"") {
                self.until("\"")?
            } else if self.eat("'") {
                self.until("'")?
            } else {
                return Err(invalid("unquoted xlsx XML attribute"));
            };
            if raw.contains('<') {
                return Err(invalid("invalid xlsx XML attribute value"));
            }
            Ok((key, raw))
        }

        fn declaration(&mut self) -> io::Result<()> {
            self.rest = self.rest.trim_start_matches(space);
            if self.attribute()? != ("version", "1.0") {
                return Err(invalid("expected xlsx XML version 1.0"));
            }
            let mut encoding = false;
            let mut standalone = false;
            loop {
                let before = self.rest.len();
                self.rest = self.rest.trim_start_matches(space);
                if self.eat("?>") {
                    return Ok(());
                }
                if before == self.rest.len() || standalone {
                    return Err(invalid("invalid xlsx XML declaration"));
                }
                match self.attribute()? {
                    ("encoding", value) if !encoding && value.eq_ignore_ascii_case("UTF-8") => {
                        encoding = true;
                    }
                    ("standalone", "yes" | "no") => standalone = true,
                    _ => return Err(invalid("invalid xlsx XML declaration or non-UTF-8 encoding")),
                }
            }
        }

        fn start(&mut self) -> io::Result<Tag<'a>> {
            if self.stack.len() >= 64 {
                return Err(invalid("excessive xlsx XML nesting"));
            }
            let name = self.name()?;
            let mut attributes = Vec::new();
            loop {
                let before = self.rest.len();
                self.rest = self.rest.trim_start_matches(space);
                self.empty = self.eat("/>");
                if self.empty || self.eat(">") {
                    break;
                }
                if before == self.rest.len() || attributes.len() >= 128 {
                    return Err(invalid("invalid or excessive xlsx XML attributes"));
                }
                let (key, raw) = self.attribute()?;
                if attributes.iter().any(|(old, _)| *old == key) {
                    return Err(invalid("duplicate xlsx XML attribute"));
                }
                let value = if raw.contains(['&', '\r']) {
                    let mut value = String::new();
                    decode(raw, Content::Attribute, &mut |part| {
                        value.push_str(part);
                        Ok(())
                    })?;
                    Cow::Owned(value)
                } else {
                    Cow::Borrowed(raw)
                };
                attributes.push((key, value));
            }
            self.stack.push(name);
            let local = name.rsplit_once(':').map_or(name, |(_, local)| local);
            Ok(Tag { name: local, attributes })
        }

        // Deliver decoded spans as they arrive. Even a single XML text node
        // can exceed the cell limit by many MiB. Do not build a copy of it.
        fn next_tag(
            &mut self,
            mut emit: impl FnMut(&str) -> io::Result<()>,
        ) -> io::Result<Option<Tag<'a>>> {
            if self.empty {
                self.empty = false;
                self.stack.pop();
                return Ok(None);
            }
            loop {
                if self.rest.is_empty() {
                    return if self.stack.is_empty() {
                        Ok(None)
                    } else {
                        Err(invalid("unclosed xlsx XML element"))
                    };
                }
                if !self.eat("<") {
                    if self.stack.is_empty() {
                        self.rest = self.rest.trim_start_matches(space);
                        if !self.rest.is_empty() && !self.rest.starts_with('<') {
                            return Err(invalid("unexpected text outside xlsx XML root"));
                        }
                    } else {
                        self.rest = decode(self.rest, Content::Text, &mut emit)?;
                    }
                    continue;
                }
                if self.eat("/") {
                    let name = self.name()?;
                    self.rest = self.rest.trim_start_matches(space);
                    if !self.eat(">") || self.stack.pop() != Some(name) {
                        return Err(invalid("mismatched xlsx XML closing tag"));
                    }
                    return Ok(None);
                }
                if self.eat("?") {
                    let target = self.name()?;
                    if target.eq_ignore_ascii_case("xml")
                        || !(self.rest.starts_with(space) || self.rest.starts_with("?>"))
                    {
                        return Err(invalid("misplaced xlsx XML declaration or invalid instruction"));
                    }
                    self.until("?>")?;
                } else if self.eat("!--") {
                    let comment = self.until("-->")?;
                    if comment.contains("--") || comment.ends_with('-') {
                        return Err(invalid("invalid xlsx XML comment"));
                    }
                } else if self.eat("![CDATA[") {
                    if self.stack.is_empty() {
                        return Err(invalid("CDATA outside xlsx XML root"));
                    }
                    self.rest = decode(self.rest, Content::Cdata, &mut emit)?;
                } else if self.eat("!") {
                    return Err(invalid("DTD and declarations are forbidden in xlsx XML"));
                } else {
                    return self.start().map(Some);
                }
            }
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Content {
        Text,
        Cdata,
        Attribute,
    }

    // Emit bounded spans before inspecting later markup. Look ahead in the
    // original input so that CRLF, UTF-8, entities and ]]> stay intact even
    // at a span boundary. Attribute values already exclude their quotes.
    fn decode<'a>(
        mut text: &'a str,
        kind: Content,
        emit: &mut impl FnMut(&str) -> io::Result<()>,
    ) -> io::Result<&'a str> {
        while !text.is_empty() {
            let mut end = 0;
            for ch in text.chars() {
                if end + ch.len_utf8() > XML_BLOCK_BYTES
                    || ch == '\r'
                    || !is_xml_char(ch)
                    || (kind != Content::Cdata && ch == '&')
                    || (kind == Content::Text && ch == '<')
                    || (kind != Content::Attribute && ch == ']' && text[end..].starts_with("]]>"))
                {
                    break;
                }
                end += ch.len_utf8();
            }
            if end > 0 {
                emit(&text[..end])?;
                text = &text[end..];
            } else if let Some(rest) = text.strip_prefix('\r') {
                // Normalize only literal line endings. A referenced CR survives.
                emit("\n")?;
                text = rest.strip_prefix('\n').unwrap_or(rest);
            } else if let Some(rest) = text.strip_prefix('&') {
                let (value, rest) = entity(rest)?;
                emit(value.encode_utf8(&mut [0; 4]))?;
                text = rest;
            } else if text.starts_with('<') {
                return Ok(text);
            } else if let Some(rest) = text.strip_prefix("]]>") {
                if kind != Content::Cdata {
                    return Err(invalid("unexpected CDATA end in xlsx XML"));
                }
                return Ok(rest);
            } else {
                return Err(invalid("xlsx text contains an XML 1.0 control character"));
            }
        }
        if kind == Content::Cdata {
            return Err(invalid("unterminated xlsx XML markup"));
        }
        Ok(text)
    }

    fn entity(text: &str) -> io::Result<(char, &str)> {
        let end = text.find([';', '&', '<'])
            .filter(|&i| text.as_bytes()[i] == b';')
            .ok_or_else(|| invalid("unterminated xlsx XML entity"))?;
        let value = match &text[..end] {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            reference => {
                let (digits, radix) = if let Some(hex) = reference.strip_prefix("#x") {
                    (hex, 16)
                } else if let Some(decimal) = reference.strip_prefix('#') {
                    (decimal, 10)
                } else {
                    return Err(invalid("unknown xlsx XML entity"));
                };
                if digits.starts_with('+') {
                    return Err(invalid("invalid xlsx XML character reference"));
                }
                u32::from_str_radix(digits, radix).ok()
                    .and_then(char::from_u32)
                    .filter(|&c| is_xml_char(c))
                    .ok_or_else(|| invalid("invalid xlsx XML character reference"))?
            }
        };
        Ok((value, &text[end + 1..]))
    }
}

fn read_shared_strings(bytes: &[u8]) -> io::Result<Vec<String>> {
    let mut xml = xml::Reader::open(bytes, "sst")?;
    let mut strings = Vec::new();
    // Do not reserve memory from the untrusted count/uniqueCount attributes.
    while let Some(tag) = xml.child_before_extensions("shared string table")? {
        match tag.name {
            "si" if strings.len() < MAX_SHARED_STRINGS => strings.push(read_string(&mut xml)?),
            "si" => return Err(invalid("too many xlsx shared strings")),
            _ => return Err(invalid("unexpected xlsx shared string element")),
        }
    }
    xml.finish()?;
    Ok(strings)
}

// Both <si> and <is> contain either plain text or rich text runs. Phonetic
// annotations also have <t> children, but are not part of the displayed text.
fn read_string(xml: &mut xml::Reader<'_>) -> io::Result<String> {
    let mut text = xml::CellText::new();
    let mut plain = false;
    let mut rich = false;
    let mut phonetic = false;
    while let Some(tag) = xml.child()? {
        match tag.name {
            "t" if !plain && !rich && !phonetic => {
                plain = true;
                xml.append_string(&mut text)?;
            }
            "r" if !plain && !phonetic => {
                rich = true;
                let mut part = xml.child()?;
                if part.as_ref().is_some_and(|p| p.name == "rPr") {
                    xml.skip()?;
                    part = xml.child()?;
                }
                if part.is_none_or(|p| p.name != "t") {
                    return Err(invalid("missing xlsx rich text run value"));
                }
                xml.append_string(&mut text)?;
                if xml.child()?.is_some() {
                    return Err(invalid("unexpected xlsx rich text element"));
                }
            }
            "rPh" => {
                phonetic = true;
                if xml.child()?.is_none_or(|p| p.name != "t") {
                    return Err(invalid("missing xlsx phonetic run value"));
                }
                let mut remaining = MAX_CELL_UNITS;
                xml.string_text("nested markup in xlsx phonetic run", |part| {
                    accept_cell_text(&mut remaining, part, |_| Ok(()))
                })?;
                if xml.child()?.is_some() {
                    return Err(invalid("unexpected xlsx phonetic run element"));
                }
            }
            "phoneticPr" => {
                xml.skip()?;
                if xml.child()?.is_some() {
                    return Err(invalid("unexpected element after xlsx phonetic properties"));
                }
                break;
            }
            _ => return Err(invalid("unexpected xlsx string element")),
        }
    }
    Ok(text.value)
}

fn decimal(value: &str) -> io::Result<usize> {
    if !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid("expected an unsigned xlsx index"));
    }
    value.parse().map_err(|_| invalid("invalid xlsx index"))
}

// Return a zero-based column and a one-based worksheet row.
fn position(reference: &str) -> io::Result<(usize, usize)> {
    let mut column = 0;
    let mut letters = 0;
    for byte in reference.bytes().take_while(u8::is_ascii_alphabetic) {
        column = column * 26 + usize::from(byte.to_ascii_uppercase() - b'A' + 1);
        if column > MAX_COLUMNS {
            return Err(invalid("xlsx column exceeds XFD"));
        }
        letters += 1;
    }
    if column == 0 {
        return Err(invalid("missing xlsx column in cell reference"));
    }
    Ok((column - 1, decimal(&reference[letters..])?))
}

// Shared formula ids label groups of formulas. They never index sharedStrings.
fn check_formula(tag: &xml::Tag<'_>) -> io::Result<()> {
    match (tag.attr("t").unwrap_or("normal"), tag.attr("si")) {
        ("normal" | "array" | "dataTable", None) => Ok(()),
        ("shared", Some(id)) => {
            let id = id.trim_matches(xml::space);
            if id.bytes().all(|b| b.is_ascii_digit()) && id.parse::<u32>().is_ok() {
                Ok(())
            } else {
                Err(invalid("invalid xlsx shared formula index"))
            }
        }
        _ => Err(invalid("invalid xlsx formula type or shared index")),
    }
}

// Import accepts +01, .5 and 1. as well as exponents. Keep the grammar
// state across XML events, without parsing the value as a machine number.
#[derive(Clone, Copy)]
enum CacheToken {
    Number,
    Sign,
    LeadingPoint,
    Integer,
    Fraction,
    Exponent,
    ExponentSign,
    ExponentDigits,
    Boolean,
    Literal(&'static [u8]),
    End,
}

impl CacheToken {
    fn complete(self) -> bool {
        use CacheToken::*;
        matches!(self, Integer | Fraction | ExponentDigits | Literal([]) | End)
    }

    fn next(self, byte: u8) -> Option<Self> {
        use CacheToken::*;
        Some(match (self, byte) {
            (Number | Boolean, b' ' | b'\t' | b'\r' | b'\n') => self,
            (Number, b'+' | b'-') => Sign,
            (Number | Sign, b'.') => LeadingPoint,
            (Number | Sign | Integer, b'0'..=b'9') => Integer,
            (Integer, b'.') | (LeadingPoint | Fraction, b'0'..=b'9') => Fraction,
            (Integer | Fraction, b'e' | b'E') => Exponent,
            (Exponent, b'+' | b'-') => ExponentSign,
            (Exponent | ExponentSign | ExponentDigits, b'0'..=b'9') => ExponentDigits,
            (Boolean, b'0' | b'1') => End,
            (Boolean, b't') => Literal(b"rue"),
            (Boolean, b'f') => Literal(b"alse"),
            (Literal([first, rest @ ..]), b) if *first == b => Literal(rest),
            (_, b' ' | b'\t' | b'\r' | b'\n') if self.complete() => End,
            _ => return None,
        })
    }
}

fn read_cache(xml: &mut xml::Reader<'_>, kind: &str) -> io::Result<String> {
    let mut token = match kind {
        "n" => Some(CacheToken::Number),
        "b" => Some(CacheToken::Boolean),
        _ => None, // Dates and errors are opaque.
    };
    let bad_token = || invalid(if kind == "b" {
        "invalid xlsx boolean cache"
    } else {
        "invalid xlsx numeric cache"
    });
    let mut cache = String::new();
    xml.bounded_text("nested markup in xlsx XML value", |part| {
        if let Some(state) = &mut token {
            *state = part.bytes().try_fold(*state, CacheToken::next).ok_or_else(bad_token)?;
        }
        cache.push_str(part);
        Ok(())
    })?;
    // An empty cache denotes NULL. Padding alone is not a token.
    if !cache.is_empty() && token.is_some_and(|state| !state.complete()) {
        return Err(bad_token());
    }
    Ok(cache)
}

struct Values<'a> {
    shared: &'a [String],
    // Repeated shared-string references can expand a small archive many times.
    shared_bytes_left: usize,
}

impl Values<'_> {
    fn shared_string(&mut self, xml: &mut xml::Reader<'_>) -> io::Result<String> {
        // Text may be split by comments, entities or CDATA. Keep only the
        // running index and whether whitespace has ended the digit sequence.
        let mut index = None;
        let mut trailing_space = false;
        xml.bounded_text("nested markup in xlsx XML value", |part| {
            for ch in part.chars() {
                if xml::space(ch) {
                    trailing_space = index.is_some();
                } else if !trailing_space && ch.is_ascii_digit() {
                    // The preceding prefix was below MAX_SHARED_STRINGS.
                    let next = index.unwrap_or(0) * 10 + usize::from(ch as u8 - b'0');
                    if next >= self.shared.len() {
                        return Err(invalid("xlsx shared string index out of range"));
                    }
                    index = Some(next);
                } else {
                    return Err(invalid("invalid xlsx shared string index"));
                }
            }
            Ok(())
        })?;
        let index = index.ok_or_else(|| invalid("invalid xlsx shared string index"))?;
        let item = &self.shared[index];
        self.shared_bytes_left = self.shared_bytes_left.checked_sub(item.len())
            .ok_or_else(|| invalid("expanded xlsx shared strings exceed 64 MiB"))?;
        Ok(item.clone())
    }

    fn read_cell(&mut self, xml: &mut xml::Reader<'_>, kind: &str) -> io::Result<Cell> {
        if !matches!(kind, "inlineStr" | "s" | "n" | "str" | "b" | "d" | "e") {
            return Err(unsupported("unsupported xlsx cell type"));
        }
        let mut value = None;
        let mut formula = false;
        while let Some(tag) = xml.child_before_extensions("cell")? {
            match tag.name {
                "is" if kind == "inlineStr" && value.is_none() => {
                    value = Some(read_string(xml)?);
                }
                "v" if kind == "s" && value.is_none() => {
                    value = Some(self.shared_string(xml)?);
                }
                "v" if kind == "str" && value.is_none() => {
                    let mut cache = xml::CellText::new();
                    xml.append_string(&mut cache)?;
                    value = Some(cache.value);
                }
                "v" if kind != "inlineStr" && value.is_none() => {
                    value = Some(read_cache(xml, kind)?);
                }
                // Never execute a formula. Only the cached value is imported.
                "f" if !formula && value.is_none() && kind != "inlineStr" => {
                    formula = true;
                    check_formula(&tag)?;
                    xml.bounded_text("nested markup in xlsx formula", |_| Ok(()))?;
                }
                "f" => return Err(invalid("misplaced or duplicate xlsx formula")),
                _ => return Err(invalid("unexpected or duplicate xlsx cell value")),
            }
        }
        Ok(value.filter(|text| !text.is_empty() || matches!(kind, "inlineStr" | "str" | "s")))
    }

    fn read_row(
        &mut self,
        xml: &mut xml::Reader<'_>,
        tag: &xml::Tag<'_>,
        previous: usize,
        width: Option<usize>,
    ) -> io::Result<(usize, Row)> {
        let mut number = tag.attr("r").map(decimal).transpose()?;
        let out_of_range = |row| row <= previous || row > MAX_ROWS;
        if previous == MAX_ROWS || number.is_some_and(out_of_range) {
            return Err(invalid("invalid or non-increasing xlsx row number"));
        }
        let mut next_column = 0;
        // An explicit NULL must still occupy its coordinate for duplicate checks.
        let mut slots: Vec<Option<Cell>> = Vec::new();
        while let Some(cell) = xml.child_before_extensions("row")? {
            if cell.name != "c" {
                return Err(invalid("expected an xlsx cell"));
            }
            let column = if let Some(reference) = cell.attr("r") {
                let (column, row) = position(reference)?;
                if *number.get_or_insert(row) != row {
                    return Err(invalid("xlsx cell reference disagrees with row"));
                }
                if out_of_range(row) {
                    return Err(invalid("invalid or non-increasing xlsx row number"));
                }
                column
            } else {
                next_column
            };
            if column >= width.unwrap_or(MAX_COLUMNS) {
                return Err(invalid("xlsx cell exceeds header width or column limit"));
            }
            next_column = column + 1;
            if next_column > slots.len() {
                slots.resize(next_column, None);
            }
            if slots[column].is_some() {
                return Err(invalid("duplicate xlsx cell reference"));
            }
            slots[column] = Some(self.read_cell(xml, cell.attr("t").unwrap_or("n"))?);
        }
        let number = number.unwrap_or(previous + 1);
        let row = slots.into_iter().map(Option::flatten).collect();
        Ok((number, row))
    }
}

fn read_worksheet(bytes: &[u8], shared: &[String], sink: &mut ImportSink<'_>) -> io::Result<()> {
    let mut xml = xml::Reader::open(bytes, "worksheet")?;
    let mut values = Values { shared, shared_bytes_left: MAX_SHARED_BYTES };
    let mut found = false;
    let mut width = None;
    let mut previous = 0;
    // Bound work from very wide sparse headers followed by tiny empty rows.
    let mut cells_left = MAX_DATA_CELLS;
    while let Some(tag) = xml.child_before_extensions("worksheet")? {
        if matches!(tag.name, "row" | "c" | "f") {
            return Err(invalid("xlsx row, cell or formula outside sheetData"));
        }
        if tag.name != "sheetData" {
            xml.skip()?;
            continue;
        }
        if found {
            return Err(invalid("duplicate xlsx sheetData"));
        }
        found = true;
        while let Some(tag) = xml.child()? {
            if tag.name != "row" {
                return Err(invalid("expected an xlsx row"));
            }
            // Even a sparse or empty row will be padded to the header width.
            // Reserve it before decoding cells or copying shared strings.
            if let Some(columns) = width {
                cells_left = cells_left.checked_sub(columns)
                    .ok_or_else(|| invalid("xlsx exceeds 16,777,216 data cells"))?;
            }
            let (number, mut row) = values.read_row(&mut xml, &tag, previous, width)?;
            previous = number;
            if let Some(columns) = width {
                row.resize(columns, None);
                sink.push(row)?;
            } else {
                width = Some(row.len());
                sink.set_columns(row.into_iter().map(Option::unwrap_or_default).collect())?;
            }
            if sink.is_full() {
                return Ok(());
            }
        }
    }
    xml.finish()?;
    if !found {
        return Err(invalid("missing xlsx sheetData"));
    }
    if width.is_none() {
        sink.set_columns(Vec::new())?;
    }
    Ok(())
}
