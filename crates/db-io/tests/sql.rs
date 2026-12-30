use db_io::{Cell, ExportOptions, Registry, Row, Sql, SqlOptions, SqlType};
use std::io::{self, BufReader, ErrorKind};

const DIALECTS: [Sql; 4] = [Sql::Standard, Sql::Sqlite, Sql::Postgres, Sql::Mysql];

fn text(value: &str) -> Cell {
    Some(value.to_owned())
}

fn registry(dialect: Sql) -> Registry {
    let mut registry = Registry::default();
    registry.register_exporter("sql", dialect);
    registry.register_importer(" .SQL ", dialect);
    registry
}

fn encode(dialect: Sql, columns: &[String], types: &[SqlType], rows: &[Row]) -> String {
    let mut options = ExportOptions::new(columns);
    options.sql = Some(SqlOptions { schema: "s\"`", table: "order", types });
    let mut bytes = Vec::new();
    let count = registry(dialect).export("sql", &options, rows, &mut bytes).unwrap();
    assert_eq!(count, rows.len());
    String::from_utf8(bytes).unwrap()
}

// Exercise boundaries inside UTF-8, doubled quotes, escapes, comments and numbers.
fn decode(dialect: Sql, bytes: &[u8]) -> io::Result<(Vec<String>, Vec<Row>)> {
    let mut input = BufReader::with_capacity(1, bytes);
    let mut rows = Vec::new();
    let report = registry(dialect).import("SQL", &mut input, None, |names, row| {
        assert_eq!(names.len(), row.len());
        rows.push(row);
        Ok(())
    })?;
    assert_eq!(report.rows, rows.len());
    Ok((report.columns, rows))
}

fn rejects(dialect: Sql, sql: &str) {
    let err = decode(dialect, sql.as_bytes()).expect_err(sql);
    assert_eq!(err.kind(), ErrorKind::InvalidData, "{dialect:?} {sql:?}: {err}");
    assert!(!err.to_string().is_empty());
}

#[test]
fn default_registry_keeps_one_statement_per_row_and_import_is_opt_in() {
    let mut registry = Registry::default();
    let columns = ["select".into()];
    let mut options = ExportOptions::new(&columns);
    options.sql = Some(SqlOptions::new("t"));
    let rows = [[text("01")], [None]];
    let mut sql = Vec::new();
    registry.export("sql", &options, &rows, &mut sql).unwrap();
    assert_eq!(sql, b"INSERT INTO \"t\" (\"select\") VALUES ('01');\n\
                      INSERT INTO \"t\" (\"select\") VALUES (NULL);\n");
    let mut input = sql.as_slice();
    let err = registry.import("sql", &mut input, None, |_, _| panic!()).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Unsupported);
    assert_eq!(input, sql);
    registry.register_importer(".Sql", Sql::Standard);
    let mut decoded = Vec::new();
    let report = registry.import("sql", &mut input, None, |_, row| {
        decoded.push(row);
        Ok(())
    }).unwrap();
    assert_eq!(report.columns, columns);
    assert_eq!(decoded, rows);
}

#[test]
fn each_dialect_quotes_reserved_words_delimiters_apostrophes_and_backslashes() {
    let columns = ["select", "a\"`b", "两 列"].map(String::from);
    let rows = [vec![text(r"O'Brien\path\''"), text(r"\n"), text("2026-12-30 01:02:03")]];
    for dialect in DIALECTS {
        let sql = encode(dialect, &columns, &[], &rows);
        let (target, values) = match dialect {
            Sql::Standard | Sql::Sqlite => (
                r#""s""`"."order" ("select", "a""`b", "两 列")"#,
                r"('O''Brien\path\''''', '\n', '2026-12-30 01:02:03')",
            ),
            Sql::Postgres => (
                r#""s""`"."order" ("select", "a""`b", "两 列")"#,
                r"(E'O''Brien\\path\\''''', E'\\n', '2026-12-30 01:02:03')",
            ),
            Sql::Mysql => (
                r#"`s"```.`order` (`select`, `a"``b`, `两 列`)"#,
                r"('O''Brien\\path\\''''', '\\n', '2026-12-30 01:02:03')",
            ),
        };
        assert_eq!(sql, format!("INSERT INTO {target} VALUES {values};\n"));
        assert_eq!(decode(dialect, sql.as_bytes()).unwrap(), (columns.to_vec(), rows.to_vec()));
    }
}

