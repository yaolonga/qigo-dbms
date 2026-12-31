use db_io::{ExportOptions, Registry, Row};
use std::io::ErrorKind;

const SHEET: &str = "xl/worksheets/sheet1.xml";
const SHARED: &str = "xl/sharedStrings.xml";
const MAX_UNITS: usize = 32_767;

fn put16(bytes: &mut [u8], at: usize, value: u16) {
    bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
}

fn put32(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn directory(bytes: &[u8]) -> usize {
    let at = bytes.len() - 6;
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize
}

// Build stored ZIP32 parts with matching checksums, independent of the exporter.
fn archive(parts: &[(&str, &str)]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut records = Vec::new();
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
        put32(&mut local, 14, !crc);
        put32(&mut local, 18, data.len() as u32);
        put32(&mut local, 22, data.len() as u32);
        put16(&mut local, 26, name.len() as u16);
        let mut record = [0; 46];
        record[..4].copy_from_slice(b"PK\x01\x02");
        put16(&mut record, 4, 20);
        record[6..32].copy_from_slice(&local[4..]);
        put32(&mut record, 42, bytes.len() as u32);
        records.extend(record);
        records.extend(name.as_bytes());
        bytes.extend(local);
        bytes.extend(name.as_bytes());
        bytes.extend(data.as_bytes());
    }
    let mut end = [0; 22];
    end[..4].copy_from_slice(b"PK\x05\x06");
    put16(&mut end, 8, parts.len() as u16);
    put16(&mut end, 10, parts.len() as u16);
    put32(&mut end, 12, records.len() as u32);
    put32(&mut end, 16, bytes.len() as u32);
    bytes.extend(records);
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
fn local_and_central_dos_timestamps_must_agree_even_on_unused_parts() {
    let bytes = export(&["name".into()], &[vec![None]]);
    let central = directory(&bytes);
    for offset in 10..14 {
        let mut changed = bytes.clone();
        changed[offset] ^= 1;
        rejected(&changed, None, "ZIP");
        changed[central + 2 + offset] ^= 1;
        assert_eq!(read(&changed, None).1, [vec![None]]);
    }
}

#[test]
fn directory_entries_cannot_supply_file_contents() {
    let xml = sheet("<row/><row/>");
    let bytes = archive(&[("xl/", ""), (SHEET, &xml)]);
    assert_eq!(read(&bytes, None).1, [Row::new()]);
    rejected(&archive(&[("xl/", "data"), (SHEET, &xml)]), Some(0), "ZIP");
    let mut bytes = archive(&[(SHEET, &xml)]);
    let central = directory(&bytes);
    bytes[central + 38] = 0x10; // MS-DOS directory attribute on sheet1.xml.
    rejected(&bytes, None, "ZIP");
    bytes[central + 5] = 3;
    put32(&mut bytes, central + 38, 0o040755 << 16);
    rejected(&bytes, None, "ZIP");
    put32(&mut bytes, central + 38, 0o100644 << 16);
    assert_eq!(read(&bytes, None).1, [Row::new()]);
}

#[test]
fn a_comment_can_end_with_an_entire_spurious_zip_end_record() {
    let mut bytes = workbook("<row/><row/>");
    let end = bytes.len();
    put16(&mut bytes, end - 2, 22);
    bytes.extend(b"PK\x05\x06");
    bytes.resize(end + 22, 0);
    assert_eq!(read(&bytes, None).1, [Row::new()]);
    // A partial comment must not turn a damaged file into an empty workbook.
    for cut in end..bytes.len() {
        rejected(&bytes[..cut], Some(0), "ZIP");
    }
}

#[test]
fn split_and_zip64_markers_still_take_precedence_over_32_bit_directory_bounds() {
    let bytes = workbook("<row/><row/>");
    let end = bytes.len() - 22;
    for field in [4, 6, 10] {
        let mut marked = bytes.clone();
        put16(&mut marked, end + field, u16::MAX);
        put32(&mut marked, end + 12, u32::MAX);
        put32(&mut marked, end + 16, u32::MAX);
        let error = Registry::default()
            .import("xlsx", &mut marked.as_slice(), None, |_, _| panic!("unexpected row"))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Unsupported);
    }
}

#[test]
fn shared_formula_indices_are_unsigned_32_bit_ids_not_string_indices() {
    for id in ["", "-1", "1.0", "1 2", "９", "4294967296"] {
        let rows = format!("<row><c><f t='shared' si='{id}'/><v>1</v></c></row>");
        rejected(&workbook(&rows), Some(0), "formula");
    }
    let body = "<row><c t='s'><f t='shared' si='4294967295'/><v>0</v></c></row>";
    let bytes = archive(&[(SHEET, &sheet(body)), (SHARED, "<sst><si><t>列</t></si></sst>")]);
    assert_eq!(read(&bytes, Some(0)).0, ["列"]);
}

