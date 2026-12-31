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
    let err = registry.import("json", input, None, |_, _| {
        seen += 1;
        Ok(())
    }).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidData);
    assert_eq!(seen, delivered, "{err}");
    err.to_string()
}

// Count calls at the strategy boundary, independent of system I/O and timing.
struct Counted<T> {
    inner: T,
    calls: usize,
}

impl<T: Read> Read for Counted<T> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.inner.read(bytes)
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

impl<T: Write> Write for Counted<T> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        assert!(bytes.len() <= 8192);
        assert!(std::str::from_utf8(bytes).is_ok());
        self.calls += 1;
        self.inner.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        panic!("the caller owns flushing")
    }
}

#[test]
fn dense_mixed_escapes_in_long_keys_and_values_are_read_in_chunks() {
    let encoded = r#"a\"\\\/\b\f\n\r\t\u0000\u009F\u4e2D\udBff\uDfFF"#.repeat(2048);
    let text = "a\"\\/\x08\x0c\n\r\t\0\u{9f}中\u{10ffff}".repeat(2048);
    let data = format!(r#"[{{"{encoded}":"{encoded}"}}]"#);
    let mut input = Counted {
        inner: BufReader::with_capacity(4096, data.as_bytes()),
        calls: 0,
    };
    let report = limited(1, text.len(), text.len())
        .import("json", &mut input, None, |names, row| {
            assert_eq!(names, [text.as_str()]);
            assert_eq!(row[0].as_deref(), Some(text.as_str()));
            Ok(())
        })
        .unwrap();
    assert_eq!(report.rows, 1);
    assert!(input.calls < 2048, "{} calls to fill_buf", input.calls);
}

#[test]
fn wide_duplicate_headers_and_short_cells_are_written_in_chunks() {
    let names: Vec<_> = ["", "\0", "🙂", "\\"].into_iter()
        .cycle().take(8192).map(str::to_owned).collect();
    let row: Row = [None, Some(""), Some("\u{85}"), Some("-0")].into_iter()
        .cycle().take(8192).map(|cell| cell.map(str::to_owned)).collect();
    let registry = limited(names.len(), 4, 6 * 2048);
    let mut out = Counted { inner: Vec::new(), calls: 0 };
    let count = registry
        .export("json", &ExportOptions::new(&names), [&row], &mut out)
        .unwrap();
    assert_eq!(count, 1);
    let mut input = out.inner.as_slice();
    let len = input.len();
    let report = registry
        .import_text_with_limits(
            "json", &mut input, None, len as u64, len - 1,
            |columns, cells| {
                assert_eq!(columns, names);
                assert_eq!(cells, row);
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(report.rows, 1);
    assert!(input.is_empty());
    assert!(out.calls < 32, "{} writes", out.calls);
}

#[test]
fn checked_empty_document_differs_from_an_unread_or_truncated_empty_array() {
    let registry = limited(0, 0, 0);
    for (prefix, at) in [("", "line 1, column 1"), ("\u{feff} \r\n\t", "line 2, column 2")] {
        for limit in [None, Some(0)] {
            let len = prefix.len();
            for tail in ["", "[]"] {
                let data = format!("{prefix}{tail}");
                let mut input = data.as_bytes();
                let err = registry.import_text_with_limits(
                    "json", &mut input, limit, len as u64, len, |_, _| panic!("unexpected row"),
                ).unwrap_err();
                let expected = if tail.is_empty() {
                    format!("unexpected end of JSON at {at}")
                } else {
                    format!("input byte limit {len} exceeded at input byte {}", len + 1)
                };
                assert_eq!(err.kind(), ErrorKind::InvalidData);
                assert_eq!(err.to_string(), expected);
                assert_eq!(input, tail.as_bytes());
            }
        }
    }
    let mut input = b"[]".as_slice();
    let report = registry.import_text_with_limits(
        "json", &mut input, Some(0), 1, 1, |_, _| panic!("unexpected row"),
    ).unwrap();
    assert!(report.columns.is_empty());
    assert_eq!(report.rows, 0);
    assert_eq!(input, b"]");
    for (data, reason) in [
        ("[", "unexpected end of JSON at line 1, column 2"),
        ("[]", "input byte limit 1 exceeded at input byte 2"),
    ] {
        let mut input = data.as_bytes();
        let err = registry.import_text_with_limits(
            "json", &mut input, None, 1, 1, |_, _| panic!("unexpected row"),
        ).unwrap_err();
        assert_eq!(err.to_string(), reason);
        assert_eq!(input, &data.as_bytes()[1..]);
    }
}

#[test]
fn every_cut_in_a_surrogate_pair_after_dense_escapes_preserves_error_precedence() {
    let first = "[{\"v\":null},\r\n";
    let line = format!(r#"{{"v":"{}"#, r"\t\u0000".repeat(1024));
    let pair = r"\uDBFF\uDFFF";
    let data = format!(r#"{first}{line}{pair}"}}]"#);
    let registry = limited(1, 2052, 2051);
    for n in 0..=pair.len() {
        let width = line.len() + n;
        let end = first.len() + width;
        let decoded = format!(
            "JSON record byte limit exceeded at line 2, column {}, row 2", line.len() + 1
        );
        let mut cut = &data.as_bytes()[..end];
        let error = rejected(&registry, &mut cut, 1);
        if n < pair.len() {
            assert_eq!(
                error,
                format!("unexpected end of JSON at line 2, column {}, row 2", width + 1)
            );
        } else {
            assert_eq!(error, decoded);
        }
        assert!(cut.is_empty());
        for (total, physical, kind, max) in [
            (end, data.len(), "input", end),
            (data.len(), width, "physical line", width),
        ] {
            let mut input = data.as_bytes();
            let mut seen = 0;
            let err = registry.import_text_with_limits(
                "json", &mut input, None, total as u64, physical, |_, _| {
                    seen += 1;
                    Ok(())
                },
            ).unwrap_err();
            assert_eq!(seen, 1);
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            if n < pair.len() {
                assert_eq!(
                    err.to_string(),
                    format!("{kind} byte limit {max} exceeded at input byte {}", end + 1)
                );
            } else {
                assert_eq!(err.to_string(), decoded);
            }
            assert_eq!(input, &data.as_bytes()[end..]);
        }
    }
}

#[test]
fn a_local_chunk_end_cannot_mask_a_reader_failure_at_the_next_escape_byte() {
    struct Failed;
    impl Read for Failed {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::new(ErrorKind::UnexpectedEof, "synthetic read failure"))
        }
    }

    let pair = r"\ud800\udc00";
    let encoded = format!(r"{}\t", r"\u0000".repeat(1363));
    assert_eq!(encoded.len() + pair.len(), 8192);
    let prefix = format!(r#"[{{"v":"{encoded}"#);
    for n in 0..=pair.len() {
        let data = format!("{prefix}{}", &pair[..n]);
        // The final pair brings the decoded size to 1368. Only a complete
        // excess scalar can stop the parser before the failed read.
        for limit in [1367, 1368, 1369] {
            let mut input = BufReader::with_capacity(data.len(), data.as_bytes().chain(Failed));
            let err = limited(1, limit, limit)
                .import("json", &mut input, None, |_, _| panic!("unexpected row"))
                .unwrap_err();
            if n == pair.len() && limit == 1367 {
                assert_eq!(err.kind(), ErrorKind::InvalidData);
                assert_eq!(err.to_string(), format!(
                    "JSON value byte limit exceeded at line 1, column {}, row 1", prefix.len() + 1
                ));
            } else {
                assert_eq!(err.kind(), ErrorKind::UnexpectedEof);
                assert_eq!(err.to_string(), "synthetic read failure");
            }
        }
    }
}

#[test]
fn bad_escapes_commit_the_same_prefix_in_a_slice_and_across_refills() {
    let prefix = "{\"columns\":[\"\"],\"rows\":[[null],\n";
    let line = format!(r#"["{}"#, r"\u009f\t".repeat(32));
    let registry = limited(1, 96, 96);
    for (consumed, rest, offset, reason) in [
        (r"\q", "tail", 1, "invalid JSON escape"),
        (r"\u0X", "tail", 3, "invalid JSON Unicode escape"),
        (r"\udd", "00tail", 1, "invalid JSON Unicode"),
        (r"\uD800", "Xtail", 6, "missing JSON low surrogate"),
        (r"\uD800\", "Xtail", 7, "missing JSON low surrogate"),
        (r"\uD800\uDb", "00tail", 8, "invalid JSON low surrogate"),
        (r"\uD800\uDfff", "tail", 0, "JSON value byte limit exceeded"),
        ("\0", "tail", 0, "unescaped control in JSON string"),
    ] {
        // The suffix also makes the failing escape eligible for the slice decoder.
        let tail = format!("{rest}{}", "z".repeat(20));
        let data = format!("{prefix}{line}{consumed}{tail}");
        for capacity in [1, 11, 12, 13, data.len()] {
            let mut input = BufReader::with_capacity(capacity, data.as_bytes());
            assert_eq!(
                rejected(&registry, &mut input, 1),
                format!("{reason} at line 2, column {}, row 2", line.len() + offset + 1)
            );
            let mut unread = String::new();
            input.read_to_string(&mut unread).unwrap();
            assert_eq!(unread, tail);
        }
    }
}

#[test]
fn duplicate_escaped_keys_require_the_closing_quote_even_when_budgets_are_full() {
    let first = r"\b\u007f\udbff\udfff".repeat(512);
    let second = r"\u0008\u007F\uDBFF\uDFFF".repeat(512);
    let prefix = format!("[{{\"{first}\":null,\r\n  \"{second}");
    let data = format!(r#"{prefix}":unread"#);
    let registry = limited(2, 3072, 6144);
    let mut cut = prefix.as_bytes();
    assert_eq!(
        rejected(&registry, &mut cut, 0),
        format!("unexpected end of JSON at line 2, column {}, row 1", second.len() + 4)
    );
    for (record, raw, reason, rest) in [
        (6143, prefix.len(), format!(
            "JSON record byte limit exceeded at line 2, column {}, row 1", second.len() - 12 + 4
        ), r#"":unread"#),
        (6144, prefix.len(), format!(
            "input byte limit {} exceeded at input byte {}", prefix.len(), prefix.len() + 1
        ), r#"":unread"#),
        (6144, prefix.len() + 1, "duplicate JSON key at line 2, column 3, row 1".into(), ":unread"),
    ] {
        let mut input = data.as_bytes();
        let err = limited(2, 3072, record).import_text_with_limits(
            "json", &mut input, None, raw as u64, data.len(), |_, _| panic!("unexpected row"),
        ).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
        assert_eq!(err.to_string(), reason);
        assert_eq!(input, rest.as_bytes());
    }
}

#[test]
fn bare_and_escaped_exponents_have_the_same_cost_but_different_stop_positions() {
    let bare = format!("-0.00E-{}7", "0".repeat(2048));
    let escaped = format!(r#""-0.00E-{}\u0037""#, r"\u0030".repeat(2048));
    let len = bare.len();
    let registry = limited(2, len, 2 * len);
    let smaller = limited(2, len, 2 * len - 1);
    let header = r#"{"columns":["n","n"],"rows":[["#;
    for (first, second, final_bytes, tail) in [
        (bare.as_str(), escaped.as_str(), 6, r#"" ]]}"#),
        (escaped.as_str(), bare.as_str(), 1, " ]]}"),
    ] {
        let data = format!("{header}{first},{second} ]]}}");
        let end = data.len() - tail.len();
        let start = end - final_bytes;
        let mut out = Vec::new();
        let report = registry.import("json", &mut data.as_bytes(), None, |names, row| {
            assert_eq!(names, ["n", "n"]);
            assert_eq!(row[0].as_deref(), Some(bare.as_str()));
            assert_eq!(row[1], row[0]);
            registry.export("json", &ExportOptions::new(names), [&row], &mut out)?;
            let mut partial = Vec::new();
            let err = smaller.export("json", &ExportOptions::new(names), [row], &mut partial)
                .unwrap_err();
            assert_eq!(err.to_string(), "JSON record byte limit exceeded");
            assert_eq!(partial, &header.as_bytes()[..header.len() - 1]);
            Ok(())
        }).unwrap();
        assert_eq!(report.rows, 1);
        assert_eq!(out, format!("{header}\"{bare}\",\"{bare}\"]]}}\n").as_bytes());

        // A bare excess digit stays unread. An escape must be decoded before
        // its size is known, so its complete spelling is consumed on overflow.
        for raw in start..=end {
            let mut input = data.as_bytes();
            let err = smaller.import_text_with_limits(
                "json", &mut input, None, raw as u64, data.len(), |_, _| panic!("unexpected row"),
            ).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            if raw < end {
                assert_eq!(err.to_string(), format!(
                    "input byte limit {raw} exceeded at input byte {}", raw + 1
                ));
                assert_eq!(input, &data.as_bytes()[raw..]);
            } else {
                assert_eq!(err.to_string(), format!(
                    "JSON record byte limit exceeded at line 1, column {}, row 1", start + 1
                ));
                let stop = if final_bytes == 1 { start } else { end };
                assert_eq!(input, &data.as_bytes()[stop..]);
            }
        }
    }
}

#[test]
fn a_full_output_chunk_still_needs_the_closing_bracket() {
    // Opening bracket, opening quote, 8183 bytes, \u0000 and closing quote.
    let name = format!("{}\0", "a".repeat(8183));
    let names = [name];
    let registry = limited(1, 8184, 8184);
    let mut out = Counted { inner: Vec::new(), calls: 0 };
    registry.export("json", &ExportOptions::new(&names), [[None]], &mut out).unwrap();
    let expected = format!("{{\"columns\":[\"{}\\u0000\"],\"rows\":[[null]]}}\n", "a".repeat(8183));
    assert_eq!(out.inner, expected.as_bytes());
}

#[test]
fn interrupted_wide_row_keeps_only_the_complete_previous_row_on_reimport() {
    let names = vec![String::new(); 2048];
    let registry = limited(names.len(), 4, 6 * 1024);
    let nulls = vec![None; names.len()];
    let cells: Row = ["🙂", "\u{85}"].into_iter()
        .cycle().take(names.len()).map(|s| Some(s.to_owned())).collect();
    let prefix = format!(
        "{{\"columns\":[{}],\"rows\":[[{}],",
        vec!["\"\""; names.len()].join(","),
        vec!["null"; names.len()].join(",")
    );
    let second = format!(r#"[{}]"#, vec![r#""🙂","\u0085""#; 1024].join(","));
    let expected = format!("{prefix}{second}");
    for n in [0, 3, 12, 8191, 8192, 8193, second.len() - 1] {
        let mut bytes = vec![0; prefix.len() + n];
        let rows = [&nulls, &cells].into_iter().chain(std::iter::from_fn(|| {
            panic!("polled a row after short write")
        }));
        let err = registry.export(
            "json", &ExportOptions::new(&names), rows, &mut bytes.as_mut_slice(),
        ).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::WriteZero);
        assert_eq!(bytes, &expected.as_bytes()[..bytes.len()]);
        let error = rejected(&registry, &mut bytes.as_slice(), 1);
        assert_eq!(error, format!(
            "unexpected end of JSON at line 1, column {}, row 2", bytes.len() + 1
        ));
    }
}
