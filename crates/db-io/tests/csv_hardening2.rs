use db_io::{Csv, ExportOptions, Registry, Row};
use std::io::{BufReader, ErrorKind, Read};

fn spreadsheet() -> Registry {
    let mut registry = Registry::default();
    registry.register_exporter("csv", Csv::spreadsheet());
    registry
}

fn limited(columns: usize, field: usize, record: usize) -> Registry {
    let mut registry = Registry::empty();
    registry.register_importer("csv", Csv::with_field_limits(columns, field, record));
    registry.register_exporter("csv", Csv::spreadsheet_with_limits(columns, field, record));
    registry
}

fn export(registry: &Registry, columns: &[String], rows: &[Row]) -> Vec<u8> {
    let mut output = Vec::new();
    let count = registry
        .export("csv", &ExportOptions::new(columns), rows, &mut output)
        .unwrap();
    assert_eq!(count, rows.len());
    output
}

// The leading character must survive in both modes. Only the spreadsheet
// exporter adds an apostrophe, and exporting the result again is idempotent.
fn check_prefixes(values: Vec<String>, protect: bool) {
    let rows = [values.iter().rev().cloned().map(Some).collect()];
    for (registry, prefix) in [
        (Registry::default(), ""),
        (spreadsheet(), if protect { "'" } else { "" }),
    ] {
        let bytes = export(&registry, &values, &rows);
        let expected: Vec<_> = values.iter().map(|s| format!("{prefix}{s}")).collect();
        let mut input = BufReader::with_capacity(1, bytes.as_slice());
        let mut decoded = Vec::new();
        let report = registry
            .import("csv", &mut input, None, |_, row| {
                decoded.push(row);
                Ok(())
            })
            .unwrap();
        assert_eq!(report.columns, expected);
        assert_eq!(report.rows, 1);
        assert_eq!(decoded[0], expected.iter().rev().cloned().map(Some).collect::<Row>());
        assert_eq!(export(&registry, &report.columns, &decoded), bytes);
    }
}

#[test]
fn controls_before_operators_do_not_hide_formulas() {
    let values = (0u8..=31)
        .chain(127..=159)
        .map(|code| format!("\t{}\u{feff} =1", char::from(code)))
        .collect();
    check_prefixes(values, true);
}

#[test]
fn invisible_formatting_before_operators_is_preserved_behind_the_apostrophe() {
    let values = [
        '\u{061c}', '\u{200b}', '\u{200c}', '\u{200d}', '\u{200e}', '\u{200f}',
        '\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}', '\u{202e}', '\u{2060}',
        '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}',
    ]
    .map(|mark| format!("\u{3000}{mark}\u{feff}\r\n+2"));
    check_prefixes(values.into(), true);
}

#[test]
fn fullwidth_operators_are_protected_without_normalizing_the_text() {
    let values = ["＝1", "＋2", "－3", "＠名", "\u{feff}\t＝\"甲,乙\""].map(String::from);
    check_prefixes(values.into(), true);
}

#[test]
fn ordinary_text_and_already_protected_values_are_unchanged() {
    let values = [
        "", "\0\t", "\u{200b}\u{feff}", "'\0=1", "\u{200b}'＠名", "e\u{301}－3",
        "👩\u{200d}💻@名", "甲\r\n＝1", "\"=1\",+2", "中\u{202e}=3",
        "\u{fffe}\u{ffff}\u{10ffff}",
    ]
    .map(String::from);
    check_prefixes(values.into(), false);
}

