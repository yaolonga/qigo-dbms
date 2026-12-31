use db_io::{ExportOptions, Exporter, Registry, Row, Xlsx};
use std::io::{self, BufReader, ErrorKind, Read, Write};

const UNITS: usize = 32_767;

// One stored ZIP32 entry with independent CRC and lengths, including when
// the worksheet itself is truncated or uses non-exporter numeric spellings.
fn archive(xml: &str) -> Vec<u8> {
    const NAME: &[u8] = b"xl/worksheets/sheet1.xml";
    let mut crc = !0u32;
    for byte in xml.bytes() {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ ((crc & 1).wrapping_neg() & 0xedb8_8320);
        }
    }
    let mut local = [0; 30];
    local[..4].copy_from_slice(b"PK\x03\x04");
    local[4] = 20;
    local[14..18].copy_from_slice(&(!crc).to_le_bytes());
    let size = u32::try_from(xml.len()).unwrap().to_le_bytes();
    local[18..22].copy_from_slice(&size);
    local[22..26].copy_from_slice(&size);
    local[26] = NAME.len() as u8;
    let mut bytes = [local.as_slice(), NAME, xml.as_bytes()].concat();
    let start = bytes.len() as u32;
    let mut record = [0; 46];
    record[..4].copy_from_slice(b"PK\x01\x02");
    record[4] = 20;
    record[6..32].copy_from_slice(&local[4..]);
    bytes.extend(record);
    bytes.extend(NAME);
    let mut end = [0; 22];
    end[..4].copy_from_slice(b"PK\x05\x06");
    end[8] = 1;
    end[10] = 1;
    end[12..16].copy_from_slice(&((46 + NAME.len()) as u32).to_le_bytes());
    end[16..20].copy_from_slice(&start.to_le_bytes());
    bytes.extend(end);
    bytes
}

fn workbook(rows: &str) -> Vec<u8> {
    archive(&format!("<worksheet><sheetData>{rows}</sheetData></worksheet>"))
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
fn split_non_zip_signature_stops_before_the_mismatch() {
    for data in [b"Plain text".as_slice(), b"P\0K", "P🙂".as_bytes()] {
        for capacity in [1, 2, 8] {
            let mut input = BufReader::with_capacity(capacity, data);
            let error = Registry::default()
                .import("xlsx", &mut input, Some(0), |_, _| panic!("unexpected row"))
                .unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Unsupported);
            let mut remaining = Vec::new();
            input.read_to_end(&mut remaining).unwrap();
            assert_eq!(remaining, &data[usize::from(capacity == 1)..]);
        }
    }
}

struct FailOnce(Option<ErrorKind>);

impl Read for FailOnce {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        if let Some(kind) = self.0.take() {
            Err(kind.into())
        } else {
            Ok(0)
        }
    }
}

#[test]
fn transient_interruptions_do_not_mask_empty_or_truncated_input() {
    for (bytes, reason) in [(b"".as_slice(), "empty"), (b"P", "truncated"), (b"PK", "truncated")] {
        let stream = FailOnce(Some(ErrorKind::Interrupted)).chain(bytes);
        let mut input = BufReader::with_capacity(1, stream);
        let error = Registry::default()
            .import("xlsx", &mut input, None, |_, _| panic!("unexpected row"))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData, "{error}");
        assert!(error.to_string().contains(reason), "{error}");
    }
}

#[test]
fn impossible_numeric_prefix_wins_over_a_broken_xml_suffix() {
    for prefix in [
        "&#43;+", ".<!--gap-->e", "1e<![CDATA[-]]>+", "1e3<?gap?>.", "1&#32;0",
        "&#xFF10;", "&#x2212;", "1&#x85;", "2&#160;", "0e&#x1F642;",
    ] {
        let bytes = workbook(&format!("<row><c><v>{prefix}&unknown;</v></c></row>"));
        rejected(&bytes, "numeric cache");
    }
}

#[test]
fn impossible_boolean_prefix_wins_over_a_truncated_suffix() {
    for prefix in ["t<!-- -->R", "fa&#108;z", "0&#13;1", "true<?gap?>0", "f&#9;", "&#xFF11;"] {
        let bytes = archive(&format!(
            "<worksheet><sheetData><row><c t='b'><f>1</f><v>{prefix}<![CDATA["
        ));
        rejected(&bytes, "boolean cache");
    }
}