#[test]
fn round_trip_escape_pairs_and_syntax_inside_strings_never_split_rows() {
    let columns = ["v".into()];
    let parts = [
        "", "'", "''", "\\", "\\'", "\r\n", "\r", "\n", "\t", "\x08\x1a", "栖构🙂",
        "--", "/*;*/", "#", "'); INSERT INTO t VALUES ('", "|| char(13) ||", "\"`",
    ];
    let mut rows = vec![vec![None]];
    for a in parts {
        for b in parts {
            rows.push(vec![Some(format!("{a}{b}"))]);
        }
    }
    for dialect in DIALECTS {
        let sql = encode(dialect, &columns, &[], &rows);
        if matches!(dialect, Sql::Mysql | Sql::Sqlite) {
            assert_eq!(sql.lines().count(), rows.len());
            assert!(!sql.contains('\r'));
        }
        assert_eq!(decode(dialect, sql.as_bytes()).unwrap(), (columns.to_vec(), rows.clone()));
    }
}

#[test]
fn explicit_numbers_are_lossless_and_dates_times_null_and_text_are_distinct() {
    use SqlType::*;
    let columns = ["id", "v", "day", "time", "stamp", "flag", "empty", "null", "x"].map(String::from);
    let types = [Number, Number, Text, Text, Text, Boolean, Text, Text, Number];
    let rows = [
        vec![
            text("18446744073709551616"), text("-1.000E+3000"), text("2024-02-29"),
            text("23:59:59.000100"), text("2026-12-30T01:02:03.123456-05:00"),
            text("t"), text(""), text("NULL"), None,
        ],
        vec![text("-0"), text("0.0e-1"), None, text("001"), None, text("0"), None, None, text("0")],
    ];
    for dialect in DIALECTS {
        let sql = encode(dialect, &columns, &types, &rows);
        assert!(sql.contains("VALUES (18446744073709551616, -1.000E+3000, '2024-02-29', \
                              '23:59:59.000100', '2026-12-30T01:02:03.123456-05:00', \
                              TRUE, '', 'NULL', NULL)"));
        assert!(sql.contains("VALUES (-0, 0.0e-1, NULL, '001', NULL, FALSE, NULL, NULL, 0)"));
        let mut expected = rows.clone();
        expected[0][5] = text("true");
        expected[1][5] = text("false");
        assert_eq!(decode(dialect, sql.as_bytes()).unwrap(), (columns.to_vec(), expected.to_vec()));
    }
}

