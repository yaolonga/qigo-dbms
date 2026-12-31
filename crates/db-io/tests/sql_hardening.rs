use db_io::{Cell, ExportOptions, Exporter, Registry, Row, Sql, SqlOptions, SqlType};
use std::io::{self, BufReader, ErrorKind, Read, Write};

const DIALECTS: [Sql; 4] = [Sql::Standard, Sql::Sqlite, Sql::Mysql, Sql::Postgres];

fn text(s: &str) -> Cell {
    Some(s.to_owned())
}

fn registry(dialect: Sql) -> Registry {
    let mut registry = Registry::empty();
    registry.register_importer("sql", dialect);
    registry.register_exporter("sql", dialect);
    registry.register_exporter("batch", dialect.batched(2).unwrap());
    registry
}

fn options<'a>(columns: &'a [String], types: &'a [SqlType]) -> ExportOptions<'a> {
    let mut options = ExportOptions::new(columns);
    options.sql = Some(SqlOptions { schema: "", table: "t", types });
    options
}

fn decode(dialect: Sql, script: &[u8], capacity: usize) -> (Vec<String>, Vec<Row>) {
    let mut rows = Vec::new();
    let mut input = BufReader::with_capacity(capacity, script);
    let report = registry(dialect).import("sql", &mut input, None, |_, row| {
        rows.push(row);
        Ok(())
    }).unwrap();
    assert_eq!(report.rows, rows.len());
    (report.columns, rows)
}

fn reject(dialect: Sql, script: &[u8], delivered: usize) -> io::Error {
    let mut input = BufReader::with_capacity(1, script);
    let mut count = 0;
    let error = registry(dialect).import("sql", &mut input, None, |_, _| {
        count += 1;
        Ok(())
    }).expect_err("invalid SQL was accepted");
    assert_eq!(count, delivered, "{dialect:?} {script:?}");
    assert_eq!(error.kind(), ErrorKind::InvalidData, "{dialect:?} {script:?}");
    error
}

#[test]
fn direct_row_writes_reject_both_width_mismatches_before_the_batch_separator() {
    let columns = ["a".into(), "b".into()];
    let options = options(&columns, &[SqlType::Number, SqlType::Text]);
    for dialect in DIALECTS {
        let batch = dialect.batched(2).unwrap();
        for writer in [&dialect as &dyn Exporter, &batch] {
            let mut out = Vec::new();
            writer.begin(&options, &mut out).unwrap();
            writer.write_row(&options, 0, &[text("1"), None], &mut out).unwrap();
            let prefix = out.clone();
            for row in [vec![], vec![None], vec![None, None, None]] {
                let error = writer.write_row(&options, 1, &row, &mut out).unwrap_err();
                assert_eq!(error.kind(), ErrorKind::InvalidData);
                assert_eq!(out, prefix);
            }
            let mut wrong_types = options;
            wrong_types.sql.as_mut().unwrap().types = &[SqlType::Text];
            let error = writer.write_row(&wrong_types, 1, &[None, None], &mut out).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidInput);
            assert_eq!(out, prefix);
        }
    }
}

#[test]
fn mysql_double_dash_requires_whitespace_even_at_end_of_input() {
    reject(Sql::Mysql, b"--", 0);
    reject(Sql::Mysql, b"INSERT INTO t VALUES (1);--", 1);
    for trailing in ["-- ", "--\t", "--\r\n", "#", "/*M ordinary */"] {
        let script = format!("INSERT INTO t VALUES (1);{trailing}");
        assert_eq!(decode(Sql::Mysql, script.as_bytes(), 1).1, [vec![text("1")]]);
    }
    for dialect in [Sql::Standard, Sql::Postgres, Sql::Sqlite] {
        assert_eq!(decode(dialect, b"--", 1).1.len(), 0);
    }
}

#[test]
fn executable_comment_markers_cannot_hide_statements() {
    for dialect in DIALECTS {
        for marker in ["/*!", "/*M!"] {
            let comment = format!("{marker}100100 INSERT INTO t VALUES (2) */");
            reject(dialect, comment.as_bytes(), 0);
            let script = format!("INSERT INTO t VALUES (1); {comment}");
            reject(dialect, script.as_bytes(), 1);
            let quoted = format!("INSERT INTO t VALUES ('{comment}')");
            assert_eq!(decode(dialect, quoted.as_bytes(), 1).1, [vec![Some(comment)]]);
        }
    }
}