#[test]
fn foreign_boms_fail_before_quotes_or_a_long_header_can_mask_the_encoding_error() {
    // A UTF-16/32 header starting with a quoted name. FE and FF can never
    // occur in UTF-8. Stop at the first such byte, even across refills.
    for (bom, suffix) in [
        (b"\xff\xfe".as_slice(), b"\"\0".as_slice()),
        (b"\xfe\xff", b"\0\""),
        (b"\xff\xfe\0\0", b"\"\0\0\0"),
        (b"\0\0\xfe\xff", b"\0\0\0\""),
    ] {
        let data = [bom, suffix, b"tail"].concat();
        let consumed = bom.iter().position(|&b| b != 0).unwrap() + 1;
        for size in [1, 2, 32] {
            let mut input = BufReader::with_capacity(size, data.as_slice());
            let error = Registry::default()
                .import("csv", &mut input, None, |_, _| panic!("unexpected row"))
                .unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidData);
            assert_eq!(error.to_string(), "CSV line 1: invalid UTF-8 (header, field 1)");
            let mut rest = Vec::new();
            input.read_to_end(&mut rest).unwrap();
            assert_eq!(rest, &data[consumed..]);
        }
    }
}

#[test]
fn invalid_bytes_inside_multiline_quotes_stop_before_a_field_limit() {
    let mut registry = Registry::empty();
    registry.register_importer("csv", Csv::with_field_limits(2, 8, 32));
    for byte in [0xc0, 0xc1].into_iter().chain(0xf5..=0xff) {
        let head = b"a,b\r\n1,ok\n2,\"a\"\"\r\n";
        let data = [head.as_slice(), &[byte], b"remaining"].concat();
        let mut input = data.as_slice();
        let mut seen = 0;
        let error = registry
            .import("csv", &mut input, None, |_, _| {
                seen += 1;
                Ok(())
            })
            .unwrap_err();
        assert_eq!(seen, 1);
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert_eq!(error.to_string(), "CSV line 4: invalid UTF-8 (row 2, field 2)");
        assert_eq!(input, b"remaining");
    }
}

#[test]
fn an_earlier_broken_sequence_wins_over_a_later_impossible_byte() {
    let bytes = b"h\r\n\"q\"\"\r\nx\x80\ry\n\xffunread";
    for split in 0..=bytes.len() {
        let (a, b) = bytes.split_at(split);
        let mut input = a.chain(b);
        let error = Registry::default()
            .import("csv", &mut input, None, |_, _| panic!("unexpected row"))
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert_eq!(error.to_string(), "CSV line 3: invalid UTF-8 (row 1, field 1)");
        let mut rest = String::new();
        input.read_to_string(&mut rest).unwrap();
        assert_eq!(rest, "unread");
    }
}

#[test]
fn zero_field_budget_distinguishes_empty_files_from_an_empty_column_name() {
    for (data, width, wire) in [
        ("", 0, ""),
        ("\u{feff}", 0, ""),
        ("\u{feff}\r\n", 1, "\"\"\r\n"),
        ("\u{feff}\"\"", 1, "\"\"\r\n"),
    ] {
        let registry = limited(width, 0, width * 2);
        let mut input = BufReader::with_capacity(1, data.as_bytes());
        let report = registry
            .import_text_with_limits("csv", &mut input, None, data.len() as u64, 5, |_, _| {
                panic!("unexpected row")
            })
            .unwrap();
        assert_eq!(report.rows, 0);
        assert_eq!(report.columns, vec![""; width]);
        assert_eq!(export(&registry, &report.columns, &[]), wire.as_bytes());
    }
}

const MIXED: &str = concat!(
    "\u{feff}\"\u{feff}＝\"\"名\n列\",z,\r\n",
    "\"\u{200b}@甲,\"\"乙\"\"\r\n丙\",,\"\"\n",
    ",2,\r\n",
);

#[test]
fn guarded_export_preserves_quoted_bom_escapes_and_mixed_newlines() {
    let registry = limited(3, 32, 64);
    let mut input = BufReader::with_capacity(1, MIXED.as_bytes());
    let mut rows = Vec::new();
    let report = registry
        .import_text_with_limits("csv", &mut input, None, MIXED.len() as u64, 32, |_, row| {
            rows.push(row);
            Ok(())
        })
        .unwrap();
    assert_eq!(report.columns, ["\u{feff}＝\"名\n列", "z", ""]);
    assert_eq!(report.rows, 2);
    let expected = concat!(
        "\"'\u{feff}＝\"\"名\n列\",\"z\",\"\"\r\n",
        "\"'\u{200b}@甲,\"\"乙\"\"\r\n丙\",,\"\"\r\n",
        ",\"2\",\r\n",
    );
    assert_eq!(export(&registry, &report.columns, &rows), expected.as_bytes());
}

