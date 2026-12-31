use db_io::{ExportOptions, Exporter, Registry, Row, Xlsx};
use std::io::{self, ErrorKind};

const SHEET: &str = "xl/worksheets/sheet1.xml";
const SHARED: &str = "xl/sharedStrings.xml";
const MAX_UNITS: usize = 32_767;
const MAX_COLUMNS: usize = 16_384;

fn put16(bytes: &mut [u8], at: usize, n: u16) {
    bytes[at..at + 2].copy_from_slice(&n.to_le_bytes());
}

fn put32(bytes: &mut [u8], at: usize, n: u32) {
    bytes[at..at + 4].copy_from_slice(&n.to_le_bytes());
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ ((crc & 1).wrapping_neg() & 0xedb8_8320);
        }
    }
    !crc
}

// Build stored ZIP32 parts independently of Xlsx, so even broken XML has a
// matching checksum. Use one optional extra field in both kinds of header.
fn zip(parts: &[(&str, &[u8])], extra: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut directory = Vec::new();
    for &(name, data) in parts {
        let mut local = [0; 30];
        local[..4].copy_from_slice(b"PK\x03\x04");
        put16(&mut local, 4, 20);
        put32(&mut local, 14, crc32(data));
        put32(&mut local, 18, data.len() as u32);
        put32(&mut local, 22, data.len() as u32);
        put16(&mut local, 26, name.len() as u16);
        put16(&mut local, 28, extra.len() as u16);
        let mut central = [0; 46];
        central[..4].copy_from_slice(b"PK\x01\x02");
        put16(&mut central, 4, 20);
        central[6..32].copy_from_slice(&local[4..]);
        put32(&mut central, 42, bytes.len() as u32);
        directory.extend(central);
        directory.extend(name.as_bytes());
        directory.extend(extra);
        bytes.extend(local);
        bytes.extend(name.as_bytes());
        bytes.extend(extra);
        bytes.extend(data);
    }
    let mut end = [0; 22];
    end[..4].copy_from_slice(b"PK\x05\x06");
    put16(&mut end, 8, parts.len() as u16);
    put16(&mut end, 10, parts.len() as u16);
    put32(&mut end, 12, directory.len() as u32);
    put32(&mut end, 16, bytes.len() as u32);
    bytes.extend(directory);
    bytes.extend(end);
    bytes
}

fn workbook(rows: &str, shared: Option<&str>) -> Vec<u8> {
    let sheet = format!("<worksheet><sheetData>{rows}</sheetData></worksheet>");
    let mut parts = vec![(SHEET, sheet.as_bytes())];
    if let Some(sst) = shared {
        parts.push((SHARED, sst.as_bytes()));
    }
    zip(&parts, &[])
}

fn read(mut bytes: &[u8]) -> (Vec<String>, Vec<Row>) {
    let mut rows = Vec::new();
    let report = Registry::default()
        .import("xlsx", &mut bytes, None, |columns, row| {
            assert_eq!(columns.len(), row.len());
            rows.push(row);
            Ok(())
        })
        .unwrap();
    assert_eq!(report.rows, rows.len());
    (report.columns, rows)
}

fn rejected(mut bytes: &[u8], kind: ErrorKind, fragment: &str) {
    let result = Registry::default().import("xlsx", &mut bytes, None, |_, _| {
        panic!("unexpected row")
    });
    let Err(error) = result else {
        panic!("corrupt workbook was accepted");
    };
    assert_eq!(error.kind(), kind, "{error}");
    assert!(error.to_string().contains(fragment), "{error}");
}

fn text(value: &str) -> Option<String> {
    Some(value.into())
}

fn export(columns: &[String], rows: &[Row]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let count = Registry::default()
        .export("xlsx", &ExportOptions::new(columns), rows, &mut bytes)
        .unwrap();
    assert_eq!(count, rows.len());
    bytes
}

