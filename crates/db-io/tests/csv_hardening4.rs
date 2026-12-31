use db_io::{Csv, ExportOptions, Exporter, Registry, Row};
use std::io::{self, BufReader, ErrorKind, Read};

fn limited(columns: usize, field: usize, record: usize, spreadsheet: bool) -> Registry {
    let mut registry = Registry::empty();
    let csv = Csv::with_field_limits(columns, field, record);
    registry.register_importer("csv", csv);
    if spreadsheet {
        registry.register_exporter("csv", Csv::spreadsheet_with_limits(columns, field, record));
    } else {
        registry.register_exporter("csv", csv);
    }
    registry
}

fn export(registry: &Registry, columns: &[String], rows: &[Row]) -> Vec<u8> {
    let mut out = Vec::new();
    let count = registry.export("csv", &ExportOptions::new(columns), rows, &mut out).unwrap();
    assert_eq!(count, rows.len());
    out
}

fn invalid(error: io::Error, expected: &str) {
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert_eq!(error.to_string(), expected);
}

// Positions are 1-based wire offsets of the decoded bytes of the first name.
// Only the second half of each doubled quote consumes field space.
fn check_header_limits(names: &[String], wire: &[u8], positions: &[usize], spreadsheet: bool) {
    let exact = limited(names.len(), positions.len(), wire.len() - 2, spreadsheet);
    assert_eq!(export(&exact, names, &[]), wire);
    for (field, &excess) in positions.iter().enumerate() {
        for record in 0..=wire.len() - 2 {
            let registry = limited(names.len(), field, record, spreadsheet);
            let mut input = wire;
            let read = registry.import("csv", &mut input, Some(0), |_, _| panic!()).unwrap_err();
            let mut out = Vec::new();
            let rows = std::iter::from_fn(|| -> Option<Row> { panic!("bad header polled a row") });
            let write = registry
                .export("csv", &ExportOptions::new(names), rows, &mut out)
                .unwrap_err();
            assert!(out.is_empty());
            assert_eq!(input, &wire[excess.min(record + 1)..]);
            let (reason, export_reason) = if record < excess {
                (format!("record exceeds {record} bytes"), format!("exceeds {record} bytes"))
            } else {
                (format!("field exceeds {field} bytes"), format!("field 1 exceeds {field} bytes"))
            };
            invalid(read, &format!("CSV line 1: {reason} (header, field 1)"));
            invalid(write, &format!("CSV header {export_reason}"));
        }
    }
}

#[test]
fn header_checks_the_opening_quote_and_escapes_before_later_commas() {
    let names = ["a\"\"字", "", "", ""].map(String::from);
    let wire = "\"a\"\"\"\"字\",\"\",\"\",\"\"\r\n".as_bytes();
    check_header_limits(&names, wire, &[2, 4, 6, 7, 8, 9], false);
}

#[test]
fn a_byte_limit_can_split_the_padding_or_operator_before_a_literal_quote() {
    // One apostrophe, four padding bytes, three operator bytes and one quote.
    let names = ["\u{e0100}\u{fe66}\"".into()];
    let wire = "\"'\u{e0100}\u{fe66}\"\"\"\r\n".as_bytes();
    check_header_limits(&names, wire, &[2, 3, 4, 5, 6, 7, 8, 9, 11], true);
}

#[test]
fn protected_row_reports_the_first_overflow_including_ties_on_escaped_quotes() {
    let names = [String::new(), String::new(), String::new()];
    let rows = [
        vec![None, None, None],
        vec![Some(String::new()), None, Some("=01\"\"字".into())],
    ];
    let complete = b"\"\",\"\",\"\"\r\n,,\r\n";
    let last = "\"\",,\"'=01\"\"\"\"字\"\r\n".as_bytes();
    let wire = [complete.as_slice(), last].concat();
    assert_eq!(export(&limited(3, 9, 17, true), &names, &rows), wire);
    for (field, excess) in [6, 7, 8, 9, 11, 13, 14, 15, 16].into_iter().enumerate() {
        for record in 8..=17 {
            let registry = limited(3, field, record, true);
            let mut out = Vec::new();
            let write = registry
                .export("csv", &ExportOptions::new(&names), &rows, &mut out)
                .unwrap_err();
            assert_eq!(out, complete);
            let mut input = wire.as_slice();
            let mut seen = 0;
            let read = registry.import("csv", &mut input, None, |_, row| {
                assert_eq!(row, rows[0]);
                seen += 1;
                Ok(())
            }).unwrap_err();
            assert_eq!(seen, 1);
            assert_eq!(input, &last[excess.min(record + 1)..]);
            let (reason, export_reason) = if record < excess {
                (format!("record exceeds {record} bytes"), format!("exceeds {record} bytes"))
            } else {
                (format!("field exceeds {field} bytes"), format!("field 3 exceeds {field} bytes"))
            };
            invalid(read, &format!("CSV line 3: {reason} (row 2, field 3)"));
            invalid(write, &format!("CSV row 2 {export_reason}"));
        }
    }
}