#[test]
fn ragged_multiline_records_leave_the_next_record_intact() {
    let registry = limited(4, 32, 64);
    for (bad, detail) in [
        ("\"短\n行\",x\r\n", "got 2 (missing field 3)"),
        ("\"多\"\"列\r\n\",x,y,\n", "got 4 (extra field 4)"),
    ] {
        let data = format!("{MIXED}{bad}unread");
        for limit in [Some(2), None] {
            let mut input = BufReader::with_capacity(1, data.as_bytes());
            let mut calls = 0;
            let result = registry.import("csv", &mut input, limit, |_, _| {
                calls += 1;
                Ok(())
            });
            assert_eq!(calls, 2);
            let mut rest = String::new();
            input.read_to_string(&mut rest).unwrap();
            if limit.is_some() {
                assert_eq!(result.unwrap().rows, 2);
                assert_eq!(rest, format!("{bad}unread"));
            } else {
                let error = result.unwrap_err();
                assert_eq!(error.kind(), ErrorKind::InvalidData);
                assert_eq!(
                    error.to_string(),
                    format!("CSV line 6: row 3: expected 3 cells, {detail}")
                );
                assert_eq!(rest, "unread");
            }
        }
    }
}

#[test]
fn header_limits_include_the_apostrophe_before_polling_rows() {
    let columns = ["z".into(), "\u{200b}＠".into()];
    let options = ExportOptions::new(&columns);
    let exact = limited(2, 7, 13);
    assert_eq!(export(&exact, &columns, &[]), "\"z\",\"'\u{200b}＠\"\r\n".as_bytes());
    for (registry, message) in [
        (limited(1, 7, 13), "CSV header exceeds column limit 1"),
        (limited(2, 6, 13), "CSV header field 2 exceeds 6 bytes"),
        (limited(2, 7, 12), "CSV header exceeds 12 bytes"),
    ] {
        let mut out = Vec::new();
        let rows = std::iter::from_fn(|| -> Option<Row> { panic!("polled past bad header") });
        let error = registry.export("csv", &options, rows, &mut out).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert_eq!(error.to_string(), message);
        assert!(out.is_empty());
    }
}

#[test]
fn a_long_invisible_prefix_costs_one_extra_byte_in_both_budgets() {
    // 65,535 source bytes, then the apostrophe. The record adds one comma,
    // two enclosing quotes and one escape for the embedded quote.
    let text = "\u{200b}".repeat(21_843) + "＝\"\r\n";
    assert_eq!(text.len(), 65_535);
    let columns = ["a".into(), "b".into()];
    let rows = [vec![Some("ok".into()), None], vec![None, Some(text.clone())]];
    let exact = limited(2, 65_536, 65_540);
    let output = export(&exact, &columns, &rows);
    let previous = b"\"a\",\"b\"\r\n\"ok\",\r\n";
    assert_eq!(output.len(), previous.len() + 65_540 + 2);
    let mut input = BufReader::with_capacity(127, output.as_slice());
    let mut decoded = Vec::new();
    let report = exact
        .import("csv", &mut input, None, |_, row| {
            decoded.push(row);
            Ok(())
        })
        .unwrap();
    assert_eq!(report.rows, 2);
    assert_eq!(decoded[1], [None, Some(format!("'{text}"))]);
    assert_eq!(export(&exact, &report.columns, &decoded), output);

    for (registry, message) in [
        (limited(2, 65_535, 65_540), "CSV row 2 field 2 exceeds 65535 bytes"),
        (limited(2, 65_536, 65_539), "CSV row 2 exceeds 65539 bytes"),
    ] {
        let mut out = Vec::new();
        let error = registry
            .export("csv", &ExportOptions::new(&columns), &rows, &mut out)
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert_eq!(error.to_string(), message);
        assert_eq!(out, previous);
    }
}
