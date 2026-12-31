use db_io::{Csv, ExportOptions, Registry, Row};
use std::io::{self, BufReader, ErrorKind, Read};

fn limited(columns: usize, field: usize, record: usize) -> Registry {
    let mut registry = Registry::empty();
    let csv = Csv::with_field_limits(columns, field, record);
    registry.register_importer("csv", csv);
    registry.register_exporter("csv", csv);
    registry
}

fn invalid(error: io::Error, message: &str) {
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert_eq!(error.to_string(), message);
}

// An EOF is final for this import. A subsequent read would belong to a
// different snapshot of the source.
struct OneEof(bool);

impl Read for OneEof {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        if self.0 {
            return Err(io::Error::new(ErrorKind::UnexpectedEof, "extra read"));
        }
        self.0 = true;
        Ok(0)
    }
}

#[test]
fn empty_input_and_eof_during_the_bom_probe_are_final() {
    for bytes in [b"".as_slice(), b"\xef", b"\xef\xbb", b"\xef\xbb\xbf"] {
        for limit in [Some(0), None] {
            let mut input = BufReader::with_capacity(1, bytes.chain(OneEof(false)));
            let result = Registry::default().import("csv", &mut input, limit, |_, _| panic!());
            if bytes.is_empty() || bytes.len() == 3 {
                let report = result.unwrap();
                assert!(report.columns.is_empty());
                assert_eq!(report.rows, 0);
            } else {
                invalid(result.unwrap_err(), "CSV line 1: invalid UTF-8 (header, field 1)");
            }
        }
    }
}

#[test]
fn eof_after_bare_quoted_or_empty_final_field_does_not_poll_again() {
    for end in ["", "\r", "\r\n", "\n"] {
        for (body, count) in [("x,x", 0), ("x,x\n1,", 1), ("x,x\n1,\"\"", 1), ("x,x\n1,2", 1)] {
            let data = format!("{body}{end}");
            let mut input = BufReader::with_capacity(1, data.as_bytes().chain(OneEof(false)));
            let report = Registry::default()
                .import("csv", &mut input, None, |_, row| {
                    assert_eq!(row[0].as_deref(), Some("1"));
                    Ok(())
                })
                .unwrap();
            assert_eq!(report.columns, ["x", "x"]);
            assert_eq!(report.rows, count);
        }
    }
}

#[test]
fn incomplete_scalar_at_eof_takes_precedence_over_an_open_quote() {
    for scalar in ["é", "字", "🙂", "\u{10ffff}"] {
        for cut in 1..scalar.len() {
            let prefix = b"a,b\r\n1,ok\n2,\"x\"\"\r\n";
            let bytes = [prefix.as_slice(), &scalar.as_bytes()[..cut]].concat();
            for size in [1, 3, 64] {
                let mut input = BufReader::with_capacity(size, bytes.as_slice());
                let mut seen = 0;
                let error = Registry::default()
                    .import("csv", &mut input, None, |_, _| {
                        seen += 1;
                        Ok(())
                    })
                    .unwrap_err();
                invalid(error, "CSV line 4: invalid UTF-8 (row 2, field 2)");
                assert_eq!(seen, 1);
            }
        }
    }
}

#[test]
fn damaged_text_precedes_later_quote_errors_at_every_split() {
    for (body, rest) in [
        (b"abc\x80\"tail".as_slice(), b"tail".as_slice()),
        (b"\xe4\xb8\"tail", b"tail"),
        (b"\"abc\r\n\xed\xa0\x80\n\"xrest", b"rest"),
        (b"\"abc\r\n\xf4\x90\r\n\"\"more", b""),
    ] {
        let bytes = [b"name,".as_slice(), body].concat();
        let line = if body.starts_with(b"\"") { 2 } else { 1 };
        for split in 0..=bytes.len() {
            let (a, b) = bytes.split_at(split);
            let mut input = a.chain(b);
            let error = Registry::default()
                .import("csv", &mut input, Some(0), |_, _| panic!())
                .unwrap_err();
            invalid(error, &format!("CSV line {line}: invalid UTF-8 (header, field 2)"));
            let mut suffix = Vec::new();
            input.read_to_end(&mut suffix).unwrap();
            assert_eq!(suffix, rest);
        }
    }
}

