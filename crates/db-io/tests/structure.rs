use db_io::structure::{
    column, headers, index, Column, DefaultValue, Index, Structure, MAX_COLUMNS,
    MAX_IDENTIFIER_BYTES, MAX_INDEXES, MAX_TEXT_BYTES,
};
use db_io::{Cell, ExportOptions, ImportSink, Importer, Registry, Row, Sql, SqlOptions, SqlType, Xml};
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};

fn text(s: &str) -> Cell {
    Some(s.to_owned())
}

fn field(name: &str) -> Row {
    column(name, "text", true, 0, false)
}

fn sample() -> Structure {
    let rows = [
        column("id", "decimal(20,5)", false, 2, true),
        field("空串"),
        column("租户", "bigint", false, 1, false),
        column("空值", "", true, 0, false),
        field("文本"),
        field("备注"),
        index("id", true, "lower('A\\B'), \"租户\" < 2; -- &\r\n/* 原文 */"),
        index("另一个", false, ""),
    ];
    let mut table = Structure::from_rows(&headers(), rows).unwrap();
    table.columns[1].default = Some(DefaultValue::Text(String::new()));
    table.columns[3].default = Some(DefaultValue::Null);
    table.columns[4].default = Some(DefaultValue::Text("NULL".into()));
    table.columns[5].default = Some(DefaultValue::Text("  '值',\\\"&<\r\n🙂  ".into()));
    table
}

fn encoded(table: &Structure, registry: &Registry, format: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    let target = (format == "sql").then(|| SqlOptions::new("catalog_records"));
    let count = table.export(registry, format, target, &mut bytes).unwrap();
    assert_eq!(count, table.columns.len() + table.indexes.len());
    bytes
}

fn round_trip(table: &Structure, registry: &Registry, format: &str) {
    let bytes = encoded(table, registry, format);
    let mut reader = BufReader::with_capacity(1, bytes.as_slice());
    let decoded = Structure::import(registry, format, &mut reader).unwrap();
    assert_eq!(&decoded, table, "{format}");
    assert_eq!(encoded(&decoded, registry, format), bytes, "{format}");
}

fn invalid(err: io::Error, details: &[&str]) {
    assert_eq!(err.kind(), ErrorKind::InvalidData, "{err}");
    let message = err.to_string();
    for detail in details {
        assert!(message.contains(detail), "missing {detail:?} in {message:?}");
    }
}

fn bad_row(row: Row, field_name: &str) {
    let err = Structure::from_rows(&headers(), [field("first"), row]).unwrap_err();
    invalid(err, &["row 2", &format!("field {field_name}")]);
}

fn bad_export(table: &Structure, details: &[&str]) {
    let mut bytes = Vec::new();
    let err = table.export(&Registry::default(), "json", None, &mut bytes).unwrap_err();
    invalid(err, details);
    assert!(bytes.is_empty(), "validation must precede the header");
}

#[test]
fn original_eight_fields_and_signatures_remain_compatible() {
    let names: [String; 8] = headers();
    assert_eq!(names, [
        "kind", "name", "data_type", "nullable", "pk", "read_only", "unique", "definition",
    ]);
    let rows = [
        column("名", "int", false, 1, true),
        index("i", true, "lower('A')"),
    ];
    assert_eq!(rows[0], [
        text("column"), text("名"), text("int"), text("false"), text("1"), text("true"),
        None, None,
    ]);
    assert_eq!(rows[1], [
        text("index"), text("i"), None, None, None, None, text("true"), text("lower('A')"),
    ]);
    let registry = Registry::default();
    let table = Structure::from_rows(&names, rows.clone()).unwrap();
    assert_eq!(table.columns, [Column {
        name: "名".into(), data_type: "int".into(), nullable: false, pk: 1,
        read_only: true, default: None,
    }]);
    assert_eq!(table.indexes, [Index {
        name: "i".into(), unique: true, definition: "lower('A')".into(),
    }]);
    for format in ["csv", "json", "xlsx"] {
        let mut old = Vec::new();
        registry.export(format, &ExportOptions::new(&names), &rows, &mut old).unwrap();
        assert_eq!(encoded(&table, &registry, format), old);
        round_trip(&table, &registry, format);
    }
}

