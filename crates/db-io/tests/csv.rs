use db_io::{Cell, Csv, ExportOptions, Registry, Row};
use std::io::{self, BufReader, ErrorKind, Read, Write};

fn text(s: &str) -> Cell {
    Some(s.to_owned())
}

fn limited(columns: usize, bytes: usize) -> Registry {
    let mut registry = Registry::empty();
    let csv = Csv::with_limits(columns, bytes);
    registry.register_importer("csv", csv);
    registry.register_exporter("csv", csv);
    registry
}

fn encode(registry: &Registry, columns: &[String], rows: &[Row]) -> io::Result<String> {
    let mut bytes = Vec::new();
    let count = registry.export(".CSV", &ExportOptions::new(columns), rows, &mut bytes)?;
    assert_eq!(count, rows.len());
    Ok(String::from_utf8(bytes).unwrap())
}

// Split the BOM, UTF-8 scalars, escaped quotes and CRLF pairs across reads.
fn decode(registry: &Registry, bytes: &[u8]) -> io::Result<(Vec<String>, Vec<Row>)> {
    let mut reader = BufReader::with_capacity(1, bytes);
    let mut rows = Vec::new();
    let report = registry.import(" csv ", &mut reader, None, |names, row| {
        assert_eq!(names.len(), row.len());
        rows.push(row);
        Ok(())
    })?;
    assert_eq!(report.rows, rows.len());
    Ok((report.columns, rows))
}

fn invalid(error: io::Error, expected: &str) {
    assert_eq!(error.kind(), ErrorKind::InvalidData, "{error}");
    assert!(error.to_string().contains(expected), "{error:?} lacks {expected:?}");
}

#[test]
fn only_the_first_bom_is_stripped_and_a_similar_utf8_prefix_survives() {
    let registry = Registry::default();
    for bytes in [b"".as_slice(), b"\xef\xbb\xbf"] {
        assert_eq!(decode(&registry, bytes).unwrap(), (vec![], vec![]));
    }
    for (start, name) in [
        ("\u{feff}\"名\"", "名"),
        ("\u{feff}\u{feff}名", "\u{feff}名"),
        ("Ａ", "Ａ"),
        ("\"\u{feff}\"", "\u{feff}"),
    ] {
        let input = format!("{start},\u{feff}x\r\n\u{feff},\"a\u{feff}b\"");
        let (header, rows) = decode(&registry, input.as_bytes()).unwrap();
        assert_eq!(header, [name, "\u{feff}x"]);
        assert_eq!(rows, [vec![text("\u{feff}"), text("a\u{feff}b")]]);
    }
}

#[test]
fn exact_wire_format_preserves_positions_commas_quotes_and_all_newlines() {
    let registry = Registry::default();
    let columns = ["", "id", "id", "a,\r\n\"b\""].map(String::from);
    let rows = vec![
        vec![None, text(""), text("001"), text("甲,\"乙\"\r\n\n\r🙂")],
        vec![text(" NULL "), text("\\N"), text("18446744073709551615"), None],
    ];
    let csv = encode(&registry, &columns, &rows).unwrap();
    assert_eq!(csv, concat!(
        "\"\",\"id\",\"id\",\"a,\r\n\"\"b\"\"\"\r\n",
        ",\"\",\"001\",\"甲,\"\"乙\"\"\r\n\n\r🙂\"\r\n",
        "\" NULL \",\"\\N\",\"18446744073709551615\",\r\n"
    ));
    assert_eq!(decode(&registry, csv.as_bytes()).unwrap(), (columns.to_vec(), rows));
}

#[test]
fn mixed_terminators_and_trailing_empty_fields_at_eof() {
    let input = ",b,c,\r1,\"a,\rb\n\nc\r\nd\",\"\"\"\",\n,\"\",NULL,\r\n, ,\t,";
    let (names, rows) = decode(&Registry::default(), input.as_bytes()).unwrap();
    assert_eq!(names, ["", "b", "c", ""]);
    assert_eq!(rows, [
        vec![text("1"), text("a,\rb\n\nc\r\nd"), text("\""), None],
        vec![None, text(""), text("NULL"), None],
        vec![None, text(" "), text("\t"), None],
    ]);
}