#[test]
fn only_definite_damage_inside_the_budget_precedes_a_size_error() {
    for bad in [b"\xe0\x9f", b"\xed\xa0", b"\xf0\x8f", b"\xf4\x90", b"\x80x"] {
        let data = [b"x\n\"".as_slice(), bad, b"Xtail"].concat();
        for registry in [limited(1, 2, 8), limited(1, 8, 3)] {
            let mut input = data.as_slice();
            let error = registry.import("csv", &mut input, None, |_, _| panic!()).unwrap_err();
            invalid(error, "CSV line 2: invalid UTF-8 (row 1, field 1)");
            assert_eq!(input, b"tail");
        }
    }
    for (registry, reason) in [
        (limited(1, 2, 8), "field exceeds 2 bytes"),
        (limited(1, 8, 3), "record exceeds 3 bytes"),
    ] {
        let mut input = &b"x\n\"\xf0\x90\x80\x80\""[..];
        let error = registry.import("csv", &mut input, None, |_, _| panic!()).unwrap_err();
        invalid(error, &format!("CSV line 2: {reason} (row 1, field 1)"));
        assert_eq!(input, b"\x80\"");
    }
}

#[test]
fn a_quote_already_inside_the_budget_rules_out_a_continuation() {
    for registry in [limited(1, 2, 16), limited(1, 16, 4)] {
        let mut input = &b"h\n\"\xe4\xb8\"\"tail"[..];
        let error = registry.import("csv", &mut input, None, |_, _| panic!()).unwrap_err();
        invalid(error, "CSV line 2: invalid UTF-8 (row 1, field 1)");
        assert_eq!(input, b"tail");
    }
}

#[test]
fn transport_failure_during_a_split_scalar_is_not_a_csv_error() {
    for bytes in [b"h\n\"\xf0\x90".as_slice(), b"h\n\xed\x9f", b"\"x\r\n\xe0"] {
        let mut input = BufReader::with_capacity(1, bytes.chain(OneEof(true)));
        let error = Registry::default()
            .import("csv", &mut input, None, |_, _| panic!())
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnexpectedEof);
        assert_eq!(error.to_string(), "extra read");
    }
}

fn export(registry: &Registry, columns: &[String], rows: &[Row]) -> Vec<u8> {
    let mut out = Vec::new();
    let count = registry.export("csv", &ExportOptions::new(columns), rows, &mut out).unwrap();
    assert_eq!(count, rows.len());
    out
}

#[test]
fn all_controls_and_utf8_range_edges_round_trip_as_names_and_values() {
    let controls: String = (0u8..=31).chain(127..=159).map(char::from).collect();
    let edges = concat!(
        "\u{80}\u{7ff}\u{800}\u{d7ff}\u{e000}\u{ffff}\u{10000}\u{10ffff}",
        "\u{2028}\u{2029}\u{feff}👩\u{200d}💻"
    );
    let columns = [controls.clone(), edges.to_owned()];
    let rows = [vec![Some(edges.to_owned()), Some(controls.clone())]];
    let registry = limited(2, controls.len(), controls.len() + edges.len() + 5);
    let wire = export(&registry, &columns, &rows);
    let expected = format!("\"{controls}\",\"{edges}\"\r\n\"{edges}\",\"{controls}\"\r\n");
    assert_eq!(wire, expected.as_bytes());
    for size in [1, 2, 7, 512] {
        let mut input = BufReader::with_capacity(size, wire.as_slice());
        let report = registry
            .import("csv", &mut input, None, |names, row| {
                assert_eq!(names, columns);
                assert_eq!(row, rows[0]);
                Ok(())
            })
            .unwrap();
        assert_eq!(report.rows, 1);
    }
    let mut input = wire.as_slice();
    let error = registry
        .import_text_with_limits("csv", &mut input, None, wire.len() as u64, 512, |_, _| panic!())
        .unwrap_err();
    invalid(error, "NUL in text input at input byte 2");
    assert_eq!(input, &wire[1..]);
}

