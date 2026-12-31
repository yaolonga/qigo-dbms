use db_io::{ExportOptions, Exporter, Json, Registry, Row};
use std::io::{self, BufRead, BufReader, ErrorKind, Read};

fn limited(columns: usize, value: usize, record: usize) -> Registry {
    let json = Json::with_limits(columns, value, record);
    let mut registry = Registry::empty();
    registry.register_importer("json", json);
    registry.register_exporter("json", json);
    registry
}

fn rejected(registry: &Registry, input: &mut dyn BufRead, delivered: usize) -> String {
    let mut calls = 0;
    let err = registry
        .import("json", input, None, |_, _| {
            calls += 1;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidData);
    assert_eq!(calls, delivered, "{err}");
    err.to_string()
}

#[test]
fn an_extra_column_cannot_hide_an_earlier_byte_overflow_in_duplicate_labels() {
    let names = ["🙂\0".to_owned(), "🙂\0".to_owned(), String::new()];
    let data = r#"{"columns":["🙂\u0000","\uD83D\uDE42\u0000",""],"rows":[]}"#;
    for (columns, value, record, reason, rest) in [
        (1, 4, 4, "value byte", r#"","\uD83D\uDE42\u0000",""],"rows":[]}"#),
        (2, 5, 9, "record byte", r#"",""],"rows":[]}"#),
        (1, 5, 5, "column", r#""\uD83D\uDE42\u0000",""],"rows":[]}"#),
        (2, 5, 10, "column", r#"""],"rows":[]}"#),
    ] {
        let registry = limited(columns, value, record);
        let mut input = data.as_bytes();
        let message = format!("JSON {reason} limit exceeded");
        assert!(rejected(&registry, &mut input, 0).starts_with(&message));
        assert_eq!(input, rest.as_bytes());

        let mut out = Vec::new();
        let never = std::iter::from_fn(|| -> Option<Row> { panic!("polled a row") });
        let err = registry
            .export("json", &ExportOptions::new(&names), never, &mut out)
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
        assert_eq!(err.to_string(), message);
        assert!(out.is_empty());
    }
}

#[test]
fn direct_row_preflight_counts_null_columns_in_order_before_writing_a_comma() {
    let names = [String::new(), String::new(), String::new()];
    let cells = [None, Some("中".to_owned()), None];
    for (columns, record, reason) in [(2, 2, "record byte"), (1, 2, "column"), (2, 3, "column")] {
        let mut out = Vec::new();
        let err = Json::with_limits(columns, 3, record)
            .write_row(&ExportOptions::new(&names), 1, &cells, &mut out)
            .unwrap_err();
        assert_eq!(err.to_string(), format!("JSON {reason} limit exceeded"));
        assert!(out.is_empty());
    }
}

// Count calls at the strategy boundary, independent of system I/O or timing.
struct Counted<'a> {
    reader: BufReader<&'a [u8]>,
    fills: usize,
}

impl<'a> Counted<'a> {
    fn new(data: &'a str) -> Self {
        Self { reader: BufReader::with_capacity(4096, data.as_bytes()), fills: 0 }
    }
}

impl Read for Counted<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reader.read(buf)
    }
}

impl BufRead for Counted<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.fills += 1;
        self.reader.fill_buf()
    }

    fn consume(&mut self, n: usize) {
        self.reader.consume(n);
    }
}

#[test]
fn whitespace_only_input_counts_split_crlf_without_per_byte_reads() {
    // The BOM and 4092 spaces put the first CR at the end of a buffer.
    let data = format!("\u{feff}{}\r\n{}\t ", " ".repeat(4092), " \t\r\n\n\r ".repeat(8192));
    let mut input = Counted::new(&data);
    assert_eq!(
        rejected(&limited(0, 0, 0), &mut input, 0),
        "unexpected end of JSON at line 24578, column 4"
    );
    assert!(input.fills < 100, "{} calls to fill_buf", input.fills);
}