struct ReaderFailure;

impl Read for ReaderFailure {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::new(ErrorKind::UnexpectedEof, "source ended early"))
    }
}

#[test]
fn real_read_errors_during_bom_probe_and_inside_tokens_are_preserved() {
    for prefix in [
        b"".as_slice(), b"\xef", b"\xef\xbb", b"/*", b"-- \xf0",
        b"INSERT INTO t VALUES ('abc", b"INSERT INTO t VALUES (1e+",
    ] {
        let mut input = BufReader::with_capacity(1, prefix.chain(ReaderFailure));
        let err = registry(Sql::Standard).import("sql", &mut input, None, |_, _| panic!())
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::UnexpectedEof, "{prefix:?}");
        assert_eq!(err.to_string(), "source ended early");
        if !prefix.is_empty() {
            reject(Sql::Standard, prefix, 0);
        }
    }
}

#[derive(Default)]
struct Writes {
    largest: usize,
    total: usize,
}

impl Write for Writes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.largest = self.largest.max(bytes.len());
        self.total += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        panic!("caller owns flush")
    }
}

#[test]
fn expanded_text_is_written_in_chunks_after_the_whole_row_is_validated() {
    let columns = ["a".into(), "b".into()];
    let options = options(&columns, &[SqlType::Text, SqlType::Number]);
    let mut row = [Some("'\n".repeat(65_536)), None];
    for dialect in DIALECTS {
        let mut writer = Writes::default();
        row[1] = text("1e+");
        let err = dialect.write_row(&options, 0, &row, &mut writer).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
        assert_eq!(writer.total, 0);
        row[1] = text("-0");
        dialect.write_row(&options, 0, &row, &mut writer).unwrap();
        assert!(writer.total > 131_072);
        assert!(writer.largest <= 8192, "{dialect:?} {}", writer.largest);
    }
}

#[test]
fn truncating_a_second_tuple_or_statement_never_delivers_an_incomplete_row() {
    use SqlType::*;
    let columns = ["列🙂", "数量", "标记", "未知"].map(String::from);
    let options = options(&columns, &[Text, Number, Boolean, Text]);
    let rows = [
        [text("ok"), text("0"), text("true"), None],
        [text("多'\\\r\n\u{10ffff}"), text("-0.0100e-005"), text("false"), None],
    ];
    for dialect in DIALECTS {
        for format in ["sql", "batch"] {
            let mut script = Vec::new();
            registry(dialect).export(format, &options, &rows, &mut script).unwrap();
            let complete = script.strip_suffix(b";\n").unwrap();
            // A complete first INSERT and optional semicolon are valid on their own.
            let start = if format == "sql" {
                complete.iter().position(|&b| b == b'\n').unwrap() + 1
            } else {
                complete.windows(3).position(|s| s == b"),\n").unwrap() + 1
            };
            assert_eq!(decode(dialect, &complete[..start], 1).1, [rows[0].clone()]);
            for end in start + 1..complete.len() {
                reject(dialect, &complete[..end], 1);
            }
            assert_eq!(decode(dialect, complete, 1).1, rows);
        }
    }
}

#[test]
fn truncated_comments_quotes_keywords_and_utf8_report_physical_byte_offsets() {
    let prefix = "\u{feff}-- 多行🙂\r\nINSERT INTO t VALUES (1); ";
    for suffix in [
        "/*未完", "/*末尾*", "-- 🙂", "INS", "INSERT INTO \"t\"\"",
        "INSERT INTO t VALUES ", "INSERT INTO t VALUES ('x''",
        "INSERT INTO t VALUES (NUL", "INSERT INTO t VALUES (tr",
        "INSERT INTO t VALUES (false", "INSERT INTO t VALUES (1), /*ok*/",
        "INSERT INTO t VALUES (-", "INSERT INTO t VALUES (1.", "INSERT INTO t VALUES (-0.01E-",
    ] {
        let mut script = format!("{prefix}{suffix}").into_bytes();
        if suffix.starts_with("--") {
            script.pop();
        }
        let delivered = if suffix.ends_with("/*ok*/") { 2 } else { 1 };
        let err = reject(Sql::Standard, &script, delivered);
        assert!(err.to_string().ends_with(&format!("byte {}", script.len() + 1)), "{err}");
    }
    for dialect in [Sql::Postgres, Sql::Mysql] {
        let open = if dialect == Sql::Postgres { "E'" } else { "'" };
        let script = format!("{prefix}INSERT INTO t VALUES ({open}abc\\");
        let err = reject(dialect, script.as_bytes(), 1);
        assert!(err.to_string().ends_with(&format!("byte {}", script.len() + 1)));
    }
}

