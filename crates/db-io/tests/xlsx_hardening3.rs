use db_io::{ExportOptions, Exporter, Registry, Row, Xlsx};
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

// Give even malformed XML a valid stored ZIP envelope and CRC.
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
        put32(&mut local, 14, !crc);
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
fn row_extensions_must_be_last_even_for_null_or_implicit_cells() {
    for suffix in ["<c/>", "<c r='A1'><v>1</v></c>", "<extLst/>"] {
        let rows = format!("<row><extLst/>{suffix}</row>");
        rejected(&workbook(&rows), Some(0), "ext");
    }
}

#[test]
fn shared_extensions_cannot_add_indices_or_repeat_after_empty_table() {
    for suffix in ["<si/>", "<si><t>late</t></si>", "<extLst/>"] {
        let shared = format!("<sst><extLst/>{suffix}</sst>");
        let bytes = archive(&[(SHEET, &sheet("<row/><row/>")), (SHARED, &shared)]);
        rejected(&bytes, Some(0), "ext");
    }
}

#[test]
fn worksheet_extensions_cannot_precede_sheet_data_or_repeat() {
    for children in [
        "<extLst/><sheetData/>",
        "<sheetData/><extLst/><extLst/>",
    ] {
        let xml = format!("<worksheet>{children}</worksheet>");
        rejected(&archive(&[(SHEET, &xml)]), None, "ext");
    }
}

fn invalid_string(content: &str, reason: &str) {
    let rows = format!("<row><c t='inlineStr'><is>{content}</is></c></row>");
    rejected(&workbook(&rows), Some(0), reason);
    let shared = format!("<sst><si>{content}</si></sst>");
    let bytes = archive(&[(SHEET, &sheet("<row/><row/>")), (SHARED, &shared)]);
    rejected(&bytes, None, reason);
}

#[test]
fn rich_runs_cannot_have_multiple_property_blocks() {
    invalid_string("<r><rPr/><rPr/><t>value</t></r>", "rich text");
}

#[test]
fn phonetic_runs_require_exactly_one_text_child() {
    for content in ["", "<rPr/>", "<t/><t/>", "<t><b/></t>", "raw"] {
        invalid_string(&format!("<t>列</t><rPh>{content}</rPh>"), "xlsx");
    }
}

#[test]
fn visible_text_cannot_resume_after_phonetic_annotations() {
    for content in [
        "<rPh><t/></rPh><t>late</t>",
        "<r><t>a</t></r><rPh><t>b</t></rPh><r><t>c</t></r>",
        "<phoneticPr/><rPh><t/></rPh>",
        "<phoneticPr/><phoneticPr/>",
    ] {
        invalid_string(content, "xlsx");
    }
}

