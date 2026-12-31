use db_io::{ExportOptions, Registry, Row};
use std::io::ErrorKind;

const UNITS: usize = 32_767;
const SHEET: &str = "xl/worksheets/sheet1.xml";
const SHARED: &str = "xl/sharedStrings.xml";

fn put16(bytes: &mut [u8], at: usize, value: usize) {
    bytes[at..at + 2].copy_from_slice(&u16::try_from(value).unwrap().to_le_bytes());
}

fn put32(bytes: &mut [u8], at: usize, value: usize) {
    bytes[at..at + 4].copy_from_slice(&u32::try_from(value).unwrap().to_le_bytes());
}

// Keep the ZIP valid even for deliberately incomplete XML and external spellings
// that the exporter would protect as literal text.
fn archive(parts: &[(&str, &str)]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut directory = Vec::new();
    for &(name, data) in parts {
        let mut crc = !0u32;
        for byte in data.bytes() {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ ((crc & 1).wrapping_neg() & 0xedb8_8320);
            }
        }
        let mut local = [0; 30];
        local[..4].copy_from_slice(b"PK\x03\x04");
        put16(&mut local, 4, 20);
        local[14..18].copy_from_slice(&(!crc).to_le_bytes());
        put32(&mut local, 18, data.len());
        put32(&mut local, 22, data.len());
        put16(&mut local, 26, name.len());
        let mut record = [0; 46];
        record[..4].copy_from_slice(b"PK\x01\x02");
        put16(&mut record, 4, 20);
        record[6..32].copy_from_slice(&local[4..]);
        put32(&mut record, 42, bytes.len());
        directory.extend(record);
        directory.extend(name.as_bytes());
        bytes.extend(local);
        bytes.extend(name.as_bytes());
        bytes.extend(data.as_bytes());
    }
    let mut end = [0; 22];
    end[..4].copy_from_slice(b"PK\x05\x06");
    put16(&mut end, 8, parts.len());
    put16(&mut end, 10, parts.len());
    put32(&mut end, 12, directory.len());
    put32(&mut end, 16, bytes.len());
    bytes.extend(directory);
    bytes.extend(end);
    bytes
}

fn sheet(rows: &str) -> String {
    format!("<worksheet><sheetData>{rows}</sheetData></worksheet>")
}

fn workbook(rows: &str) -> Vec<u8> {
    archive(&[(SHEET, &sheet(rows))])
}

fn export(columns: &[String], rows: &[Row]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let count = Registry::default()
        .export("xlsx", &ExportOptions::new(columns), rows, &mut bytes)
        .unwrap();
    assert_eq!(count, rows.len());
    bytes
}

fn read(mut bytes: &[u8], limit: Option<usize>) -> (Vec<String>, Vec<Row>) {
    let mut rows = Vec::new();
    let report = Registry::default()
        .import("xlsx", &mut bytes, limit, |columns, row| {
            assert_eq!(columns.len(), row.len());
            rows.push(row);
            Ok(())
        })
        .unwrap();
    assert_eq!(report.rows, rows.len());
    (report.columns, rows)
}

fn rejected(mut bytes: &[u8], limit: Option<usize>, reason: &str) {
    let error = Registry::default()
        .import("xlsx", &mut bytes, limit, |_, _| panic!("unexpected row"))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidData, "{error}");
    assert!(error.to_string().contains(reason), "{error}");
}

#[test]
fn nonempty_end_record_in_comment_needs_room_for_actual_records() {
    let original = workbook("<row><c/></row><row><c><v>1</v></c></row>");
    for (count, size) in [(1, 0), (1, 46), (2, 93), (1, 47), (9, 9 * 47)] {
        let mut bytes = original.clone();
        let start = bytes.len();
        put16(&mut bytes, start - 2, size + 22);
        bytes.resize(start + size, 0);
        if size > 0 && size != 47 {
            bytes[start..start + 4].copy_from_slice(b"PK\x01\x02");
        }
        let mut fake = [0; 22];
        fake[..4].copy_from_slice(b"PK\x05\x06");
        put16(&mut fake, 8, count);
        put16(&mut fake, 10, count);
        put32(&mut fake, 12, size);
        put32(&mut fake, 16, start);
        // Bounds add up, but the directory or local records cannot fit,
        // or the first directory signature is missing.
        bytes.extend(fake);
        assert_eq!(read(&bytes, None).1, [vec![Some("1".into())]]);
        bytes.pop();
        rejected(&bytes, Some(0), "ZIP");
    }
}