#[test]
fn batched_unicode_controls_quotes_and_backslash_runs_round_trip_in_all_dialects() {
    let columns = ["'\"\u{60}\\列\n\t", "e\u{301}", "é", "组\u{200d}🙂"].map(String::from);
    let mut options = options(&columns, &[]);
    options.sql = Some(SqlOptions { schema: "表.\"\u{feff}", table: "a\\'\u{60}b", types: &[] });
    let controls: String = (1u8..=31).map(char::from).collect();
    let mut rows = Vec::new();
    for n in 0..=9 {
        let slashes = "\\".repeat(n);
        rows.push(vec![
            Some(format!("{slashes}'{slashes}''{slashes}")),
            text(&controls),
            text("\u{feff}\u{7f}\u{80}\u{7ff}\u{800}\u{d7ff}\u{e000}\u{10000}\u{10ffff}"),
            text("',); -- /*M! */ #\r\n\t\\n\\0\\Z"),
        ]);
    }
    for dialect in DIALECTS {
        let mut script = Vec::new();
        registry(dialect).export("batch", &options, &rows, &mut script).unwrap();
        for capacity in [1, 2, 3, 7, 31, 1024] {
            let (names, decoded) = decode(dialect, &script, capacity);
            assert_eq!(names, columns);
            assert_eq!(decoded, rows);
        }
    }
}

#[test]
fn bare_numbers_nulls_booleans_and_quoted_lookalikes_stay_distinct() {
    let script = concat!(
        "INSERT INTO t VALUES (NuLl, '', 'NULL', TrUe, FaLsE, 'tRuE', ",
        "-0.000E+000, 1e-0009, 999999999999999999999999999999999999, '0001', '-0')"
    );
    let expected = vec![
        None, text(""), text("NULL"), text("true"), text("false"), text("tRuE"),
        text("-0.000E+000"), text("1e-0009"), text("999999999999999999999999999999999999"),
        text("0001"), text("-0"),
    ];
    use SqlType::*;
    let types = [Number, Text, Text, Boolean, Boolean, Text, Number, Number, Number, Text, Text];
    for dialect in DIALECTS {
        let (columns, rows) = decode(dialect, script.as_bytes(), 1);
        assert_eq!(rows[0], expected);
        let mut out = Vec::new();
        registry(dialect).export("sql", &options(&columns, &types), &rows, &mut out).unwrap();
        let sql = std::str::from_utf8(&out).unwrap();
        assert!(sql.ends_with(concat!(
            "(NULL, '', 'NULL', TRUE, FALSE, 'tRuE', -0.000E+000, 1e-0009, ",
            "999999999999999999999999999999999999, '0001', '-0');\n"
        )));
        assert_eq!(decode(dialect, &out, 2).1, rows);
    }
}

#[test]
fn malformed_scalars_are_rejected_on_both_sides_before_any_row_bytes() {
    let columns = ["n".into()];
    for (kind, bad) in [
        (SqlType::Number, &["-01", "0.", "1E+", "0e--2", "1.0.1", "１２", "1_2", "9e1x"][..]),
        (SqlType::Boolean, &["T1", "00", "TRU", "真", "FALSE0", "TRUE$"][..]),
    ] {
        for &value in bad {
            for dialect in DIALECTS {
                let mut bytes = Vec::new();
                let err = registry(dialect).export(
                    "sql", &options(&columns, &[kind]), [[text(value)]], &mut bytes,
                ).unwrap_err();
                assert_eq!(err.kind(), ErrorKind::InvalidData);
                assert!(bytes.is_empty());
                let script = format!("INSERT INTO t VALUES ({value})");
                reject(dialect, script.as_bytes(), 0);
            }
        }
    }
}