#[test]
fn compound_keys_keep_ordinals_independent_of_column_and_index_order() {
    let table = Structure::from_rows(&headers(), [
        index("i2", false, "z"),
        column("z", "int", false, 3, false),
        field("memo"),
        index("i1", true, "id, tenant"),
        column("id", "int", false, 2, false),
        column("tenant", "int", false, 1, true),
    ]).unwrap();
    assert_eq!(table.keys().iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        ["tenant", "id", "z"]);
    assert_eq!(table.columns.iter().map(|c| c.pk).collect::<Vec<_>>(), [3, 0, 2, 1]);
    assert_eq!(table.indexes[0].name, "i2");
    assert_eq!(table.indexes[1].name, "i1");
    round_trip(&table, &Registry::default(), "json");
}

#[test]
fn default_presence_null_empty_string_and_literal_null_have_distinct_wire_values() {
    let registry = Registry::default();
    let bytes = encoded(&sample(), &registry, "json");
    let mut rows = Vec::new();
    let report = registry.import("json", &mut bytes.as_slice(), None, |_, row| {
        rows.push(row);
        Ok(())
    }).unwrap();
    assert_eq!(&report.columns[..8], headers());
    assert_eq!(&report.columns[8..], ["has_default", "default"]);
    assert_eq!(rows[0][8..], [text("false"), None]);
    assert_eq!(rows[1][8..], [text("true"), text("")]);
    assert_eq!(rows[3][8..], [text("true"), None]);
    assert_eq!(rows[4][8..], [text("true"), text("NULL")]);
    assert_eq!(rows[6][8..], [None, None]);
    assert_eq!(Structure::from_rows(&report.columns, rows).unwrap(), sample());
}

#[test]
fn extended_metadata_round_trips_through_registered_strategies() {
    let mut registry = Registry::default();
    registry.register_importer("xml", Xml);
    let table = sample();
    for format in [" .CsV ", "json", "xml", "xlsx"] {
        round_trip(&table, &registry, format);
    }
    registry.register_exporter("xml", Xml::named());
    round_trip(&table, &registry, "xml");
}

#[test]
fn sql_strategies_only_encode_and_decode_metadata_as_values() {
    let table = sample();
    let mut registry = Registry::default();
    for dialect in [Sql::Standard, Sql::Mysql, Sql::Postgres, Sql::Sqlite] {
        registry.register_exporter("sql", dialect.batched(3).unwrap());
        registry.register_importer("sql", dialect);
        round_trip(&table, &registry, "sql");
    }
}

#[test]
fn sql_target_cannot_drop_an_empty_header_or_coerce_default_text() {
    use SqlType::{Boolean, Number, Text};

    let mut registry = Registry::default();
    registry.register_importer("sql", Sql::Standard);
    let mut out = Vec::new();
    let target = SqlOptions::new("metadata");
    let err = Structure::default().export(&registry, "sql", Some(target), &mut out).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidInput);
    assert!(out.is_empty());

    let mut table = Structure::from_rows(&headers(), [field("x")]).unwrap();
    table.columns[0].default = Some(DefaultValue::Text("0".into()));
    let mut wrong = [Text; 10];
    wrong[9] = Boolean;
    let bad = SqlOptions { types: &wrong, ..target };
    let err = table.export(&registry, "sql", Some(bad), &mut out).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidInput);
    assert!(err.to_string().contains("field default"));
    assert!(out.is_empty());

    let typed = SqlOptions {
        types: &[Text, Text, Text, Boolean, Number, Boolean, Boolean, Text, Boolean, Text],
        ..target
    };
    table.export(&registry, "sql", Some(typed), &mut out).unwrap();
    assert_eq!(Structure::import(&registry, "sql", &mut out.as_slice()).unwrap(), table);
}