#[test]
fn literal_escape_markers_are_protected_in_headers_and_data() {
    let cases = [
        ("_x0000_", "_x005F_x0000_"),
        ("_x005F_x0041_", "_x005F_x005F_x005F_x0041_"),
        ("_x0041__x0042_", "_x005F_x0041__x005F_x0042_"),
        ("字&_xD83d__xde42_<", "字&amp;_x005F_xD83d__x005F_xde42_&lt;"),
        ("_x0_🙂_x000g__x12345_", "_x0_🙂_x000g__x12345_"),
    ];
    for (literal, encoded) in cases {
        let columns = vec![literal.to_owned()];
        let rows = vec![vec![Some(literal.to_owned())]];
        let bytes = export(&columns, &rows);
        let xml = String::from_utf8_lossy(&bytes);
        assert_eq!(xml.matches(&format!(">{encoded}</t>")).count(), 2, "{literal}");
        assert_eq!(read(&bytes, None), (columns, rows));
    }
}

#[test]
fn escaped_shared_inline_and_cached_names_align_by_position() {
    let shared = "<sst><si><t>列_xD83D__xDE42_</t></si></sst>";
    let xml = sheet(
        "<row><c r='C1' t='str'><f>1</f><v>_x5217_🙂</v></c>\
         <c r='A1' t='s'><v>0</v></c>\
         <c r='b1' t='inlineStr'><is><r><t>列</t></r><r><t>🙂</t></r></is></c>\
         <c r='D1' t='str'><v>_x005F_x5217_🙂</v></c></row>\
         <row><c r='d2' t='str'><v/></c><c r='B2'><v>7</v></c></row>",
    );
    let bytes = archive(&[(SHEET, &xml), (SHARED, shared)]);
    let (columns, rows) = read(&bytes, None);
    assert_eq!(columns, ["列🙂", "列🙂", "列🙂", "_x5217_🙂"]);
    assert_eq!(rows, [vec![None, Some("7".into()), None, Some(String::new())]]);
    assert_eq!(read(&export(&columns, &rows), None), (columns, rows));
}

#[test]
fn xml_fragments_do_not_reset_an_escape_or_its_surrogate_pair() {
    let encoded = "_xD83d__xdE42_";
    for point in 0..=encoded.len() {
        let (a, b) = encoded.split_at(point);
        let bytes = workbook(&format!(
            "<row><c t='inlineStr'><is><t>前{a}<!-- --><?p?><![CDATA[{b}]]>\
             &#95;x00&#48;D_\n_x0009__x005F_x0001_尾</t></is></c></row>"
        ));
        assert_eq!(read(&bytes, Some(0)).0, ["前🙂\r\n\t_x0001_尾"]);
    }
}

#[test]
fn adjacent_utf16_boundary_values_decode_once_in_cached_strings() {
    let bytes = workbook(
        "<row><c t='str'><v>_xD7ff__xD800__xDC00__xDBFF__xDFFF__xE000_\
         _x005F__x0041__x005F_x0041_</v></c></row>",
    );
    let columns = read(&bytes, Some(0)).0;
    assert_eq!(columns, ["\u{d7ff}\u{10000}\u{10ffff}\u{e000}_A_x0041_"]);
    assert_eq!(read(&export(&columns, &[]), None).0, columns);
}

#[test]
fn forbidden_escaped_controls_fail_even_in_unused_shared_text_and_phonetics() {
    for code in (0..32).filter(|n| !matches!(n, 9 | 10 | 13)).chain([0xfffe, 0xffff]) {
        let encoded = format!("_x{code:04X}_");
        for body in [format!("<t>{encoded}</t>"), format!("<rPh><t>{encoded}</t></rPh>")] {
            let shared = format!("<sst><si>{body}</si></sst>");
            let bytes = archive(&[(SHEET, &sheet("<row/><row/>")), (SHARED, &shared)]);
            rejected(&bytes, Some(0), "control");
        }
        let bytes = workbook(&format!("<row><c t='str'><v>{encoded}</v></c></row>"));
        rejected(&bytes, Some(0), "control");
    }
}

