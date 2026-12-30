use crate::{json, Cell, ExportOptions, Exporter, ImportSink, Importer};
use std::io::{self, BufRead, ErrorKind, Write};
use std::cell::RefCell;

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

/// Writes a minimal, uncompressed XLSX workbook with one worksheet.
///
/// XLSX import is deliberately not implemented. The exporter uses the ZIP
/// data-descriptor form so worksheet XML can be sent to the caller a row at a
/// time without retaining the table in memory.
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

impl Importer for Xlsx {
    fn import(&self, _: &mut dyn BufRead, _: &mut ImportSink<'_>) -> io::Result<()> {
        Err(io::Error::new(
            ErrorKind::Unsupported,
            "xlsx import is not implemented",
        ))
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