#[test]
fn empty_header_only_structures_and_no_key_columns_are_supported() {
    let mut registry = Registry::default();
    registry.register_importer("xml", Xml);
    let no_keys = Structure::from_rows(&headers(), [field("x"), field("y")]).unwrap();
    assert!(no_keys.keys().is_empty());
    for format in ["csv", "json", "xml", "xlsx"] {
        round_trip(&Structure::default(), &registry, format);
        round_trip(&no_keys, &registry, format);
    }
    let err = Structure::from_rows(&headers(), [index("i", false, "x")]).unwrap_err();
    invalid(err, &["row 1", "kind", "without columns"]);
}

fn extended_headers() -> Vec<String> {
    let mut names = Vec::from(headers());
    names.extend(["has_default".into(), "default".into()]);
    names
}

#[test]
fn header_checked_even_with_no_rows_and_before_interpreting_data() {
    let registry = Registry::default();
    for width in [0, 1, 7, 9, 11] {
        let mut names = extended_headers();
        names.resize(width, "extra".into());
        invalid(Structure::from_rows(&names, []).unwrap_err(), &["header", "8 or 10"]);
    }
    for (i, expected) in extended_headers().iter().enumerate() {
        let mut names = extended_headers();
        names[i] = if i == 0 { String::new() } else { "kind".into() };
        for suffix in ["", "broken,,,,,,,,,\n"] {
            let csv = format!("{}\n{suffix}", names.join(","));
            let err = Structure::import(&registry, "csv", &mut csv.as_bytes()).unwrap_err();
            invalid(err, &[&format!("header field {}", i + 1), expected]);
        }
    }
    let mut swapped = headers();
    swapped.swap(2, 3);
    invalid(Structure::from_rows(&swapped, []).unwrap_err(), &["header field 3", "data_type"]);
    invalid(Structure::import(&registry, "csv", &mut &b""[..]).unwrap_err(), &["header"]);
}

#[test]
fn short_long_and_mixed_width_records_report_the_data_row() {
    for width in [0, 1, 7, 9, 10, 11] {
        let mut row = field("second");
        row.resize(width, None);
        let err = Structure::from_rows(&headers(), [field("first"), row]).unwrap_err();
        invalid(err, &["row 2", "expected 8", &format!("got {width}")]);
    }
    let err = Structure::from_rows(&extended_headers(), [field("short")]).unwrap_err();
    invalid(err, &["row 1", "expected 10"]);
    let csv = format!("{}\ncolumn,x,text,true,0,false,,\nindex,i\n", headers().join(","));
    let err = Structure::import(&Registry::default(), "csv", &mut csv.as_bytes()).unwrap_err();
    invalid(err, &["line 3", "row 2", "expected 8"]);
}

#[test]
fn blank_null_nul_and_repeated_names_fail_in_separate_namespaces() {
    for name in ["", " \t\u{3000}", "\0", "a\0b"] {
        bad_row(field(name), "name");
        bad_row(index(name, false, "x"), "name");
    }
    for mut row in [field("x"), index("ix", true, "x")] {
        row[1] = None;
        bad_row(row, "name");
    }
    bad_row(field("first"), "name");
    let err = Structure::from_rows(&headers(), [
        field("x"), index("i", true, "x"), index("i", false, "x"),
    ]).unwrap_err();
    invalid(err, &["row 3", "field name", "duplicate index"]);
    let table = Structure::from_rows(&headers(), [
        field("x"), field("X"), field(" x "), index("x", true, "x"),
    ]).unwrap();
    round_trip(&table, &Registry::default(), "json");
}

