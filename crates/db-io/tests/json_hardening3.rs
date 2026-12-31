use db_io::{ExportOptions, Json, Registry, Row};
use std::io::{BufRead, BufReader, ErrorKind, Read};

fn limited(columns: usize, value: usize, record: usize) -> Registry {
    let json = Json::with_limits(columns, value, record);
    let mut registry = Registry::empty();
    registry.register_importer("json", json);
    registry.register_exporter("json", json);
    registry
}

fn rejected(registry: &Registry, input: &mut dyn BufRead, delivered: usize) -> String {
    let mut count = 0;
    let error = registry
        .import("json", input, None, |_, _| {
            count += 1;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert_eq!(count, delivered, "{error}");
    error.to_string()
}

#[test]
fn empty_fields_at_capacity_are_syntax_errors_before_column_or_width_checks() {
    // At the start of a container, its own closing delimiter is still legal.
    for (prefix, count, delivered, invalid) in [
        (r#"{"columns":["x","#, 1, 0, ",:]}"),
        (r#"{"columns":["x"],"rows":[[1],[2,"#, 1, 1, ",:]}"),
        (r#"[{"x":1},{"x":2,"#, 1, 1, ",:]}"),
        (r#"{"columns":["#, 0, 0, ",:}"),
        (r#"{"columns":[],"rows":[[],["#, 0, 1, ",:}"),
        ("[{},{", 0, 1, ",:]"),
    ] {
        let context = if delivered == 0 { "" } else { ", row 2" };
        for max in [count, count + 1] {
            for delimiter in invalid.chars() {
                let tail = format!("{delimiter}rest");
                let data = format!("{prefix}\r\n \t{tail}");
                let mut input = data.as_bytes();
                assert_eq!(
                    rejected(&limited(max, 1, 1), &mut input, delivered),
                    format!("unexpected JSON delimiter at line 2, column 3{context}")
                );
                assert_eq!(input, tail.as_bytes());
            }
        }
    }
}

#[test]
fn impossible_first_member_stops_at_the_first_decoded_character() {
    for first in ["r", r"\u0072"] {
        for tail in ["", "ows\":[]}", r"\uD800"] {
            let data = format!("\u{feff}{{\r\n \"{first}{tail}");
            let mut input = data.as_bytes();
            assert_eq!(
                rejected(&Registry::default(), &mut input, 0),
                "expected JSON member 'columns' at line 2, column 2"
            );
            assert_eq!(input, tail.as_bytes());
        }
    }
}

#[test]
fn simultaneous_overflows_report_the_tighter_budget_in_both_directions() {
    let names = ["a".to_owned(), "b".to_owned()];
    // The first field uses four bytes, leaving one, four or five for the next.
    for (record, reason) in [(5, "record"), (8, "value"), (9, "value")] {
        let registry = limited(2, 4, record);
        let message = format!("JSON {reason} byte limit exceeded");
        for (encoded, value) in [("12345", "12345"), ("a🙂", "a🙂"), (r"a\uD83D\uDE42", "a🙂")] {
            let data = format!(r#"[{{"a":"abcd","b":"{encoded}"}}]"#);
            let error = rejected(&registry, &mut data.as_bytes(), 0);
            assert!(error.starts_with(&message), "{error}");
            let rows = [[Some("abcd".into()), Some(value.into())]];
            let mut out = Vec::new();
            let error = registry
                .export("json", &ExportOptions::new(&names), rows, &mut out)
                .unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidData);
            assert_eq!(error.to_string(), message);
            assert_eq!(out, br#"{"columns":["a","b"],"rows":["#);
        }
    }
}

#[test]
fn zero_row_limit_still_requires_a_document_after_bom_and_whitespace() {
    let registry = limited(0, 0, 0);
    for (space, line, column) in [("", 1, 1), (" \t", 1, 3), ("\r\n\n\r\t ", 4, 3)] {
        for bom in ["", "\u{feff}"] {
            let data = format!("{bom}{space}");
            for limit in [None, Some(0)] {
                let mut input = BufReader::with_capacity(1, data.as_bytes());
                let error = registry.import("json", &mut input, limit, |_, _| panic!()).unwrap_err();
                assert_eq!(error.kind(), ErrorKind::InvalidData);
                assert_eq!(
                    error.to_string(),
                    format!("unexpected end of JSON at line {line}, column {column}")
                );
            }
        }
    }
}

#[test]
fn export_and_import_keep_empty_duplicate_headers_without_polling_a_row() {
    let registry = limited(2, 0, 0);
    let names = [String::new(), String::new()];
    let mut options = ExportOptions::new(&names);
    options.limit = Some(0);
    let never = std::iter::from_fn(|| -> Option<Row> { panic!("polled a row") });
    let mut out = Vec::new();
    assert_eq!(registry.export("json", &options, never, &mut out).unwrap(), 0);
    assert_eq!(out, b"{\"columns\":[\"\",\"\"],\"rows\":[]}\n");
    let mut input = out.as_slice();
    let report = registry.import("json", &mut input, Some(0), |_, _| panic!()).unwrap();
    assert_eq!(report.columns, names);
    assert_eq!(report.rows, 0);
    assert_eq!(input, b"]}\n");
}

#[test]
fn long_duplicate_labels_keep_positions_and_charge_decoded_bytes_per_occurrence() {
    const SIZE: usize = 65_536;
    let prefix = "x".repeat(SIZE - 7);
    let name = format!("{prefix}\0\u{85}🙂");
    let escaped = format!(r"{prefix}\u0000\u0085\uD83D\uDE42");
    let mixed = format!(r"{prefix}\u0000\u0085🙂");
    let data = format!(
        r#"{{"columns":["{escaped}","{mixed}"],"rows":[[null,"{mixed}"],["{escaped}",null]]}}"#
    );
    let names = [name.clone(), name.clone()];
    let rows = [[None, Some(name.clone())], [Some(name), None]];
    let registry = limited(2, SIZE, 2 * SIZE);
    let mut out = Vec::new();
    assert_eq!(registry.export("json", &ExportOptions::new(&names), &rows, &mut out).unwrap(), 2);
    assert_eq!(std::str::from_utf8(&out).unwrap().matches(&mixed).count(), 4);
    for bytes in [data.as_bytes(), out.as_slice()] {
        let mut input = BufReader::with_capacity(257, bytes);
        let mut i = 0;
        let report = registry.import_text_with_limits(
            "json", &mut input, None, bytes.len() as u64, bytes.len(), |columns, row| {
                assert_eq!(columns, names);
                assert_eq!(row, rows[i]);
                i += 1;
                Ok(())
            },
        ).unwrap();
        assert_eq!(report.rows, 2);
        assert_eq!(i, 2);
    }
    for (value, record, reason) in [(SIZE - 1, 2 * SIZE, "value"), (SIZE, 2 * SIZE - 1, "record")] {
        let registry = limited(2, value, record);
        let message = format!("JSON {reason} byte limit exceeded");
        let mut input = data.as_bytes();
        assert!(rejected(&registry, &mut input, 0).starts_with(&message));
        assert_eq!(input[0], b'"');
        let mut out = Vec::new();
        let error = registry
            .export("json", &ExportOptions::new(&names), &rows, &mut out)
            .unwrap_err();
        assert_eq!(error.to_string(), message);
        assert!(out.is_empty());
    }
}

#[test]
fn long_reordered_object_keys_collide_only_after_decoding_the_last_scalar() {
    let prefix = "a".repeat(65_532);
    let left = format!("{prefix}🙂");
    let right = format!("{prefix}🙃");
    let registry = limited(2, left.len(), left.len() + right.len());
    let start = format!("[{{\"{left}\":0,\"{right}\":1}},\r\n{{\"{right}\":null,\n ");
    let data = format!(r#"{start}"{prefix}\ud83d\ude43":unread"#);
    for capacity in [3, 4096, data.len()] {
        let mut input = BufReader::with_capacity(capacity, data.as_bytes());
        assert_eq!(
            rejected(&registry, &mut input, 1),
            "duplicate JSON key at line 3, column 2, row 2"
        );
        let mut tail = String::new();
        input.read_to_string(&mut tail).unwrap();
        assert_eq!(tail, ":unread");
    }
}

#[test]
fn at_exact_byte_limits_bad_and_incomplete_characters_are_still_distinct() {
    let registry = limited(1, 4, 4);
    for (start, line) in [
        (r#"{"columns":["x"],"rows":[[null],"#, r#"["abcd"#),
        (r#"[{"x":null},"#, r#"{"x":"abcd"#),
    ] {
        let prefix = format!("{start}\r\n{line}");
        for part in [b"\xf0\x9f\x99".as_slice(), br"\uD83D\uDE4", b"\\"] {
            let data = [prefix.as_bytes(), part].concat();
            let mut input = BufReader::with_capacity(1, data.as_slice());
            let col = line.len() + part.len() + 1;
            assert_eq!(
                rejected(&registry, &mut input, 1),
                format!("unexpected end of JSON at line 2, column {col}, row 2")
            );
        }
        for (part, reason) in [
            (b"\xf0\x9f\x99!".as_slice(), "invalid JSON UTF-8"),
            (b"\0", "unescaped control in JSON string"),
            (b"\r", "unescaped control in JSON string"),
            (br"\u0000", "JSON value byte limit exceeded"),
            (br"\uD83D\uDE42", "JSON value byte limit exceeded"),
        ] {
            let data = [prefix.as_bytes(), part, b"rest"].concat();
            let mut input = data.as_slice();
            let col = line.len() + 1;
            assert_eq!(
                rejected(&registry, &mut input, 1),
                format!("{reason} at line 2, column {col}, row 2")
            );
            assert_eq!(input, b"rest");
        }
    }
}