#[test]
fn unmatched_and_truncated_surrogates_never_cross_text_elements() {
    for bad in [
        "_xDC00_", "_xD800_", "_xD800__x0041_", "_xDBFF__xD800_",
        "_xD800_文_xDC00_", "_xD800__xDC00", "_xD800__xDC0",
    ] {
        let bytes = workbook(&format!("<row><c t='inlineStr'><is><t>{bad}</t></is></c></row>"));
        rejected(&bytes, Some(0), "surrogate");
    }
    let bytes = workbook(
        "<row><c t='inlineStr'><is><r><t>_xD800_</t></r>\
         <r><t>_xDC00_</t></r></is></c></row>",
    );
    rejected(&bytes, Some(0), "surrogate");
}

#[test]
fn decoded_length_is_shared_across_runs_but_separate_for_phonetics() {
    let encoded = "_x754C_".repeat(UNITS - 2);
    let make = |extra: &str, phonetic: &str| {
        let shared = format!(
            "<sst><si><r><t>{encoded}</t></r><r><t>_xD83D__xDE42_{extra}</t></r>\
             <rPh><t>{encoded}🙂{phonetic}</t></rPh></si></sst>"
        );
        archive(&[(SHEET, &sheet("<row><c t='s'><v>0</v></c></row>")), (SHARED, &shared)])
    };
    assert_eq!(read(&make("", ""), Some(0)).0, [format!("{}🙂", "界".repeat(UNITS - 2))]);
    rejected(&make("_x0041_", ""), Some(0), "32,767");
    rejected(&make("", "_x0041_"), Some(0), "32,767");
}

#[test]
fn xml_preambles_alone_are_not_empty_tables_or_empty_strings() {
    let prefix = "\u{feff}<?xml version='1.0'?>\r\n<!--空--><?note?>\t";
    let empty = sheet("");
    let blank = format!("{prefix}<sst/>");
    for limit in [None, Some(0)] {
        rejected(&archive(&[(SHEET, prefix)]), limit, "root");
        rejected(&archive(&[(SHEET, &empty), (SHARED, prefix)]), limit, "root");
        let bytes = archive(&[(SHEET, &format!("{prefix}{empty}")), (SHARED, &blank)]);
        assert_eq!(read(&bytes, limit), (vec![], vec![]));
    }

    let xml = sheet(
        "<row><c r='E1'/></row><row><c t='str'><v><!-- --><?p?></v></c>\
         <c t='inlineStr'><is><t><![CDATA[]]></t></is></c><c t='s'><v>0</v></c>\
         <c t='s'/><c t='str'><f/></c></row>",
    );
    let shared = "<sst><si><r><t><!-- --></t></r></si></sst>";
    let (columns, rows) = read(&archive(&[(SHEET, &xml), (SHARED, shared)]), None);
    assert_eq!(columns, ["", "", "", "", ""]);
    assert_eq!(rows, [vec![Some("".into()), Some("".into()), Some("".into()), None, None]]);
    assert_eq!(read(&export(&columns, &rows), None), (columns, rows));
}

#[test]
fn duplicate_positions_still_fail_after_case_padding_and_implicit_columns() {
    for repeated in ["<c r='B2'/>", "<c r='&#98;002'/>", "<c r='a2'/><c/>"] {
        let bytes = workbook(&format!(
            "<row><c t='str'><v>_x0041_</v></c><c t='str'><v>A</v></c></row>\
             <row><c r='b02'/>{repeated}</row>"
        ));
        assert_eq!(read(&bytes, Some(0)).0, ["A", "A"]);
        rejected(&bytes, None, "duplicate xlsx cell");
    }
}

#[test]
fn partial_markers_remain_literal_at_text_boundaries_and_before_unicode() {
    let marker = "_x0041_";
    for end in 1..marker.len() {
        let (left, right) = marker.split_at(end);
        let bytes = workbook(&format!(
            "<row><c t='inlineStr'><is><r><t>{left}</t></r><r><t>{right}</t></r></is></c>\
             <c t='str'><v>{left}🙂_x0042_</v></c></row>"
        ));
        let columns = read(&bytes, None).0;
        assert_eq!(columns, [marker.to_owned(), format!("{left}🙂B")]);
        assert_eq!(read(&export(&columns, &[]), None).0, columns);
    }
}