#[test]
fn phonetic_text_has_its_own_decoded_limit_and_never_changes_display_text() {
    let prefix = "字".repeat(MAX_UNITS - 2);
    let content = format!("<t>显示</t><rPh><t>{prefix}&#x1F642;</t></rPh><phoneticPr/>");
    let rows = format!("<row><c t='inlineStr'><is>{content}</is></c></row>");
    assert_eq!(read(&workbook(&rows), None).0, ["显示"]);
    invalid_string(&content.replace("</t></rPh>", "x</t></rPh>"), "32,767");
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
fn unicode_prefixes_and_equivalent_header_encodings_keep_positions() {
    let xml = "\u{feff}<表:worksheet xmlns:表='urn:test' 扩展='值'>\
        <表:sheetData><表:row>\
        <表:c t='s'><表:v>0</表:v></表:c>\
        <表:c t='inlineStr'><表:is><表:r><表:t>名</表:t></表:r>\
        <表:r><表:t><![CDATA[🙂]]></表:t></表:r></表:is></表:c>\
        <表:c t='str'><表:v>名&#128578;</表:v></表:c>\
        <表:c t='str'><表:v>é</表:v></表:c>\
        <表:c t='str'><表:v>e&#x301;</表:v></表:c></表:row>\
        <表:row><表:c r='C2'><表:v>3</表:v></表:c>\
        <表:c r='A2' t='str'><表:v/></表:c></表:row>\
        </表:sheetData><表:extLst><附·注 属性='值'/></表:extLst></表:worksheet>";
    let shared = "<𠀀:sst xmlns:𠀀='urn:test'><𠀀:si><𠀀:t>名&#x1F642;</𠀀:t>\
        <𠀀:rPh><𠀀:t>音</𠀀:t></𠀀:rPh></𠀀:si><𠀀:extLst/></𠀀:sst>";
    let bytes = archive(&[(SHEET, xml), (SHARED, shared)]);
    let (columns, rows) = read(&bytes, None);
    assert_eq!(columns, ["名🙂", "名🙂", "名🙂", "é", "e\u{301}"]);
    assert_eq!(rows, [vec![Some(String::new()), None, Some("3".into()), None, None]]);
    assert_eq!(read(&export(&columns, &rows), None), (columns, rows));
}

#[test]
fn unicode_xml_names_check_start_continuation_and_qualified_end_tags() {
    for name in ["名\u{301}", "名·字", "名\u{203f}", "\u{effff}"] {
        let xml = format!("<worksheet><{name}/><sheetData/></worksheet>");
        assert_eq!(read(&archive(&[(SHEET, &xml)]), None), (vec![], vec![]));
    }
    for name in [
        "\u{301}名", "·名", "\u{203f}", "\u{f0000}", "名\u{7f}", "名\u{1f}",
        "名:2", ":名", "名:", "名:名:名", "名\u{37e}", "名\u{fffe}",
    ] {
        let xml = format!("<worksheet><{name}/><sheetData/></worksheet>");
        rejected(&archive(&[(SHEET, &xml)]), None, "XML");
    }
    let xml = "<甲:worksheet><甲:sheetData/></乙:worksheet>";
    rejected(&archive(&[(SHEET, xml)]), None, "mismatched");
}

#[test]
fn every_forbidden_xml_control_fails_in_headers_rows_and_ignored_markup() {
    let columns = ["first".to_owned(), "second".to_owned()];
    let registry = Registry::default();
    for ch in (0..32).filter_map(char::from_u32)
        .filter(|ch| !matches!(ch, '\t' | '\n' | '\r'))
        .chain(['\u{fffe}', '\u{ffff}'])
    {
        let bad = format!("🙂{ch}尾");
        let mut bytes = Vec::new();
        let bad_header = [columns[0].clone(), bad.clone()];
        let error = registry
            .export("xlsx", &ExportOptions::new(&bad_header), std::iter::empty::<Row>(), &mut bytes)
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert!(bytes.is_empty());

        let row = vec![Some("valid".into()), Some(bad.clone())];
        let error = registry
            .export("xlsx", &ExportOptions::new(&columns), [row], &mut bytes)
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert!(bytes.ends_with(b"</row>"));
        assert!(!bytes.windows(6).any(|w| w == b"valid<"));

        let rows = format!("<row><c><extLst><ext a='&#x{:X};'/></extLst></c></row>", ch as u32);
        rejected(&workbook(&rows), None, "character");
        invalid_string(&format!("<t><![CDATA[{bad}]]></t>"), "control");
        invalid_string(&format!("<rPh><t>&#{};</t></rPh>", ch as u32), "character");
    }
}

#[test]
fn legal_xml_controls_and_unicode_extremes_survive_header_and_data_export() {
    let text = "\t\r\n\r\u{7f}\u{85}\u{d7ff}\u{e000}\u{feff}\u{fffd}\u{10000}\u{10ffff}";
    let columns = [text.to_owned(), text.to_owned()];
    let rows = [vec![None, Some(text.to_owned())]];
    let bytes = export(&columns, &rows);
    assert_eq!(read(&bytes, None), (columns.to_vec(), rows.to_vec()));
}

#[test]
fn empty_input_empty_parts_and_empty_data_have_distinct_outcomes() {
    for limit in [None, Some(0)] {
        rejected(&[], limit, "empty xlsx ZIP");
        rejected(b"P", limit, "truncated");
        rejected(&archive(&[(SHEET, "")]), limit, "root");
        rejected(&archive(&[(SHEET, &sheet("")), (SHARED, "")]), limit, "root");
        assert_eq!(read(&workbook(""), limit), (vec![], vec![]));
    }
    let columns = [String::new(), String::new()];
    let options = ExportOptions { limit: Some(0), ..ExportOptions::new(&columns) };
    let mut bytes = Vec::new();
    let source = std::iter::from_fn(|| -> Option<Row> { panic!("polled at zero limit") });
    let count = Registry::default().export("xlsx", &options, source, &mut bytes).unwrap();
    assert_eq!(count, 0);
    assert_eq!(read(&bytes, None), (columns.to_vec(), vec![]));
}

#[test]
fn direct_export_rejects_duplicate_and_decreasing_indices_before_writing() {
    let columns = ["列".into(), "列".into()];
    let options = ExportOptions::new(&columns);
    let row = [None, Some("值".into())];
    for index in [6, 5, 0] {
        let mut bytes = Vec::new();
        Xlsx.begin(&options, &mut bytes).unwrap();
        Xlsx.write_row(&options, 6, &row, &mut bytes).unwrap();
        let before = bytes.len();
        let error = Xlsx.write_row(&options, index, &row, &mut bytes).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
        assert_eq!(bytes.len(), before);
        assert!(Xlsx.finish(&mut bytes).is_err());
    }

    let mut bytes = Vec::new();
    Xlsx.begin(&options, &mut bytes).unwrap();
    for index in [6, 1_048_574] {
        Xlsx.write_row(&options, index, &row, &mut bytes).unwrap();
    }
    Xlsx.finish(&mut bytes).unwrap();
    assert_eq!(read(&bytes, None), (columns.to_vec(), vec![row.to_vec(); 2]));
}

#[test]
fn truncated_writer_never_finishes_a_partial_archive_or_poisons_the_next_export() {
    let columns = ["列".into()];
    let rows = [vec![Some("🙂<&".into())]];
    let full = export(&columns, &rows);
    let at = |needle: &[u8]| full.windows(needle.len()).position(|s| s == needle).unwrap();
    for end in [
        0, 3, at("列".as_bytes()) + 1, at("🙂".as_bytes()) + 2, at(b"&amp;") + 3,
        at(b"PK\x07\x08") + 7, at(b"PK\x01\x02") + 1, full.len() - 1,
    ] {
        let mut partial = vec![0; end];
        let error = Registry::default()
            .export("xlsx", &ExportOptions::new(&columns), &rows, &mut partial.as_mut_slice())
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::WriteZero);
        assert_eq!(partial, full[..end]);
        assert!(Xlsx.finish(&mut partial).is_err());
        rejected(&partial, Some(0), "ZIP");
        assert_eq!(export(&columns, &rows), full);
    }
}

