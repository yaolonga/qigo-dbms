use crate::{invalid, json, Cell, ExportOptions, Exporter, ImportSink, Importer, Row};
use std::cell::RefCell;
use std::io::{self, BufRead, ErrorKind, Read, Write};

const MAX_COLUMNS: usize = 16_384;
const MAX_ROWS: usize = 1_048_576;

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
pub struct Xlsx;

impl Exporter for Xlsx {
    fn begin(&self, options: &ExportOptions<'_>, out: &mut dyn Write) -> io::Result<()> {
        // A zero-width source has no representable worksheet header. Keeping
        // this direction unsupported also preserves the registry's existing
        // no-poll behavior for an empty column set.
        if options.columns.is_empty() {
            return Err(io::Error::new(
                ErrorKind::Unsupported,
                "xlsx requires at least one column",
            ));
        }
        if options.columns.len() > MAX_COLUMNS {
            return Err(invalid_input("xlsx has more than 16,384 columns"));
        }

        ARCHIVE.with(|slot| {
            let mut slot = slot.borrow_mut();
            *slot = None;
            let mut archive = Archive::new();
            let result = (|| {
                archive.add_static("[Content_Types].xml", CONTENT_TYPES, out)?;
                archive.add_static("_rels/.rels", ROOT_RELS, out)?;
                archive.add_static("xl/workbook.xml", WORKBOOK, out)?;
                archive.add_static("xl/_rels/workbook.xml.rels", WORKBOOK_RELS, out)?;
                archive.start_worksheet(out)?;
                archive.sheet_bytes(SHEET_START, out)?;
                for (column, name) in options.columns.iter().enumerate() {
                    write_text_cell(&mut archive, out, column, 1, name)?;
                }
                archive.sheet_bytes(b"</row>", out)
            })();

            if result.is_ok() {
                *slot = Some(archive);
            }
            result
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
    worksheet: usize,
    offset: u64,
    sheet_size: u64,
    sheet_crc: u32,
}

struct Entry {
    name: &'static str,
    crc: u32,
    size: u32,
    offset: u32,
    descriptor: bool,
}

impl Archive {
    fn new() -> Self {
        Self {
            entries: Vec::with_capacity(5),
            worksheet: 0,
            offset: 0,
            sheet_size: 0,
            sheet_crc: !0,
        }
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

    fn sheet_bytes(&mut self, bytes: &[u8], out: &mut dyn Write) -> io::Result<()> {
        let next = self
            .sheet_size
            .checked_add(bytes.len() as u64)
            .ok_or_else(|| invalid_input("xlsx worksheet is too large"))?;
        if next > u32::MAX as u64 {
            return Err(invalid_input("xlsx worksheet exceeds ZIP32 size"));
        }
        out.write_all(bytes)?;
        self.offset += bytes.len() as u64;
        self.sheet_size = next;
        self.sheet_crc = crc32_update(self.sheet_crc, bytes);
        Ok(())
    }

    fn write_row(&mut self, index: usize, row: &[Cell], out: &mut dyn Write) -> io::Result<()> {
        let row_number = index
            .checked_add(2)
            .filter(|number| *number <= MAX_ROWS)
            .ok_or_else(|| invalid_input("xlsx has more than 1,048,576 rows"))?;
        if row.len() > MAX_COLUMNS {
            return Err(invalid_input("xlsx has more than 16,384 columns"));
        }

        let open = format!("<row r=\"{row_number}\">");
        self.sheet_bytes(open.as_bytes(), out)?;
        for (column, cell) in row.iter().enumerate() {
            match cell {
                None => write_null_cell(self, out, column, row_number)?,
                Some(value) if json::valid_number(value.as_bytes()) => {
                    write_number_cell(self, out, column, row_number, value)?
                }
                Some(value) => write_text_cell(self, out, column, row_number, value)?,
            }
        }
        self.sheet_bytes(b"</row>", out)
    }

    fn finish(&mut self, out: &mut dyn Write) -> io::Result<()> {
        self.sheet_bytes(SHEET_END, out)?;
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
    validate_xml_text(value)?;
    let reference = cell_reference(column, row);
    let prefix = format!(
        "<c r=\"{reference}\" t=\"inlineStr\"><is><t xml:space=\"preserve\">"
    );
    archive.sheet_bytes(prefix.as_bytes(), out)?;
    write_escaped_xml(archive, out, value)?;
    archive.sheet_bytes(b"</t></is></c>", out)
}

fn validate_xml_text(value: &str) -> io::Result<()> {
    if value.chars().any(|ch| !is_xml_char(ch)) {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "xlsx text contains an XML 1.0 control character",
        ));
    }
    Ok(())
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

impl Importer for Xlsx {
    fn import(&self, input: &mut dyn BufRead, sink: &mut ImportSink<'_>) -> io::Result<()> {
        let prefix = input.fill_buf()?;
        if !b"PK".starts_with(&prefix[..prefix.len().min(2)]) {
            // Leave non-ZIP streams available for other formats.
            return Err(unsupported("xlsx requires a ZIP archive"));
        }
        let mut bytes = Vec::new();
        input.take(MAX_ZIP_BYTES as u64).read_to_end(&mut bytes)?;
        if bytes.len() == MAX_ZIP_BYTES && !input.fill_buf()?.is_empty() {
            return Err(invalid("xlsx ZIP exceeds 64 MiB"));
        }
        let parts = zip::read(&bytes)?;
        let shared = match parts.shared {
            Some(xml) => read_shared_strings(xml)?,
            None => Vec::new(),
        };
        read_worksheet(parts.sheet, &shared, sink)
    }
}

fn unsupported(message: &'static str) -> io::Error {
    io::Error::new(ErrorKind::Unsupported, message)
}

mod zip {
    use super::{crc32, invalid, io, unsupported, MAX_ZIP_ENTRIES};
    use std::collections::HashSet;

    pub(super) struct Parts<'a> {
        pub sheet: &'a [u8],
        pub shared: Option<&'a [u8]>,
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

    fn check_method(method: u16) -> io::Result<()> {
        match method {
            0 => Ok(()),
            8 => Err(unsupported("xlsx ZIP deflate is unsupported (stored entries only)")),
            _ => Err(unsupported("unsupported xlsx ZIP compression method")),
        }
    }

    struct Record<'a> {
        offset: usize,
        name: &'a [u8],
        flags: u16,
        // CRC32, compressed and uncompressed lengths, in on-disk order.
        fields: &'a [u8],
    }

    fn central_record<'a>(directory: &mut &'a [u8]) -> io::Result<Record<'a>> {
        let header = take(directory, 46)?;
        if !header.starts_with(b"PK\x01\x02") {
            return Err(invalid("invalid xlsx ZIP central directory signature"));
        }
        check_method(u16_at(header, 10))?;
        let flags = u16_at(header, 8);
        if flags & !0x0808 != 0 || u16_at(header, 34) != 0 {
            return Err(unsupported("unsupported xlsx ZIP flags, encryption or split archive"));
        }
        let name = take(directory, u16_at(header, 28) as usize)?;
        take(directory, u16_at(header, 30) as usize)?;
        take(directory, u16_at(header, 32) as usize)?;
        if name.is_empty() || u32_at(header, 20) != u32_at(header, 24) {
            return Err(invalid("invalid stored xlsx ZIP name or size"));
        }
        Ok(Record {
            offset: u32_at(header, 42) as usize,
            name,
            flags,
            fields: &header[16..28],
        })
    }

    fn local_data<'a>(local: &mut &'a [u8], entry: &Record<'_>) -> io::Result<&'a [u8]> {
        let header = take(local, 30)?;
        if !header.starts_with(b"PK\x03\x04") {
            return Err(invalid("invalid xlsx ZIP local signature"));
        }
        check_method(u16_at(header, 8))?;
        let name = take(local, u16_at(header, 26) as usize)?;
        take(local, u16_at(header, 28) as usize)?;
        if name != entry.name || u16_at(header, 6) != entry.flags {
            return Err(invalid("xlsx ZIP local and central headers disagree"));
        }
        let descriptor = entry.flags & 8 != 0;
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
        if crc32(data) != u32_at(entry.fields, 0) {
            return Err(invalid("xlsx ZIP CRC32 mismatch"));
        }
        Ok(data)
    }

    pub(super) fn read(bytes: &[u8]) -> io::Result<Parts<'_>> {
        // An end record can be followed by at most 65535 comment bytes.
        let end = (bytes.len().saturating_sub(22 + u16::MAX as usize)..bytes.len())
            .rev()
            .find(|&i| {
                let tail = &bytes[i..];
                tail.len() >= 22 && tail.starts_with(b"PK\x05\x06")
                    && tail.len() == 22 + u16_at(tail, 20) as usize
            })
            .ok_or_else(|| invalid("missing or truncated xlsx ZIP end record"))?;
        let trailer = &bytes[end..];
        let count = u16_at(trailer, 10) as usize;
        if u32_at(trailer, 4) != 0 || count == u16::MAX as usize {
            return Err(unsupported("split or ZIP64 xlsx archive is unsupported"));
        }
        if count > MAX_ZIP_ENTRIES || count != u16_at(trailer, 8) as usize {
            return Err(invalid("invalid or excessive xlsx ZIP entry count"));
        }
        let start = u32_at(trailer, 16) as usize;
        let mut directory = bytes.get(start..end)
            .filter(|slice| slice.len() == u32_at(trailer, 12) as usize)
            .ok_or_else(|| invalid("invalid xlsx ZIP central directory bounds"))?;
        let mut records = Vec::with_capacity(count);
        let mut names = HashSet::new();
        for _ in 0..count {
            let entry = central_record(&mut directory)?;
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
            let data = local_data(&mut local, &entry)?;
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
    use super::{invalid, io, is_xml_char, validate_xml_text};
    use std::borrow::Cow;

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

    enum Event<'a> {
        Start(Tag<'a>),
        Text(Cow<'a, str>),
        End,
    }

    pub(super) struct Reader<'a> {
        rest: &'a str,
        stack: Vec<&'a str>,
        empty: bool,
    }

    fn space(c: char) -> bool {
        matches!(c, ' ' | '\t' | '\r' | '\n')
    }

    impl<'a> Reader<'a> {
        pub fn open(bytes: &'a [u8], root: &str) -> io::Result<Self> {
            let text = std::str::from_utf8(bytes).map_err(|_| invalid("invalid xlsx XML UTF-8"))?;
            let mut xml = Self {
                rest: text.strip_prefix('\u{feff}').unwrap_or(text),
                stack: Vec::new(),
                empty: false,
            };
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
            loop {
                match self.next()? {
                    Event::Start(tag) => return Ok(Some(tag)),
                    Event::End => return Ok(None),
                    Event::Text(text) if text.chars().all(space) => {}
                    Event::Text(_) => return Err(invalid("unexpected text in xlsx XML")),
                }
            }
        }

        pub fn skip(&mut self) -> io::Result<()> {
            let depth = self.stack.len();
            while self.stack.len() >= depth {
                self.next()?;
            }
            Ok(())
        }

        pub fn append_text(&mut self, value: &mut String) -> io::Result<()> {
            loop {
                match self.next()? {
                    Event::End => return Ok(()),
                    Event::Text(text) => value.push_str(&text),
                    Event::Start(_) => return Err(invalid("nested markup in xlsx XML value")),
                }
            }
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

        fn name(&mut self) -> io::Result<&'a str> {
            let len = self.rest.bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b':' | b'.' | b'-'))
                .count();
            let (name, rest) = self.rest.split_at(len);
            if name.matches(':').count() > 1 || !name.split(':').all(|part| {
                part.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            }) {
                return Err(invalid("invalid xlsx XML name"));
            }
            self.rest = rest;
            Ok(name)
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
                let key = self.name()?;
                self.rest = self.rest.trim_start_matches(space);
                if !self.eat("=") || attributes.iter().any(|(old, _)| *old == key) {
                    return Err(invalid("missing or duplicate xlsx XML attribute"));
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
                attributes.push((key, decode(raw)?));
            }
            self.stack.push(name);
            let local = name.rsplit_once(':').map_or(name, |(_, local)| local);
            Ok(Tag { name: local, attributes })
        }

        fn next(&mut self) -> io::Result<Event<'a>> {
            if self.empty {
                self.empty = false;
                self.stack.pop();
                return Ok(Event::End);
            }
            loop {
                if self.rest.is_empty() {
                    return if self.stack.is_empty() {
                        Ok(Event::End)
                    } else {
                        Err(invalid("unclosed xlsx XML element"))
                    };
                }
                if !self.eat("<") {
                    let len = self.rest.find('<').unwrap_or(self.rest.len());
                    let (text, rest) = self.rest.split_at(len);
                    self.rest = rest;
                    validate_xml_text(text)?;
                    if text.contains("]]>") {
                        return Err(invalid("unexpected CDATA end in xlsx XML"));
                    }
                    return Ok(Event::Text(decode(text)?));
                }
                if self.eat("/") {
                    let name = self.name()?;
                    self.rest = self.rest.trim_start_matches(space);
                    if !self.eat(">") || self.stack.pop() != Some(name) {
                        return Err(invalid("mismatched xlsx XML closing tag"));
                    }
                    return Ok(Event::End);
                }
                if self.eat("?") {
                    self.name()?;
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
                    return Ok(Event::Text(normalize(self.until("]]>")?)));
                } else if self.eat("!") {
                    return Err(invalid("DTD and declarations are forbidden in xlsx XML"));
                } else {
                    return self.start().map(Event::Start);
                }
            }
        }
    }

    // Normalize literal XML line endings before expanding character references:
    // the exporter's &#13; must survive a round trip, including before a newline.
    fn normalize(text: &str) -> Cow<'_, str> {
        if text.contains('\r') {
            Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
        } else {
            Cow::Borrowed(text)
        }
    }

    fn decode(raw: &str) -> io::Result<Cow<'_, str>> {
        let normalized = normalize(raw);
        if !normalized.contains('&') {
            return Ok(normalized);
        }
        let mut text = normalized.as_ref();
        let mut result = String::new();
        while let Some((before, rest)) = text.split_once('&') {
            result.push_str(before);
            let (entity, after) = rest.split_once(';')
                .ok_or_else(|| invalid("unterminated xlsx XML entity"))?;
            let value = match entity {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                _ => {
                    let (digits, radix) = if let Some(hex) = entity.strip_prefix("#x") {
                        (hex, 16)
                    } else if let Some(decimal) = entity.strip_prefix('#') {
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
            result.push(value);
            text = after;
        }
        result.push_str(text);
        Ok(Cow::Owned(result))
    }
}

fn read_shared_strings(bytes: &[u8]) -> io::Result<Vec<String>> {
    let mut xml = xml::Reader::open(bytes, "sst")?;
    let mut strings = Vec::new();
    // Do not reserve memory from the untrusted count/uniqueCount attributes.
    while let Some(tag) = xml.child()? {
        match tag.name {
            "si" if strings.len() < MAX_SHARED_STRINGS => strings.push(read_string(&mut xml)?),
            "si" => return Err(invalid("too many xlsx shared strings")),
            "extLst" => xml.skip()?,
            _ => return Err(invalid("unexpected xlsx shared string element")),
        }
    }
    xml.finish()?;
    Ok(strings)
}

// Both <si> and <is> contain either plain text or rich text runs. Phonetic
// annotations also have <t> children, but are not part of the displayed text.
fn read_string(xml: &mut xml::Reader<'_>) -> io::Result<String> {
    let mut text = String::new();
    let mut plain = false;
    let mut rich = false;
    while let Some(tag) = xml.child()? {
        match tag.name {
            "t" if !plain && !rich => {
                plain = true;
                xml.append_text(&mut text)?;
            }
            "r" if !plain => {
                rich = true;
                let mut has_text = false;
                while let Some(part) = xml.child()? {
                    match part.name {
                        "t" if !has_text => {
                            xml.append_text(&mut text)?;
                            has_text = true;
                        }
                        "rPr" if !has_text => xml.skip()?,
                        _ => return Err(invalid("unexpected xlsx rich text element")),
                    }
                }
                if !has_text {
                    return Err(invalid("missing xlsx rich text run value"));
                }
            }
            "rPh" | "phoneticPr" => xml.skip()?,
            _ => return Err(invalid("unexpected xlsx string element")),
        }
    }
    Ok(text)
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

struct Values<'a> {
    shared: &'a [String],
    // Repeated shared-string references can expand a small archive many times.
    shared_bytes_left: usize,
}

impl Values<'_> {
    fn read_cell(&mut self, xml: &mut xml::Reader<'_>, kind: &str) -> io::Result<Cell> {
        if !matches!(kind, "inlineStr" | "s" | "n" | "str" | "b" | "d" | "e") {
            return Err(unsupported("unsupported xlsx cell type"));
        }
        let mut value = None;
        while let Some(tag) = xml.child()? {
            match tag.name {
                "is" if kind == "inlineStr" && value.is_none() => {
                    value = Some(read_string(xml)?);
                }
                "v" if kind != "inlineStr" && value.is_none() => {
                    xml.append_text(value.insert(String::new()))?;
                }
                // Never execute a formula. Only the cached value is imported.
                "f" | "extLst" => xml.skip()?,
                _ => return Err(invalid("unexpected or duplicate xlsx cell value")),
            }
        }
        let Some(text) = value else {
            return Ok(None);
        };
        match kind {
            "s" => {
                let index = decimal(text.trim())?;
                let item = self.shared.get(index)
                    .ok_or_else(|| invalid("xlsx shared string index out of range"))?;
                self.shared_bytes_left = self.shared_bytes_left.checked_sub(item.len())
                    .ok_or_else(|| invalid("expanded xlsx shared strings exceed 64 MiB"))?;
                Ok(Some(item.clone()))
            }
            "inlineStr" | "str" => Ok(Some(text)),
            _ if text.is_empty() => Ok(None),
            // Preserve the exact cached lexeme, including 64-bit integers.
            _ => Ok(Some(text)),
        }
    }

    fn read_row(
        &mut self,
        xml: &mut xml::Reader<'_>,
        tag: &xml::Tag<'_>,
        previous: usize,
        width: Option<usize>,
    ) -> io::Result<(usize, Row)> {
        let mut number = tag.attr("r").map(decimal).transpose()?;
        let mut next_column = 0;
        // An explicit NULL must still occupy its coordinate for duplicate checks.
        let mut slots: Vec<Option<Cell>> = Vec::new();
        while let Some(cell) = xml.child()? {
            if cell.name == "extLst" {
                xml.skip()?;
                continue;
            }
            if cell.name != "c" {
                return Err(invalid("expected an xlsx cell"));
            }
            let column = if let Some(reference) = cell.attr("r") {
                let (column, row) = position(reference)?;
                if *number.get_or_insert(row) != row {
                    return Err(invalid("xlsx cell reference disagrees with row"));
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
        if number <= previous || number > MAX_ROWS {
            return Err(invalid("invalid or non-increasing xlsx row number"));
        }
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
    while let Some(tag) = xml.child()? {
        if matches!(tag.name, "row" | "c") {
            return Err(invalid("xlsx row or cell outside sheetData"));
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
            let (number, mut row) = values.read_row(&mut xml, &tag, previous, width)?;
            previous = number;
            if let Some(columns) = width {
                cells_left = cells_left.checked_sub(columns)
                    .ok_or_else(|| invalid("xlsx exceeds 16,777,216 data cells"))?;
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