#[test]
fn blank_lines_are_single_nulls_and_a_final_terminator_adds_no_record() {
    let registry = Registry::default();
    for end in ["\r\n", "\r", "\n"] {
        let input = ["", "", "\"\"", " ", "", "", ""].join(end);
        let (names, rows) = decode(&registry, input.as_bytes()).unwrap();
        assert_eq!(names, [""]);
        assert_eq!(rows, [
            vec![None], vec![text("")], vec![text(" ")], vec![None], vec![None],
        ]);
        let csv = encode(&registry, &names, &rows).unwrap();
        assert_eq!(decode(&registry, csv.as_bytes()).unwrap(), (names, rows));
        for suffix in ["", end] {
            let header = format!("a,b{suffix}");
            let (names, rows) = decode(&registry, header.as_bytes()).unwrap();
            assert_eq!(names, ["a", "b"]);
            assert!(rows.is_empty());
        }
    }
    let (_, rows) = decode(&registry, b"a,b\n,\n").unwrap();
    assert_eq!(rows, [vec![None, None]]);
}

#[test]
fn width_errors_report_record_start_line_and_data_row_after_multiline_fields() {
    let registry = Registry::default();
    for (bad, width) in [("\r\n", 1), ("\"a\nb\"", 1), ("1,2,3", 3), ("1,2,,\r", 4)] {
        // Header starts on line 1, data on 3, the bad record on 7.
        let data = format!("\"h\r\nh\",b\r1,\"a\rb\nc\r\nd\"\n{bad}");
        let mut seen = 0;
        let error = registry.import("csv", &mut data.as_bytes(), None, |_, _| {
            seen += 1;
            Ok(())
        }).unwrap_err();
        assert_eq!(seen, 1);
        invalid(error, &format!("line 7: row 2: expected 2 cells, got {width}"));
    }
    let error = decode(&registry, b"a,b\n\nx,y\n").unwrap_err();
    invalid(error, "line 2: row 1: expected 2 cells, got 1");
}

#[test]
fn rejects_truncated_bom_and_invalid_utf8_in_headers_and_data() {
    for (data, line) in [
        (b"\xef".as_slice(), 1),
        (b"\xef\xbb", 1),
        (b"\xef\xbb\x00", 1),
        (b"\"\xff\"\n", 1),
        (b"h\n\xe4\xb8", 2),
        (b"h\r\n\"\xc0\x80\"", 2),
        (b"h\r1\n\xff", 3),
    ] {
        let error = decode(&Registry::default(), data).unwrap_err();
        invalid(error, &format!("line {line}:"));
    }
}

#[test]
fn malformed_quotes_report_the_physical_line_without_echoing_data() {
    for (data, line) in [
        ("\"broken", 1),
        ("x\"broken\n", 1),
        ("h\n\"broken\"x", 2),
        ("h\r\n\"broken\" ", 2),
        ("h\r\n \"broken\"", 2),
        ("h\nbroken\"", 2),
        ("h\r\"broken\"\"", 2),
        ("h\r\"broken\r\nnext\rline\n", 5),
        ("h\n\"broken\n\"\"x\"!", 3),
    ] {
        let error = decode(&Registry::default(), data.as_bytes()).unwrap_err();
        assert!(!error.to_string().contains("broken"));
        invalid(error, &format!("line {line}:"));
    }
}

#[test]
fn default_preserves_formulas_and_spreadsheet_prefixes_headers_and_values() {
    let columns = ["=k", "+k", "-k", "@k", "v"].map(String::from);
    let rows = vec![
        vec![text("=1+1"), text("+2"), text("-0.5"), text("@x"), None],
        vec![text("\t=1"), text(" +2"), text("\r\n-3"), text("\u{feff}@x"), text("")],
        vec![text("'=1"), text("x+y"), text("a-b"), text("a@b"), text("=f(\"a,b\")")],
    ];
    let mut registry = Registry::default();
    let raw = encode(&registry, &columns, &rows).unwrap();
    assert!(raw.starts_with("\"=k\",\"+k\",\"-k\",\"@k\",\"v\"\r\n"));
    assert_eq!(decode(&registry, raw.as_bytes()).unwrap(), (columns.to_vec(), rows.clone()));

    registry.register_exporter("csv", Csv::spreadsheet());
    let protected = encode(&registry, &columns, &rows).unwrap();
    assert!(protected.starts_with("\"'=k\",\"'+k\",\"'-k\",\"'@k\",\"v\"\r\n"));
    let (names, values) = decode(&registry, protected.as_bytes()).unwrap();
    assert_eq!(names, ["'=k", "'+k", "'-k", "'@k", "v"]);
    assert_eq!(values[0], [text("'=1+1"), text("'+2"), text("'-0.5"), text("'@x"), None]);
    assert_eq!(values[1], [
        text("'\t=1"), text("' +2"), text("'\r\n-3"), text("'\u{feff}@x"), text(""),
    ]);
    assert_eq!(values[2][..4], rows[2][..4]);
    assert_eq!(values[2][4], text("'=f(\"a,b\")"));
    assert_eq!(encode(&registry, &names, &values).unwrap(), protected);
}

