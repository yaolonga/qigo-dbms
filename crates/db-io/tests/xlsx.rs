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


fn import(bytes: &[u8]) -> io::Result<(Vec<String>, Vec<Row>)> {
    let mut rows = Vec::new();
    let mut headers = None;
    let report = Registry::default().import(" .XLSX ", &mut &bytes[..], None, |names, row| {
        assert_eq!(headers.get_or_insert_with(|| names.to_vec()), names);
        assert_eq!(row.len(), names.len());
        rows.push(row);
        Ok(())
    })?;
    assert_eq!(report.rows, rows.len());
    if let Some(headers) = headers {
        assert_eq!(report.columns, headers);
    }
    Ok((report.columns, rows))
}

fn text(value: &str) -> Option<String> {
    Some(value.into())
}

#[test]
fn xlsx_round_trip_keeps_positions_text_and_numeric_lexemes() {
    let columns = ["列<&", "", "列<&", "空", "数值", "引号\"'", "最后一列"];
    let rows = vec![
        vec![
            text("001"), text(""), text("栖构  \t🙂"), None,
            text("-12.30e+4"), text(" <&>\"'\r\n&#13; "), text("9223372036854775807"),
        ],
        vec![None, text("NULL"), text("0"), text(" "), text("-0"), text("]]>"), None],
        vec![None; columns.len()],
    ];
    let bytes = export(&columns, &rows);
    let (header, actual) = import(&bytes).unwrap();
    assert_eq!(header, columns);
    assert_eq!(actual, rows);
}

#[test]
fn xlsx_import_header_only_with_a_one_byte_buffer() {
    let bytes = export(&["一", "二"], &[]);
    let mut reader = io::BufReader::with_capacity(1, bytes.as_slice());
    let report = Registry::default().import("xlsx", &mut reader, None, |_, _| panic!()).unwrap();
    assert_eq!(report.columns, ["一", "二"]);
    assert_eq!(report.rows, 0);
}

const SHEET: &str = "xl/worksheets/sheet1.xml";
const STRINGS: &str = "xl/sharedStrings.xml";