#[test]
fn truncated_extension_in_later_row_only_leaves_preceding_rows_delivered() {
    let start = "<worksheet><sheetData><row><c/></row><row><c><v>1</v></c></row>\
        <row><c/><extLst><ext>🙂";
    for tail in ["", "&amp", "<![CDATA[", "</ext>", "</ext></extLst>", "</ext></extLst></ro"] {
        let xml = format!("{start}{tail}");
        let bytes = archive(&[(SHEET, &xml)]);
        let (_, expected) = read(&bytes, Some(1));
        assert_eq!(expected, [vec![Some("1".into())]]);
        let mut delivered = Vec::new();
        let error = Registry::default()
            .import("xlsx", &mut bytes.as_slice(), None, |_, row| {
                delivered.push(row);
                Ok(())
            })
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert_eq!(delivered, expected);
    }
}

#[test]
fn xml_depth_and_attribute_limits_apply_inside_ignored_extensions() {
    let make = |depth: usize, count: usize| {
        let attrs = (0..count).map(|i| format!(" 名{i}='🙂'")).collect::<String>();
        let xml = format!(
            "<worksheet><sheetData/><extLst>{}<末{attrs}/>{}</extLst></worksheet>",
            "<层>".repeat(depth - 3), "</层>".repeat(depth - 3),
        );
        archive(&[(SHEET, &xml)])
    };
    assert_eq!(read(&make(64, 128), None), (vec![], vec![]));
    rejected(&make(65, 128), None, "nesting");
    rejected(&make(64, 129), None, "attributes");
}