#[test]
fn reject_empty_nul_and_duplicate_targets_before_consuming_input() {
    for dialect in DIALECTS {
        let mut registry = registry(dialect);
        registry.register_exporter("batch", dialect.batched(2).unwrap());
        for (schema, table, names) in [
            ("", "  ", ["x", "y"]), ("\0", "t", ["x", "y"]), (" ", "t", ["x", "y"]),
            ("", "t", ["x", "x"]), ("", "t", ["x\0y", "x"]), ("", "t", ["x", "\t"]),
        ] {
            let columns = names.map(String::from);
            let mut options = ExportOptions::new(&columns);
            options.sql = Some(SqlOptions { schema, table, types: &[] });
            for format in ["sql", "batch"] {
                let rows = std::iter::from_fn(|| -> Option<Row> { panic!("unexpected poll") });
                let mut out = Vec::new();
                let err = registry.export(format, &options, rows, &mut out).unwrap_err();
                assert_eq!(err.kind(), ErrorKind::InvalidInput);
                assert!(out.is_empty());
            }
        }
        rejects(dialect, "INSERT INTO t (x, x) VALUES (1, 2)");
        let columns = ["X".into(), "x".into()];
        let mut options = ExportOptions::new(&columns);
        options.sql = Some(SqlOptions::new("t"));
        let result = registry.export("sql", &options, [[None, None]], &mut Vec::new());
        if matches!(dialect, Sql::Sqlite | Sql::Mysql) {
            assert_eq!(result.unwrap_err().kind(), ErrorKind::InvalidInput);
            rejects(dialect, "INSERT INTO t (X, x) VALUES (1, 2)");
        } else {
            assert_eq!(result.unwrap(), 1);
            decode(dialect, br#"INSERT INTO t ("X", "x") VALUES (1, 2)"#).unwrap();
        }
    }
    rejects(Sql::Postgres, "INSERT INTO t (X, x) VALUES (1, 2)");
    rejects(Sql::Mysql, "INSERT INTO t (`Ä`, `ä`) VALUES (1, 2)");
}

#[test]
fn invalid_typed_cells_do_not_emit_a_partial_row_or_separator() {
    for dialect in DIALECTS {
        let columns = ["v".into()];
        let mut registry = registry(dialect);
        registry.register_exporter("batch", dialect.batched(2).unwrap());
        for (ty, bad) in [
            (SqlType::Text, "ab\0cd"), (SqlType::Boolean, "truth"),
            (SqlType::Number, "1);"), (SqlType::Number, "00"), (SqlType::Number, "NaN"),
        ] {
            let types = [ty];
            let mut options = ExportOptions::new(&columns);
            options.sql = Some(SqlOptions { types: &types, ..SqlOptions::new("t") });
            let mut bytes = Vec::new();
            let err = registry.export("batch", &options, [[None], [text(bad)]], &mut bytes).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            assert!(bytes.ends_with(b"VALUES (NULL)"));
        }
    }
}

#[test]
fn empty_exports_and_comment_only_imports_have_no_statements_or_columns() {
    let columns = ["x".into()];
    let mut options = ExportOptions::new(&columns);
    options.sql = Some(SqlOptions::new("t"));
    for dialect in DIALECTS {
        let mut registry = registry(dialect);
        registry.register_exporter("batch", dialect.batched(2).unwrap());
        for (format, expected) in [("sql", ""), ("batch", "-- SQL INSERT;\n")] {
            for limit in [None, Some(0)] {
                options.limit = limit;
                let mut bytes = Vec::new();
                let rows = std::iter::from_fn(|| -> Option<Row> {
                    assert_ne!(limit, Some(0), "unexpected poll");
                    None
                });
                assert_eq!(registry.export(format, &options, rows, &mut bytes).unwrap(), 0);
                assert_eq!(bytes, expected.as_bytes());
                assert_eq!(decode(dialect, &bytes).unwrap(), (vec![], vec![]));
            }
        }
        for sql in ["", " \t\r\n", "\u{feff}-- 空表\r\n/* ' */ -- ;"] {
            assert_eq!(decode(dialect, sql.as_bytes()).unwrap(), (vec![], vec![]));
        }
    }
}

#[test]
fn batch_boundaries_partial_last_batch_and_row_limit_reset_between_exports() {
    assert_eq!(Sql::MAX_BATCH_SIZE, 1_000);
    for size in [0, Sql::MAX_BATCH_SIZE + 1, usize::MAX] {
        let err = Sql::Standard.batched(size).err().unwrap();
        assert_eq!(err.kind(), ErrorKind::InvalidInput);
    }
    let columns = ["id".into()];
    let mut options = ExportOptions::new(&columns);
    options.sql = Some(SqlOptions { types: &[SqlType::Number], ..SqlOptions::new("t") });
    for size in [1, 2, Sql::MAX_BATCH_SIZE] {
        let mut registry = registry(Sql::Standard);
        registry.register_exporter("sql", Sql::Standard.batched(size).unwrap());
        for limit in [size - 1, size, size + 1, size * 2, size * 2 + 1] {
            options.limit = Some(limit);
            let rows = (0..).map(|i| {
                assert!(i < limit, "read beyond limit");
                [Some(i.to_string())]
            });
            let mut bytes = Vec::new();
            assert_eq!(registry.export("sql", &options, rows, &mut bytes).unwrap(), limit);
            let sql = std::str::from_utf8(&bytes).unwrap();
            assert_eq!(sql.matches("INSERT INTO").count(), limit.div_ceil(size));
            if limit > 0 {
                assert!(sql.ends_with(");\n"));
                for (i, batch) in sql.strip_prefix("-- SQL INSERT\n").unwrap()
                    .split_terminator(";\n").enumerate()
                {
                    assert!(batch.starts_with("INSERT INTO \"t\" (\"id\") VALUES ("));
                    assert_eq!(batch.lines().count(), size.min(limit - i * size));
                }
            }
            let (_, decoded) = decode(Sql::Standard, &bytes).unwrap();
            let expected: Vec<_> = (0..limit).map(|i| vec![Some(i.to_string())]).collect();
            assert_eq!(decoded, expected);
        }
    }
}

#[test]
fn batch_rows_reach_writer_between_polls_for_every_dialect() {
    use std::cell::Cell as Counter;

    struct Writer<'a>(&'a Counter<usize>, Vec<u8>);
    impl io::Write for Writer<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.1.extend_from_slice(bytes);
            self.0.set(self.1.len());
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let columns = ["order".into(), "x".into()];
    let mut options = ExportOptions::new(&columns);
    options.sql = Some(SqlOptions::new("log"));
    let rows = [
        vec![text("';\\\r\n"), None], vec![text("3"), text("04")], vec![None, text("a,(b);")],
    ];
    for dialect in DIALECTS {
        let mut registry = registry(dialect);
        registry.register_exporter("sql", dialect.batched(2).unwrap());
        let count = Counter::new(0);
        let mut writer = Writer(&count, Vec::new());
        let mut last = 0;
        let iter = rows.iter().inspect(|_| {
            assert!(count.get() > last);
            last = count.get();
        });
        registry.export("sql", &options, iter, &mut writer).unwrap();
        assert_eq!(decode(dialect, &writer.1).unwrap(), (columns.to_vec(), rows.to_vec()));
    }
}