#[test]
fn closing_a_cache_rejects_incomplete_tokens_before_cell_extensions() {
    for (kind, token, reason) in [
        ("n", "-.", "numeric"), ("n", "1e-", "numeric"), ("n", "&#13;", "numeric"),
        ("b", "fals", "boolean"), ("b", "&#9;", "boolean"),
    ] {
        let bytes = archive(&format!(
            "<worksheet><sheetData><row><c t='{kind}'><v>{token}</v><extLst>"
        ));
        rejected(&bytes, reason);
    }
}

#[test]
fn invalid_row_numbers_fail_before_decoding_unreachable_cells() {
    for row in [
        "<row r='0'><c t='other'/>",
        "<row r='1048577'><c t='other'/>",
        "<row><c r='A1048577' t='other'/>",
        "<row r='1048576'><c/></row><row><c t='other'/>",
        "<row r='007'><c/></row><row><c r='A&#55;' t='other'/>",
    ] {
        rejected(&workbook(row), "row number");
    }
}

#[derive(Default)]
struct Output {
    bytes: Vec<u8>,
    calls: usize,
    largest: usize,
}

impl Write for Output {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.calls += 1;
        self.largest = self.largest.max(bytes.len());
        self.bytes.extend(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn dense_escapes_are_batched_without_changing_duplicate_header_text() {
    let name = format!("{}雪", "&\r\"'<>".repeat(5461));
    assert_eq!(name.encode_utf16().count(), UNITS);
    let columns = vec![name.clone(), name];
    let rows = vec![vec![Some("_x0001_".repeat(4681)), Some(String::new())]];
    let mut out = Output::default();
    Registry::default()
        .export("xlsx", &ExportOptions::new(&columns), &rows, &mut out)
        .unwrap();
    println!("dense escapes: {} writes, {} bytes max", out.calls, out.largest);
    assert!(out.calls < 100, "{} writes", out.calls);
    assert!(out.largest <= 8192);
    assert_eq!(read(&out.bytes, None), (columns, rows));
}

#[test]
fn long_unescaped_unicode_and_numeric_cells_use_bounded_writes() {
    let columns = vec!["雪".repeat(UNITS), "雪".repeat(UNITS)];
    let number = format!("-1E-{}307", "0".repeat(UNITS - 7));
    let rows = vec![vec![Some(format!("{}尾", "🙂".repeat(16383))), Some(number.clone())]];
    let mut out = Output::default();
    Registry::default()
        .export("xlsx", &ExportOptions::new(&columns), &rows, &mut out)
        .unwrap();
    assert!(out.largest <= 8192, "{} bytes", out.largest);
    assert!(String::from_utf8_lossy(&out.bytes).contains(&format!("<v>{number}</v>")));
    assert_eq!(read(&out.bytes, None), (columns, rows));
}

#[test]
fn split_signature_retries_an_interruption_but_propagates_unexpected_eof() {
    let bytes = workbook("<row><c/><c/></row><row/>");
    for kind in [ErrorKind::Interrupted, ErrorKind::UnexpectedEof] {
        let input = bytes[..1].chain(FailOnce(Some(kind))).chain(&bytes[1..]);
        let mut input = BufReader::new(input);
        let mut rows = Vec::new();
        let result = Registry::default().import("xlsx", &mut input, None, |_, row| {
            rows.push(row);
            Ok(())
        });
        if kind == ErrorKind::Interrupted {
            assert_eq!(result.unwrap().columns, ["", ""]);
            assert_eq!(rows, [vec![None, None]]);
        } else {
            assert_eq!(result.unwrap_err().kind(), kind);
            assert!(rows.is_empty());
        }
    }
}

#[test]
fn split_signature_counts_the_first_byte_and_retries_the_size_probe() {
    const LIMIT: u64 = 64 * 1024 * 1024;
    let stream = b"P".as_slice()
        .chain(b"K".as_slice())
        .chain(io::repeat(0).take(LIMIT - 2))
        .chain(FailOnce(Some(ErrorKind::Interrupted)))
        .chain(b"!".as_slice());
    let mut input = BufReader::new(stream);
    let error = Registry::default()
        .import("xlsx", &mut input, Some(0), |_, _| panic!("unexpected row"))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert!(error.to_string().contains("64 MiB"), "{error}");
    let mut suffix = Vec::new();
    input.read_to_end(&mut suffix).unwrap();
    assert_eq!(suffix, b"!");
}

#[test]
fn every_split_preserves_the_token_and_its_xml_whitespace() {
    for (kind, token) in [
        ("n", "+001.e-0007"), ("n", "-.25E+03"), ("n", "42."), ("n", "0e0"),
        ("b", "true"), ("b", "false"), ("b", "0"), ("b", "1"),
    ] {
        for split in 0..=token.len() {
            let (left, right) = token.split_at(split);
            let bytes = workbook(&format!(
                "<row><c/></row><row><c t='{kind}'><f>1</f>\
                 <v>&#9;{left}<!-- --><?gap?><![CDATA[{right}]]>&#13;\r\n</v></c></row>"
            ));
            assert_eq!(read(&bytes, None).1, [vec![Some(format!("\t{token}\r\n"))]]);
        }
    }
}

#[test]
fn zero_length_xml_events_do_not_complete_partial_numbers_or_booleans() {
    // Offsets at which the prefix is a complete nonempty token.
    for (kind, token, complete) in [
        ("n", "-.25E+03", &[3, 4, 7, 8][..]),
        ("n", "+01.e-2", &[2, 3, 4, 7]),
        ("b", "false", &[5]),
        ("b", "true", &[4]),
    ] {
        for end in 0..=token.len() {
            let prefix = &token[..end];
            let bytes = workbook(&format!(
                "<row><c/></row><row><c t='{kind}'><v>{prefix}<![CDATA[]]><!-- --><?p?></v></c></row>"
            ));
            if end == 0 {
                assert_eq!(read(&bytes, None).1, [vec![None]]);
            } else if complete.contains(&end) {
                assert_eq!(read(&bytes, None).1, [vec![Some(prefix.into())]]);
            } else {
                rejected(&bytes, "cache");
            }
        }
    }
}

#[test]
fn token_limit_counts_split_exponent_or_literal_and_normalized_whitespace() {
    for (kind, token, len) in [
        ("n", "1.<!-- -->e&#43;<![CDATA[0]]>", 5),
        ("b", "f&#97;<?gap?>lse", 5),
    ] {
        let padding = " ".repeat(UNITS - len - 1);
        let make = |tail: &str| {
            workbook(&format!(
                "<row><c t='{kind}'><v>{padding}{token}\r\n{tail}</v></c></row>"
            ))
        };
        let value = if kind == "n" { "1.e+0" } else { "false" };
        assert_eq!(read(&make(""), None).0, [format!("{padding}{value}\n")]);
        rejected(&make("&#9;&unknown;"), "32,767");
        rejected(&make("&#x1F642;"), "32,767");
    }
}

#[test]
fn last_two_duplicate_columns_stay_distinct_until_a_coordinate_repeats() {
    let body = "<row><c r='xfd7' t='str'><v>🙂</v></c>\
                    <c r='XFC7' t='str'><v>&#x1F642;</v></c></row>\
                <row><c r='XFC8' t='b'><v>false</v></c><c><v>-.5</v></c></row>";
    for last in ["<c r='xf&#100;09' t='other'/>", "<c r='XFC9'/><c t='other'/>"] {
        let bytes = workbook(&format!("{body}<row><c r='XFD9'/>{last}</row>"));
        let (columns, rows) = read(&bytes, Some(1));
        assert_eq!(&columns[16_382..], ["🙂", "🙂"]);
        assert_eq!(&rows[0][16_382..], [Some("false".into()), Some("-.5".into())]);
        let mut delivered = Vec::new();
        let error = Registry::default()
            .import("xlsx", &mut bytes.as_slice(), None, |_, row| {
                delivered.push(row);
                Ok(())
            })
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert!(error.to_string().contains("duplicate xlsx cell"));
        assert_eq!(delivered, rows);
    }
}

#[test]
fn failed_block_writes_stop_before_polling_the_following_row() {
    let columns = ["重名".into(), "重名".into()];
    let options = ExportOptions::new(&columns);
    let rows = [
        vec![None, Some(String::new())],
        vec![Some("🙂\r&".repeat(8100)), Some("-0e+307".into())],
    ];
    let registry = Registry::default();
    let mut full = Vec::new();
    registry.export("xlsx", &options, &rows, &mut full).unwrap();
    let tag = b"<row r=\"3\">";
    let start = full.windows(tag.len()).position(|w| w == tag).unwrap();
    for end in [start + 8191, start + 8192, start + 8193, start + 100_000] {
        let source = rows.iter().chain(std::iter::from_fn(|| panic!("polled after failure")));
        let mut partial = vec![0; end];
        let error = registry
            .export("xlsx", &options, source, &mut partial.as_mut_slice())
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::WriteZero);
        assert_eq!(partial, full[..end]);
        assert!(Xlsx.finish(&mut partial).is_err());
        rejected(&partial, "ZIP");
    }
}