#[test]
fn later_bad_string_stops_at_a_whole_row_and_honors_limits() {
    for bad in ["_xD800_", "_x0001_", "_xDC00_", "_xD800_&#32;_xDC00_"] {
        let bytes = workbook(&format!(
            "<row><c/><c/></row><row><c t='str'><v>_x000D_</v></c></row>\
             <row><c><v>2</v></c><c t='str'><f>1</f><v>{bad}</v></c></row>"
        ));
        let rows = read(&bytes, Some(1)).1;
        assert_eq!(rows, [vec![Some("\r".into()), None]]);
        let mut delivered = Vec::new();
        let error = Registry::default()
            .import("xlsx", &mut bytes.as_slice(), None, |_, row| {
                delivered.push(row);
                Ok(())
            })
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert!(!error.to_string().contains(bad));
        assert_eq!(delivered, rows);
    }
}

#[test]
fn escaped_literal_growth_does_not_consume_the_decoded_cell_budget() {
    let literal = "_x0000_".repeat(UNITS / 7);
    assert_eq!(literal.encode_utf16().count(), UNITS);
    let columns = vec![literal.clone()];
    let rows = vec![vec![Some(literal.clone())]];
    let bytes = export(&columns, &rows);
    assert!(String::from_utf8_lossy(&bytes).contains("_x005F_x0000_"));
    assert_eq!(read(&bytes, None), (columns, rows));

    let mut partial = Vec::new();
    let bad = vec![Some(format!("{literal}_"))];
    let error = Registry::default()
        .export("xlsx", &ExportOptions::new(&[literal]), [bad], &mut partial)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert!(partial.ends_with(b"</row>"));
    assert!(bytes[partial.len()..].starts_with(b"<row r=\"2\">"));
}

#[test]
fn escaped_digits_are_only_decoded_in_strings() {
    let shared = "<sst><si><t>first</t></si></sst>";
    for (kind, reason) in [("n", "numeric"), ("b", "boolean"), ("s", "index")] {
        let xml = sheet(&format!("<row><c t='{kind}'><v>_x0030_</v></c></row>"));
        rejected(&archive(&[(SHEET, &xml), (SHARED, shared)]), Some(0), reason);
    }
    let bytes = workbook(
        "<row><c/><c/><c/></row><row>\
         <c t='str'><v>_x0030_01</v></c><c t='str'><f>1</f><v>_x0031_e307</v></c>\
         <c t='str'><v>_x003D_1+1</v></c></row>",
    );
    let (columns, rows) = read(&bytes, None);
    assert_eq!(rows, [vec![Some("001".into()), Some("1e307".into()), Some("=1+1".into())]]);
    let out = export(&columns, &rows);
    let xml = String::from_utf8_lossy(&out);
    assert!(xml.contains(">001</t>"));
    assert!(xml.contains("<v>1e307</v>"));
    assert!(xml.contains(">=1+1</t>"));
    assert!(!xml.contains("<f"));
    assert_eq!(read(&out, None), (columns, rows));
}

#[test]
fn maximum_length_fraction_and_exponent_can_cancel_without_rounding() {
    // 0. + padding + 15 digits + E+ + five exponent digits.
    let padding = "0".repeat(UNITS - 24);
    for (power, numeric) in [(-308, false), (-307, true), (307, true), (308, false)] {
        let exponent = padding.len() as i32 + 1 + power;
        let value = format!("0.{padding}123456789012345E+{exponent}");
        assert_eq!(value.len(), UNITS);
        let bytes = workbook(&format!(
            "<row><c/></row><row><c><v>0.<!-- -->{padding}123456789012345E&#43;{exponent}</v></c></row>"
        ));
        let (columns, rows) = read(&bytes, None);
        assert_eq!(rows[0][0].as_deref(), Some(value.as_str()));
        let out = export(&columns, &rows);
        let xml = String::from_utf8_lossy(&out);
        assert_eq!(xml.contains("<c r=\"A2\"><v>"), numeric, "{power}");
        assert_eq!(xml.contains("<c r=\"A2\" t=\"inlineStr\">"), !numeric, "{power}");
        assert_eq!(read(&out, None), (columns, rows));
    }
}