#[test]
fn record_limit_counts_utf8_quotes_commas_and_embedded_breaks_but_not_bom_or_terminator() {
    for record in ["名,字", "\"\",\"\"", "\"a\"\"b\",", ",\"\r\n\"", "a,b,", ",,x"] {
        for end in ["", "\r", "\n", "\r\n"] {
            let header = format!("\u{feff}{record}{end}");
            let bytes = header.as_bytes();
            let exact = limited(3, record.len());
            let short = limited(3, record.len() - 1);
            let (names, rows) = decode(&exact, bytes).unwrap();
            assert!(rows.is_empty());
            invalid(decode(&short, bytes).unwrap_err(), "record exceeds");

            // Use a short, bare header so only the data record reaches the limit.
            let data = format!("{}\n{record}{end}", ",".repeat(names.len() - 1));
            assert_eq!(decode(&exact, data.as_bytes()).unwrap().1.len(), 1);
            invalid(decode(&short, data.as_bytes()).unwrap_err(), "record exceeds");
        }
    }
}

#[test]
fn limits_apply_to_empty_fields_and_zero_budgets() {
    let none = limited(0, 0);
    assert_eq!(decode(&none, b"").unwrap(), (vec![], vec![]));
    assert_eq!(encode(&none, &[], &[]).unwrap(), "");
    invalid(decode(&none, b"\n").unwrap_err(), "column limit 0");
    invalid(encode(&none, &["".into()], &[]).unwrap_err(), "column limit");
    invalid(encode(&none, &[], &[vec![]]).unwrap_err(), "zero-width");

    let empty = limited(1, 0);
    let (names, rows) = decode(&empty, b"\xef\xbb\xbf\r\n\r\n").unwrap();
    assert_eq!(names, [""]);
    assert_eq!(rows, [vec![None]]);
    for bytes in [b"x".as_slice(), b"\n\"\"", b"\n,", b"\n "] {
        invalid(decode(&empty, bytes).unwrap_err(), "exceeds 0 bytes");
    }
}

#[test]
fn reject_excess_column_before_reading_it_in_header_or_data() {
    let registry = limited(2, 64);
    for prefix in ["a,b,", "a,b\n1,2,", "a,b\n,,"] {
        for rest in ["", "unread", "\"unterminated"] {
            let input = format!("{prefix}{rest}");
            let mut bytes = input.as_bytes();
            let error = registry.import("csv", &mut bytes, None, |_, _| panic!()).unwrap_err();
            invalid(error, "column limit 2");
            assert_eq!(bytes, rest.as_bytes());
        }
    }
    let columns = ["a", "b", "c"].map(String::from);
    let mut output = Vec::new();
    let source = std::iter::from_fn(|| -> Option<Row> { panic!("unexpected poll") });
    let err = registry.export("csv", &ExportOptions::new(&columns), source, &mut output)
        .unwrap_err();
    invalid(err, "header exceeds column limit 2");
    assert!(output.is_empty());
}

#[test]
fn default_column_cap_accepts_16384_and_rejects_16385() {
    let registry = Registry::default();
    let max = Csv::DEFAULT_MAX_COLUMNS;
    assert_eq!(max, 16_384);
    let columns = vec![String::new(); max];
    let rows = [vec![None; max]];
    let csv = encode(&registry, &columns, &rows).unwrap();
    assert_eq!(decode(&registry, csv.as_bytes()).unwrap(), (columns, rows.to_vec()));

    let header = ",".repeat(max);
    invalid(decode(&registry, header.as_bytes()).unwrap_err(), "column limit 16384");
    let wide = vec![String::new(); max + 1];
    invalid(encode(&registry, &wide, &[]).unwrap_err(), "column limit");
    let raised = limited(max + 1, usize::MAX);
    let csv = encode(&raised, &wide, &[]).unwrap();
    assert_eq!(decode(&raised, csv.as_bytes()).unwrap().0, wide);
}