#[test]
fn bom_comments_multi_values_and_repeated_qualified_inserts() {
    let sql = concat!(
        "\u{feff}-- 前言 ');\r\n/* 多行\n;🙂 */ inSeRt/**/iNtO s . \"表.一\"",
        " (id, \"a\"\"b\", 备注) VaLuEs/* head */ ( -2.3E-4, tRuE, 'a,); -- /*''*/' )",
        ",-- between\r\n(NULL, FALSE, 'b\nc') /* ; */ ;",
        "INSERT INTO s.\"表.一\"(id,\"a\"\"b\",备注) VALUES (1-- after number\n, null, '')",
        " -- last statement may end at EOF"
    );
    let (columns, rows) = decode(Sql::Standard, sql.as_bytes()).unwrap();
    assert_eq!(columns, ["id", "a\"b", "备注"]);
    assert_eq!(rows, [
        vec![text("-2.3E-4"), text("true"), text("a,); -- /*'*/")],
        vec![None, text("false"), text("b\nc")],
        vec![text("1"), None, text("")],
    ]);
}

#[test]
fn omitted_columns_infer_one_positional_header_and_check_all_widths() {
    let (columns, rows) = decode(Sql::Standard, b"INSERT INTO s.t VALUES (1, 'a'), (2, NULL);\
        INSERT INTO s.t VALUES (3, 'b');").unwrap();
    assert_eq!(columns, ["column1", "column2"]);
    assert_eq!(rows, [
        vec![text("1"), text("a")], vec![text("2"), None], vec![text("3"), text("b")],
    ]);
    for sql in [
        "INSERT INTO t VALUES (1), (2, 3)",
        "INSERT INTO t VALUES (1, 2); INSERT INTO t VALUES (3)",
        "INSERT INTO t VALUES (1); INSERT INTO t (column1) VALUES (2)",
        "INSERT INTO t (x) VALUES (1); INSERT INTO t VALUES (2)",
    ] {
        rejects(Sql::Standard, sql);
    }
}