#[test]
fn invalid_formula_metadata_fails_even_without_a_cache() {
    for attrs in ["t='other'", "t='shared'", "t='array' si='0'", "si='0'"] {
        let rows = format!("<row><c/></row><row><c t='str'><f {attrs}/></c></row>");
        rejected(&workbook(&rows), None, "formula");
    }
}

#[test]
fn boolean_caches_reject_non_boolean_tokens_with_or_without_a_formula() {
    for formula in ["", "<f t='normal'>1=1</f>"] {
        for value in ["2", "01", "-1", "1.0", "TRUE", "false0", "&#160;0", " "] {
            let rows = format!("<row><c t='b'>{formula}<v>{value}</v></c></row>");
            rejected(&workbook(&rows), Some(0), "boolean");
        }
    }
}

#[test]
fn numeric_caches_require_a_complete_decimal_without_coercing_text_cells() {
    for kind in ["", " t='n'"] {
        for value in [
            ".", "-.", "1.2.3", "+", "1e", ".e1", "1E+", "1 2", "1,2", "NaN",
            "-INF", "0x10", "&#160;1", "１", "=2+2", "#N/A",
        ] {
            let rows = format!("<row><c{kind}><f>1</f><v>{value}</v></c></row>");
            rejected(&workbook(&rows), Some(0), "numeric");
            let rows = format!("<row><c t='str'><v>{value}</v></c></row>");
            assert_eq!(read(&workbook(&rows), None).0, [value.replace("&#160;", "\u{a0}")]);
        }
    }
}

#[test]
fn typed_formula_results_preserve_spelling_and_the_difference_between_empty_and_null() {
    let bytes = workbook(
        "<row><c r='K1'/></row><row>\
         <c><f t='normal'>1</f><v> &#43;001. </v></c>\
         <c t='n'><f>2</f><v>-.<![CDATA[50]]>0E-02</v></c>\
         <c t='b'><f>3</f><v>&#9;tr<!--split-->ue&#13;</v></c>\
         <c t='b'><v>false</v></c><c t='b'><v/></c>\
         <c t='n'><f>4</f><v/></c><c t='str'><f>5</f><v/></c>\
         <c t='str'><f>6</f></c><c t='s'><f>7</f></c>\
         <c t='e'><f>8</f><v>#N/A</v></c>\
         <c t='d'><f>9</f><v>2026-12-30</v></c></row>",
    );
    let (columns, rows) = read(&bytes, None);
    assert_eq!(rows, [vec![
        Some(" +001. ".into()), Some("-.500E-02".into()), Some("\ttrue\r".into()),
        Some("false".into()), None, None, Some(String::new()), None, None,
        Some("#N/A".into()), Some("2026-12-30".into()),
    ]]);
    let out = export(&columns, &rows);
    assert!(!out.windows(2).any(|p| p == b"<f"));
    assert_eq!(read(&out, None), (columns, rows));
}

#[test]
fn later_cache_failures_leave_only_whole_rows_and_respect_the_row_limit() {
    for (cell, kind) in [
        ("<c t='b'><v>bad-value</v></c>", ErrorKind::InvalidData),
        ("<c><v>bad-value</v></c>", ErrorKind::InvalidData),
        ("<c><f t='shared' si='bad-value'/></c>", ErrorKind::InvalidData),
        ("<c t='bad-value'><f/></c>", ErrorKind::Unsupported),
    ] {
        let rows = format!(
            "<row><c/><c/></row><row><c/><c><v>1</v></c></row>\
             <row><c><v>2</v></c>{cell}</row>"
        );
        let bytes = workbook(&rows);
        let (_, expected) = read(&bytes, Some(1));
        assert_eq!(expected, [vec![None, Some("1".into())]]);
        let mut delivered = Vec::new();
        let error = Registry::default()
            .import("xlsx", &mut bytes.as_slice(), None, |_, row| {
                delivered.push(row);
                Ok(())
            })
            .unwrap_err();
        assert_eq!(error.kind(), kind);
        assert!(!error.to_string().contains("bad-value"));
        assert_eq!(delivered, expected);
    }
}

fn indexed(value: &str) -> Vec<u8> {
    let rows = format!("<row><c t='s'><f t='shared' si='8'/><v>{value}</v></c></row>");
    let shared = "<sst><si/><si><t>last</t></si></sst>";
    archive(&[(SHEET, &sheet(&rows)), (SHARED, shared)])
}

#[test]
fn shared_index_state_survives_empty_fragments_and_stops_at_impossible_prefixes() {
    let parts = "&#9;<![CDATA[0]]><!--gap--><?next?>&#48;1<![CDATA[]]>&#13;";
    assert_eq!(read(&indexed(parts), Some(0)).0, ["last"]);
    for bad in [
        "0&#32;<!--gap-->1", "0<![CDATA[\r\n]]>&#49;", "&#9;<?next?>&#13;",
        "0&#xFF11;", "0<!--gap-->+1", "&#49;<![CDATA[0]]>",
    ] {
        rejected(&indexed(bad), Some(0), "shared string index");
    }
    // Index 2 is already out of range. The malformed suffix is never needed.
    rejected(&indexed("&#50;&unknown;"), Some(0), "index out of range");
}

