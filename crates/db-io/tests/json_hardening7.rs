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
    let mut seen = 0;
    let error = registry
        .import("json", input, None, |_, _| {
            seen += 1;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert_eq!(seen, delivered, "{error}");
    error.to_string()
}

struct Counted<T> {
    inner: T,
    calls: usize,
}

impl<T: Read> Read for Counted<T> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}

impl<T: BufRead> BufRead for Counted<T> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.calls += 1;
        self.inner.fill_buf()
    }

    fn consume(&mut self, n: usize) {
        self.inner.consume(n);
    }
}

impl Write for Counted<Vec<u8>> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        assert!(buf.len() <= 8192);
        assert!(std::str::from_utf8(buf).is_ok());
        self.calls += 1;
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        panic!("the caller owns flushing")
    }
}

#[test]
fn short_bare_scalars_in_wide_rows_share_buffered_reads() {
    let group = "null,true,false,-0,1.20E-03,-9e+7";
    let columns = vec!["\"\""; 384].join(",");
    let row = format!("[{}]", vec![group; 64].join(","));
    let rows = vec![row; 16].join(",");
    let data = format!(r#"{{"columns":[{columns}],"rows":[{rows}]}}"#);
    let mut input = Counted {
        inner: BufReader::with_capacity(4096, data.as_bytes()),
        calls: 0,
    };
    let expected = [None, Some("true"), Some("false"), Some("-0"), Some("1.20E-03"), Some("-9e+7")];
    let report = limited(384, 8, 24 * 64)
        .import("json", &mut input, None, |_, row| {
            for cells in row.chunks_exact(6) {
                assert!(cells.iter().map(Option::as_deref).eq(expected));
            }
            Ok(())
        })
        .unwrap();
    assert_eq!(report.columns, vec![""; 384]);
    assert_eq!(report.rows, 16);
    eprintln!("{} fills", input.calls);
    assert!(input.calls < 8 * 384 * 16, "{} calls to fill_buf", input.calls);
}

#[test]
fn short_rows_include_their_separator_in_the_first_write() {
    for (names, row, encoded) in [
        (vec![], vec![], "[]"),
        (vec!["".into(), "".into()], vec![None, Some("\u{85}".into())], r#"[null,"\u0085"]"#),
    ] {
        let registry = limited(names.len(), 2, 2);
        let mut out = Counted { inner: Vec::new(), calls: 0 };
        let rows = std::iter::repeat_n(&row, 1024);
        let count = registry.export("json", &ExportOptions::new(&names), rows, &mut out).unwrap();
        assert_eq!(count, 1024);
        let columns = vec!["\"\""; names.len()].join(",");
        let data = vec![encoded; count].join(",");
        let expected = format!("{{\"columns\":[{columns}],\"rows\":[{data}]}}\n");
        assert_eq!(out.inner, expected.as_bytes());
        eprintln!("{} columns, {} writes", names.len(), out.calls);
        assert!(out.calls <= count + 4, "{} writes", out.calls);
    }
}

#[test]
fn an_empty_body_after_a_partial_bom_distinguishes_eof_from_a_raw_cut() {
    let registry = limited(0, 0, 0);
    let bom = b"\xef\xbb\xbf";
    for n in 1..=2 {
        let mut plain = &bom[..n];
        assert_eq!(
            rejected(&registry, &mut plain, 0),
            "invalid JSON UTF-8 prefix at line 1, column 1"
        );
        assert!(plain.is_empty());
        for limit in [None, Some(0)] {
            for (data, reason) in [
                (&bom[..n], "truncated UTF-8 sequence".to_owned()),
                (&bom[..], format!("input byte limit {n} exceeded")),
            ] {
                let mut input = BufReader::with_capacity(1, data);
                let err = registry.import_text_with_limits(
                    "json", &mut input, limit, n as u64, n, |_, _| panic!("unexpected row"),
                ).unwrap_err();
                assert_eq!(err.kind(), ErrorKind::InvalidData);
                assert_eq!(err.to_string(), format!("{reason} at input byte {}", n + 1));
                let mut rest = Vec::new();
                input.read_to_end(&mut rest).unwrap();
                assert_eq!(rest, &data[n..]);
            }
        }
    }
}

#[test]
fn each_boolean_prefix_competes_with_syntax_and_both_decoded_limits() {
    let header = r#"{"columns":["",""],"rows":[[null,null],"#;
    for word in ["true", "false"] {
        for n in 0..word.len() {
            for (first, value, record, cause) in [
                ("null", n, n, "value"),
                ("0", word.len(), n + 1, "record"),
            ] {
                let registry = limited(2, value, record);
                let row = format!("[{first},");
                let start = row.len() + 1;
                let prefix = format!("{header}\r\n{row}{}", &word[..n]);
                for (suffix, reason, at) in [
                    ("", "unexpected end of JSON".to_owned(), start + n),
                    ("X", "invalid JSON scalar".to_owned(), start),
                    (&word[n..], format!("JSON {cause} byte limit exceeded"), start + n),
                ] {
                    let data = format!("{prefix}{suffix}");
                    for capacity in [1, 3, data.len()] {
                        let mut input = BufReader::with_capacity(capacity, data.as_bytes());
                        assert_eq!(
                            rejected(&registry, &mut input, 1),
                            format!("{reason} at line 2, column {at}, row 2")
                        );
                        let mut unread = String::new();
                        input.read_to_string(&mut unread).unwrap();
                        assert_eq!(unread, suffix);
                    }
                }
            }
        }
    }
}

#[test]
fn null_still_needs_a_delimiter_even_when_no_text_bytes_are_left() {
    let registry = limited(2, 1, 1);
    let prefix = r#"[{"":null,"a":0},{"a":1,"":"#;
    for (word, suffix) in [("nu", "Ll"), ("nul", "L"), ("null", "0"), ("null", "\0")] {
        let data = format!("{prefix}{word}{suffix}");
        let mut input = data.as_bytes();
        assert_eq!(
            rejected(&registry, &mut input, 1),
            format!("invalid JSON scalar at line 1, column {}, row 2", prefix.len() + 1)
        );
        assert_eq!(input, suffix.as_bytes());
    }
    let data = format!("{prefix}null}}]");
    let mut input = BufReader::with_capacity(1, data.as_bytes());
    let report = registry.import("json", &mut input, None, |names, row| {
        assert_eq!(names, ["", "a"]);
        assert_eq!(row[0], None);
        Ok(())
    }).unwrap();
    assert_eq!(report.rows, 2);
}

#[test]
fn unicode_and_controls_cannot_terminate_a_full_bare_scalar() {
    let registry = limited(1, 5, 5);
    for word in ["false", "1e+00", "-0.00"] {
        for ch in ['\0', '\u{1f}', '\u{7f}', '\u{85}', '\u{a0}', '\u{2028}', '\u{feff}', '９'] {
            let tail = format!("{ch}}}]");
            let data = format!("[{{\"中\":{word}{tail}");
            let mut input = data.as_bytes();
            assert_eq!(
                rejected(&registry, &mut input, 0),
                "invalid JSON scalar at line 1, column 9, row 1"
            );
            assert_eq!(input, tail.as_bytes());
        }
    }
}

#[test]
fn a_bare_scalar_between_cr_and_lf_keeps_two_line_breaks_before_a_duplicate() {
    let registry = limited(2, 5, 5);
    let first = r#"[{"\u0000":null,"\u0085":null},"#;
    for token in ["false", "-0E+0"] {
        let data = format!("{first}{{\"\u{85}\":\r{token}\n,\t\"\\u0085\":null}}]");
        for size in [1, 5, data.len()] {
            let mut input = BufReader::with_capacity(size, data.as_bytes());
            assert_eq!(
                rejected(&registry, &mut input, 1),
                "duplicate JSON key at line 3, column 3, row 2"
            );
            let mut tail = String::new();
            input.read_to_string(&mut tail).unwrap();
            assert_eq!(tail, ":null}]");
        }
    }
}

#[test]
fn a_long_number_can_split_at_each_exponent_transition_without_rounding() {
    let max = limited(1, usize::MAX, usize::MAX);
    let prefix = r#"{"columns":["n"],"rows":[["#;
    for cut in 0..=4 {
        // Move the 8192-byte boundary from just before E to after E+00.
        let token = format!("-0.{}E+0018446744073709551616", "9".repeat(8192 - 3 - cut));
        let data = format!("{prefix}{token}]]}}");
        let len = token.len();
        let exact = limited(1, len, len);
        for registry in [&max, &exact] {
            let mut out = Vec::new();
            let report = registry.import("json", &mut data.as_bytes(), None, |names, row| {
                assert_eq!(row[0].as_deref(), Some(token.as_str()));
                registry.export("json", &ExportOptions::new(names), [row], &mut out)?;
                Ok(())
            }).unwrap();
            assert_eq!(report.rows, 1);
            assert_eq!(out, format!("{prefix}\"{token}\"]]}}\n").as_bytes());
        }

        // One fewer decoded byte stops before the last digit. If the raw
        // limit hides that digit, only the text reader can diagnose it.
        let small = limited(1, len, len - 1);
        let at = prefix.len() + len;
        for raw in [at - 1, at] {
            let mut input = data.as_bytes();
            let err = small.import_text_with_limits(
                "json", &mut input, None, raw as u64, data.len(), |_, _| panic!("unexpected row"),
            ).unwrap_err();
            let expected = if raw == at {
                format!("JSON record byte limit exceeded at line 1, column {at}, row 1")
            } else {
                format!("input byte limit {raw} exceeded at input byte {at}")
            };
            assert_eq!(err.to_string(), expected);
            assert_eq!(input, b"6]]}");
        }
    }
}

#[test]
fn only_the_reader_can_distinguish_a_missing_terminator_from_a_failed_read() {
    struct Failure;
    impl Read for Failure {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::new(ErrorKind::BrokenPipe, "synthetic read error"))
        }
    }

    let long = format!("1e-{}", "0".repeat(8189));
    for token in ["false", "true", "null", &long] {
        let data = format!("[{{\"\":null}},{{\"\":{token}");
        let len = if token == "null" { 0 } else { token.len() };
        let registry = limited(1, len, len);
        assert_eq!(
            rejected(&registry, &mut data.as_bytes(), 1),
            format!("unexpected end of JSON at line 1, column {}, row 2", data.len() + 1)
        );
        let mut input = BufReader::with_capacity(data.len(), data.as_bytes().chain(Failure));
        let mut seen = 0;
        let error = registry.import("json", &mut input, None, |_, _| {
            seen += 1;
            Ok(())
        }).unwrap_err();
        assert_eq!(seen, 1);
        assert_eq!(error.kind(), ErrorKind::BrokenPipe);
        assert_eq!(error.to_string(), "synthetic read error");
    }
}