#[test]
fn escapes_are_dialect_specific_and_not_applied_to_identifiers() {
    let mysql = r#"# comment
        INSERT INTO `t` (`a\n`) VALUES ('a\'b\\c\n\t\r\b\Z\"'), ('\\n'); -- ok"#;
    let (columns, rows) = decode(Sql::Mysql, mysql.as_bytes()).unwrap();
    assert_eq!(columns, [r"a\n"]);
    assert_eq!(rows, [vec![text("a'b\\c\n\t\r\x08\x1a\"")], vec![text(r"\n")]]);
    let pg = r#"insert into T (Foo, "Foo") VALUES (e'a\'b\\c\n\t\r\b\f', '\n')"#;
    let (columns, rows) = decode(Sql::Postgres, pg.as_bytes()).unwrap();
    assert_eq!(columns, ["foo", "Foo"]);
    assert_eq!(rows, [vec![text("a'b\\c\n\t\r\x08\x0c"), text(r"\n")]]);
    for dialect in [Sql::Standard, Sql::Sqlite, Sql::Postgres] {
        let (_, rows) = decode(dialect, br"INSERT INTO t VALUES ('a\n\')").unwrap();
        assert_eq!(rows, [vec![text("a\\n\\")]]);
        rejects(dialect, mysql);
    }
    rejects(Sql::Standard, pg);
    rejects(Sql::Mysql, "INSERT INTO \"t\" VALUES ('a')");
    rejects(Sql::Mysql, "INSERT INTO t VALUES (1)--missing whitespace");
    for escape in [r"\0", r"\q", r"\x01", "\\"] {
        rejects(Sql::Mysql, &format!("INSERT INTO t VALUES ('{escape}')"));
        rejects(Sql::Postgres, &format!("INSERT INTO t VALUES (E'{escape}')"));
    }
}

#[test]
fn sqlite_accepts_only_the_exported_newline_expression() {
    let sql = "INSERT INTO t VALUES ('a' || CHAR ( 13 ) || '' || char(10) || 'b')";
    let (_, rows) = decode(Sql::Sqlite, sql.as_bytes()).unwrap();
    assert_eq!(rows, [vec![text("a\r\nb")]]);
    for dialect in [Sql::Mysql, Sql::Postgres, Sql::Standard] {
        rejects(dialect, sql);
    }
    for value in [
        "char(13)", "NULL || char(13) || ''", "'a' || 'b'", "'' || char(0) || ''",
        "'' || char(101) || ''", "'' || hex(13) || ''", "'' | | char(10) || ''",
        "'' || char(13) ||", "'' || char(10) || upper('b')", "'' || char(13) | ''",
    ] {
        rejects(Sql::Sqlite, &format!("INSERT INTO t VALUES ({value})"));
    }
}

#[test]
fn malformed_or_non_insert_statements_are_never_skipped() {
    for sql in [
        ";", "SELECT 1;", "DELETE FROM t;", "BEGIN; INSERT INTO t VALUES (1); COMMIT;",
        "INSERTINTO t VALUES (1)", "INSERT INTOt VALUES (1)", "INSERT t VALUES (1)",
        "INSERT INTO", "INSERT INTO .t VALUES (1)", "INSERT INTO a.b.c VALUES (1)",
        "INSERT INTO t () VALUES ()", "INSERT INTO t (a,) VALUES (1)", "INSERT INTO t (x y) VALUES (1)",
        "INSERT INTO t VALUES", "INSERT INTO t VALUES1 (1)", "INSERT INTO t SELECT 1",
        "INSERT INTO t VALUES ()", "INSERT INTO t VALUES (1,)", "INSERT INTO t VALUES (,1)",
        "INSERT INTO t VALUES (1),", "INSERT INTO t VALUES (1) (2)",
        "INSERT INTO t (x, y) VALUES (1)", "INSERT INTO t (x) VALUES (1,2)",
        "INSERT INTO t VALUES (1) RETURNING x", "INSERT INTO t VALUES (1);;",
        "INSERT INTO t VALUES (1) INSERT INTO t VALUES (2);",
        "INSERT INTO t VALUES (1); SELECT 2;", "INSERT INTO t VALUES (1); INSERT INTO",
        "INSERT INTO t VALUES (1); /* broken", "/* outer /* inner */ */",
        "/*! INSERT INTO t VALUES (1) */", "-- ok\n/* bad", "INSERT INTO t VALUES ('oops)",
        "INSERT INTO t VALUES ('bad\0text')", "INSERT INTO t VALUES (1); -- bad\0comment",
    ] {
        for dialect in DIALECTS {
            rejects(dialect, sql);
        }
    }
    for sql in [
        "INSERT INTO \"t (x) VALUES (1)", "INSERT INTO \"\" VALUES (1)",
        "INSERT INTO \"  \" VALUES (1)", "INSERT INTO t (\"x\0y\") VALUES (1)",
        "INSERT INTO t (\"\") VALUES (1)", "INSERT INTO t (1) VALUES (1)",
    ] {
        rejects(Sql::Standard, sql);
    }
}