#[test]
fn duplicate_decoded_names_do_not_merge_or_normalize_columns() {
    let source = "\u{feff},\"\",é,\"é\",e\u{301},\"名\"\"字\",\"名\"\"字\"\n,\"\",1,,3,4,";
    let names = ["", "", "é", "é", "e\u{301}", "名\"字", "名\"字"].map(String::from);
    let values = [None, Some(""), Some("1"), None, Some("3"), Some("4"), None]
        .map(|cell| cell.map(String::from));
    let registry = limited(7, 7, 64);
    let mut input = BufReader::with_capacity(1, source.as_bytes());
    let report = registry
        .import("csv", &mut input, None, |columns, row| {
            assert_eq!(columns, names);
            assert_eq!(row, values);
            Ok(())
        })
        .unwrap();
    assert_eq!(report.columns, names);
    assert_eq!(report.rows, 1);
    let wire = export(&registry, &report.columns, &[values.to_vec()]);
    assert_eq!(
        wire,
        concat!(
            "\"\",\"\",\"é\",\"é\",\"e\u{301}\",\"名\"\"字\",\"名\"\"字\"\r\n",
            ",\"\",\"1\",,\"3\",\"4\",\r\n"
        ).as_bytes()
    );
    let mut input = source.as_bytes();
    let error = limited(6, 7, 64).import("csv", &mut input, Some(0), |_, _| panic!()).unwrap_err();
    invalid(error, "CSV line 1: column limit 6 exceeded (header, field 7)");
    assert!(input.starts_with("\"名\"\"字\"".as_bytes()));
}

#[test]
fn spreadsheet_prefix_collisions_stay_positional_and_idempotent() {
    let mut registry = limited(2, 3, 11);
    registry.register_exporter("csv", Csv::spreadsheet_with_limits(2, 3, 11));
    let columns = ["=1".into(), "'=1".into()];
    let rows = [vec![None, Some(String::new())], vec![Some("1".into()), None]];
    let wire = export(&registry, &columns, &rows);
    assert_eq!(wire, b"\"'=1\",\"'=1\"\r\n,\"\"\r\n\"1\",\r\n");
    let mut parsed = Vec::new();
    let report = registry
        .import("csv", &mut wire.as_slice(), None, |names, row| {
            assert_eq!(names, ["'=1", "'=1"]);
            parsed.push(row);
            Ok(())
        })
        .unwrap();
    assert_eq!(parsed, rows);
    assert_eq!(export(&registry, &report.columns, &parsed), wire);
}

#[test]
fn quote_dense_field_uses_both_exact_limits_and_never_writes_an_oversize_row() {
    const QUOTES: usize = 32_768;
    const FIELD: usize = QUOTES + 4;
    const RECORD: usize = 1 + 2 + 2 * QUOTES + 4;
    let columns = ["a".into(), "a".into()];
    let rows = [
        vec![None, Some(String::new())],
        vec![None, Some(format!("{}🙂", "\"".repeat(QUOTES)))],
    ];
    let registry = limited(2, FIELD, RECORD);
    let wire = export(&registry, &columns, &rows);
    let complete = b"\"a\",\"a\"\r\n,\"\"\r\n";
    assert_eq!(wire.len(), complete.len() + RECORD + 2);
    let mut input = BufReader::with_capacity(127, wire.as_slice());
    let mut seen = 0;
    registry.import("csv", &mut input, None, |_, row| {
        assert_eq!(row, rows[seen]);
        seen += 1;
        Ok(())
    }).unwrap();
    assert_eq!(seen, 2);
    for (registry, import_reason, export_reason, rest) in [
        (
            limited(2, FIELD - 1, RECORD),
            "field exceeds 32771 bytes",
            "field 2 exceeds 32771 bytes",
            "\"\r\n",
        ),
        (
            limited(2, FIELD, RECORD - 1),
            "record exceeds 65542 bytes",
            "exceeds 65542 bytes",
            "\r\n",
        ),
    ] {
        let mut out = Vec::new();
        let error = registry
            .export("csv", &ExportOptions::new(&columns), &rows, &mut out)
            .unwrap_err();
        invalid(error, &format!("CSV row 2 {export_reason}"));
        assert_eq!(out, complete);
        let mut input = wire.as_slice();
        let mut seen = 0;
        let error = registry.import("csv", &mut input, None, |_, row| {
            assert_eq!(row, rows[0]);
            seen += 1;
            Ok(())
        }).unwrap_err();
        invalid(error, &format!("CSV line 3: {import_reason} (row 2, field 2)"));
        assert_eq!(seen, 1);
        assert_eq!(input, rest.as_bytes());
    }
}