fn set16(data: &mut [u8], offset: usize, value: u16) {
    data[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn set32(data: &mut [u8], offset: usize, value: u32) {
    data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

// Independent of the exporter. No data descriptors, central records in reverse
// order, and a ZIP comment containing an embedded end-record signature.
fn archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut directory = Vec::new();
    for &(name, data) in entries {
        let offset = bytes.len() as u32;
        let mut local = [0u8; 30];
        local[..4].copy_from_slice(b"PK\x03\x04");
        set16(&mut local, 4, 20);
        set16(&mut local, 6, 0x0800);
        set32(&mut local, 14, crc32(data));
        set32(&mut local, 18, data.len() as u32);
        set32(&mut local, 22, data.len() as u32);
        set16(&mut local, 26, name.len() as u16);
        bytes.extend(local);
        bytes.extend(name.as_bytes());
        bytes.extend(data);

        let mut central = [0u8; 46];
        central[..4].copy_from_slice(b"PK\x01\x02");
        set16(&mut central, 4, 20);
        central[6..32].copy_from_slice(&local[4..30]);
        set32(&mut central, 42, offset);
        directory.push((central, name));
    }
    let start = bytes.len();
    for (record, name) in directory.into_iter().rev() {
        bytes.extend(record);
        bytes.extend(name.as_bytes());
    }
    let comment = b"PK\x05\x06 in synthetic ZIP comment";
    let mut end = [0u8; 22];
    end[..4].copy_from_slice(b"PK\x05\x06");
    set16(&mut end, 8, entries.len() as u16);
    set16(&mut end, 10, entries.len() as u16);
    set32(&mut end, 12, (bytes.len() - start) as u32);
    set32(&mut end, 16, start as u32);
    set16(&mut end, 20, comment.len() as u16);
    bytes.extend(end);
    bytes.extend(comment);
    bytes
}

fn worksheet(rows: &str) -> Vec<u8> {
    let xml = format!("<worksheet><sheetData>{rows}</sheetData></worksheet>");
    archive(&[(SHEET, xml.as_bytes())])
}

fn invalid_data(bytes: &[u8]) {
    let error = import(bytes).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidData, "{error}");
}

#[test]
fn xlsx_shared_strings_after_sheet_rich_runs_entities_and_namespaces() {
    let shared = r#"<?xml version="1.0"?>
        <x:sst xmlns:x="urn:test" uniqueCount="4294967295">
          <x:si><x:t>标&#x9898;&amp;列</x:t></x:si>
          <x:si>
            <x:r><x:rPr><x:b/></x:rPr><x:t xml:space="preserve"> 共享</x:t></x:r>
            <x:r><x:t>字&#31526;串&#x1F642;</x:t></x:r>
            <x:rPh><x:t>忽略注音</x:t></x:rPh>
          </x:si>
          <x:si><x:t/></x:si>
        </x:sst>"#;
    let sheet = r#"<x:worksheet xmlns:x='urn:test'>
        <x:dimension ref='A1:XFD1048576'/>
        <x:sheetData>
          <!-- coordinates and types may appear in either order -->
          <x:row r='1'>
            <x:c t='s' r='A1'><x:v>0</x:v></x:c>
            <x:c r='B1' t='s'><x:v>0</x:v></x:c>
            <x:c r='C1'/>
          </x:row>
          <x:row r='2'>
            <x:c t='s'><x:v>1</x:v></x:c>
            <x:c t='s'><x:v>2</x:v></x:c>
            <x:c t='s'><x:v>1</x:v></x:c>
          </x:row>
        </x:sheetData>
        <x:extLst><x:ext><x:row/></x:ext></x:extLst>
    </x:worksheet>"#;
    let bytes = archive(&[(SHEET, sheet.as_bytes()), (STRINGS, shared.as_bytes())]);
    let (header, rows) = import(&bytes).unwrap();
    assert_eq!(header, ["标题&列", "标题&列", ""]);
    assert_eq!(rows, [vec![text(" 共享字符串🙂"), text(""), text(" 共享字符串🙂")]]);
}

#[test]
fn xlsx_sparse_references_preserve_column_positions_and_explicit_rows() {
    let bytes = worksheet(r#"
        <row r="3"><c r="AA3" t="str"><v>末</v></c><c r="B3"><v>2</v></c></row>
        <row><c r="Z5"><v>3.00E-9</v></c><c t="n"><v>123</v></c><c r="A5"/></row>
        <row r="7"/>
        <row><c/><c t="inlineStr"><is/></c></row>
    "#);
    let (header, rows) = import(&bytes).unwrap();
    let mut expected = vec![String::new(); 27];
    expected[1] = "2".into();
    expected[26] = "末".into();
    assert_eq!(header, expected);
    let mut expected = vec![vec![None; 27]; 3];
    expected[0][25] = text("3.00E-9");
    expected[0][26] = text("123");
    expected[2][1] = text("");
    assert_eq!(rows, expected);
}

#[test]
fn xlsx_empty_sheet_data_has_no_header_or_rows() {
    for sheet in ["<worksheet><sheetData/></worksheet>", "<worksheet><sheetData> </sheetData></worksheet>"] {
        let bytes = archive(&[(SHEET, sheet.as_bytes())]);
        assert_eq!(import(&bytes).unwrap(), (vec![], vec![]));
    }
}

#[test]
fn xlsx_inline_rich_text_cdata_and_cached_values() {
    let xml = concat!(
        "\u{feff}<?xml version=\"1.0\"?><worksheet><sheetData>",
        "<row><c/><c/><c/><c/><c/></row>",
        "<row><c t='inlineStr'><is><r><t>&lt;&amp;lt;<!-- split -->&#xD;\r\n</t></r>",
        "<r><t><![CDATA[<中文>&]]></t></r></is></c>",
        "<c><f>2+2</f><v>4</v></c><c t='b'><v>0</v></c><c><v/></c>",
        "<c t='str'><v></v></c></row></sheetData></worksheet>"
    );
    let (_, rows) = import(&archive(&[(SHEET, xml.as_bytes())])).unwrap();
    assert_eq!(rows, [vec![text("<&lt;\r\n<中文>&"), text("4"), text("0"), None, text("")]]);
}

#[test]
fn xlsx_limit_counts_only_data_and_stops_before_malformed_later_rows() {
    let bytes = worksheet(
        "<row><c t='str'><v>列</v></c></row><row><c><v>2</v></c></row><row><c></row>"
    );
    let registry = Registry::default();
    for limit in [0, 1] {
        let mut calls = 0;
        let report = registry.import("xlsx", &mut bytes.as_slice(), Some(limit), |names, row| {
            calls += 1;
            assert_eq!(names, ["列"]);
            assert_eq!(row, [text("2")]);
            Ok(())
        }).unwrap();
        assert_eq!(calls, limit);
        assert_eq!(report.columns, ["列"]);
        assert_eq!(report.rows, limit);
    }
    invalid_data(&bytes);
    let zero = worksheet("<row><c/></row><row><c t='s'><v>99</v></c></row>");
    let report = registry.import("xlsx", &mut zero.as_slice(), Some(0), |_, _| panic!()).unwrap();
    assert_eq!(report.columns, [""]);
    assert_eq!(report.rows, 0);
}

#[test]
fn xlsx_callback_error_aborts_before_next_row() {
    let bytes = worksheet("<row><c/></row><row/><row r='0'/>");
    let mut calls = 0;
    let error = Registry::default().import("xlsx", &mut bytes.as_slice(), None, |_, row| {
        calls += 1;
        assert_eq!(row, [None]);
        Err(io::Error::new(ErrorKind::BrokenPipe, "stop"))
    }).unwrap_err();
    assert_eq!(calls, 1);
    assert_eq!(error.kind(), ErrorKind::BrokenPipe);
    assert_eq!(error.to_string(), "stop");
}

#[test]
fn xlsx_zip_deflate_explicitly_unsupported_before_any_callback() {
    // A valid final DEFLATE block with BTYPE=00, wrapped as ZIP method 8.
    let xml = b"<worksheet><sheetData><row><c/></row><row/></sheetData></worksheet>";
    let len = xml.len() as u16;
    let mut block = vec![1];
    block.extend(len.to_le_bytes());
    block.extend((!len).to_le_bytes());
    block.extend(xml);
    let mut bytes = archive(&[(SHEET, &block)]);
    let central = 30 + SHEET.len() + block.len();
    for base in [0, central + 2] {
        set16(&mut bytes, base + 8, 8);
        set32(&mut bytes, base + 14, crc32(xml));
        set32(&mut bytes, base + 22, xml.len() as u32);
    }
    let err = Registry::default()
        .import("xlsx", &mut bytes.as_slice(), None, |_, _| panic!()).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Unsupported);
    assert!(err.to_string().contains("deflate"));
}

#[test]
fn xlsx_zip_truncation_corrupt_headers_and_payload_are_rejected() {
    let bytes = export(&["列"], &[vec![text("42")]]);
    let end = bytes.len() - 22;
    let central = read_u32(&bytes, end + 16) as usize;
    for length in [0, 1, 2, 4, 30, central - 1, central, end, bytes.len() - 1] {
        invalid_data(&bytes[..length]);
    }
    for offset in [
        2, 6, 14, 18, 26, 30,            // local signature, flags, CRC, size, name
        central - 16, central - 12, central - 4, // worksheet descriptor
        central, central + 16, central + 20, central + 42, // central fields
        end, end + 8, end + 12, end + 16, end + 20, // end record
    ] {
        let mut bad = bytes.clone();
        bad[offset] ^= 1;
        invalid_data(&bad);
    }
    let mut bad = bytes.clone();
    set32(&mut bad, end + 16, u32::MAX);
    invalid_data(&bad);
    let mut bad = bytes;
    let value = bad.windows(9).position(|x| x == b"<v>42</v>").unwrap();
    bad[value + 3] = b'5';
    let error = Registry::default()
        .import("xlsx", &mut bad.as_slice(), None, |_, _| panic!()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert!(error.to_string().contains("CRC32"));
}

#[test]
fn xlsx_zip_accepts_descriptor_without_signature() {
    let mut bytes = export(&["a"], &[vec![text("01")]]);
    let end = bytes.len() - 22;
    let central = read_u32(&bytes, end + 16) as usize;
    set32(&mut bytes, end + 16, (central - 4) as u32);
    bytes.drain(central - 16..central - 12);
    assert_eq!(import(&bytes).unwrap().1, [vec![text("01")]]);
}

#[test]
fn xlsx_zip_duplicate_missing_encrypted_and_overlapping_entries() {
    let xml = b"<worksheet><sheetData/></worksheet>";
    invalid_data(&archive(&[]));
    invalid_data(&archive(&[(STRINGS, b"<sst/>")]));
    invalid_data(&archive(&[(SHEET, xml), (SHEET, xml)]));
    let mut overlap = archive(&[(SHEET, xml), (STRINGS, b"<sst/>")]);
    let central = 60 + SHEET.len() + xml.len() + STRINGS.len() + 6;
    set32(&mut overlap, central + 42, 0);
    invalid_data(&overlap);

    let bytes = archive(&[(SHEET, xml)]);
    let central = 30 + SHEET.len() + xml.len();
    for (field, value) in [(8, 1), (10, 12), (34, 1)] {
        let mut bad = bytes.clone();
        set16(&mut bad, central + field, value);
        assert_eq!(import(&bad).unwrap_err().kind(), ErrorKind::Unsupported);
    }
    let mut bad = bytes;
    for offset in [18, 22, central + 20, central + 24] {
        set32(&mut bad, offset, u32::MAX);
    }
    invalid_data(&bad);
}

#[test]
fn xlsx_row_and_column_bounds_duplicate_and_mismatched_coordinates() {
    let maximum = worksheet(
        "<row r='1048575'><c r='XFD1048575'/></row><row><c r='XFD1048576'><v>7</v></c></row>"
    );
    let (header, rows) = import(&maximum).unwrap();
    assert_eq!(header.len(), 16_384);
    assert_eq!(rows[0][16_383], text("7"));

    for rows in [
        "<row r='0'/>",
        "<row r='1048577'/>",
        "<row r='1048576'/><row/>",
        "<row r='2'/><row r='2'/>",
        "<row r='2'/><row r='1'/>",
        "<row r='2'><c r='A1'/></row>",
        "<row><c r='A1'/><c r='B2'/></row>",
        "<row><c r='A1'/><c r='A1'/></row>",
        "<row><c r='XFD1'/><c/></row>",
        "<row><c/></row><row><c r='B2'/></row>",
        "<row><c/></row><row><c/><c/></row>",
    ] {
        invalid_data(&worksheet(rows));
    }
    for reference in [
        "", "1", "A", "A0", "A-1", "A+1", "A1B", "$A$1", "中1", "XFE1", "AAAA1",
        "A1048577", "A18446744073709551616", "ZZZZZZZZZZZZZZZZZZZZZZZ1",
    ] {
        invalid_data(&worksheet(&format!("<row><c r='{reference}'/></row>")));
    }
}

#[test]
fn xlsx_shared_indices_require_present_valid_entries() {
    for index in ["", "-1", "1", "+0", "0.0", "18446744073709551616"] {
        let xml = format!(
            "<worksheet><sheetData><row><c t='s'><v>{index}</v></c></row></sheetData></worksheet>"
        );
        invalid_data(&archive(&[(SHEET, xml.as_bytes()), (STRINGS, b"<sst><si/></sst>")]));
    }
    invalid_data(&worksheet("<row><c t='s'><v>0</v></c></row>"));
    for bad in ["<sst>", "<sst><si><t>x</si></sst>", "<sst><t>y</t></sst>", "<si/>"] {
        invalid_data(&archive(&[
            (SHEET, b"<worksheet><sheetData/></worksheet>"), (STRINGS, bad.as_bytes()),
        ]));
    }
}

#[test]
fn xlsx_rejects_malformed_xml_and_forbidden_entities() {
    for bad in [
        "", "<worksheet/>", "<worksheet><sheetData>", "<worksheet><row/></worksheet>",
        "<worksheet><sheetData/><sheetData/></worksheet>",
        "<worksheet><sheetData/></worksheet><worksheet/>",
        "<worksheet><sheetData/></worksheet>tail",
        "<!DOCTYPE worksheet><worksheet><sheetData/></worksheet>",
        "<worksheet><sheetData></worksheet>",
        "<worksheet><sheetData><row></x:row></sheetData></worksheet>",
        "<worksheet><sheetData><!-- no close </sheetData></worksheet>",
        "<worksheet><sheetData><c/></sheetData></worksheet>",
    ] {
        invalid_data(&archive(&[(SHEET, bad.as_bytes())]));
    }
    invalid_data(&archive(&[(SHEET, b"<worksheet><sheetData/>\xff</worksheet>")]));
    for bad in [
        "<row r=1/>", "<row r='1' r='1'/>", "<row r='1'bad='1'/>",
        "<row><c><v>0</v><v>1</v></c></row>", "<row><c><is/></c></row>",
        "<row><c t='inlineStr'><v>1</v></c></row>", "<row><c><v><t/></v></c></row>",
        "<row><c><v><![CDATA[bad</v></c></row>", "<row>&bad;</row>",
    ] {
        invalid_data(&worksheet(bad));
    }
    for value in [
        "&", "&foo;", "&amp", "&#;", "&#x;", "&#0;", "&#xD800;", "&#x110000;",
        "&#xFFFE;", "&#+1;", "&#-1;", "&#x+41;", "\0", "]]>",
    ] {
        let row = format!("<row><c t='inlineStr'><is><t>{value}</t></is></c></row>");
        invalid_data(&worksheet(&row));
    }
    let nested = format!("<worksheet>{}<sheetData/>{}</worksheet>", "<a>".repeat(65), "</a>".repeat(65));
    invalid_data(&archive(&[(SHEET, nested.as_bytes())]));
}

#[test]
fn xlsx_reader_errors_are_propagated_without_callbacks() {
    use std::io::Read;

    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::new(ErrorKind::ConnectionReset, "fake read error"))
        }
    }
    for prefix in [b"".as_slice(), b"PK\x03\x04"] {
        let mut input = io::BufReader::new(prefix.chain(Broken));
        let error = Registry::default()
            .import("xlsx", &mut input, None, |_, _| panic!()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::ConnectionReset);
        assert_eq!(error.to_string(), "fake read error");
    }
}