#[test]
fn reject_expressions_malformed_scalars_and_out_of_grammar_numbers() {
    for value in [
        "NUL", "NULLx", "TRUE0", "False_", "DEFAULT", "now()", "(1)", "1 + 2", "1-2",
        "1/* hi */2", "1/2", "'a' 'b'", "'a' || 'b'", "NULL::text", "0xFF", "+1", "01",
        "-", "-.5", ".5", "1.", "1e", "1.e+3", "1e-", "1E++2", "NaN", "Infinity", "-inf",
    ] {
        let sql = format!("INSERT INTO t VALUES ({value})");
        for dialect in DIALECTS {
            rejects(dialect, &sql);
        }
    }
}

#[test]
fn changes_to_schema_table_or_column_order_stop_before_the_changed_row() {
    for header in [
        "s.u (a,b)", "t (a,b)", "other.t (a,b)", "\"s.t\" (a,b)",
        "s.t (b,a)", "s.t (a,c)", "s.t (a,b,c)", "s.t (a,a)", "s.t",
    ] {
        let sql = format!("INSERT INTO s.t (a,b) VALUES (1,2); INSERT INTO {header} VALUES (3,4)");
        let mut delivered = Vec::new();
        let err = registry(Sql::Standard).import("sql", &mut sql.as_bytes(), None, |_, row| {
            delivered.push(row);
            Ok(())
        }).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
        assert_eq!(delivered, [vec![text("1"), text("2")]]);
    }
}

#[test]
fn truncations_and_invalid_utf8_including_comments_fail_explicitly() {
    for dialect in DIALECTS {
        let sql = encode(dialect, &["\"`列".into()], &[], &[vec![text("引'\\号\r\n🙂")]]);
        let statement = sql.strip_suffix(";\n").unwrap().as_bytes();
        for end in 1..statement.len() {
            let err = decode(dialect, &statement[..end]).expect_err("accepted truncated INSERT");
            assert_eq!(err.kind(), ErrorKind::InvalidData, "{dialect:?} at {end}");
        }
        assert_eq!(decode(dialect, statement).unwrap().1.len(), 1);
    }
    for bytes in [
        b"\xef".as_slice(), b"\xef\xbb", b"INSERT INTO t VALUES ('\xff')",
        b"INSERT INTO \"\xc0\x80\" VALUES (0)", b"-- \xed\xa0\x80", b"/*\xc2*/",
        b"--\xff", b"INSERT INTO t VALUES (1); /*\xff*/", b"INSERT INTO t VALUES (1);\xff",
    ] {
        assert_eq!(decode(Sql::Standard, bytes).unwrap_err().kind(), ErrorKind::InvalidData);
    }
}

#[test]
fn limits_stop_after_values_or_the_last_requested_tuple_without_a_delimiter() {
    for (n, prefix, suffix, columns) in [
        (0, "INSERT INTO t (a) VALUES", " (bad", vec!["a"]),
        (0, "INSERT INTO t VALUES", "(invalid", vec![]),
        (1, "INSERT INTO t (a) VALUES ('a,\n)')", ", (broken", vec!["a"]),
        (1, "INSERT INTO t VALUES (42)", " invalid", vec!["column1"]),
        (2, "INSERT INTO t VALUES (1), (2)", "; /*bad", vec!["column1"]),
        (2, "INSERT INTO t (a) VALUES (1); INSERT INTO t (a) VALUES (2)", "!", vec!["a"]),
    ] {
        let sql = format!("{prefix}{suffix}");
        let mut input = sql.as_bytes();
        let mut delivered = 0;
        let report = registry(Sql::Standard).import("sql", &mut input, Some(n), |names, _| {
            assert_eq!(names, columns);
            delivered += 1;
            Ok(())
        }).unwrap();
        assert_eq!(report.rows, n);
        assert_eq!(report.columns, columns);
        assert_eq!(delivered, n);
        assert_eq!(input, suffix.as_bytes());
        rejects(Sql::Standard, &sql);
    }
}