#[test]
fn long_unterminated_or_multiline_records_fail_without_reading_the_suffix() {
    let registry = limited(2, 8);
    for prefix in ["", "a,b\n"] {
        for bad in ["123456789", "\"12345678", "\"\r\n\r\n\r\n\r\n", "1234,5678"] {
            let input = format!("{prefix}{bad}unread");
            let mut bytes = input.as_bytes();
            let error = registry.import("csv", &mut bytes, None, |_, _| panic!()).unwrap_err();
            invalid(error, "record exceeds 8 bytes");
            assert_eq!(bytes, b"unread");
        }
    }
}

#[test]
fn default_byte_cap_handles_a_full_record_and_stops_an_unterminated_field() {
    let registry = Registry::default();
    let max = Csv::DEFAULT_MAX_RECORD_BYTES;
    assert_eq!(max, 8 * 1024 * 1024);
    // Stream the payload instead of constructing another copy of it in the test.
    let source = b"h\n".as_slice()
        .chain(io::repeat(b'x').take(max as u64))
        .chain(b"\n\"".as_slice())
        .chain(io::repeat(b'y').take(max as u64 + 32));
    let mut input = BufReader::new(source);
    let mut seen = 0;
    let err = registry.import("csv", &mut input, None, |_, row| {
        seen += 1;
        assert_eq!(row[0].as_ref().unwrap().len(), max);
        Ok(())
    }).unwrap_err();
    invalid(err, &format!("line 3: record exceeds {max} bytes"));
    assert_eq!(seen, 1);
    assert_eq!(io::copy(&mut input, &mut io::sink()).unwrap(), 32);
}

#[test]
fn spreadsheet_prefix_counts_toward_the_default_export_limit() {
    let mut registry = Registry::default();
    let columns = ["h".to_owned()];
    let options = ExportOptions::new(&columns);
    let max = Csv::DEFAULT_MAX_RECORD_BYTES;
    let rows = [[Some("=".repeat(max - 2))]];
    assert_eq!(registry.export("csv", &options, &rows, &mut io::sink()).unwrap(), 1);
    registry.register_exporter("csv", Csv::spreadsheet());
    let mut output = Vec::new();
    let err = registry.export("csv", &options, &rows, &mut output).unwrap_err();
    invalid(err, &format!("row 1 exceeds {max} bytes"));
    assert_eq!(output, b"\"h\"\r\n");
}

#[test]
fn export_limit_checks_encoded_bytes_before_writing_each_record() {
    let columns = ["h".to_string()];
    let rows = [vec![text("中")], vec![text("\"\r\n")]];
    let exact = limited(1, 6);
    let csv = encode(&exact, &columns, &rows).unwrap();
    assert_eq!(csv, "\"h\"\r\n\"中\"\r\n\"\"\"\r\n\"\r\n");
    assert_eq!(decode(&exact, csv.as_bytes()).unwrap().1, rows);

    let options = ExportOptions::new(&columns);
    let mut out = Vec::new();
    let error = limited(1, 2).export("csv", &options, &rows, &mut out).unwrap_err();
    invalid(error, "header exceeds 2 bytes");
    assert!(out.is_empty());
    let error = limited(1, 5).export("csv", &options, &rows, &mut out).unwrap_err();
    invalid(error, "row 2 exceeds 5 bytes");
    assert_eq!(out, "\"h\"\r\n\"中\"\r\n".as_bytes());

    let pair = ["".to_string(), String::new()];
    let rows = [vec![None, text("abcde")]];
    invalid(encode(&limited(2, 7), &pair, &rows).unwrap_err(), "row 1 exceeds 7 bytes");
    assert_eq!(encode(&limited(2, 8), &pair, &rows).unwrap(), "\"\",\"\"\r\n,\"abcde\"\r\n");
}

