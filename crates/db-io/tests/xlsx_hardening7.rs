use db_io::{ExportOptions, Registry, Row};
use std::io::{self, ErrorKind, Write};

const UNITS: usize = 32_767;
const BLOCK: usize = 8192;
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

fn rejected(mut bytes: &[u8], reason: &str) {
    let error = Registry::default()
        .import("xlsx", &mut bytes, None, |_, _| panic!("unexpected row"))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidData, "{error}");
    assert!(error.to_string().contains(reason), "expected {reason}, got {error}");
}

#[test]
fn overlong_values_precede_a_late_control_or_stray_cdata_end() {
    let value = "🙂".repeat(16_384);
    for tail in ["\0", "]]>"] {
        for open in ["<c t='str'><v>", "<c t='inlineStr'><is><t>", "<c><f>", "<c t='d'><v>"] {
            let xml = format!("<worksheet><sheetData><row>{open}{value}{tail}");
            rejected(&archive(&[(SHEET, &xml)]), "32,767");
        }
    }
}

#[test]
fn truncated_cdata_still_charges_the_decoded_prefix() {
    let exact = format!("{}\r\n", "🙂".repeat(16_383));
    for (tail, reason) in [("", "unterminated"), ("\t", "32,767"), ("🙂", "32,767")] {
        let xml = format!("<worksheet><sheetData><row><c t='str'><v><![CDATA[{exact}{tail}");
        rejected(&archive(&[(SHEET, &xml)]), reason);
    }
}

#[test]
fn unused_shared_runs_check_decoded_escapes_before_a_broken_cdata_tail() {
    let empty = sheet("");
    for (value, reason) in [
        ("_x000B_", "control"),
        ("_xD800_x", "surrogate"),
        ("_xDC00_", "surrogate"),
    ] {
        for open in ["<r>", "<rPh>"] {
            let shared = format!("<sst><si>{open}<t><![CDATA[{value}");
            rejected(&archive(&[(SHEET, &empty), (SHARED, &shared)]), reason);
        }
    }
}

#[test]
fn invalid_tokens_inside_unclosed_cdata_fail_before_the_missing_delimiter() {
    for (kind, token, reason) in [
        ("n", "-1E+.", "numeric cache"),
        ("n", "1e\u{ff11}", "numeric cache"),
        ("b", "false0", "boolean cache"),
        ("s", "0", "index out of range"),
    ] {
        let xml = format!("<worksheet><sheetData><row><c t='{kind}'><v><![CDATA[{token}");
        rejected(&archive(&[(SHEET, &xml)]), reason);
    }
}

#[test]
fn invalid_token_before_overflow_in_the_same_span_is_not_masked() {
    // Put the invalid byte near the end as well as at the beginning. The
    // first error must not depend on how the parser splits a long span.
    for at in [0, 8191, 8192, UNITS - 1, UNITS] {
        let value = format!("{}!{}", "0".repeat(at), "0".repeat(UNITS - at));
        let reason = if at == UNITS { "32,767" } else { "numeric cache" };
        rejected(&workbook(&format!("<row><c><v>{value}</v></c></row>")), reason);
    }
}