#[test]
fn long_unescaped_unicode_keys_and_values_use_buffered_reads_at_exact_limits() {
    let text = "极🙂é".repeat(8192);
    let data = format!(r#"[{{"{text}":"{text}"}}]"#);
    let mut input = Counted::new(&data);
    let report = limited(1, text.len(), text.len())
        .import("json", &mut input, None, |names, row| {
            assert_eq!(names, [text.as_str()]);
            assert_eq!(row[0].as_deref(), Some(text.as_str()));
            Ok(())
        })
        .unwrap();
    assert_eq!(report.rows, 1);
    assert!(input.fills < 512, "{} calls to fill_buf", input.fills);
}

#[test]
fn only_json_whitespace_is_skipped_before_an_empty_table_even_at_zero_rows() {
    for ch in ['\x0b', '\x0c', '\u{85}', '\u{a0}', '\u{2028}', '\u{2029}', '\u{3000}', '\u{feff}'] {
        let tail = format!("{ch}[]");
        let data = format!("\u{feff} \t\r\n\t{tail}");
        let mut input = data.as_bytes();
        let err = limited(0, 0, 0)
            .import("json", &mut input, Some(0), |_, _| panic!("unexpected row"))
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "expected a JSON table or array of objects at line 2, column 2"
        );
        assert_eq!(input, tail.as_bytes());
    }
}

#[test]
fn a_partial_scalar_at_the_bulk_copy_boundary_is_validated_before_charging() {
    // After the first character, an 8192-byte span ends inside the emoji.
    let text = format!("x{}a", "中".repeat(2730));
    assert_eq!(text.len(), 8192);
    let before = format!("[{{\"v\":null}},\r\n{{\"v\":\"{text}");
    let column = r#"{"v":""#.len() + text.len() + 1;
    for spare in 1..=3 {
        let registry = limited(1, text.len() + 4, text.len() + spare);
        for (part, rest, reason) in [
            (b"\xf0\x9f\x99".as_slice(), "", "unexpected end of JSON"),
            (b"\xf0\x80", "rest", "invalid JSON UTF-8"),
            (b"\xf0\x9f\x99!", "rest", "invalid JSON UTF-8"),
            (b"\x1f", "rest", "unescaped control in JSON string"),
            ("🙂".as_bytes(), "rest", "JSON record byte limit exceeded"),
            (br"\ud83d\ude42", "rest", "JSON record byte limit exceeded"),
        ] {
            let data = [before.as_bytes(), part, rest.as_bytes()].concat();
            let at = if rest.is_empty() { column + part.len() } else { column };
            for capacity in [3, 4096, data.len()] {
                let mut input = BufReader::with_capacity(capacity, data.as_slice());
                assert_eq!(
                    rejected(&registry, &mut input, 1),
                    format!("{reason} at line 2, column {at}, row 2")
                );
                let mut tail = Vec::new();
                input.read_to_end(&mut tail).unwrap();
                assert_eq!(tail, rest.as_bytes());
            }
        }
    }
}

#[test]
fn checked_input_limits_inside_a_scalar_precede_the_decoded_limit() {
    let prefix = "{\"columns\":[\"v\"],\"rows\":[[null],\r\n";
    // Make the second line longer than the header.
    let line = format!("{}[\"中文", " ".repeat(40));
    let data = format!("{prefix}{line}🙂\"]]}}");
    let registry = limited(1, "中文".len() + 1, 32);
    for n in 1..=4 {
        let width = line.len() + n;
        let cut = prefix.len() + width;
        for (bytes, max_line, reason, limit) in [
            (cut, data.len(), "input", cut),
            (data.len(), width, "physical line", width),
        ] {
            let mut input = data.as_bytes();
            let mut seen = 0;
            let err = registry
                .import_text_with_limits("json", &mut input, None, bytes as u64, max_line, |_, _| {
                    seen += 1;
                    Ok(())
                })
                .unwrap_err();
            assert_eq!(seen, 1);
            let message = if n < 4 {
                format!("{reason} byte limit {limit} exceeded at input byte {}", cut + 1)
            } else {
                let col = line.len() + 1;
                format!("JSON value byte limit exceeded at line 2, column {col}, row 2")
            };
            assert_eq!(err.to_string(), message);
            assert_eq!(input, &data.as_bytes()[cut..]);
        }
    }
}