#[test]
fn every_truncated_prefix_and_inconsistent_zip_range_is_an_error() {
    let bytes = workbook("<row><c/></row><row/>", None);
    read(&bytes);
    for end in 0..bytes.len() {
        rejected(&bytes[..end], ErrorKind::InvalidData, "ZIP");
    }
    let end = bytes.len() - 22;
    let central = end - 46 - SHEET.len();
    for at in [26, 28, central + 28, central + 30, central + 32, end + 20] {
        let mut bad = bytes.clone();
        put16(&mut bad, at, u16::MAX);
        rejected(&bad, ErrorKind::InvalidData, "ZIP");
    }
    for at in [central + 42, end + 12, end + 16] {
        let mut bad = bytes.clone();
        put32(&mut bad, at, u32::MAX);
        rejected(&bad, ErrorKind::InvalidData, "ZIP");
    }
}

#[test]
fn zip_extra_fields_must_fit_their_local_and_central_headers() {
    let sheet = b"<worksheet><sheetData><row><c/></row><row/></sheetData></worksheet>";
    let parts = [(SHEET, sheet.as_slice())];
    let extra = [0x34, 0x12, 1, 0, 7];
    let bytes = zip(&parts, &extra);
    assert_eq!(read(&bytes).1, [vec![None]]);
    for at in [30 + SHEET.len(), bytes.len() - 22 - extra.len()] {
        let mut bad = bytes.clone();
        put16(&mut bad, at + 2, 2);
        rejected(&bad, ErrorKind::InvalidData, "extra");
        let mut zip64 = bytes.clone();
        put16(&mut zip64, at, 1);
        rejected(&zip64, ErrorKind::Unsupported, "ZIP64");
    }
    rejected(&zip(&parts, &[1, 2, 3]), ErrorKind::InvalidData, "extra");
}

#[test]
fn unused_parts_still_require_stored_method_and_valid_crc_before_callbacks() {
    let sheet = b"<worksheet><sheetData><row><c/></row><row/></sheetData></worksheet>";
    let name = "xl/unused.xml";
    let bytes = zip(&[(SHEET, sheet), (name, b"abc")], &[]);
    let local = 30 + SHEET.len() + sheet.len();
    let central = bytes.len() - 22 - 46 - name.len();
    let mut damaged = bytes.clone();
    damaged[local + 30 + name.len()] ^= 1;
    rejected(&damaged, ErrorKind::InvalidData, "CRC32");
    // A valid mixed ZIP with a final DEFLATE block containing "abc".
    let block = b"\x01\x03\x00\xfc\xffabc";
    let mut mixed = zip(&[(SHEET, sheet), (name, block)], &[]);
    let mixed_central = mixed.len() - 22 - 46 - name.len();
    for base in [local, mixed_central + 2] {
        put16(&mut mixed, base + 8, 8);
        put32(&mut mixed, base + 14, crc32(b"abc"));
        put32(&mut mixed, base + 22, 3);
    }
    rejected(&mixed, ErrorKind::Unsupported, "deflate");

    // Neither header may silently override the other's compression method.
    for (local_method, central_method) in [(8, 0), (0, 8)] {
        let mut bad = bytes.clone();
        put16(&mut bad, local + 8, local_method);
        put16(&mut bad, central + 10, central_method);
        rejected(&bad, ErrorKind::Unsupported, "deflate");
    }
}

#[test]
fn xml_declarations_processing_instructions_and_root_boundaries_are_checked() {
    let root = "<worksheet><sheetData/></worksheet>";
    let valid = format!(
        "\u{feff}<?xml version = '1.0' encoding='utf-8' standalone='no'?>\
         <?xml-stylesheet href='local'?>{root}<!--done--><?end?>"
    );
    assert_eq!(read(&zip(&[(SHEET, valid.as_bytes())], &[])), (vec![], vec![]));
    for before in [
        "<?xml?>", "<?XML version='1.0'?>", "<?xml version='1.1'?>",
        " <?xml version='1.0'?>", "<?xml version='1.0' encoding='UTF-16'?>",
        "<?xml version='1.0' version='1.0'?>", "<?xml version='1.0' standalone='1'?>",
        "<?xml version='1.0'?><?xml version='1.0'?>", "<?test=bad?>", "&#32;",
    ] {
        let xml = format!("{before}{root}");
        rejected(&zip(&[(SHEET, xml.as_bytes())], &[]), ErrorKind::InvalidData, "XML");
    }
    let xml = format!("{root}&#10;");
    rejected(&zip(&[(SHEET, xml.as_bytes())], &[]), ErrorKind::InvalidData, "XML");
    rejected(&workbook("<?xml version='1.0'?>", None), ErrorKind::InvalidData, "XML");
    let bad = workbook("<row/><row/>", Some("<?xml garbage?><sst/>"));
    rejected(&bad, ErrorKind::InvalidData, "XML");
}

