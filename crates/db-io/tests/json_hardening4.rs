use db_io::{ExportOptions, Json, Registry, Row};
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};

fn limited(columns: usize, value: usize, record: usize) -> Registry {
    let json = Json::with_limits(columns, value, record);
    let mut registry = Registry::empty();
    registry.register_importer("json", json);
    registry.register_exporter("json", json);
    registry
}

fn rejected(registry: &Registry, input: &mut dyn BufRead, delivered: usize) -> String {
    let mut calls = 0;
    let error = registry
        .import("json", input, None, |_, _| {
            calls += 1;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert_eq!(calls, delivered, "{error}");
    error.to_string()
}

// Model an input that grows after the first EOF. A new read can see the
// appended bytes, but they must never complete the current document.
struct Appended<'a> {
    ended: bool,
    bytes: &'a [u8],
}

impl Read for Appended<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !self.ended {
            self.ended = true;
            return Ok(0);
        }
        self.bytes.read(buf)
    }
}

fn growing<'a>(prefix: &'a [u8], extra: &'a [u8], size: usize) -> impl BufRead + 'a {
    let next = Appended { ended: false, bytes: extra };
    BufReader::with_capacity(size, prefix.chain(next))
}

#[test]
fn complete_documents_do_not_probe_for_trailing_data_after_eof() {
    for data in [r#"[{"":null},{"":""}]"#, r#"{"columns":[""],"rows":[[null],[""]]}"#] {
        let data = format!("\u{feff}{data}\r\n \t");
        for checked in [false, true] {
            let mut input = growing(data.as_bytes(), b"[]", 1);
            let registry = Registry::default();
            let report = if checked {
                registry.import_text_with_limits(
                    "json", &mut input, None, data.len() as u64, data.len(), |_, _| Ok(()),
                )
            } else {
                registry.import("json", &mut input, None, |_, _| Ok(()))
            }
            .unwrap();
            assert_eq!(report.rows, 2);
            assert_eq!(input.fill_buf().unwrap(), b"[");
        }
    }
}

#[test]
fn a_read_error_after_the_closing_delimiter_is_not_clean_eof() {
    struct Failure;
    impl Read for Failure {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::new(ErrorKind::UnexpectedEof, "synthetic read failure"))
        }
    }

    for data in [r#"[{"x":null}]"#, r#"{"columns":["x"],"rows":[[null]]}"#] {
        let mut input = BufReader::new(data.as_bytes().chain(Failure));
        let mut seen = 0;
        let error = Registry::default()
            .import("json", &mut input, None, |_, row| {
                assert_eq!(row, [None]);
                seen += 1;
                Ok(())
            })
            .unwrap_err();
        assert_eq!(seen, 1);
        assert_eq!(error.kind(), ErrorKind::UnexpectedEof);
        assert_eq!(error.to_string(), "synthetic read failure");
    }
}