#[test]
fn over_budget_sparse_row_is_rejected_before_reading_its_first_cell() {
    // 16,383 * 1,024 leaves 1,024 cells, too few even for a single sparse row.
    let xml = format!(
        "<worksheet><sheetData><row><c r='XFC1'/></row>{}<row><c t='unknown'>",
        "<row/>".repeat(1024)
    );
    let bytes = archive(&[(SHEET, &xml)]);
    let mut calls = 0;
    let error = Registry::default()
        .import("xlsx", &mut bytes.as_slice(), None, |_, row| {
            assert_eq!(row.len(), 16_383);
            calls += 1;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(calls, 1024);
    assert_eq!(error.kind(), ErrorKind::InvalidData, "{error}");
    assert!(error.to_string().contains("data cells"), "{error}");
}

#[test]
fn export_checks_controls_in_order_even_when_a_long_header_also_overflows() {
    for (name, reason) in [
        (format!("{}\u{b}🙂", "🙂".repeat(16_383)), "control"),
        (format!("{}🙂\u{b}", "🙂".repeat(16_383)), "32,767"),
    ] {
        let columns = ["first".into(), name];
        let mut bytes = Vec::new();
        let rows = std::iter::from_fn(|| -> Option<Row> { panic!("polled row source") });
        let error = Registry::default()
            .export("xlsx", &ExportOptions::new(&columns), rows, &mut bytes)
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert!(error.to_string().contains(reason), "{error}");
        assert!(bytes.is_empty());
    }
}

#[test]
fn escape_and_utf8_boundaries_preserve_duplicate_columns_and_empty_cells() {
    let pair = "_xD83D__xDE42_";
    for cut in 0..=pair.len() {
        let pad = "a".repeat(BLOCK - cut);
        let name = format!("{pad}🙂");
        let rows = format!(
            "<row><c r='B1' t='str'><v>{pad}{pair}</v></c>\
             <c r='A1' t='inlineStr'><is><t><![CDATA[{name}]]></t></is></c></row>\
             <row><c r='B2' t='str'><v/></c><c r='A2'/></row>\
             <row><c t='inlineStr'><is/></c><c t='str'/></row>"
        );
        let (columns, data) = read(&workbook(&rows), None);
        assert_eq!(columns, [name.clone(), name]);
        assert_eq!(data, [vec![None, Some(String::new())], vec![Some(String::new()), None]]);
        assert_eq!(read(&export(&columns, &data), None), (columns, data));
    }
}

#[test]
fn cdata_delimiters_are_distinct_from_escaped_or_literal_brackets() {
    for cut in 0..=3 {
        let pad = "a".repeat(BLOCK - cut);
        let good = workbook(&format!(
            "<row><c t='str'><v><![CDATA[{pad}]]><![CDATA[<&amp;]]></v></c>\
             <c t='str'><v>{pad}]]&gt;</v></c></row>"
        ));
        assert_eq!(read(&good, None).0, [format!("{pad}<&amp;"), format!("{pad}]]>")]);
        let bad = workbook(&format!("<row><c t='str'><v>{pad}]]></v></c></row>"));
        rejected(&bad, "unexpected CDATA end");
    }
}

#[test]
fn literal_crlf_and_referenced_cr_have_separate_costs_at_the_limit() {
    let head = "a".repeat(BLOCK - 1);
    let tail = "中".repeat(UNITS - head.len() - 3);
    let expected = format!("{head}\n\r\n{tail}");
    for prefix in [format!("{head}\r\n"), format!("<![CDATA[{head}\r\n]]>")] {
        let make = |extra: &str| {
            workbook(&format!(
                "<row><c t='str'><v>{prefix}&#13;\n{tail}{extra}</v></c></row>"
            ))
        };
        assert_eq!(read(&make(""), None).0, [expected.as_str()]);
        rejected(&make("&#13;"), "32,767");
    }
}

#[test]
fn empty_table_accepts_only_xml_whitespace_around_the_root() {
    let space = " ".repeat(BLOCK - 1);
    let root = format!(
        "<worksheet note='a&amp;]]>b'><sheetData><![CDATA[{space}\r\n]]></sheetData></worksheet>"
    );
    let xml = format!("\u{feff}{space}\r\n{root}{space}\t");
    assert_eq!(read(&archive(&[(SHEET, &xml)]), None), (vec![], vec![]));
    for invalid in ["&#32;", "\u{85}", "\u{a0}", "\0", "<![CDATA[]]>"] {
        for xml in [format!("{space}{invalid}{root}"), format!("{root}{space}{invalid}")] {
            rejected(&archive(&[(SHEET, &xml)]), "XML");
        }
    }
}

#[test]
fn ignored_metadata_does_not_hide_controls_or_consume_a_following_entity() {
    let pad = "a".repeat(BLOCK - 1);
    for bad in ["\u{1f}", "\u{fffe}", "\u{ffff}"] {
        for value in [format!("{pad}{bad}"), format!("<![CDATA[{pad}{bad}]]>")] {
            let xml = format!("<worksheet><meta>{value}</meta><sheetData/></worksheet>");
            rejected(&archive(&[(SHEET, &xml)]), "control");
        }
    }
    for suffix in ["&amp;", "<x>;</x>", "</meta><x a=';'/>"] {
        let xml = format!("<worksheet><meta>{pad}&#65{suffix}</meta><sheetData/></worksheet>");
        rejected(&archive(&[(SHEET, &xml)]), "unterminated");
    }
}

#[test]
fn empty_cached_values_and_missing_values_differ_after_empty_xml_events() {
    let empty = "<![CDATA[]]><?p?><!--gap-->";
    let shared = format!("<sst><si><r><t>{empty}</t></r></si></sst>");
    let xml = sheet(&format!(
        "<row><c r='F1'/></row><row>\
         <c t='str'><f/><v>{empty}</v></c><c t='s'><v>0</v></c>\
         <c t='inlineStr'><is><t>{empty}</t></is></c>\
         <c t='s'/><c t='str'><f/></c><c t='n'><v>{empty}</v></c></row>"
    ));
    let bytes = archive(&[(SHEET, &xml), (SHARED, &shared)]);
    let (columns, rows) = read(&bytes, None);
    assert_eq!(columns, [""; 6]);
    let blank = Some(String::new());
    assert_eq!(rows, [vec![blank.clone(), blank.clone(), blank, None, None, None]]);
    assert_eq!(read(&export(&columns, &rows), None), (columns, rows));
}

#[test]
fn long_exponents_across_span_boundaries_retain_sign_and_precision() {
    let mut xml = String::from("<row><c/></row>");
    let mut expected = Vec::new();
    for (mantissa, exponent, numeric) in [
        ("-123456789012345", "+293", true),
        ("-123456789012345", "+294", false),
        ("-1234567890123450", "+292", false),
        ("0.001", "-304", true),
        ("0.001", "-305", false),
        ("-0.00", "-307", true),
        ("-0.00", "-308", false),
    ] {
        let zeros = "0".repeat(BLOCK - 1 - mantissa.len() - 2);
        let value = format!("{mantissa}E{}{zeros}{}", &exponent[..1], &exponent[1..]);
        xml.push_str(&format!("<row><c><f>1</f><v>{value}</v></c></row>"));
        expected.push((value, numeric));
    }
    let (columns, rows) = read(&workbook(&xml), None);
    let out = export(&columns, &rows);
    let output = String::from_utf8_lossy(&out);
    for (index, (value, numeric)) in expected.iter().enumerate() {
        assert_eq!(rows[index][0].as_ref(), Some(value));
        let tag = if *numeric { "v" } else { "t" };
        assert!(output.contains(&format!(">{value}</{tag}>")), "case {index}");
    }
    assert_eq!(read(&out, None), (columns, rows));
}

#[test]
fn broken_late_span_stops_at_a_whole_row_and_honors_limits() {
    let head = "<row><c/><c/></row><row><c><v>1</v></c></row>";
    let pad = " ".repeat(BLOCK - 1);
    for tail in ["\0", "]]>", "<![CDATA["] {
        let xml = format!("<worksheet><sheetData>{head}<row><c/><c t='b'><v>{pad}trX{tail}");
        let bytes = archive(&[(SHEET, &xml)]);
        assert_eq!(read(&bytes, Some(0)), (vec![String::new(); 2], vec![]));
        let expected = vec![vec![Some("1".into()), None]];
        assert_eq!(read(&bytes, Some(1)).1, expected);
        let mut rows = Vec::new();
        let error = Registry::default()
            .import("xlsx", &mut bytes.as_slice(), None, |_, row| {
                rows.push(row);
                Ok(())
            })
            .unwrap_err();
        assert_eq!(rows, expected);
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert!(error.to_string().contains("boolean cache"), "{error}");
    }
}

#[test]
fn long_character_references_charge_the_scalar_not_their_digit_count() {
    let zeros = "0".repeat(UNITS + 1);
    let pad = "a".repeat(UNITS - 2);
    let make = |reference: &str| {
        workbook(&format!("<row><c t='str'><v>{pad}{reference}</v></c></row>"))
    };
    for reference in [format!("&#x{zeros}10FFFF;"), format!("&#{zeros}1114111;")] {
        assert_eq!(read(&make(&reference), None).0, [format!("{pad}\u{10ffff}")]);
        rejected(&make(&format!("{reference}&#9;")), "32,767");
    }
    for value in ["110000", "D800", "0", "FFFFFFFFF"] {
        rejected(&make(&format!("&#x{zeros}{value};")), "character reference");
    }
    rejected(&make(&format!("&#x{zeros}41")), "unterminated");
}

#[test]
fn interrupted_short_writes_preserve_multibyte_text_offsets_and_crc() {
    #[derive(Default)]
    struct ShortWriter {
        bytes: Vec<u8>,
        interrupt: bool,
    }

    impl Write for ShortWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.interrupt = !self.interrupt;
            if self.interrupt {
                return Err(ErrorKind::Interrupted.into());
            }
            let n = bytes.len().min(31);
            self.bytes.extend_from_slice(&bytes[..n]);
            Ok(n)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let columns = vec!["🙂".into(), "🙂".into()];
    let text = "🙂&\r_x000A_".repeat(UNITS / 11) + &"中".repeat(UNITS % 11);
    assert_eq!(text.encode_utf16().count(), UNITS);
    let rows = vec![
        vec![Some(text), Some("-0e+307".into())],
        vec![None, Some(String::new())],
    ];
    let mut short = ShortWriter::default();
    Registry::default()
        .export("xlsx", &ExportOptions::new(&columns), &rows, &mut short)
        .unwrap();
    assert_eq!(short.bytes, export(&columns, &rows));
    assert_eq!(read(&short.bytes, None), (columns, rows));
}