#[test]
fn multiline_comments_can_separate_tokens_but_cannot_split_literals() {
    let script = concat!(
        "\u{feff}/* 多行\r\n🙂 ' -- ; */INSERT-- head\rINTO/*x*/表 /*c*/(甲,乙)",
        "\nVALUES /*v*/( -1.0e+03/*;*/, '一\n-- # ; /* not comment */\r\n二' )",
        " /*'*/,\r-- next\n ( NULL, TRUE ) -- end\r\n; /*尾*/"
    );
    for dialect in DIALECTS {
        for capacity in 1..=script.len() {
            let (columns, rows) = decode(dialect, script.as_bytes(), capacity);
            assert_eq!(columns, ["甲", "乙"]);
            assert_eq!(rows, [
                vec![text("-1.0e+03"), text("一\n-- # ; /* not comment */\r\n二")],
                vec![None, text("true")],
            ]);
        }
        for value in ["N/*x*/ULL", "TR-- a\nUE", "1e/*x*/+2", "'x'/**/'y'", "-/*x*/1"] {
            reject(dialect, format!("INSERT INTO t VALUES ({value})").as_bytes(), 0);
        }
    }
}

fn limited(dialect: Sql, columns: usize, bytes: usize) -> Registry {
    let mut registry = Registry::empty();
    registry.register_importer("sql", dialect.with_import_limits(columns, bytes));
    registry
}

#[test]
fn statement_limit_counts_encoded_bytes_including_comments_and_resets_per_insert() {
    let statement = "INSERT/*开*/INTO 表 (甲,乙) VALUES ('🙂'';',-1.0E+02),\r\n(NULL,TRUE)/*尾*/;";
    let leading = "\u{feff}\r\n-- 前言\n/*;*/";
    let script = format!("{leading}{statement}\n/*间隔*/ {statement} -- done");
    for dialect in DIALECTS {
        for capacity in [1, 3, 256] {
            let mut input = BufReader::with_capacity(capacity, script.as_bytes());
            let report = limited(dialect, 2, statement.len()).import("sql", &mut input, None, |_, _| {
                Ok(())
            }).unwrap();
            assert_eq!(report.columns, ["甲", "乙"]);
            assert_eq!(report.rows, 4);
        }
        // Every cut of the allowed budget, including inside UTF-8 and comments.
        let first_row_end = statement.find("),").unwrap() + 1;
        let second_row_end = statement.find(")/*尾").unwrap() + 1;
        for bytes in 0..statement.len() {
            let mut input = script.as_bytes();
            let mut count = 0;
            let error = limited(dialect, 2, bytes).import("sql", &mut input, None, |_, _| {
                count += 1;
                Ok(())
            }).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidData);
            assert!(error.to_string().contains("statement byte limit"), "{bytes}: {error}");
            assert_eq!(count, usize::from(bytes >= first_row_end) + usize::from(bytes >= second_row_end));
            assert_eq!(input, &script.as_bytes()[leading.len() + bytes..], "{bytes}");
        }
    }
}

#[test]
fn column_limit_covers_explicit_and_inferred_headers_before_growing_them() {
    for dialect in DIALECTS {
        for (start, tail) in [
            ("INSERT INTO t (a,b,", "third) VALUES (1,2,3)"),
            ("INSERT INTO t VALUES (NULL,'',", "'third')"),
        ] {
            let script = format!("{start}{tail}");
            let mut input = script.as_bytes();
            let err = limited(dialect, 2, usize::MAX).import("sql", &mut input, None, |_, _| {
                panic!("overwide row")
            }).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            assert!(err.to_string().contains("column limit"));
            assert_eq!(input, tail.as_bytes());
            let report = limited(dialect, 3, usize::MAX)
                .import("sql", &mut script.as_bytes(), None, |_, _| Ok(())).unwrap();
            assert_eq!(report.columns.len(), 3);
            assert_eq!(report.rows, 1);
            let err = limited(dialect, 0, usize::MAX)
                .import("sql", &mut script.as_bytes(), None, |_, _| panic!()).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::InvalidData);
        }
        let mut empty = &b"/* ok */-- end"[..];
        let report = limited(dialect, 0, 0).import("sql", &mut empty, None, |_, _| panic!()).unwrap();
        assert_eq!(report.rows, 0);
        assert!(report.columns.is_empty());
    }
}