#[test]
fn every_truncated_xml_prefix_including_partial_utf8_is_rejected() {
    let sheet = "<?xml version='1.0'?><worksheet><sheetData><row>\
                 <c t='s'><v>0</v></c><c t='inlineStr'><is><t>列</t></is></c>\
                 </row></sheetData></worksheet>".as_bytes();
    let shared = "<sst><si><t>标题&amp;<![CDATA[🙂]]></t></si></sst>".as_bytes();
    let complete = zip(&[(SHEET, sheet), (SHARED, shared)], &[]);
    assert_eq!(read(&complete).0, ["标题&🙂", "列"]);
    for end in 0..sheet.len() {
        let truncated = zip(&[(SHEET, &sheet[..end]), (SHARED, shared)], &[]);
        rejected(&truncated, ErrorKind::InvalidData, "XML");
    }
    for end in 0..shared.len() {
        let truncated = zip(&[(SHEET, sheet), (SHARED, &shared[..end])], &[]);
        rejected(&truncated, ErrorKind::InvalidData, "XML");
    }
}

#[test]
fn malformed_formulas_cannot_hide_or_override_cached_values() {
    for body in ["<f>1</f><f>2</f>", "<v>1</v><f>2</f>", "<f><v>3</v></f>"] {
        let rows = format!("<row><c/></row><row><c>{body}</c></row>");
        rejected(&workbook(&rows, None), ErrorKind::InvalidData, "formula");
    }
}

#[test]
fn unsorted_sparse_coordinates_keep_duplicate_and_empty_names_by_position() {
    let shared = "<sst><si><t>同名</t></si><si><t/></si></sst>";
    let bytes = workbook(
        "<row r='4'><c r='E4'/><c r='D4' t='s'><v>0</v></c>\
         <c r='B4' t='s'><v>0</v></c><c t='inlineStr'><is/></c></row>\
         <row><c r='D8' t='s'><v>1</v></c><c r='B8'><v>42</v></c></row>\
         <row r='9'/><row><c r='C10'/><c t='str'><v/></c><c><v>3</v></c></row>",
        Some(shared),
    );
    let (columns, rows) = read(&bytes);
    assert_eq!(columns, ["", "同名", "", "同名", ""]);
    assert_eq!(rows, [
        vec![None, text("42"), None, text(""), None],
        vec![None; 5],
        vec![None, None, None, text(""), text("3")],
    ]);
    assert_eq!(read(&export(&columns, &rows)), (columns, rows));
}

#[test]
fn sparse_coordinates_reject_duplicate_nulls_and_beyond_header_values() {
    for cells in ["<c r='B2'/><c r='b2'/>", "<c r='B2'/><c/>", "<c r='C2'/>"] {
        let rows = format!("<row><c r='B1'/></row><row>{cells}</row>");
        rejected(&workbook(&rows, None), ErrorKind::InvalidData, "xlsx");
    }
}

#[test]
fn dates_numbers_and_cached_results_keep_their_original_lexemes() {
    let bytes = workbook(
        "<row><c r='I1'/></row><row>\
         <c t='d'><v>2024-02-29T23:59:59.120+08:00</v></c>\
         <c s='14'><v>45351.0000</v></c>\
         <c t='n'><v>18446744073709551615</v></c>\
         <c t='str'><v>001234</v></c>\
         <c><f>1+1</f><v>-2.300E+004</v></c>\
         <c t='str'><f>TEXT(A2,&quot;0&quot;)</f><v/></c>\
         <c><f t='shared' si='0'/></c>\
         <c t='e'><f>1/0</f><v>#DIV/0!</v></c>\
         <c t='b'><f>1&lt;2</f><v>1</v></c></row>",
        None,
    );
    let (columns, rows) = read(&bytes);
    assert_eq!(rows, [vec![
        text("2024-02-29T23:59:59.120+08:00"), text("45351.0000"),
        text("18446744073709551615"), text("001234"), text("-2.300E+004"),
        text(""), None, text("#DIV/0!"), text("1"),
    ]]);
    let exported = export(&columns, &rows);
    assert!(!exported.windows(3).any(|w| w == b"<f>"));
    assert_eq!(read(&exported), (columns, rows));
}