#[test]
fn callback_error_is_preserved_and_the_delimiter_is_unread() {
    let mut input = &b"INSERT INTO t VALUES (1), (2); SELECT 3;"[..];
    let err = registry(Sql::Standard).import("sql", &mut input, None, |_, row| {
        assert_eq!(row, [text("1")]);
        Err(io::Error::new(ErrorKind::Interrupted, "stop"))
    }).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Interrupted);
    assert_eq!(err.to_string(), "stop");
    assert_eq!(input, b", (2); SELECT 3;");
}

struct Broken;

impl io::Read for Broken {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("reader failed"))
    }
}

impl io::Write for Broken {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::new(ErrorKind::BrokenPipe, "writer failed"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn reader_failure_after_a_complete_row_is_observed_only_without_limit() {
    use std::io::Read;
    for limit in [Some(1), None] {
        let mut reader = BufReader::new("INSERT INTO t VALUES ('ok')".as_bytes().chain(Broken));
        let mut count = 0;
        let result = registry(Sql::Standard).import("sql", &mut reader, limit, |_, row| {
            assert_eq!(row, [text("ok")]);
            count += 1;
            Ok(())
        });
        assert_eq!(count, 1);
        if limit.is_some() {
            assert_eq!(result.unwrap().rows, 1);
        } else {
            assert_eq!(result.unwrap_err().to_string(), "reader failed");
        }
    }
}

#[test]
fn source_and_writer_errors_abort_without_more_polls_or_finish() {
    let mut registry = registry(Sql::Standard);
    registry.register_exporter("batch", Sql::Standard.batched(2).unwrap());
    let columns = ["v".into()];
    let mut options = ExportOptions::new(&columns);
    options.sql = Some(SqlOptions::new("t"));
    let mut output = Vec::new();
    let rows = [Ok([None]), Err(io::Error::other("source failed"))];
    let err = registry.try_export("batch", &options, rows, &mut output).unwrap_err();
    assert_eq!(err.to_string(), "source failed");
    assert!(output.ends_with(b"(NULL)"));
    for format in ["sql", "batch"] {
        let mut polls = 0;
        let rows = std::iter::from_fn(|| {
            polls += 1;
            assert!(polls <= 1);
            Some([None])
        });
        let err = registry.export(format, &options, rows, &mut Broken).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::BrokenPipe);
        assert_eq!(polls, usize::from(format == "sql"));
    }
}

#[test]
fn import_limit_is_independent_of_the_generated_statement_size() {
    let sql = format!("INSERT INTO t (x) VALUES {}(2);", "(1),".repeat(Sql::MAX_BATCH_SIZE));
    let mut input = sql.as_bytes();
    let registry = registry(Sql::Standard);
    let report = registry.import("sql", &mut input, Some(Sql::MAX_BATCH_SIZE), |_, row| {
        assert_eq!(row, [text("1")]);
        Ok(())
    }).unwrap();
    assert_eq!(report.rows, Sql::MAX_BATCH_SIZE);
    assert_eq!(input, b",(2);");
    let (_, rows) = decode(Sql::Standard, sql.as_bytes()).unwrap();
    assert_eq!(rows.len(), Sql::MAX_BATCH_SIZE + 1);
    assert_eq!(rows.last().unwrap(), &[text("2")]);
}

#[test]
fn structure_records_round_trip_and_index_definitions_stay_opaque() {
    use db_io::structure;
    let columns = structure::headers();
    let rows = [
        structure::column("select", "decimal(20,5)", true, 2, false),
        structure::index("i\"`x", true, "lower('A\\B'); -- note\r\n/* 内容 */"),
    ];
    for dialect in DIALECTS {
        let sql = encode(dialect, &columns, &[], &rows);
        assert_eq!(decode(dialect, sql.as_bytes()).unwrap(), (columns.to_vec(), rows.to_vec()));
    }
}