#[test]
fn row_limits_and_callback_abort_leave_the_suffix_unread_even_at_byte_limit() {
    let header = "INSERT INTO t (a) VALUES";
    let row = " ('文;''字')";
    let prefix = format!("{header}{row}");
    let script = format!("{prefix},('broken");
    for n in [0, 1] {
        let bytes = if n == 0 { header.len() } else { prefix.len() };
        let registry = limited(Sql::Standard, 1, bytes);
        let mut input = script.as_bytes();
        let report = registry.import("sql", &mut input, Some(n), |_, _| Ok(())).unwrap();
        assert_eq!(report.columns, ["a"]);
        assert_eq!(report.rows, n);
        assert_eq!(input, &script.as_bytes()[bytes..]);
        let err = registry.import("sql", &mut script.as_bytes(), None, |_, _| Ok(())).unwrap_err();
        assert!(err.to_string().contains("statement byte limit"));
    }
    let mut input = script.as_bytes();
    let err = limited(Sql::Standard, 1, prefix.len()).import("sql", &mut input, None, |_, _| {
        Err(io::Error::new(ErrorKind::InvalidData, "consumer stopped"))
    }).unwrap_err();
    assert_eq!(err.to_string(), "consumer stopped");
    assert_eq!(input, b",('broken");
    reject(Sql::Standard, script.as_bytes(), 1);
}

#[test]
fn long_values_and_identifiers_round_trip_without_a_statement_sized_write() {
    let columns = [format!("{}'\"", "列".repeat(4097)), "num".into()];
    let options = options(&columns, &[SqlType::Text, SqlType::Number]);
    let value = format!("{}'\\\r\n🙂{}", "中".repeat(350_000), "a".repeat(16_385));
    let number = format!("-1.{}E+00042", "0123456789".repeat(8193));
    let row = [Some(value), Some(number)];
    for dialect in DIALECTS {
        let mut script = Vec::new();
        registry(dialect).export("sql", &options, [&row], &mut script).unwrap();
        assert!(script.len() > 1024 * 1024);
        let mut input = BufReader::with_capacity(8191, &script[..]);
        let report = limited(dialect, 2, script.len() - 1).import("sql", &mut input, None, |_, got| {
            assert_eq!(got, row);
            Ok(())
        }).unwrap();
        assert_eq!(report.columns, columns);
        assert_eq!(report.rows, 1);

        // A length bound in the middle of a large token must not consume its tail.
        for bytes in [1024, 64 * 1024, script.len() - 100] {
            let mut input = script.as_slice();
            let err = limited(dialect, 2, bytes)
                .import("sql", &mut input, None, |_, _| panic!()).unwrap_err();
            assert!(err.to_string().contains("statement byte limit"));
            assert_eq!(input.len(), script.len() - bytes);
        }
        let end = script.len() - 4;
        let err = registry(dialect)
            .import("sql", &mut &script[..end], None, |_, _| panic!()).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
    }
}

#[test]
fn long_single_insert_streams_complete_rows_before_a_damaged_final_tuple() {
    let count = 32_768;
    let prefix = format!("INSERT INTO t VALUES {}", "('🙂;''',NULL),\n".repeat(count));
    for tail in ["('done',1)", "('unfinished", "/*broken"] {
        let script = format!("{prefix}{tail}");
        let mut input = BufReader::with_capacity(127, script.as_bytes());
        let mut delivered = 0;
        let result = registry(Sql::Standard).import("sql", &mut input, None, |_, row| {
            if delivered < count {
                assert_eq!(row[0].as_deref(), Some("🙂;'"));
                assert_eq!(row[1], None);
            } else {
                assert_eq!(row, [text("done"), text("1")]);
            }
            delivered += 1;
            Ok(())
        });
        if tail.ends_with(')') {
            assert_eq!(result.unwrap().rows, count + 1);
            assert_eq!(delivered, count + 1);
        } else {
            assert_eq!(result.unwrap_err().kind(), ErrorKind::InvalidData);
            assert_eq!(delivered, count);
        }
    }
}

#[test]
fn malformed_numbers_stop_before_an_arbitrarily_long_invalid_tail() {
    for (bad, repeat) in [
        ("0", "9"), ("-0", "9"), ("1e+", "."), ("1.2", "."), ("1E-1", "."), ("1.e", "9"),
    ] {
        let script = format!("INSERT INTO t VALUES ({bad}{})", repeat.repeat(65_536));
        let mut input = script.as_bytes();
        let error = registry(Sql::Standard).import("sql", &mut input, None, |_, _| panic!())
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert!(input.len() >= 65_536, "{bad}");
    }
}