#[test]
fn xlsx_shared_text_expansion_is_bounded_before_copying_the_next_row() {
    // Reuse a 16 KiB string and discard each row immediately.
    let shared = format!("<sst><si><t>{}</t></si></sst>", "x".repeat(16 * 1024));
    let sheet = format!(
        "<worksheet><sheetData><row><c/></row>{}</sheetData></worksheet>",
        "<row><c t='s'><v>0</v></c></row>".repeat(4097)
    );
    let bytes = archive(&[(SHEET, sheet.as_bytes()), (STRINGS, shared.as_bytes())]);
    let mut rows = 0;
    let error = Registry::default().import("xlsx", &mut bytes.as_slice(), None, |_, row| {
        assert_eq!(row[0].as_ref().unwrap().len(), 16 * 1024);
        rows += 1;
        Ok(())
    }).unwrap_err();
    assert_eq!(rows, 4096);
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert!(error.to_string().contains("expanded"));
}

#[test]
fn xlsx_sparse_table_cannot_expand_into_unbounded_null_cells() {
    let bytes = worksheet(&format!(
        "<row><c r='XFD1'/></row>{}", "<row/>".repeat(1025)
    ));
    let mut rows = 0;
    let error = Registry::default().import("xlsx", &mut bytes.as_slice(), None, |_, row| {
        assert_eq!(row.len(), 16_384);
        rows += 1;
        Ok(())
    }).unwrap_err();
    assert_eq!(rows, 1024);
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert!(error.to_string().contains("data cells"));
}