#[test]
fn identifier_limits_count_utf8_bytes_and_do_not_truncate() {
    let ascii = "a".repeat(MAX_IDENTIFIER_BYTES);
    let unicode = format!("{}{}", "字".repeat(MAX_IDENTIFIER_BYTES / 3),
        "x".repeat(MAX_IDENTIFIER_BYTES % 3));
    for exact in [ascii, unicode] {
        assert_eq!(exact.len(), MAX_IDENTIFIER_BYTES);
        let mut table = Structure::from_rows(&headers(), [
            field(&exact), index(&exact, false, ""),
        ]).unwrap();
        round_trip(&table, &Registry::default(), "csv");
        let long = format!("{exact}x");
        for row in [field(&long), index(&long, true, "")] {
            let err = Structure::from_rows(&headers(), [field("x"), row]).unwrap_err();
            invalid(err, &["row 2", "field name", "UTF-8 bytes"]);
        }
        table.indexes[0].name = long.clone();
        bad_export(&table, &["row 2", "name", "UTF-8 bytes"]);
        table.columns[0].name = long;
        bad_export(&table, &["row 1", "name", "UTF-8 bytes"]);
    }
}

#[test]
fn malformed_kinds_required_fields_and_booleans_identify_the_field() {
    for kind in [None, text(""), text("COLUMN"), text("view")] {
        let mut row = field("x");
        row[0] = kind;
        bad_row(row, "kind");
    }
    for (mut row, pos) in [(field("x"), 2), (index("i", true, "x"), 7)] {
        row[pos] = None;
        bad_row(row, &headers()[pos]);
    }
    for pos in [3, 5, 6] {
        for flag in [None, text("TRUE"), text("0"), text(""), text("true ")] {
            let mut row = if pos == 6 { index("i", true, "x") } else { field("x") };
            row[pos] = flag;
            bad_row(row, &headers()[pos]);
        }
    }
}

#[test]
fn stray_values_in_reserved_cells_cannot_disappear_on_reexport() {
    for pos in 2..=7 {
        let mut row = if pos >= 6 { field("x") } else { index("i", true, "x") };
        row[pos] = text("");
        bad_row(row, &headers()[pos]);
    }
    let names = extended_headers();
    for pos in 8..=9 {
        let mut row = index("i", false, "x");
        row.resize(10, None);
        row[pos] = text("false");
        let err = Structure::from_rows(&names, [row]).unwrap_err();
        invalid(err, &["row 1", &format!("field {}", names[pos]), "expected NULL"]);
    }
}

#[test]
fn a_default_requires_an_unambiguous_presence_flag() {
    let names = extended_headers();
    for flag in [None, text(""), text("1"), text("TRUE")] {
        let mut row = field("x");
        row.extend([flag, None]);
        let err = Structure::from_rows(&names, [row]).unwrap_err();
        invalid(err, &["row 1", "field has_default"]);
    }
    for unexpected in ["", "NULL", "00"] {
        let mut row = field("x");
        row.extend([text("false"), text(unexpected)]);
        let err = Structure::from_rows(&names, [row]).unwrap_err();
        invalid(err, &["row 1", "field default", "expected NULL"]);
    }
}

#[test]
fn malformed_key_positions_including_overflow_are_never_used_as_sizes() {
    for value in [None, text(""), text("+1"), text("-1"), text("01"), text("00"),
        text(" 1"), text("1.0"), text("一"), text("18446744073709551616"),
        text(&"9".repeat(2048)), text(&usize::MAX.to_string())]
    {
        let mut row = field("x");
        row[4] = value;
        bad_row(row, "pk");
    }
    let mut table = sample();
    table.columns[0].pk = usize::MAX;
    bad_export(&table, &["row 1", "field pk", "limit"]);
}

#[test]
fn key_gaps_and_duplicates_report_original_rows_including_interleaved_indexes() {
    let key = |name, pk| column(name, "int", false, pk, false);
    let err = Structure::from_rows(&headers(), [
        key("x", 1), index("i", false, "x"), key("z", 1),
    ]).unwrap_err();
    invalid(err, &["row 3", "field pk", "duplicate", "row 1"]);
    let err = Structure::from_rows(&headers(), [
        field("x"), index("i", true, "x"), key("z", 3), key("y", 1),
    ]).unwrap_err();
    invalid(err, &["row 3", "field pk", "contiguous"]);
    let err = Structure::from_rows(&headers(), [key("x", 2)]).unwrap_err();
    invalid(err, &["row 1", "field pk", "1..=1"]);
}