#[test]
fn no_cut_can_be_repaired_by_bytes_appended_after_eof() {
    let registry = Registry::default();
    for (first, second, end) in [
        (r#"[{"🙂":null,"n":""}"#, r#",{"n":-1.20E+3,"\uD83D\uDE42":"xyz"}"#, "]"),
        (r#"{"columns":["🙂","n"],"rows":[[null,""]"#, r#",["xyz",-1.20E+3]"#, "]}"),
    ] {
        let data = format!("{first}{second}{end}");
        for cut in 0..data.len() {
            let (prefix, rest) = data.as_bytes().split_at(cut);
            let delivered = usize::from(cut >= first.len())
                + usize::from(cut >= first.len() + second.len());
            for size in [1, data.len()] {
                let mut input = growing(prefix, rest, size);
                let error = rejected(&registry, &mut input, delivered);
                let location = format!("unexpected end of JSON at line 1, column {}", cut + 1);
                assert_eq!(error.split(", row ").next(), Some(location.as_str()), "{cut}");
                let mut tail = Vec::new();
                input.read_to_end(&mut tail).unwrap();
                assert_eq!(tail, rest, "{cut}");
            }
        }
    }
}

#[test]
fn batched_digits_and_ascii_must_observe_the_same_eof_as_single_bytes() {
    let registry = Registry::default();
    for (before, after) in [
        (r#"{"n":1"#, "0}]"),
        (r#"{"n":0.1"#, "2}]"),
        (r#"{"n":-0.00E-9"#, "9}]"),
        (r#"{"n":"x"#, r#"y"}]"#),
        (r#"{"n"#, r#"":""}]"#),
    ] {
        let data = format!("[{{\"n\":null}},\r\n{before}");
        let mut input = growing(data.as_bytes(), after.as_bytes(), data.len());
        assert_eq!(
            rejected(&registry, &mut input, 1),
            format!("unexpected end of JSON at line 2, column {}, row 2", before.len() + 1)
        );
        assert_eq!(input.fill_buf().unwrap(), after.as_bytes());
    }
}

#[test]
fn an_extended_fixed_name_cannot_be_a_duplicate_even_if_the_suffix_is_incomplete() {
    let registry = Registry::default();
    for (start, name, reason, delivered) in [
        ("{", r"c\u006flumns", "expected JSON member 'columns'", 0),
        (r#"{"columns":[],"#, "columns", "expected JSON member 'rows'", 0),
        (r#"{"columns":[],"#, r"row\u0073", "expected JSON member 'rows'", 0),
        (r#"{"columns":[],"rows":[[]],"#, "rows", "unexpected JSON table member", 1),
    ] {
        for extra in [r"\", r"\uD800", r#"\u0078":null"#, "🙂"] {
            let data = format!("{start}\r\n \"{name}{extra}");
            let mut input = data.as_bytes();
            assert_eq!(
                rejected(&registry, &mut input, delivered),
                format!("{reason} at line 2, column 2")
            );
            assert_eq!(input, extra.as_bytes());
        }
    }
}

fn check_table(registry: &Registry, bytes: &[u8], names: &[String], rows: &[Row]) {
    let mut input = BufReader::with_capacity(257, bytes);
    let mut seen = 0;
    let report = registry
        .import_text_with_limits(
            "json", &mut input, None, bytes.len() as u64, bytes.len(), |columns, row| {
                assert_eq!(columns, names);
                assert_eq!(row, rows[seen]);
                seen += 1;
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(report.columns, names);
    assert_eq!(report.rows, rows.len());
    assert_eq!(seen, rows.len());
}

#[derive(Default)]
struct Output {
    data: Vec<u8>,
    writes: usize,
    largest: usize,
}

impl Write for Output {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        assert!(std::str::from_utf8(bytes).is_ok());
        self.writes += 1;
        self.largest = self.largest.max(bytes.len());
        self.data.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        panic!("the caller owns flushing")
    }
}

#[test]
fn long_plain_spans_are_written_in_bounded_chunks_in_names_and_values() {
    let plain = format!("{}🙂{}", "a".repeat(8191), "栖".repeat(32_768));
    for value in [plain.clone(), format!("{plain}\"{plain}\\{plain}")] {
        let names = [value.clone()];
        let registry = limited(1, value.len(), value.len());
        let rows = [vec![Some(value)], vec![None], vec![Some(String::new())]];
        let mut out = Output::default();
        registry.export("json", &ExportOptions::new(&names), &rows, &mut out).unwrap();
        assert!(out.largest <= 8192, "largest write was {} bytes", out.largest);
        check_table(&registry, &out.data, &names, &rows);
    }
}

#[test]
fn dense_escapes_are_batched_and_survive_expansion_at_exact_limits() {
    let text = "\0\u{1f}\u{7f}\u{9f}\"\\🙂".repeat(8192);
    let encoded = r#"\u0000\u001f\u007f\u009f\"\\🙂"#.repeat(8192);
    let registry = limited(1, text.len(), text.len());
    let names = ["k".into()];
    let rows = [vec![Some(text)]];
    let mut out = Output::default();
    registry.export("json", &ExportOptions::new(&names), &rows, &mut out).unwrap();
    let expected = format!("{{\"columns\":[\"k\"],\"rows\":[[\"{encoded}\"]]}}\n");
    assert_eq!(out.data, expected.as_bytes());
    assert!(out.largest <= 8192);
    assert!(out.writes < 100, "made {} writes", out.writes);
    check_table(&registry, &out.data, &names, &rows);
}

#[test]
fn short_writes_in_an_escaped_chunk_stop_before_the_next_row() {
    let names = ["v".into()];
    let text = "🙂\n\\".repeat(4096);
    let escaped = r"🙂\u000a\\".repeat(4096);
    let expected = format!(r#"{{"columns":["v"],"rows":[["{escaped}"]]}}"#);
    for cut in [8191, 8192, 8193, 32_768] {
        let mut bytes = vec![0; cut];
        let mut polls = 0;
        let rows = std::iter::from_fn(|| {
            polls += 1;
            assert_eq!(polls, 1);
            Some([Some(text.clone())])
        });
        let error = Registry::default()
            .export("json", &ExportOptions::new(&names), rows, &mut bytes.as_mut_slice())
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::WriteZero);
        assert_eq!(bytes, &expected.as_bytes()[..cut]);
    }
}

#[test]
fn adjacent_supplementary_characters_in_keys_preserve_variation_selectors() {
    // U+20000 and U+20000 followed by U+E0100 are distinct column names.
    let base = "\u{20000}";
    let variant = "\u{20000}\u{e0100}";
    let escaped = r"\ud840\uDc00\uDb40\udd00";
    let first = format!(r#"{{"{base}":null,"{escaped}":"","":"\u006eull"}}"#);
    let second = format!(r#"{{"":"","{variant}":null,"\uD840\uDC00":"\uFEFF"}}"#);
    let data = format!("[{first},{second}]");
    let names = [base.into(), variant.into(), String::new()];
    let rows = [
        vec![None, Some(String::new()), Some("null".into())],
        vec![Some("\u{feff}".into()), None, Some(String::new())],
    ];
    let registry = limited(3, 8, 12);
    check_table(&registry, data.as_bytes(), &names, &rows);
    let mut out = Vec::new();
    registry.export("json", &ExportOptions::new(&names), &rows, &mut out).unwrap();
    check_table(&registry, &out, &names, &rows);

    // Resolve an exact duplicate before looking at the nested value.
    for previous in ["null", r#""""#] {
        let data = format!("[{first},{{\"{variant}\":{previous},\n \"{escaped}\":[");
        let mut input = data.as_bytes();
        assert_eq!(
            rejected(&limited(3, 8, 16), &mut input, 1),
            "duplicate JSON key at line 2, column 2, row 2"
        );
        assert_eq!(input, b":[");
    }
}

#[test]
fn a_high_surrogate_cannot_pair_through_an_escaped_backslash() {
    for start in [r#"[{"":null},{"#, r#"{"columns":[""],"rows":[[null],["#] {
        for (suffix, reason, column, unread) in [
            (r"\\uDC00", "missing JSON low surrogate", 9, r"\uDC00"),
            (r"\u005cuDC00", "invalid JSON low surrogate", 10, "05cuDC00"),
        ] {
            let data = format!("{start}\r\n\"\\uD800{suffix}");
            let mut input = data.as_bytes();
            assert_eq!(
                rejected(&Registry::default(), &mut input, 1),
                format!("{reason} at line 2, column {column}, row 2")
            );
            assert_eq!(input, unread.as_bytes());
        }
    }
}

#[test]
fn long_exponents_and_adjacent_mantissas_use_the_exact_remaining_record_bytes() {
    let exponent = "0".repeat(4096);
    let a = format!("-9007199254740993.0000000000000001E+{exponent}9007199254740992");
    let b = format!("-9007199254740993.0000000000000002E+{exponent}9007199254740993");
    let names = ["a".into(), "b".into()];
    let rows = [vec![Some(a.clone()), Some(b.clone())]];
    let total = a.len() + b.len();
    let exact = limited(2, a.len(), total);
    let short = limited(2, a.len(), total - 1);
    for (prefix, end) in [
        (format!(r#"{{"columns":["a","b"],"rows":[[{a},"#), "]]}"),
        (format!(r#"[{{"a":{a},"b":"#), "}]"),
    ] {
        let data = format!("{prefix}{b}{end}");
        check_table(&exact, data.as_bytes(), &names, &rows);
        let mut input = data.as_bytes();
        let col = prefix.len() + b.len();
        assert_eq!(
            rejected(&short, &mut input, 0),
            format!("JSON record byte limit exceeded at line 1, column {col}, row 1")
        );
        assert_eq!(input, format!("3{end}").as_bytes());
    }
    let mut out = Vec::new();
    let options = ExportOptions::new(&names);
    exact.export("json", &options, &rows, &mut out).unwrap();
    check_table(&exact, &out, &names, &rows);
    out.clear();
    let error = short.export("json", &options, &rows, &mut out).unwrap_err();
    assert_eq!(error.to_string(), "JSON record byte limit exceeded");
    assert_eq!(out, br#"{"columns":["a","b"],"rows":["#);
}

#[test]
fn a_full_record_still_accepts_null_and_empty_text_but_never_nested_cells() {
    let registry = limited(2, 8, 8);
    let names = ["a".into(), "b".into()];
    for (prefix, end) in [
        (r#"{"columns":["a","b"],"rows":[[null,""],[-1.2E+34,"#, "]]}"),
        (r#"[{"a":null,"b":""},{"a":-1.2E+34,"b":"#, "}]"),
    ] {
        for nested in ["[", "{"] {
            let data = format!("{prefix}\n {nested}");
            let mut input = data.as_bytes();
            assert_eq!(
                rejected(&registry, &mut input, 1),
                "nested JSON cell at line 2, column 2, row 2"
            );
            assert_eq!(input, nested.as_bytes());
        }
        for (scalar, expected) in [("null", None), (r#""""#, Some(String::new()))] {
            let data = format!("{prefix}\n {scalar}{end}");
            let rows = [
                vec![None, Some(String::new())],
                vec![Some("-1.2E+34".into()), expected],
            ];
            check_table(&registry, data.as_bytes(), &names, &rows);
        }
        let data = format!("{prefix}\n 0{end}");
        let mut input = data.as_bytes();
        assert_eq!(
            rejected(&registry, &mut input, 1),
            "JSON record byte limit exceeded at line 2, column 2, row 2"
        );
        assert_eq!(input, format!("0{end}").as_bytes());
    }
}
