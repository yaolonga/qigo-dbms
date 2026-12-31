use db_io::{ExportOptions, Registry, Row};
use std::io::ErrorKind;

const SHEET: &str = "xl/worksheets/sheet1.xml";
const SHARED: &str = "xl/sharedStrings.xml";
const MAX_UNITS: usize = 32_767;

fn put16(bytes: &mut [u8], at: usize, n: u16) {
    bytes[at..at + 2].copy_from_slice(&n.to_le_bytes());
}

fn put32(bytes: &mut [u8], at: usize, n: u32) {
    bytes[at..at + 4].copy_from_slice(&n.to_le_bytes());
}

fn directory_offset(bytes: &[u8]) -> usize {
    let at = bytes.len() - 22 + 16;
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ ((crc & 1).wrapping_neg() & 0xedb8_8320);
        }
    }
    !crc
}

// Stored ZIP32 with UTF-8 names. Each synthetic part has its own valid CRC,
// even when the worksheet or shared string values are intentionally invalid.
fn archive(parts: &[(&str, &str)]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut directory = Vec::new();
    for &(name, data) in parts {
        let mut local = [0; 30];
        local[..4].copy_from_slice(b"PK\x03\x04");
        put16(&mut local, 4, 20);
        put16(&mut local, 6, 0x0800);
        put32(&mut local, 14, crc32(data.as_bytes()));
        put32(&mut local, 18, data.len() as u32);
        put32(&mut local, 22, data.len() as u32);
        put16(&mut local, 26, name.len() as u16);
        let mut central = [0; 46];
        central[..4].copy_from_slice(b"PK\x01\x02");
        put16(&mut central, 4, 20);
        central[6..32].copy_from_slice(&local[4..]);
        put32(&mut central, 42, bytes.len() as u32);
        directory.extend(central);
        directory.extend(name.as_bytes());
        bytes.extend(local);
        bytes.extend(name.as_bytes());
        bytes.extend(data.as_bytes());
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

fn sheet(rows: &str) -> String {
    format!("<worksheet><sheetData>{rows}</sheetData></worksheet>")
}

fn workbook(rows: &str) -> Vec<u8> {
    archive(&[(SHEET, &sheet(rows))])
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
    assert!(error.to_string().contains(reason), "{error}");
}

#[test]
fn shared_indices_allow_only_xml_whitespace_around_digits() {
    let shared = "<sst><si><t>value</t></si></sst>";
    for index in ["&#160;0", "0&#x3000;", "0&#x85;", "0&#9;0"] {
        let rows = format!("<row><c t='s'><v>{index}</v></c></row>");
        rejected(&archive(&[(SHEET, &sheet(&rows)), (SHARED, shared)]), "index");
    }
}

#[test]
fn shared_formula_cache_uses_actual_table_length_and_stops_before_the_bad_row() {
    let shared = "<sst count='999' uniqueCount='999'><si><t>列</t></si><si><t>末</t></si></sst>";
    for index in ["2".to_owned(), usize::MAX.to_string(), "9".repeat(100)] {
        let xml = sheet(&format!(
            "<row><c t='s'><v>0</v></c></row>\
             <row><c t='s'><v>\t0<![CDATA[1]]>&#13; </v></c></row>\
             <row r='1048576'><c t='s'><f>1</f><v>{index}</v></c></row>"
        ));
        let bytes = archive(&[(SHEET, &xml), (SHARED, shared)]);
        let (names, rows) = read(&bytes, Some(1));
        assert_eq!(names, ["列"]);
        assert_eq!(rows, [vec![text("末")]]);

        let mut delivered = Vec::new();
        let error = Registry::default()
            .import("xlsx", &mut bytes.as_slice(), None, |_, row| {
                delivered.push(row);
                Ok(())
            })
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert!(error.to_string().contains("shared string index"), "{error}");
        assert_eq!(delivered, rows);
    }
}

#[test]
fn padded_shared_index_is_bounded_before_parsing() {
    let shared = "<sst><si><t>first</t></si></sst>";
    let make = |len| {
        let rows = format!("<row><c t='s'><v>{}</v></c></row>", "0".repeat(len));
        archive(&[(SHEET, &sheet(&rows)), (SHARED, shared)])
    };
    assert_eq!(read(&make(MAX_UNITS), Some(0)).0, ["first"]);
    rejected(&make(MAX_UNITS + 1), "32,767");
}

#[test]
fn date_serials_round_trip_across_both_epochs_without_calendar_conversion() {
    // Include serial 60 in the 1900 system and the last day and following
    // midnight for both epochs. Numeric caches can also lie outside the calendar.
    let serials = [
        "-1", "-0.25", "0", "0.5000", "1", "59", "60", "60.75", "61", "1462",
        "2957003", "2957004", "2958465", "2958465.99999999", "2958466", "2.958465000000000E6",
    ];
    let mut body = String::from("<row><c t='str'><v>serial</v></c></row>");
    for serial in serials {
        body.push_str(&format!("<row><c s='1' t='n'><v>{serial}</v></c></row>"));
    }
    let styles = "<styleSheet><cellXfs count='2'><xf/><xf numFmtId='14'/></cellXfs></styleSheet>";
    let expected: Vec<Row> = serials.iter().map(|s| vec![text(s)]).collect();
    for epoch in [0, 1] {
        let book = format!("<workbook><workbookPr date1904='{epoch}'/></workbook>");
        let bytes = archive(&[
            ("xl/workbook.xml", &book),
            ("xl/styles.xml", styles),
            (SHEET, &sheet(&body)),
        ]);
        let (columns, rows) = read(&bytes, None);
        assert_eq!(rows, expected);
        let out = export(&columns, &rows);
        let xml = String::from_utf8_lossy(&out);
        assert!(xml.contains("<v>60</v>"));
        assert!(xml.contains("<v>2958465.99999999</v>"));
        assert!(xml.contains(">2.958465000000000E6</t>"));
        assert_eq!(read(&out, None), (columns, rows));
    }
}

#[test]
fn missing_rows_do_not_consume_the_limit_but_empty_rows_do() {
    let xml = sheet(
        "<row r='7'><c r='I7'/></row><row r='1048574'/><row/>\
         <row><c r='B1048576' t='s'/><c t='inlineStr'/><c t='inlineStr'><is/></c>\
         <c t='str'/><c t='str'><v/></c><c t='d'><v/></c><c t='s'><v>0</v></c></row>"
    );
    let bytes = archive(&[(SHEET, &xml), (SHARED, "<sst><si/></sst>")]);
    let (columns, rows) = read(&bytes, None);
    assert_eq!(columns, vec![""; 9]);
    assert_eq!(rows, [
        vec![None; 9],
        vec![None; 9],
        vec![None, None, None, text(""), None, text(""), None, text(""), None],
    ]);
    for n in 0..=3 {
        assert_eq!(read(&bytes, Some(n)).1, rows[..n]);
    }
    assert_eq!(read(&export(&columns, &rows), None), (columns, rows));
}

#[test]
fn empty_first_row_defines_zero_width_even_after_a_gap() {
    let bytes = workbook("<row r='100'/><row r='500'/><row/>");
    let (names, rows) = read(&bytes, None);
    assert!(names.is_empty());
    assert_eq!(rows, [Row::new(), Row::new()]);
    let bytes = workbook("<row r='100'/><row r='500'><c/></row>");
    assert!(read(&bytes, Some(0)).0.is_empty());
    rejected(&bytes, "width");
}

#[test]
fn shared_and_array_formulas_export_only_their_individual_caches() {
    let bytes = workbook(
        "<row><c t='str'><f>UPPER(&quot;h&quot;)</f><v>H</v></c><c><f>1</f></c><c/></row>\
         <row><c t='str'><f t='shared' si='8' ref='A2:A3'>B2</f><v>=1+2</v>\
         <extLst><ext><v>ignored</v></ext></extLst></c>\
         <c><f t='array' ref='B2:B3'>SUM(1,2)</f><v>60.000</v></c>\
         <c t='str'><f>1</f></c></row>\
         <row><c t='str'><f t='shared' si='8'/><v/></c><c/>\
         <c><f t='dataTable' ref='C3'/><v/></c></row>"
    );
    let (columns, rows) = read(&bytes, None);
    assert_eq!(columns, ["H", "", ""]);
    assert_eq!(rows, [
        vec![text("=1+2"), text("60.000"), None],
        vec![text(""), None, None],
    ]);
    let out = export(&columns, &rows);
    let xml = String::from_utf8_lossy(&out);
    assert!(xml.contains(">=1+2</t>"));
    for marker in ["<f>", "<f ", "<f/>", "UPPER(", "SUM(", "ignored"] {
        assert!(!xml.contains(marker), "{marker}");
    }
    assert_eq!(read(&out, None), (columns, rows));
}

#[test]
fn formulas_cannot_be_worksheet_children_or_inline_string_values() {
    let xml = "<worksheet><f>1</f><sheetData><row><c/></row><row/></sheetData></worksheet>";
    rejected(&archive(&[(SHEET, xml)]), "formula");
    let rows = "<row><c/></row><row><c t='inlineStr'><f>1</f><is><t>1</t></is></c></row>";
    rejected(&workbook(rows), "formula");
}

#[test]
fn formula_and_cache_each_have_a_full_decoded_budget() {
    let prefix = "x".repeat(MAX_UNITS - 2);
    let rows = format!(
        "<row><c/></row><row><c t='str'><f>{prefix}&#x1F642;</f>\
         <v>{prefix}<![CDATA[🙂]]></v></c></row>"
    );
    let (columns, rows) = read(&workbook(&rows), None);
    assert_eq!(rows, [vec![Some(format!("{prefix}🙂"))]]);
    assert_eq!(read(&export(&columns, &rows), None), (columns, rows));
}

#[test]
fn formula_length_is_bounded_even_without_a_cached_value() {
    let prefix = "x".repeat(MAX_UNITS - 1);
    for cache in ["", "<v>1</v>"] {
        let rows = format!(
            "<row><c/></row><row><c><f><![CDATA[{prefix}]]><!--split-->\
             &#x1F642;</f>{cache}</c></row>"
        );
        rejected(&workbook(&rows), "32,767");
    }
}

#[test]
fn a_cell_extension_list_must_follow_the_formula_and_cache() {
    for body in [
        "<extLst/><f>1</f><v>1</v>",
        "<f>1</f><extLst/><v>1</v>",
        "<extLst/><extLst/>",
    ] {
        let rows = format!("<row><c/></row><row><c>{body}</c></row>");
        rejected(&workbook(&rows), "cell");
    }
}

#[test]
fn oversized_later_export_row_is_skipped_at_limit_or_rejected_before_its_tag() {
    let columns = ["a".to_owned(), "b".to_owned()];
    let exact = format!("={}", "🙂".repeat(MAX_UNITS / 2));
    let rows = [
        vec![None, text(&exact)],
        vec![text("unwritten"), Some(format!("{exact}!"))],
    ];
    let mut options = ExportOptions::new(&columns);
    options.limit = Some(1);
    let registry = Registry::default();
    let mut good = Vec::new();
    assert_eq!(registry.export("xlsx", &options, &rows, &mut good).unwrap(), 1);
    assert_eq!(read(&good, None).1, rows[..1]);

    options.limit = None;
    let mut partial = Vec::new();
    let error = registry.export("xlsx", &options, &rows, &mut partial).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert!(partial.ends_with(b"</row>"));
    assert!(good.starts_with(&partial));
    assert!(good[partial.len()..].starts_with(b"</sheetData>"));
}

#[test]
fn zip_rejects_nul_in_an_unused_entry_name_even_when_both_headers_agree() {
    let xml = sheet("<row><c/></row><row/>");
    let bytes = archive(&[(SHEET, &xml), ("xl/sharedStrings.xml\0suffix", "<sst/>")]);
    rejected(&bytes, "ZIP");
}

#[test]
fn zip_checks_utf8_names_only_when_flagged() {
    let xml = sheet("<row><c/></row><row/>");
    let mut bytes = archive(&[("extra", ""), (SHEET, &xml)]);
    let central = directory_offset(&bytes);
    bytes[30] = 0xff;
    bytes[central + 46] = 0xff;
    rejected(&bytes, "ZIP");
    put16(&mut bytes, 6, 0);
    put16(&mut bytes, central + 8, 0);
    assert_eq!(read(&bytes, None).1, [vec![None]]);
}

#[test]
fn zip_checks_utf8_entry_comments_even_when_the_sheet_is_valid() {
    let mut bytes = workbook("<row><c/></row><row/>");
    let central = directory_offset(&bytes);
    let end = bytes.len() - 22;
    put16(&mut bytes, central + 32, 2);
    put32(&mut bytes, end + 12, (end - central + 2) as u32);
    bytes.splice(end..end, "é".bytes());
    assert_eq!(read(&bytes, None).1, [vec![None]]);
    bytes[end + 1] = 0xff;
    rejected(&bytes, "ZIP");
}

#[test]
fn zip_local_and_central_versions_needed_must_agree() {
    let mut bytes = workbook("<row><c/></row><row/>");
    put16(&mut bytes, 4, 10);
    rejected(&bytes, "ZIP");
    let central = directory_offset(&bytes);
    put16(&mut bytes, central + 6, 10);
    assert_eq!(read(&bytes, None).1, [vec![None]]);
}

#[test]
fn zip_descriptor_must_be_complete_even_if_the_directory_offset_is_adjusted() {
    let bytes = export(&["a".into()], &[vec![text("42")]]);
    let central = directory_offset(&bytes);
    assert_eq!(&bytes[central - 16..central - 12], b"PK\x07\x08");
    for missing in 1..=16 {
        let mut bad = bytes.clone();
        let end = bad.len() - 22;
        put32(&mut bad, end + 16, (central - missing) as u32);
        bad.drain(central - missing..central);
        rejected(&bad, "ZIP");
    }
}

#[test]
fn zip_rejects_unclaimed_bytes_before_or_inside_the_directory() {
    let bytes = workbook("<row><c/></row><row/>");
    let central = directory_offset(&bytes);
    let end = bytes.len() - 22;
    let mut gap = bytes.clone();
    put32(&mut gap, end + 16, (central + 1) as u32);
    gap.insert(central, 0);
    rejected(&gap, "before xlsx ZIP central directory");

    let mut extra = bytes;
    put32(&mut extra, end + 12, (end - central + 1) as u32);
    extra.insert(end, 0);
    rejected(&extra, "ZIP central directory data");
}