#[test]
fn a_multiline_record_hits_both_budgets_on_the_last_doubled_quote() {
    const FIELD: usize = 65_536;
    const RECORD: usize = 2 * FIELD + 7;
    let names = ["a".into(), "b".into()];
    let rows = [vec![Some("x".repeat(FIELD)), Some("\r\n".repeat(FIELD / 2) + "\"")]];
    let exact = limited(2, FIELD + 1, RECORD, false);
    let wire = export(&exact, &names, &rows);
    let header = b"\"a\",\"b\"\r\n";
    assert_eq!(wire.len(), header.len() + RECORD + 2);
    let mut input = BufReader::with_capacity(257, wire.as_slice());
    let report = exact.import("csv", &mut input, None, |_, row| {
        assert_eq!(row, rows[0]);
        Ok(())
    }).unwrap();
    assert_eq!(report.rows, 1);
    for (cap, read_reason, write_reason, rest) in [
        (RECORD - 3, "record exceeds 131076 bytes", "exceeds 131076 bytes", b"\"\"\r\n".as_slice()),
        (RECORD - 2, "record exceeds 131077 bytes", "exceeds 131077 bytes", b"\"\r\n"),
        (RECORD - 1, "field exceeds 65536 bytes", "field 2 exceeds 65536 bytes", b"\"\r\n"),
    ] {
        let registry = limited(2, FIELD, cap, false);
        let mut input = wire.as_slice();
        let read = registry.import("csv", &mut input, None, |_, _| panic!()).unwrap_err();
        invalid(read, &format!("CSV line 32770: {read_reason} (row 1, field 2)"));
        assert_eq!(input, rest);
        let mut out = Vec::new();
        let write = registry
            .export("csv", &ExportOptions::new(&names), &rows, &mut out)
            .unwrap_err();
        invalid(write, &format!("CSV row 1 {write_reason}"));
        assert_eq!(out, header);
    }
}

#[test]
fn every_cut_through_quotes_a_scalar_crlf_and_a_literal_backslash() {
    let start = b"a,b\r\nok,\"\"\n,";
    let tail = "\"\"\"🚀\r\n\\\"\"\"".as_bytes();
    for cut in 0..=tail.len() {
        let data = [start.as_slice(), &tail[..cut]].concat();
        for size in [1, 3, 64] {
            let mut input = BufReader::with_capacity(size, data.as_slice());
            let mut rows = Vec::new();
            let result = Registry::default().import("csv", &mut input, None, |_, row| {
                rows.push(row);
                Ok(())
            });
            assert_eq!(rows[0], [Some("ok".into()), Some(String::new())]);
            let value = match cut {
                0 => None,
                2 => Some(""),
                11 => Some("\"🚀\r\n\\"),
                13 => Some("\"🚀\r\n\\\""),
                _ => {
                    let line = if cut < 8 { 3 } else { 4 };
                    let reason = if (4..=6).contains(&cut) {
                        "invalid UTF-8"
                    } else {
                        "unterminated CSV quote"
                    };
                    let message = format!("CSV line {line}: {reason} (row 2, field 2)");
                    invalid(result.unwrap_err(), &message);
                    assert_eq!(rows.len(), 1);
                    continue;
                }
            };
            assert_eq!(result.unwrap().rows, 2);
            assert_eq!(rows[1], [None, value.map(String::from)]);
        }
    }
}

#[test]
fn backslashes_cannot_escape_quotes_or_hide_junk_after_a_close() {
    for (bad, reason) in [
        ("bare\\\"", "quote inside unquoted CSV field"),
        ("\"quoted\\\"x", "unexpected character after CSV quote"),
        ("\"\"\"\"\\", "unexpected character after CSV quote"),
    ] {
        let data = format!("a,b\n,\"\"\n,{bad}rest");
        for split in 0..=data.len() {
            let (a, b) = data.as_bytes().split_at(split);
            let mut input = a.chain(b);
            let mut seen = 0;
            let error = Registry::default().import("csv", &mut input, None, |_, row| {
                assert_eq!(row, [None, Some(String::new())]);
                seen += 1;
                Ok(())
            }).unwrap_err();
            invalid(error, &format!("CSV line 3: {reason} (row 2, field 2)"));
            assert_eq!(seen, 1);
            let mut rest = Vec::new();
            input.read_to_end(&mut rest).unwrap();
            assert_eq!(rest, b"rest");
        }
    }
}

fn check_spreadsheet(values: Vec<String>, prefix: &str) {
    let rows = [values.iter().rev().cloned().map(Some).collect()];
    let mut protected = Registry::default();
    protected.register_exporter("csv", Csv::spreadsheet());
    for (registry, added) in [(Registry::default(), ""), (protected, prefix)] {
        let expected: Vec<_> = values.iter().map(|s| format!("{added}{s}")).collect();
        let wire = export(&registry, &values, &rows);
        let mut input = BufReader::with_capacity(1, wire.as_slice());
        let mut parsed = Vec::new();
        let report = registry.import("csv", &mut input, None, |names, row| {
            assert_eq!(names, expected);
            assert_eq!(row, expected.iter().rev().cloned().map(Some).collect::<Row>());
            parsed.push(row);
            Ok(())
        }).unwrap();
        assert_eq!(report.rows, 1);
        assert_eq!(export(&registry, &report.columns, &parsed), wire);
    }
}