#[test]
fn a_row_separator_shares_an_exact_chunk_with_an_escaped_long_field() {
    let names = ["\u{85}".to_owned(), "\u{85}".to_owned()];
    // Comma, bracket, quote, 8182 plain bytes, six-byte escape, quote.
    let plain = format!("{}🙂", "中".repeat(2726));
    assert_eq!(plain.len(), 8182);
    let field = format!("{plain}\0");
    let rows: [Row; 2] = [
        vec![None, Some(String::new())],
        vec![Some(field.clone()), Some("\u{7f}".into())],
    ];
    let registry = limited(2, field.len(), field.len() + 1);
    let options = ExportOptions::new(&names);
    let first = r#"{"columns":["\u0085","\u0085"],"rows":[[null,""]"#;
    let expected = format!("{first},[\"{plain}\\u0000\",\"\\u007f\"]]}}\n");
    let mut out = Counted { inner: Vec::new(), calls: 0 };
    assert_eq!(registry.export("json", &options, &rows, &mut out).unwrap(), 2);
    assert_eq!(out.inner, expected.as_bytes());
    let mut seen = 0;
    let n = out.inner.len();
    let report = registry.import_text_with_limits(
        "json", &mut out.inner.as_slice(), None, n as u64, n - 1, |columns, row| {
            assert_eq!(columns, names);
            assert_eq!(row, rows[seen]);
            seen += 1;
            Ok(())
        },
    ).unwrap();
    assert_eq!(report.rows, 2);

    // An overlong second row must not leak its comma, even when its first
    // field would otherwise fill a complete chunk.
    for (value, record, cause) in [
        (field.len() - 1, field.len() + 1, "value"),
        (field.len(), field.len(), "record"),
    ] {
        let mut partial = Vec::new();
        let error = limited(2, value, record)
            .export("json", &options, &rows, &mut partial)
            .unwrap_err();
        assert_eq!(error.to_string(), format!("JSON {cause} byte limit exceeded"));
        assert_eq!(partial, first.as_bytes());
    }
}