#[test]
fn xlsx_rejects_ambiguous_values_and_misplaced_rows() {
    for content in ["<r/>", "<t/><t/>", "<r><t/></r><t/>", "<r><t/><t/></r>"] {
        let row = format!("<row><c t='inlineStr'><is>{content}</is></c></row>");
        invalid_data(&worksheet(&row));
    }
    invalid_data(&archive(&[(SHEET, b"<worksheet><sheetData/><row/></worksheet>")]));
    let unknown = worksheet("<row><c t='unknown'><v>0</v></c></row>");
    assert_eq!(import(&unknown).unwrap_err().kind(), ErrorKind::Unsupported);
}

#[test]
fn opt_in_deflate_import_checks_size_and_crc_before_callbacks() {
    use flate2::{write::DeflateEncoder, Compression};
    use std::io::Write;
    let xml = br#"<worksheet><sheetData><row><c t="inlineStr"><is><t>id</t></is></c></row><row><c><v>42</v></c></row></sheetData></worksheet>"#;
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(xml).unwrap();
    let data = encoder.finish().unwrap();
    let mut bytes = archive(&[(SHEET, &data)]);
    let central = 30 + SHEET.len() + data.len();
    set16(&mut bytes, 8, 8);
    set16(&mut bytes, central + 10, 8);
    set32(&mut bytes, 14, crc32(xml));
    set32(&mut bytes, central + 16, crc32(xml));
    set32(&mut bytes, 22, xml.len() as u32);
    set32(&mut bytes, central + 24, xml.len() as u32);

    let mut registry = Registry::default();
    registry.register_importer("xlsx", db_io::Xlsx::with_deflate());
    let report = registry
        .import("xlsx", &mut bytes.as_slice(), None, |names, row| {
            assert_eq!(names, ["id"]);
            assert_eq!(row, [Some("42".into())]);
            Ok(())
        })
        .unwrap();
    assert_eq!(report.rows, 1);

    for size in [0, xml.len() as u32 - 1, xml.len() as u32 + 1, u32::MAX] {
        let mut bad = bytes.clone();
        set32(&mut bad, 22, size);
        set32(&mut bad, central + 24, size);
        assert!(registry
            .import("xlsx", &mut bad.as_slice(), None, |_, _| panic!())
            .is_err());
    }
    bytes[14] ^= 1;
    bytes[central + 16] ^= 1;
    let err = registry
        .import("xlsx", &mut bytes.as_slice(), None, |_, _| panic!())
        .unwrap_err();
    assert!(err.to_string().contains("CRC"));
}