#[test]
fn unicode_separators_are_content_and_only_c1_needs_escaping_for_checked_input() {
    let text = "中\u{2028}\u{85}\u{2029}";
    let escaped = "中\u{2028}\\u0085\u{2029}";
    let data = format!(r#"[{{"{text}":"{text}"}}]"#);
    let registry = limited(1, text.len(), text.len());
    let mut out = Vec::new();
    registry
        .import("json", &mut data.as_bytes(), None, |names, row| {
            registry.export("json", &ExportOptions::new(names), [row], &mut out)?;
            Ok(())
        })
        .unwrap();
    let expected = format!("{{\"columns\":[\"{escaped}\"],\"rows\":[[\"{escaped}\"]]}}\n");
    assert_eq!(out, expected.as_bytes());
    let report = registry
        .import_text_with_limits(
            "json",
            &mut out.as_slice(),
            None,
            out.len() as u64,
            out.len() - 1,
            |names, row| {
                assert_eq!(names, [text]);
                assert_eq!(row[0].as_deref(), Some(text));
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(report.rows, 1);
}

#[test]
fn raw_line_separators_do_not_reset_the_column_of_an_escaped_duplicate_key() {
    let first = "{\"中\u{2028}\u{85}\u{2029}\":null,";
    let duplicate = r#""\u4e2D\u2028\u0085\u2029""#;
    let data = format!("[\r\n{first}{duplicate}:unread");
    let mut input = data.as_bytes();
    assert_eq!(
        rejected(&limited(2, 11, 22), &mut input, 0),
        format!("duplicate JSON key at line 2, column {}, row 1", first.len() + 1)
    );
    assert_eq!(input, b":unread");
}

#[test]
fn number_transitions_at_full_capacity_distinguish_eof_invalid_and_excess_bytes() {
    for (start, row) in [
        (r#"[{"":null,"n":null},"#, r#"{"":0,"n":"#),
        (r#"{"columns":["","n"],"rows":[[null,null],"#, "[0,"),
    ] {
        for (number, legal, illegal) in [
            ("-", "0", "+"),
            ("-0", ".", "1"),
            ("12", "E", "-"),
            ("1.", "0", "e"),
            ("1.0", "e", "."),
            ("0E", "+", "E"),
            ("0e-", "1", "１"),
            ("-0E+0", "0", "e"),
        ] {
            let at = row.len() + 1;
            let next = at + number.len();
            // The first cell has already used one record byte.
            for (extra, limit) in [
                (0, "JSON value byte limit exceeded"),
                (1, "JSON record byte limit exceeded"),
            ] {
                let registry = limited(2, number.len() + extra, number.len() + 1);
                for (tail, reason, column) in [
                    ("", "unexpected end of JSON", next),
                    (illegal, "invalid JSON scalar", at),
                    (legal, limit, next),
                ] {
                    let data = format!("{start}\r\n{row}{number}{tail}");
                    let mut input = data.as_bytes();
                    assert_eq!(
                        rejected(&registry, &mut input, 1),
                        format!("{reason} at line 2, column {column}, row 2"),
                        "{number}{tail}"
                    );
                    assert_eq!(input, tail.as_bytes());
                }
            }
        }
    }
}

#[test]
fn numeric_punctuation_after_full_chunks_preserves_spelling_and_rejects_a_second_exponent() {
    // One digit advances the grammar, then 8192 more fill the bulk copy.
    let digits = "9".repeat(8193);
    let number = format!("-{digits}.{digits}E-{digits}");
    let prefix = format!(r#"{{"columns":["n"],"rows":[[{number}],["#);
    let data = format!("{prefix}{number}e+1]]}}");
    let registry = limited(1, number.len(), number.len());
    let mut input = data.as_bytes();
    let mut out = Vec::new();
    let err = registry
        .import("json", &mut input, None, |names, row| {
            registry.export("json", &ExportOptions::new(names), [row], &mut out)?;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidData);
    assert_eq!(
        err.to_string(),
        format!("invalid JSON scalar at line 1, column {}, row 2", prefix.len() + 1)
    );
    assert_eq!(input, b"e+1]]}");
    let expected = format!("{{\"columns\":[\"n\"],\"rows\":[[\"{number}\"]]}}\n");
    assert_eq!(out, expected.as_bytes());
}