#[test]
fn shared_index_limit_counts_normalized_padding_and_decoded_digits_together() {
    let zeros = "0".repeat(MAX_UNITS - 3);
    let index = format!("\r\n<![CDATA[{zeros}]]>&#49;&#9;");
    assert_eq!(read(&indexed(&index), Some(0)).0, ["last"]);
    rejected(&indexed(&format!("{index}&#10;")), Some(0), "32,767");
}

#[test]
fn typed_caches_charge_xml_padding_before_token_checks() {
    for (kind, value) in [("b", "1"), ("n", "1.e-9"), ("e", "#N/A"), ("d", "2026-12-30")] {
        let padding = " ".repeat(MAX_UNITS - value.len());
        let make = |tail: &str| {
            workbook(&format!(
                "<row><c t='{kind}'><f>1</f><v><![CDATA[{padding}]]>{value}{tail}</v></c></row>"
            ))
        };
        assert_eq!(read(&make(""), Some(0)).0, [format!("{padding}{value}")]);
        rejected(&make("&#9;"), Some(0), "32,767");
    }
}

#[test]
fn precision_and_normalized_exponent_boundaries_apply_to_cached_decimals_on_export() {
    let cases = [
        ("0.000123456789012345E+311", true),  // 15 digits, power 307
        ("0.000123456789012345E+312", false),
        ("0.0001234567890123450E+311", false),
        ("-100000000000000e-321", true), // 15 digits, power -307
        ("-100000000000000e-322", false),
        ("-1000000000000000e-322", false),
        ("-0.000E+0307", true),
        ("0e-0308", false),
        ("9007199254740991", false),
        ("9007199254740992", false),
        ("9007199254740993", false),
        ("+1.0", false),
        ("1.e+003", false),
        (".5", false),
    ];
    let mut body = String::from("<row><c/></row>");
    for (value, _) in cases {
        body.push_str(&format!("<row><c t='n'><f>1</f><v>{value}</v></c></row>"));
    }
    let (columns, rows) = read(&workbook(&body), None);
    let out = export(&columns, &rows);
    let xml = String::from_utf8_lossy(&out);
    for (i, (value, numeric)) in cases.into_iter().enumerate() {
        assert_eq!(rows[i][0].as_deref(), Some(value));
        let cell = format!("<c r=\"A{}\"", i + 2);
        let expected = if numeric {
            format!("{cell}><v>{value}</v></c>")
        } else {
            format!("{cell} t=\"inlineStr\"><is><t xml:space=\"preserve\">{value}</t></is></c>")
        };
        assert!(xml.contains(&expected), "{value}");
    }
    assert_eq!(read(&out, None), (columns, rows));
}

#[test]
fn maximum_length_numbers_do_not_overflow_or_lose_exponent_digits() {
    let columns = ["integer".into(), "exponent".into(), "padded".into()];
    let integer = "9".repeat(MAX_UNITS);
    let exponent = format!("1e-{}", "9".repeat(MAX_UNITS - 3));
    let padded = format!("1e+{}307", "0".repeat(MAX_UNITS - 6));
    let rows = [vec![Some(integer.clone()), Some(exponent.clone()), Some(padded.clone())]];
    let bytes = export(&columns, &rows);
    let xml = String::from_utf8_lossy(&bytes);
    assert!(xml.contains(&format!(">{integer}</t>")));
    assert!(xml.contains(&format!(">{exponent}</t>")));
    assert!(xml.contains(&format!("<v>{padded}</v>")));
    assert_eq!(read(&bytes, None), (columns.to_vec(), rows.to_vec()));

    let mut partial = Vec::new();
    let bad_row = vec![None, None, Some(format!("{padded}0"))];
    let error = Registry::default()
        .export("xlsx", &ExportOptions::new(&columns), [bad_row], &mut partial)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert!(partial.ends_with(b"</row>"));
    assert!(bytes[partial.len()..].starts_with(b"<row r=\"2\">"));
}

#[test]
fn truncating_the_last_central_record_cannot_borrow_bytes_from_the_end_record() {
    let mut bytes = archive(&[(SHEET, &sheet("<row/><row/>")), ("unused", "")]);
    let start = directory(&bytes);
    let last = start + 46 + SHEET.len();
    let end = bytes.len() - 22;
    let extra = [0xfe, 0xca, 2, 0, 0, 1];
    let comment = "字🙂".as_bytes();
    put16(&mut bytes, last + 30, extra.len() as u16);
    put16(&mut bytes, last + 32, comment.len() as u16);
    put32(&mut bytes, end + 12, (end - start + extra.len() + comment.len()) as u32);
    bytes.splice(end..end, extra.iter().chain(comment).copied());
    assert_eq!(read(&bytes, None).1, [Row::new()]);

    let end = bytes.len() - 22;
    for cut in last..end {
        let mut truncated = bytes.clone();
        put32(&mut truncated, end + 12, (cut - start) as u32);
        truncated.drain(cut..end);
        rejected(&truncated, None, "ZIP");
    }
}