#[test]
fn escaped_literals_are_charged_as_encoded_even_with_no_final_semicolon() {
    let columns = ["col".into()];
    for dialect in DIALECTS {
        let mut out = Vec::new();
        let value = text("🙂\r\n'\\\x1a");
        registry(dialect).export("sql", &options(&columns, &[]), [[value.clone()]], &mut out)
            .unwrap();
        let statement = out.strip_suffix(b";\n").unwrap();
        for n in 0..statement.len() {
            let mut input = statement;
            let error = limited(dialect, 1, n).import("sql", &mut input, None, |_, _| panic!())
                .unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidData);
            assert!(error.to_string().contains("statement byte limit"), "{dialect:?} {n}: {error}");
            assert_eq!(input, &statement[n..]);
        }
        let mut input = statement;
        let report = limited(dialect, 1, statement.len()).import("sql", &mut input, None, |_, row| {
            assert_eq!(row[0], value);
            Ok(())
        }).unwrap();
        assert_eq!(report.rows, 1);
        assert!(input.is_empty());
    }
}

#[test]
fn invalid_utf8_nul_and_misplaced_bom_never_disappear_in_comments_or_values() {
    for dialect in DIALECTS {
        for bad in [
            b"\x00".as_slice(), b"\x80", b"\xc0\x80", b"\xed\xa0\x80",
            b"\xf4\x90\x80\x80", b"\xf0\x9f\x99", b"\xef\xbb",
        ] {
            for (before, after) in [
                ("-- ", "\n"), ("/* ", " */"), ("INSERT INTO t VALUES ('", "')"),
                ("INSERT INTO t (x", ") VALUES (1)"),
            ] {
                let script = [before.as_bytes(), bad, after.as_bytes()].concat();
                reject(dialect, &script, 0);
            }
        }
        for script in ["\u{feff}\u{feff}", " \u{feff}", "INSERT \u{feff}INTO t VALUES (0)"] {
            reject(dialect, script.as_bytes(), 0);
        }
    }
}

#[test]
fn mysql_and_postgres_reject_unsupported_escapes_only_in_escape_strings() {
    for raw in [r"\0", r"\q", r"\x41", r"\u1234", r"\123"] {
        let plain = format!("INSERT INTO t VALUES ('{raw}')");
        let pg = format!("INSERT INTO t VALUES (e'{raw}')");
        reject(Sql::Mysql, plain.as_bytes(), 0);
        reject(Sql::Postgres, pg.as_bytes(), 0);
        for dialect in [Sql::Standard, Sql::Sqlite, Sql::Postgres] {
            assert_eq!(decode(dialect, plain.as_bytes(), 1).1, [vec![text(raw)]]);
        }
    }
    reject(Sql::Mysql, br"INSERT INTO t VALUES ('\f')", 0);
    reject(Sql::Postgres, br"INSERT INTO t VALUES (E'\Z')", 0);
}

#[test]
fn short_writes_preserve_bytes_and_mid_row_failure_stops_without_another_poll() {
    struct ShortWriter {
        remaining: usize,
        bytes: Vec<u8>,
        failed: bool,
    }

    impl Write for ShortWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            assert!(!self.failed, "retried a failed write");
            if self.remaining == 0 {
                self.failed = true;
                return Err(io::Error::new(ErrorKind::BrokenPipe, "stopped mid-row"));
            }
            let n = self.remaining.min(buf.len()).min(7);
            self.bytes.extend_from_slice(&buf[..n]);
            self.remaining -= n;
            Ok(n)
        }

        fn flush(&mut self) -> io::Result<()> {
            panic!("caller owns flush")
        }
    }

    let registry = registry(Sql::Postgres);
    let columns = ["值".into()];
    let options = options(&columns, &[]);
    let row = [Some("🙂'\\\r\n".repeat(4096))];
    for format in ["sql", "batch"] {
        let mut expected = Vec::new();
        registry.export(format, &options, [&row], &mut expected).unwrap();
        for limit in [9_001, expected.len()] {
            let mut writer = ShortWriter { remaining: limit, bytes: Vec::new(), failed: false };
            let mut polls = 0;
            let source = std::iter::from_fn(|| {
                polls += 1;
                (polls == 1).then_some(&row)
            });
            let result = registry.export(format, &options, source, &mut writer);
            if limit == expected.len() {
                assert_eq!(result.unwrap(), 1);
                assert_eq!(polls, 2);
            } else {
                let err = result.unwrap_err();
                assert_eq!(err.kind(), ErrorKind::BrokenPipe);
                assert_eq!(err.to_string(), "stopped mid-row");
                assert_eq!(polls, 1);
            }
            assert_eq!(writer.bytes, expected[..limit]);
        }
    }
}