#[test]
fn invalid_typed_schemas_are_rejected_before_writing_any_bytes() {
    let mut table = sample();
    table.columns[0].pk = 3;
    bad_export(&table, &["row 1", "field pk", "contiguous"]);
    table.columns[0].pk = 1;
    bad_export(&table, &["row 3", "field pk", "duplicate"]);
    table.columns[0].pk = 2;
    table.indexes[1].name = table.indexes[0].name.clone();
    bad_export(&table, &["row 8", "duplicate index"]);
    table.columns[2].name = table.columns[0].name.clone();
    bad_export(&table, &["row 3", "duplicate column"]);
    table.columns[2].name.clear();
    bad_export(&table, &["row 3", "name", "blank"]);
}

#[test]
fn maximum_column_count_with_reverse_key_order_round_trips_then_one_more_fails() {
    let rows = (0..MAX_COLUMNS).map(|i| {
        column(&format!("c{i}"), "i", false, MAX_COLUMNS - i, false)
    });
    let mut table = Structure::from_rows(&headers(), rows).unwrap();
    assert_eq!(table.keys()[0].name, format!("c{}", MAX_COLUMNS - 1));
    let registry = Registry::default();
    let mut bytes = encoded(&table, &registry, "csv");
    let imported = Structure::import(&registry, "csv", &mut bytes.as_slice()).unwrap();
    assert_eq!(imported, table);
    bytes.extend_from_slice(b"column,extra,text,true,0,false,,\r\nunread");
    let mut input = bytes.as_slice();
    let err = Structure::import(&registry, "csv", &mut input).unwrap_err();
    let position = format!("row {}", MAX_COLUMNS + 1);
    invalid(err, &[&position, "column limit"]);
    assert_eq!(input, b"unread");
    let mut extra = table.columns[0].clone();
    extra.name = "extra".into();
    extra.pk = 0;
    table.columns.push(extra);
    bad_export(&table, &[&position, "column limit"]);
}

#[test]
fn index_count_is_bounded_independently_even_for_a_custom_importer() {
    struct Generated(usize);

    impl Importer for Generated {
        fn import(&self, _: &mut dyn BufRead, sink: &mut ImportSink<'_>) -> io::Result<()> {
            sink.set_columns(headers().to_vec())?;
            sink.push(field("x"))?;
            for i in 0..self.0 {
                assert!(!sink.is_full());
                sink.push(index(&format!("i{i}"), false, "x"))?;
                assert!(i < MAX_INDEXES, "accepted too many indexes");
            }
            Ok(())
        }
    }

    let mut registry = Registry::empty();
    registry.register_importer("custom", Generated(MAX_INDEXES));
    let mut table = Structure::import(&registry, ".CUSTOM", &mut io::empty()).unwrap();
    assert_eq!(table.indexes.len(), MAX_INDEXES);
    registry.register_importer("custom", Generated(MAX_INDEXES + 1));
    let err = Structure::import(&registry, "custom", &mut io::empty()).unwrap_err();
    let position = format!("row {}", MAX_INDEXES + 2);
    invalid(err, &[&position, "index limit"]);
    table.indexes.push(Index { name: "extra".into(), unique: false, definition: "x".into() });
    bad_export(&table, &[&position, "index limit"]);
}

#[test]
fn text_budget_counts_names_types_defaults_and_definitions_across_rows() {
    // x + int + 字 + i = 8 UTF-8 bytes. Move the large value into the decoder.
    let rows = |size| {
        let mut c = column("x", "int", true, 0, false);
        c.extend([text("true"), text("字")]);
        let mut i = index("i", true, "");
        i[7] = Some("a".repeat(size));
        i.extend([None, None]);
        [c, i]
    };
    let names = extended_headers();
    let mut table = Structure::from_rows(&names, rows(MAX_TEXT_BYTES - 8)).unwrap();
    table.indexes[0].name.push('y');
    bad_export(&table, &["row 2", "field definition", "text limit"]);
    drop(table);
    let err = Structure::from_rows(&names, rows(MAX_TEXT_BYTES - 7)).unwrap_err();
    invalid(err, &["row 2", "field definition", "text limit"]);
}