#[test]
fn expanded_utf8_bytes_include_both_duplicate_headers_and_exclude_nulls() {
    // 65,536 bytes per shared string and 1,024 references including both headers.
    let value = "🙂字字字字".repeat(4096);
    assert_eq!(value.len(), 65_536);
    let shared = format!("<sst><si><t>{value}</t></si><si><t>x</t></si></sst>");
    let pair = "<row><c t='s'><v>0</v></c><c t='s'><v>0</v></c></row>";
    let rows = format!("{}<row/><row><c t='s'><v>1</v></c></row>", pair.repeat(512));
    let bytes = archive(&[(SHEET, &sheet(&rows)), (SHARED, &shared)]);
    let mut delivered = 0;
    let error = Registry::default()
        .import("xlsx", &mut bytes.as_slice(), None, |columns, row| {
            assert_eq!(columns, [value.as_str(), value.as_str()]);
            if delivered == 511 {
                assert_eq!(row, [None, None]);
            } else {
                assert_eq!(row[0].as_deref(), Some(value.as_str()));
                assert_eq!(row[1].as_deref(), Some(value.as_str()));
            }
            delivered += 1;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert!(error.to_string().contains("expanded"));
    assert_eq!(delivered, 512);
}

#[test]
fn shared_count_uses_actual_items_even_for_empty_strings_at_the_limit() {
    const COUNT: usize = 1_048_576;
    let xml = sheet("<row><c/></row><row><c t='s'><v>1048575</v></c></row>");
    let make = |count| {
        let shared = format!("<sst uniqueCount='0'>{}<extLst/></sst>", "<si/>".repeat(count));
        archive(&[(SHEET, &xml), (SHARED, &shared)])
    };
    assert_eq!(read(&make(COUNT), None).1, [vec![Some(String::new())]]);
    rejected(&make(COUNT + 1), Some(0), "too many xlsx shared strings");
}

#[test]
fn zip_entry_count_and_maximum_comment_are_inclusive() {
    let names: Vec<_> = (1..=4096).map(|i| format!("unused/{i}")).collect();
    let xml = sheet("<row/><row/>");
    let mut parts = vec![(SHEET, xml.as_str())];
    parts.extend(names.iter().map(|name| (name.as_str(), "")));
    let mut bytes = archive(&parts[..4096]);
    let end = bytes.len();
    put16(&mut bytes, end - 2, u16::MAX);
    bytes.resize(end + usize::from(u16::MAX), b'x');
    assert_eq!(read(&bytes, None), (vec![], vec![vec![]]));
    bytes.pop();
    rejected(&bytes, Some(0), "truncated");
    rejected(&archive(&parts), Some(0), "entry count");
}

#[test]
fn zip_byte_limit_probes_the_next_byte_without_consuming_it() {
    use std::io::{self, BufReader, Read};

    const LIMIT: u64 = 64 * 1024 * 1024;
    for extra in [0, 1] {
        // Stream padding instead of allocating a second copy of the input.
        let prefix = b"PK".as_slice().chain(io::repeat(0).take(LIMIT - 2));
        let mut input = BufReader::new(prefix.chain(b"!".as_slice().take(extra)));
        let error = Registry::default()
            .import("xlsx", &mut input, Some(0), |_, _| panic!("unexpected row"))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        if extra == 0 {
            // Exactly 64 MiB reaches ZIP parsing. The padding has no end record.
            assert!(error.to_string().contains("end record"), "{error}");
        } else {
            assert!(error.to_string().contains("64 MiB"), "{error}");
            let mut next = [0];
            input.read_exact(&mut next).unwrap();
            assert_eq!(next, [b'!']);
        }
    }
}