#[test]
fn import_limit_counts_logical_rows_including_nulls_and_leaves_bad_suffix_unread() {
    let registry = limited(1, 8);
    for end in ["\r", "\n", "\r\n"] {
        let header = format!("\u{feff}\"h\nh\"{end}");
        let first = format!("\"a\r\nb\"{end}");
        let bad = "\"excess bytes";
        let data = format!("{header}{first}{end}{bad}");
        for (limit, rest) in [
            (0, format!("{first}{end}{bad}")),
            (1, format!("{end}{bad}")),
            (2, bad.to_owned()),
        ] {
            let mut input = data.as_bytes();
            let mut seen = Vec::new();
            let report = registry.import("csv", &mut input, Some(limit), |names, row| {
                assert_eq!(names, ["h\nh"]);
                seen.push(row);
                Ok(())
            }).unwrap();
            assert_eq!(report.columns, ["h\nh"]);
            assert_eq!(report.rows, limit);
            assert_eq!(seen, [vec![text("a\r\nb")], vec![None]][..limit]);
            assert_eq!(input, rest.as_bytes());
        }
        invalid(decode(&registry, data.as_bytes()).unwrap_err(), "exceeds 8 bytes");
    }
    let err = registry.import("csv", &mut &b"bad,header"[..], Some(0), |_, _| panic!())
        .unwrap_err();
    invalid(err, "column limit 1");
}

#[test]
fn export_limit_stops_polling_and_ragged_rows_fail_before_output() {
    let mut registry = Registry::default();
    registry.register_exporter("csv", Csv::spreadsheet());
    let columns = ["h".to_owned()];
    let mut options = ExportOptions::new(&columns);
    for limit in 0..=2 {
        options.limit = Some(limit);
        let mut polls = 0;
        let rows = std::iter::from_fn(|| {
            polls += 1;
            assert!(polls <= limit);
            Some([text("=x")])
        });
        let mut out = Vec::new();
        assert_eq!(registry.export("csv", &options, rows, &mut out).unwrap(), limit);
        assert_eq!(polls, limit);
        assert_eq!(out, format!("\"h\"\r\n{}", "\"'=x\"\r\n".repeat(limit)).as_bytes());
    }

    options.limit = None;
    for bad in [vec![], vec![None, text("y")]] {
        let mut out = Vec::new();
        let rows = [vec![text("a\rb")], bad];
        let error = registry.export("csv", &options, rows, &mut out).unwrap_err();
        invalid(error, "row 2: expected 1 cells");
        assert_eq!(out, b"\"h\"\r\n\"a\rb\"\r\n");
    }
}

#[test]
fn failed_callback_keeps_its_error_and_stops_after_the_current_record() {
    let mut input = &b"h\r\n\"a\n\"\"b\"\r\nrest"[..];
    let error = Registry::default().import("csv", &mut input, None, |_, row| {
        assert_eq!(row, [text("a\n\"b")]);
        Err(io::Error::new(ErrorKind::InvalidData, "callback stopped"))
    }).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert_eq!(error.to_string(), "callback stopped");
    assert_eq!(input, b"rest");
}

struct FailedIo;

impl Read for FailedIo {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("read failed"))
    }
}

impl Write for FailedIo {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::new(ErrorKind::BrokenPipe, "write failed"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn input_writer_and_row_source_failures_propagate_without_extra_polls() {
    let registry = limited(2, 32);
    for (prefix, expected) in [(b"\xef\xbb".as_slice(), 0), (b"h\nx\n\"part", 1)] {
        let mut input = BufReader::with_capacity(1, prefix.chain(FailedIo));
        let mut seen = 0;
        let err = registry.import("csv", &mut input, None, |_, _| {
            seen += 1;
            Ok(())
        }).unwrap_err();
        assert_eq!(err.to_string(), "read failed");
        assert_eq!(seen, expected);
    }

    let columns = ["h".to_owned()];
    let options = ExportOptions::new(&columns);
    let source = std::iter::from_fn(|| -> Option<Row> { panic!("unexpected poll") });
    let err = registry.export("csv", &options, source, &mut FailedIo).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::BrokenPipe);
    let source = [Ok([None]), Err(io::Error::other("source failed"))];
    let mut out = Vec::new();
    let err = registry.try_export("csv", &options, source, &mut out).unwrap_err();
    assert_eq!(err.to_string(), "source failed");
    assert_eq!(out, b"\"h\"\r\n\r\n");
}