#[test]
fn precision_sensitive_numbers_dates_and_formula_like_text_use_inline_strings() {
    let numeric = [
        "42", "-0", "123456789012345", "0.000123456789012345", "-1.230E+4",
        "9.9e307", "1e-307", "0.1e308", "10e-308",
    ];
    let strings = [
        "1234567890123456", "-9223372036854775808", "0.1234567890123456",
        "1.234567890123456e+7", "00123", "+42", "2026-12-30", "=1+2", " 01 ",
        "1e999999999999999999999999999999", "1e-999", "10e307", "0.1e-307",
        "1e-2147483648", "1e2147483647",
    ];
    let rows: Vec<Row> = numeric.iter().chain(&strings).map(|v| vec![text(v)]).collect();
    let columns = ["001".to_owned()];
    let bytes = export(&columns, &rows);
    let xml = String::from_utf8_lossy(&bytes);
    for value in numeric {
        assert!(xml.contains(&format!("<v>{value}</v>")), "{value}");
    }
    for value in strings {
        assert!(xml.contains(&format!("xml:space=\"preserve\">{value}</t>")), "{value}");
    }
    assert_eq!(read(&bytes), (columns.to_vec(), rows));
}

#[test]
fn exact_length_uses_decoded_utf16_across_runs_entities_and_cdata() {
    let prefix = "列".repeat(MAX_UNITS - 4);
    let expected = format!("{prefix}&🙂\r");
    let rich = format!(
        "<r><t>{prefix}&amp;</t></r><r><t><![CDATA[🙂]]><!--split-->&#13;</t></r>"
    );
    let shared = format!("<sst><si>{rich}</si></sst>");
    let rows = format!(
        "<row><c t='s'><v>0</v></c></row>\
         <row><c t='inlineStr'><is>{rich}</is></c></row>\
         <row><c t='s'><v>0</v></c></row>"
    );
    let (names, rows) = read(&workbook(&rows, Some(&shared)));
    assert_eq!(names, [expected.as_str()]);
    assert_eq!(rows, [vec![text(&expected)], vec![text(&expected)]]);
    assert_eq!(read(&export(&names, &rows)), (names, rows));
}

#[test]
fn literal_line_endings_normalize_before_counting_but_references_survive() {
    let prefix = "\r\n".repeat(MAX_UNITS - 5);
    let content = format!("{prefix}&#13;\n<![CDATA[\r\n\r&]]>");
    let rows = format!("<row><c/></row><row><c t='str'><v>{content}</v></c></row>");
    let (_, rows) = read(&workbook(&rows, None));
    let expected = format!("{}\r\n\n\n&", "\n".repeat(MAX_UNITS - 5));
    assert_eq!(rows, [vec![Some(expected)]]);
    let rows = format!("<row><c t='str'><v>{content}&amp;</v></c></row>");
    rejected(&workbook(&rows, None), ErrorKind::InvalidData, "32,767");
}

#[test]
fn oversize_headers_values_and_shared_strings_fail_before_row_delivery() {
    let prefix = "a".repeat(MAX_UNITS - 1);
    let rich = format!("<r><t>{prefix}</t></r><r><t>&#x1F642;</t></r>");
    for rows in [
        format!("<row><c t='inlineStr'><is>{rich}</is></c></row>"),
        format!("<row><c/></row><row><c t='inlineStr'><is>{rich}</is></c></row>"),
        format!("<row><c/></row><row><c t='str'><f>1</f><v>{prefix}<![CDATA[🙂]]></v></c></row>"),
        format!("<row><c/></row><row><c><v>{}</v></c></row>", "1".repeat(MAX_UNITS + 1)),
    ] {
        rejected(&workbook(&rows, None), ErrorKind::InvalidData, "32,767");
    }
    let shared = format!("<sst><si>{rich}</si></sst>");
    let bytes = workbook("<row><c/></row><row/>", Some(&shared));
    rejected(&bytes, ErrorKind::InvalidData, "32,767");
}

