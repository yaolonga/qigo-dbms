use db_io::{Csv, ImportSink, Importer, Registry, Sql, Xml};
use std::io::{self, BufRead, BufReader, ErrorKind, Read};

fn registry() -> Registry {
    let mut registry = Registry::default();
    registry.register_importer("sql", Sql::Standard);
    registry.register_importer("xml", Xml);
    registry
}

fn rejected(
    format: &str,
    input: &mut dyn BufRead,
    total: u64,
    line: usize,
    delivered: usize,
    reason: &str,
) -> String {
    let mut count = 0;
    let err = registry()
        .import_text_with_limits(format, input, None, total, line, |_, _| {
            count += 1;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(count, delivered, "{format}: {err}");
    assert_eq!(err.kind(), ErrorKind::InvalidData, "{format}: {err}");
    assert!(err.to_string().contains(reason), "{format}: {err}");
    err.to_string()
}

#[test]
fn empty_and_bom_only_follow_each_format_even_at_exact_limits() {
    let registry = registry();
    for data in [b"".as_slice(), b"\xef\xbb\xbf"] {
        for format in ["csv", "sql", "json", "xml"] {
            let result = registry.import_text_with_limits(
                format, &mut &data[..], None, data.len() as u64, data.len(),
                |_, _| panic!("unexpected row"),
            );
            if matches!(format, "csv" | "sql") {
                let report = result.unwrap();
                assert!(report.columns.is_empty());
                assert_eq!(report.rows, 0);
            } else {
                assert_eq!(result.unwrap_err().kind(), ErrorKind::InvalidData);
            }
        }
    }
}

#[test]
fn every_split_preserves_bom_lookalikes_and_embedded_feff() {
    let registry = registry();
    for header in ["\u{fefe}", "Ａ", "abc\u{feff}", "\u{feff}名"] {
        let data = format!("{header}\r\né\u{feff}🙂");
        let total = data.len() as u64;
        for split in 0..=data.len() {
            let (a, b) = data.as_bytes().split_at(split);
            let report = registry
                .import_text_with_limits(" .CSV ", &mut a.chain(b), None, total, 9, |_, row| {
                    assert_eq!(row, [Some("é\u{feff}🙂".into())]);
                    Ok(())
                })
                .unwrap();
            assert_eq!(report.columns, [header.trim_start_matches('\u{feff}')]);
            assert_eq!(report.rows, 1);
        }
    }
}

#[test]
fn all_text_formats_accept_split_utf8_and_reject_invalid_cell_bytes() {
    let registry = registry();
    for (format, prefix, suffix) in [
        ("csv", "x\n\"", "\""),
        ("json", r#"[{"x":""#, r#""}]"#),
        ("sql", "INSERT INTO t (x) VALUES ('", "');"),
        ("xml", "<rows><row x='", "'/></rows>"),
    ] {
        let start = format!("\u{feff}{prefix}");
        let value = "\u{a0}字🙂\u{10ffff}";
        let text = format!("{start}{value}{suffix}");
        let mut input = BufReader::with_capacity(1, text.as_bytes());
        let report = registry
            .import_text_with_limits(format, &mut input, None, text.len() as u64, 128, |_, row| {
                assert_eq!(row[0].as_deref(), Some(value));
                Ok(())
            })
            .unwrap();
        assert_eq!(report.rows, 1);
        assert_eq!(report.columns, ["x"]);
        for (bytes, reason) in [
            (b"\0".as_slice(), "NUL"),
            (b"\x1b", "control character"),
            (b"\xf0\x9f", "truncated UTF-8"),
            (b"\xed\xa0\x80", "invalid UTF-8"),
        ] {
            let data = [start.as_bytes(), bytes].concat();
            let mut input = BufReader::with_capacity(1, data.as_slice());
            rejected(format, &mut input, 128, 128, 0, reason);
        }
    }
}

#[test]
fn repeated_truncated_and_foreign_boms_are_not_silently_removed() {
    for (bytes, reason) in [
        (b"\xef".as_slice(), "truncated UTF-8"),
        (b"\xef\xbb", "truncated UTF-8"),
        (b"\xef\xbbX", "invalid UTF-8"),
        (b"\xef\xbb\xbf\xef\xbb\xbfid", "duplicate UTF-8 BOM"),
        (b"\xff\xfeh\0", "invalid UTF-8"),
        (b"\xfe\xff\0h", "invalid UTF-8"),
        (b"\0\0\xfe\xff", "NUL"),
        (b"\xff\xfe\0\0", "invalid UTF-8"),
    ] {
        for capacity in [1, 2, 3, 64] {
            let mut input = BufReader::with_capacity(capacity, bytes);
            rejected("csv", &mut input, 64, 64, 0, reason);
        }
    }
}

#[test]
fn every_incomplete_scalar_at_eof_fails_before_its_row() {
    for scalar in ["é", "字", "🙂", "\u{10ffff}"] {
        for cut in 1..scalar.len() {
            let bytes = [b"x\nok\n".as_slice(), &scalar.as_bytes()[..cut]].concat();
            for capacity in [1, 2, 64] {
                let mut input = BufReader::with_capacity(capacity, bytes.as_slice());
                let err = rejected("csv", &mut input, bytes.len() as u64, 8, 1, "truncated UTF-8");
                assert!(err.ends_with(&format!("byte {}", bytes.len() + 1)), "{err}");
            }
        }
    }
}

#[test]
fn invalid_scalars_cannot_cross_a_delimiter_or_be_replaced() {
    for bad in [
        b"\x80".as_slice(), b"\xc0\x80", b"\xe0\x80\x80", b"\xed\xa0\x80",
        b"\xf4\x90\x80\x80", b"\xf5", b"\xe2\n", b"\xe2\x82\r", b"\xf0\x90,",
    ] {
        let data = [b"h\nok\nsample".as_slice(), bad, b"\n"].concat();
        let mut input = BufReader::with_capacity(1, data.as_slice());
        let err = rejected("csv", &mut input, 64, 64, 1, "invalid UTF-8");
        assert!(!err.contains("sample"));
    }
}

#[test]
fn raw_controls_are_rejected_except_for_tab_cr_and_lf() {
    for code in (0u8..32).chain(127..=159) {
        if matches!(code, b'\t' | b'\r' | b'\n') {
            continue;
        }
        let text = format!("x\n\"sample{}\"\n", char::from(code));
        let reason = if code == 0 { "NUL" } else { "control character" };
        for capacity in [1, 64] {
            let mut input = BufReader::with_capacity(capacity, text.as_bytes());
            let err = rejected("csv", &mut input, 64, 64, 0, reason);
            assert!(!err.contains("sample"));
        }
    }
    let mut input = &b"h\r\n\"\t\r\nx\ry\n\"\n"[..];
    let report = registry()
        .import_text_with_limits("csv", &mut input, None, 32, 2, |_, row| {
            assert_eq!(row, [Some("\t\r\nx\ry\n".into())]);
            Ok(())
        })
        .unwrap();
    assert_eq!(report.rows, 1);
}

#[test]
fn raw_checks_do_not_change_escaped_values_or_ordinary_import() {
    let registry = registry();
    let mut json = &br#"[{"v":"\u0000\u001b\u0085"}]"#[..];
    let report = registry
        .import_text_with_limits("json", &mut json, None, 64, 64, |_, row| {
            assert_eq!(row, [Some("\0\u{1b}\u{85}".into())]);
            Ok(())
        })
        .unwrap();
    assert_eq!(report.rows, 1);
    let mut csv = "\u{feff}\u{feff}v\n\0\u{1b}".as_bytes();
    let report = registry.import("csv", &mut csv, None, |_, row| {
        assert_eq!(row, [Some("\0\u{1b}".into())]);
        Ok(())
    }).unwrap();
    assert_eq!(report.columns, ["\u{feff}v"]);
    assert_eq!(report.rows, 1);
}

#[test]
fn total_includes_bom_and_line_endings_and_leaves_first_excess_byte() {
    let data = "\u{feff}名\r\n值".as_bytes();
    for max in 0..data.len() {
        let mut input = data;
        let err = rejected("csv", &mut input, max as u64, 6, 0, "input byte limit");
        assert_eq!(err, format!("input byte limit {max} exceeded at input byte {}", max + 1));
        assert_eq!(input, &data[max..]);
    }
    let report = registry()
        .import_text_with_limits("csv", &mut &data[..], None, data.len() as u64, 6, |_, row| {
            assert_eq!(row, [Some("值".into())]);
            Ok(())
        })
        .unwrap();
    assert_eq!(report.columns, ["名"]);
    assert_eq!(report.rows, 1);
    let mut input = data;
    rejected("csv", &mut input, 64, 5, 0, "physical line byte limit");
    assert_eq!(input, &data[5..]);
}

#[test]
fn physical_line_limits_reset_on_cr_lf_and_crlf_inside_quoted_fields() {
    for ending in ["\r", "\n", "\r\n"] {
        let value = format!("ab{ending}名{ending}xy");
        let text = format!("h{ending}\"{value}\"");
        for capacity in [1, 2, 64] {
            let mut input = BufReader::with_capacity(capacity, text.as_bytes());
            let report = registry()
                .import_text_with_limits("csv", &mut input, None, u64::MAX, 3, |_, row| {
                    assert_eq!(row[0].as_deref(), Some(value.as_str()));
                    Ok(())
                })
                .unwrap();
            assert_eq!(report.rows, 1);
        }
        let bad = text.replace('名', "名!");
        let mut input = bad.as_bytes();
        rejected("csv", &mut input, 64, 3, 0, "physical line byte limit");
        assert_eq!(input, format!("!{ending}xy\"").as_bytes());
    }
}

#[test]
fn zero_line_budget_accepts_only_empty_physical_lines() {
    let mut input = &b"\r\n\n\r"[..];
    let report = registry()
        .import_text_with_limits("csv", &mut input, None, 4, 0, |_, row| {
            assert_eq!(row, [None]);
            Ok(())
        })
        .unwrap();
    assert_eq!(report.columns, [""]);
    assert_eq!(report.rows, 2);
    let mut input = &b"\n\nx"[..];
    rejected("csv", &mut input, 3, 0, 1, "physical line byte limit");
    assert_eq!(input, b"x");
}

#[test]
fn long_unterminated_line_stops_without_reading_the_whole_stream() {
    const MAX: usize = 1024 * 1024;
    let prefix = &b"h\n"[..];
    let mut exact = BufReader::new(prefix.chain(io::repeat(b'x').take(MAX as u64)));
    let report = registry()
        .import_text_with_limits("csv", &mut exact, None, u64::MAX, MAX, |_, row| {
            assert_eq!(row[0].as_ref().unwrap().len(), MAX);
            Ok(())
        })
        .unwrap();
    assert_eq!(report.rows, 1);

    // No newline or EOF follows. A one-byte overrun must suffice to reject it.
    let mut input = BufReader::with_capacity(4093, prefix.chain(io::repeat(b'x')));
    let err = rejected("csv", &mut input, u64::MAX, MAX, 0, "physical line byte limit");
    assert_eq!(err, format!("physical line byte limit {MAX} exceeded at input byte {}", MAX + 3));
    assert_eq!(input.fill_buf().unwrap().first(), Some(&b'x'));
}

#[test]
fn raw_limits_also_cover_format_whitespace_and_comments() {
    for (format, text) in [
        ("json", "[]   "),
        ("sql", "-- abc"),
        ("xml", "<rows/>   "),
    ] {
        let max = text.len();
        let report = registry()
            .import_text_with_limits(format, &mut text.as_bytes(), None, max as u64, max, |_, _| {
                panic!("unexpected row")
            })
            .unwrap();
        assert_eq!(report.rows, 0);
        for (total, line, reason) in [
            (max as u64, max - 1, "physical line byte limit"),
            (max as u64 - 1, max, "input byte limit"),
        ] {
            let mut input = text.as_bytes();
            rejected(format, &mut input, total, line, 0, reason);
            assert_eq!(input, &text.as_bytes()[max - 1..]);
        }
    }
}

#[test]
fn format_record_budget_still_applies_across_physical_lines() {
    let mut registry = Registry::empty();
    registry.register_importer("csv", Csv::with_limits(1, 4));
    let mut input = &b"h\n\"a\nb\""[..];
    let err = registry
        .import_text_with_limits("csv", &mut input, None, 7, 2, |_, _| panic!("bad row"))
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidData);
    assert!(err.to_string().contains("record exceeds 4 bytes"), "{err}");
}

#[test]
fn row_limits_stop_before_bad_suffixes_in_one_large_buffer() {
    for (format, prefix, rows) in [
        ("csv", "x\r\n", 0),
        ("csv", "x\n\"a\nb\"\n", 1),
        ("json", "[", 0),
        ("json", r#"[{"x":1}"#, 1),
        ("sql", "INSERT INTO t VALUES (1)", 1),
        ("xml", "<rows>", 0),
        ("xml", "<rows><row x='1'/>", 1),
    ] {
        let suffix = b"\0\xffnever read";
        let data = [prefix.as_bytes(), suffix].concat();
        for total in [prefix.len() as u64, u64::MAX] {
            let mut input = data.as_slice();
            let report = registry()
                .import_text_with_limits(format, &mut input, Some(rows), total, usize::MAX, |_, _| {
                    Ok(())
                })
                .unwrap();
            assert_eq!(report.rows, rows, "{format}");
            assert_eq!(input, suffix);
        }
        rejected(format, &mut data.as_slice(), u64::MAX, usize::MAX, rows, "NUL");
    }
}

#[test]
fn lookahead_counts_once_and_cannot_consume_a_byte_over_the_limit() {
    for (format, prefix) in [("csv", "x\r"), ("sql", "INSERT INTO t (x) VALUES")] {
        let text = format!("{prefix} more");
        let max = prefix.len() as u64;
        let mut input = text.as_bytes();
        let err = registry()
            .import_text_with_limits(format, &mut input, Some(0), max, 64, |_, _| panic!())
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
        assert!(err.to_string().contains("input byte limit"));
        assert_eq!(input, b" more");
        let mut input = text.as_bytes();
        let report = registry()
            .import_text_with_limits(format, &mut input, Some(0), max + 1, 64, |_, _| panic!())
            .unwrap();
        assert_eq!(report.columns, ["x"]);
        assert_eq!(report.rows, 0);
        assert_eq!(input, b" more");
    }
}

#[test]
fn callback_errors_win_over_later_errors_in_the_same_buffer() {
    for (format, prefix) in [
        ("csv", "x\n1\n"),
        ("json", r#"[{"x":1}"#),
        ("sql", "INSERT INTO t VALUES (1)"),
        ("xml", "<rows><row x='1'/>"),
    ] {
        let bytes = [prefix.as_bytes(), b"\xff"].concat();
        let mut input = bytes.as_slice();
        let err = registry()
            .import_text_with_limits(format, &mut input, None, 64, 64, |_, _| {
                Err(io::Error::new(ErrorKind::InvalidData, "callback stopped"))
            })
            .unwrap_err();
        assert_eq!(err.to_string(), "callback stopped");
        assert_eq!(input, b"\xff");
    }
}

struct Broken;

impl Read for Broken {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::new(ErrorKind::UnexpectedEof, "source failed"))
    }
}

#[test]
fn transport_errors_survive_bom_and_scalar_splits_and_exact_total() {
    for bytes in [b"".as_slice(), b"\xef", b"\xef\xbb", b"h\nok\n", b"h\nok\n\xf0\x90"] {
        let mut input = BufReader::with_capacity(1, bytes.chain(Broken));
        let mut calls = 0;
        let err = registry()
            .import_text_with_limits("csv", &mut input, None, bytes.len() as u64, 16, |_, _| {
                calls += 1;
                Ok(())
            })
            .unwrap_err();
        assert_eq!(calls, usize::from(bytes.starts_with(b"h")));
        assert_eq!(err.kind(), ErrorKind::UnexpectedEof);
        assert_eq!(err.to_string(), "source failed");
    }
}

#[test]
fn unregistered_formats_never_poll_the_source() {
    for format in ["sql", "xml", "unknown"] {
        let mut input = BufReader::new(Broken);
        let err = Registry::default()
            .import_text_with_limits(format, &mut input, None, 0, 0, |_, _| panic!())
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Unsupported);
    }
}

// Exercise both Read and BufRead through the unchanged public trait.
struct SingleValue;

impl Importer for SingleValue {
    fn import(&self, input: &mut dyn BufRead, sink: &mut ImportSink<'_>) -> io::Result<()> {
        sink.set_columns(vec!["value".into()])?;
        if sink.is_full() {
            return Ok(());
        }
        assert_eq!(input.read(&mut [])?, 0);
        assert_eq!(input.fill_buf()?.first(), Some(&b'a'));
        assert_eq!(input.fill_buf()?.first(), Some(&b'a'));
        input.consume(1);
        let mut value = String::new();
        input.read_to_string(&mut value)?;
        sink.push(vec![Some(value)])
    }
}

#[test]
fn custom_importer_cannot_bypass_checks_by_switching_to_read() {
    let mut registry = Registry::empty();
    registry.register_importer("text", SingleValue);
    let data = format!("a{}🙂", "b".repeat(8190));
    let total = data.len() as u64;
    for capacity in [1, 32_768] {
        let mut input = BufReader::with_capacity(capacity, data.as_bytes());
        let report = registry
            .import_text_with_limits("text", &mut input, None, total, data.len(), |_, row| {
                assert_eq!(row[0].as_deref(), Some(&data[1..]));
                Ok(())
            })
            .unwrap();
        assert_eq!(report.rows, 1);
    }
    for (data, reason) in [
        (b"abc\0".as_slice(), "NUL"),
        (b"abc\xf0", "truncated UTF-8"),
        (b"abcde", "physical line byte limit"),
    ] {
        let err = registry
            .import_text_with_limits("text", &mut &data[..], None, 64, 4, |_, _| panic!())
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
        assert!(err.to_string().contains(reason), "{err}");
    }
}