#[test]
fn metadata_errors_abort_in_the_callback_using_logical_not_physical_rows() {
    let registry = Registry::default();
    let csv = format!(
        "{}\ncolumn,x,text,true,0,false,,\nindex,i,,,,,true,\"x\n+ 1\"\n\
         column,x,text,false,0,true,,\nremaining",
        headers().join(","),
    );
    let mut bytes = csv.as_bytes();
    let err = Structure::import(&registry, "csv", &mut bytes).unwrap_err();
    invalid(err, &["row 3", "field name", "duplicate column"]);
    assert_eq!(bytes, b"remaining");
}

#[test]
fn corrupted_and_truncated_documents_do_not_return_partial_tables() {
    let registry = Registry::default();
    let data = encoded(&sample(), &registry, "json");
    // The JSON exporter appends one optional newline after the closing brace.
    assert!(data.ends_with(b"}\n"));
    for end in 0..data.len() - 1 {
        let err = Structure::import(&registry, "json", &mut &data[..end]).unwrap_err();
        invalid(err, &["line", "column"]);
    }
    let mut trailing = data;
    trailing.extend_from_slice(b"extra");
    let err = Structure::import(&registry, "json", &mut trailing.as_slice()).unwrap_err();
    invalid(err, &["line 2", "column"]);
    let mut csv = encoded(&sample(), &registry, "csv");
    csv.extend_from_slice(b"column,x,\"unterminated");
    invalid(Structure::import(&registry, "csv", &mut csv.as_slice()).unwrap_err(), &["line"]);
    let mut invalid_utf8 = headers().join(",").into_bytes();
    invalid_utf8.extend_from_slice(b"\ncolumn,\xff,text,true,0,false,,\n");
    let err = Structure::import(&registry, "csv", &mut invalid_utf8.as_slice()).unwrap_err();
    invalid(err, &["line 2"]);
}

#[test]
fn directions_and_io_failures_preserve_their_error_kind() {
    struct Failed;
    impl Read for Failed {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::new(ErrorKind::ConnectionReset, "synthetic read failure"))
        }
    }
    impl Write for Failed {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(ErrorKind::BrokenPipe, "synthetic write failure"))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let registry = Registry::default();
    for format in ["sql", "xml", "missing"] {
        let mut bytes = &b"untouched"[..];
        let err = Structure::import(&registry, format, &mut bytes).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Unsupported);
        assert_eq!(bytes, b"untouched");
    }
    for format in ["csv", "json"] {
        let bytes = encoded(&sample(), &registry, format);
        let mut reader = BufReader::new(bytes.as_slice().chain(Failed));
        let err = Structure::import(&registry, format, &mut reader).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::ConnectionReset);
        assert_eq!(err.to_string(), "synthetic read failure");
        let err = sample().export(&registry, format, None, &mut Failed).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::BrokenPipe);
        assert_eq!(err.to_string(), "synthetic write failure");
    }
}

#[test]
fn syntax_errors_without_line_numbers_include_consumed_utf8_bytes() {
    let mut registry = Registry::default();
    registry.register_importer("sql", Sql::Standard);
    registry.register_importer("xml", Xml);
    for format in ["sql", "xml"] {
        let mut bytes = encoded(&sample(), &registry, format);
        let incomplete = if format == "sql" { "INSERT INTO \"未闭合" } else { "<未闭合" };
        if format == "xml" {
            let end = bytes.windows(8).position(|s| s == b"</table>").unwrap();
            bytes.truncate(end);
        }
        bytes.extend_from_slice(incomplete.as_bytes());
        let mut input = BufReader::with_capacity(1, bytes.as_slice());
        let err = Structure::import(&registry, format, &mut input).unwrap_err();
        let consumed = bytes.len() - input.get_ref().len() - input.buffer().len();
        assert!(consumed > 0);
        invalid(err, &[&format!("consumed {consumed} bytes")]);
    }
}