#[test]
fn row_limit_does_not_parse_oversize_cells_in_later_rows() {
    let rows = format!(
        "<row><c/></row><row/><row><c t='str'><v>{}</v></c></row>",
        "a".repeat(MAX_UNITS + 1)
    );
    let bytes = workbook(&rows, None);
    for limit in [Some(0), Some(1), None] {
        let mut calls = 0;
        let result = Registry::default().import("xlsx", &mut bytes.as_slice(), limit, |_, row| {
            calls += 1;
            assert!(row == [None]);
            Ok(())
        });
        assert_eq!(calls, limit.unwrap_or(1));
        if let Some(n) = limit {
            assert_eq!(result.unwrap().rows, n);
        } else {
            assert_eq!(result.unwrap_err().kind(), ErrorKind::InvalidData);
        }
    }
}

#[test]
fn invalid_header_width_or_text_fails_before_output_or_polling() {
    for (columns, kind) in [
        (vec![], ErrorKind::Unsupported),
        (vec![String::new(); MAX_COLUMNS + 1], ErrorKind::InvalidInput),
        (vec!["ok".into(), "a".repeat(MAX_UNITS + 1)], ErrorKind::InvalidData),
        (vec!["bad\0name".into()], ErrorKind::InvalidData),
    ] {
        // Simulate a previous export interrupted by its input iterator.
        Xlsx.begin(&ExportOptions::new(&["old".into()]), &mut io::sink()).unwrap();
        let mut bytes = Vec::new();
        let rows = std::iter::from_fn(|| -> Option<Row> { panic!("polled row source") });
        let error = Registry::default()
            .export("xlsx", &ExportOptions::new(&columns), rows, &mut bytes)
            .unwrap_err();
        assert_eq!(error.kind(), kind);
        assert!(Xlsx.finish(&mut bytes).is_err());
        assert!(bytes.is_empty());
    }
}

#[test]
fn bad_export_data_does_not_write_part_of_the_row_or_poison_the_next_export() {
    let columns = ["a".into(), "b".into()];
    let options = ExportOptions::new(&columns);
    for invalid in ["🙂".repeat(MAX_UNITS / 2 + 1), "7".repeat(MAX_UNITS + 1), "\0".into()] {
        let mut bytes = Vec::new();
        Xlsx.begin(&options, &mut bytes).unwrap();
        let start = bytes.len();
        let error = Xlsx.write_row(&options, 0, &[text("ok"), Some(invalid)], &mut bytes)
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert_eq!(bytes.len(), start);
        assert!(Xlsx.finish(&mut bytes).is_err());
    }
    let valid = vec![vec![text("ok"), text("1")]];
    assert_eq!(read(&export(&columns, &valid)).1, valid);
}

#[test]
fn direct_export_checks_width_against_the_header_before_writing() {
    let columns = ["a".into(), "b".into()];
    let options = ExportOptions::new(&columns);
    for (width, kind) in [
        (1, ErrorKind::InvalidData),
        (3, ErrorKind::InvalidData),
        (MAX_COLUMNS + 1, ErrorKind::InvalidInput),
    ] {
        let mut bytes = Vec::new();
        Xlsx.begin(&options, &mut bytes).unwrap();
        let start = bytes.len();
        let err = Xlsx.write_row(&options, 0, &vec![None; width], &mut bytes).unwrap_err();
        assert_eq!(err.kind(), kind);
        assert_eq!(bytes.len(), start);
        assert!(Xlsx.finish(&mut bytes).is_err());
    }
}

#[test]
fn last_column_and_last_row_are_inclusive_and_index_overflow_is_checked() {
    let mut columns = vec![String::new(); MAX_COLUMNS];
    columns[MAX_COLUMNS - 1] = "末".into();
    let mut row = vec![None; MAX_COLUMNS];
    row[MAX_COLUMNS - 1] = text("1");
    let options = ExportOptions::new(&columns);
    let mut bytes = Vec::new();
    Xlsx.begin(&options, &mut bytes).unwrap();
    Xlsx.write_row(&options, 1_048_574, &row, &mut bytes).unwrap();
    Xlsx.finish(&mut bytes).unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains("r=\"XFD1048576\""));
    assert_eq!(read(&bytes), (columns, vec![row]));

    let names = ["a".into()];
    let options = ExportOptions::new(&names);
    for index in [1_048_575, usize::MAX] {
        Xlsx.begin(&options, &mut io::sink()).unwrap();
        let error = Xlsx.write_row(&options, index, &[None], &mut io::sink()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
    }
}
