use db_io::{ExportOptions, Registry, Row};
use std::collections::BTreeMap;
use std::io::{self, ErrorKind};

#[derive(Debug)]
struct ZipEntry<'a> {
    name: String,
    flags: u16,
    crc: u32,
    size: usize,
    data: &'a [u8],
}

fn export(columns: &[&str], rows: &[Row]) -> Vec<u8> {
    let columns: Vec<String> = columns.iter().map(|column| (*column).into()).collect();
    let mut output = Vec::new();
    Registry::default()
        .export("xlsx", &ExportOptions::new(&columns), rows, &mut output)
        .unwrap();
    output
}

fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn zip_entries(bytes: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let eocd = bytes
        .windows(4)
        .rposition(|window| window == b"PK\x05\x06")
        .expect("ZIP end record");
    let count = read_u16(bytes, eocd + 10) as usize;
    let central_offset = read_u32(bytes, eocd + 16) as usize;
    let mut entries = Vec::new();
    let mut cursor = central_offset;
    for _ in 0..count {
        assert_eq!(&bytes[cursor..cursor + 4], b"PK\x01\x02");
        let flags = read_u16(bytes, cursor + 8);
        let crc = read_u32(bytes, cursor + 16);
        let size = read_u32(bytes, cursor + 20) as usize;
        let name_len = read_u16(bytes, cursor + 28) as usize;
        let extra_len = read_u16(bytes, cursor + 30) as usize;
        let comment_len = read_u16(bytes, cursor + 32) as usize;
        let local_offset = read_u32(bytes, cursor + 42) as usize;
        let name = std::str::from_utf8(&bytes[cursor + 46..cursor + 46 + name_len])
            .unwrap()
            .to_owned();
        cursor += 46 + name_len + extra_len + comment_len;

        assert_eq!(&bytes[local_offset..local_offset + 4], b"PK\x03\x04");
        let local_flags = read_u16(bytes, local_offset + 6);
        assert_eq!(local_flags, flags);
        let local_name_len = read_u16(bytes, local_offset + 26) as usize;
        let local_extra_len = read_u16(bytes, local_offset + 28) as usize;
        assert_eq!(
            &bytes[local_offset + 30..local_offset + 30 + local_name_len],
            name.as_bytes()
        );
        let data_start = local_offset + 30 + local_name_len + local_extra_len;
        let data = &bytes[data_start..data_start + size];
        assert_eq!(crc32(data), crc, "CRC mismatch for {name}");
        if flags & 0x0008 != 0 {
            let descriptor = data_start + size;
            assert_eq!(&bytes[descriptor..descriptor + 4], b"PK\x07\x08");
            assert_eq!(read_u32(bytes, descriptor + 4), crc);
            assert_eq!(read_u32(bytes, descriptor + 8), size as u32);
            assert_eq!(read_u32(bytes, descriptor + 12), size as u32);
        } else {
            assert_eq!(read_u32(bytes, local_offset + 14), crc);
            assert_eq!(read_u32(bytes, local_offset + 18), size as u32);
            assert_eq!(read_u32(bytes, local_offset + 22), size as u32);
        }
        entries.push(ZipEntry { name, flags, crc, size, data });
    }
    entries
        .into_iter()
        .map(|entry| {
            assert!(entry.flags & 0x0008 == 0 || entry.size > 0);
            assert_eq!(crc32(entry.data), entry.crc);
            (entry.name, entry.data.to_vec())
        })
        .collect()
}

#[test]
fn xlsx_has_expected_entries_crc_and_cell_types() {
    let bytes = export(
        &["列<&", "数值", "空", "文本"],
        &[vec![
            Some("001".into()),
            Some("42".into()),
            None,
            Some("<&\"'\r\n栖构".into()),
        ]],
    );
    let entries = zip_entries(&bytes);
    assert_eq!(
        entries.keys().collect::<Vec<_>>(),
        vec![
            &"[Content_Types].xml".to_string(),
            &"_rels/.rels".to_string(),
            &"xl/_rels/workbook.xml.rels".to_string(),
            &"xl/workbook.xml".to_string(),
            &"xl/worksheets/sheet1.xml".to_string(),
        ]
    );
    let sheet = std::str::from_utf8(entries.get("xl/worksheets/sheet1.xml").unwrap()).unwrap();
    assert!(sheet.contains(r#"<c r="A1" t="inlineStr"><is><t xml:space="preserve">列&lt;&amp;</t></is></c>"#));
    assert!(sheet.contains(r#"<c r="B1" t="inlineStr"><is><t xml:space="preserve">数值</t></is></c>"#));
    assert!(sheet.contains(r#"<c r="A2" t="inlineStr"><is><t xml:space="preserve">001</t></is></c>"#));
    assert!(sheet.contains(r#"<c r="B2"><v>42</v></c>"#));
    assert!(sheet.contains(r#"<c r="C2"/>"#));
    assert!(sheet.contains(r#"<c r="D2" t="inlineStr"><is><t xml:space="preserve">&lt;&amp;&quot;&apos;&#13;
栖构</t></is></c>"#));
    assert!(std::str::from_utf8(entries.get("xl/workbook.xml").unwrap())
        .unwrap()
        .contains("Sheet1"));
}

#[test]
fn xlsx_empty_table_keeps_header_row_and_is_a_valid_zip() {
    let bytes = export(&["a", "b"], &[]);
    let entries = zip_entries(&bytes);
    let sheet = std::str::from_utf8(entries.get("xl/worksheets/sheet1.xml").unwrap()).unwrap();
    assert!(sheet.contains(r#"<sheetData><row r="1"><c r="A1""#));
    assert!(sheet.contains(r#"<c r="B1" t="inlineStr"><is><t xml:space="preserve">b</t>"#));
    assert!(!sheet.contains(r#"<row r="2""#));
}

#[test]
fn xlsx_streams_before_requesting_the_next_row() {
    use std::cell::Cell as Counter;
    use std::io::Write;

    struct CountingWriter<'a>(&'a Counter<usize>);
    impl Write for CountingWriter<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.set(self.0.get() + bytes.len());
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let columns = vec!["x".to_owned()];
    let bytes = Counter::new(0);
    let mut previous = 0;
    let source = (0..3).map(|index| {
        assert!(bytes.get() > previous, "xlsx buffered a previous row");
        previous = bytes.get();
        vec![Some(index.to_string())]
    });
    Registry::default()
        .export(
            "xlsx",
            &ExportOptions::new(&columns),
            source,
            &mut CountingWriter(&bytes),
        )
        .unwrap();
    assert!(bytes.get() > previous);
}

#[test]
fn xlsx_rejects_xml_controls_and_oversized_dimensions() {
    let columns = vec!["x".to_owned()];
    let err = Registry::default()
        .export(
            "xlsx",
            &ExportOptions::new(&columns),
            [[Some("bad\u{0}".to_owned())]],
            &mut Vec::new(),
        )
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidData);

    let too_many = (0..16_385).map(|index| index.to_string()).collect::<Vec<_>>();
    let err = Registry::default()
        .export("xlsx", &ExportOptions::new(&too_many), std::iter::empty::<Row>(), &mut Vec::new())
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidInput);
}