#[test]
fn default_ignorable_marks_between_controls_do_not_hide_a_formula() {
    // Include variation selectors and supplementary-plane tags.
    let values = [
        '\u{ad}', '\u{34f}', '\u{115f}', '\u{1160}', '\u{17b4}', '\u{17b5}',
        '\u{180b}', '\u{180e}', '\u{180f}', '\u{2061}', '\u{2064}', '\u{206a}',
        '\u{206f}', '\u{3164}', '\u{fe00}', '\u{fe0f}', '\u{ffa0}', '\u{1bca0}',
        '\u{1bca3}', '\u{1d173}', '\u{1d17a}', '\u{e0001}', '\u{e007f}',
        '\u{e0100}', '\u{e01ef}',
    ].map(|mark| format!("\u{85}{mark}\t\u{200b}＝\"甲,乙\""));
    check_spreadsheet(values.into(), "'");
}

#[test]
fn small_cjk_operators_are_protected_without_folding_the_rest_of_the_text() {
    let values = ['\u{fe62}', '\u{fe63}', '\u{fe66}', '\u{fe6b}']
        .map(|op| format!("\u{feff}\r\n{op}①,\"Ａ\""));
    check_spreadsheet(values.into(), "'");
}

#[test]
fn padding_stops_at_a_visible_character_a_quote_or_an_existing_apostrophe() {
    let values = [
        "\u{ad}\u{34f}\u{fe0f}", "\u{2063}'\u{fe66}1", "\u{e0100}\"=1\",+2",
        "\u{180e}标记\n@1", "\u{2061}👩\u{200d}💻=1", "\u{fe61}+2", "\u{fe64}=3",
    ].map(String::from);
    check_spreadsheet(values.into(), "");
}

#[test]
fn a_new_prefix_costs_one_byte_next_to_a_doubled_quote_and_empty_cells() {
    let names = ["", "", ""].map(String::from);
    let text = "\u{e0100}\u{fe66}\"";
    let rows = [vec![None, Some(text.into()), Some(String::new())]];
    let header = b"\"\",\"\",\"\"\r\n";
    let wire = [header.as_slice(), format!(",\"'{}\"\",\"\"\r\n", text).as_bytes()].concat();
    assert_eq!(text.len(), 8);
    let registry = limited(3, 9, 16, true);
    assert_eq!(export(&registry, &names, &rows), wire);
    let mut input = wire.as_slice();
    let report = registry.import_text_with_limits(
        "csv", &mut input, None, wire.len() as u64, 16, |_, row| {
            assert_eq!(row, [None, Some(format!("'{text}")), Some(String::new())]);
            Ok(())
        },
    ).unwrap();
    assert_eq!(report.rows, 1);
    for (field, record, reason) in [
        (8, 16, "field 2 exceeds 8 bytes"),
        (9, 15, "exceeds 15 bytes"),
    ] {
        let mut out = Vec::new();
        let error = limited(3, field, record, true)
            .export("csv", &ExportOptions::new(&names), &rows, &mut out)
            .unwrap_err();
        invalid(error, &format!("CSV row 1 {reason}"));
        assert_eq!(out, header);
    }
}

#[test]
fn the_final_comma_of_a_wide_zero_byte_row_represents_a_null_even_at_eof() {
    let width = Csv::DEFAULT_MAX_COLUMNS;
    let header = ",".repeat(width - 1) + "\r\n";
    let mut record = "\"\",,".repeat(width / 2);
    record.pop();
    let data = format!("{header}{record}");
    let exact = record.len();
    assert_eq!(exact, 32_767);
    let registry = limited(width, 0, exact, false);
    let mut input = data.as_bytes();
    let mut out = Vec::new();
    let report = registry.import_text_with_limits(
        "csv", &mut input, None, data.len() as u64, exact, |names, row| {
            assert_eq!(row.len(), width);
            for pair in row.chunks_exact(2) {
                assert_eq!(pair[0].as_deref(), Some(""));
                assert_eq!(pair[1], None);
            }
            Csv::with_field_limits(width, 0, exact)
                .write_row(&ExportOptions::new(names), 0, &row, &mut out)
        },
    ).unwrap();
    assert_eq!(report.rows, 1);
    assert_eq!(out, (record + "\r\n").as_bytes());

    // The outer text checker leaves the excess comma in the buffer.
    let mut input = data.as_bytes();
    let error = registry.import_text_with_limits(
        "csv", &mut input, None, data.len() as u64, exact - 1, |_, _| panic!(),
    ).unwrap_err();
    invalid(error, "physical line byte limit 32766 exceeded at input byte 49152");
    assert_eq!(input, b",");

    // CSV itself consumes it as the delimiter of the preceding field.
    let mut input = data.as_bytes();
    let error = limited(width, 0, exact - 1, false)
        .import("csv", &mut input, None, |_, _| panic!())
        .unwrap_err();
    invalid(error, "CSV line 2: record exceeds 32766 bytes (row 1, field 16383)");
    assert!(input.is_empty());
}
