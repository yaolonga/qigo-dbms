use super::*;
use std::io::BufReader;

fn names(values: &[&str]) -> Vec<String> {
    values.iter().map(|s| s.to_string()).collect()
}

fn text(value: &str) -> Cell {
    Some(value.to_owned())
}

fn encode(format: &str, options: &ExportOptions<'_>, rows: &[Row]) -> io::Result<String> {
    let mut bytes = Vec::new();
    let count = Registry::default().export(format, options, rows, &mut bytes)?;
    assert_eq!(count, rows.len().min(options.limit.unwrap_or(usize::MAX)));
    Ok(String::from_utf8(bytes).unwrap())
}

fn decode(format: &str, bytes: &[u8]) -> io::Result<(Vec<String>, Vec<Row>)> {
    let mut rows = Vec::new();
    // Force UTF-8, BOM, escaped quotes, CRLF and surrogate pairs across buffers.
    let mut input = BufReader::with_capacity(1, bytes);
    let report = Registry::default().import(format, &mut input, None, |columns, row| {
        assert_eq!(columns.len(), row.len());
        rows.push(row);
        Ok(())
    })?;
    assert_eq!(report.rows, rows.len());
    Ok((report.columns, rows))
}

#[test]
fn positional_round_trip_keeps_duplicate_names_nulls_and_text() {
    let columns = names(&["", "id", "id", "价,\r\n\"格\"", "🙂"]);
    let rows = vec![
        vec![None, text("001"), text("9223372036854775807"), text(""), text(" \t")],
        vec![text("NULL"), text("false"), text("a,b"), text("\""), text("a\r\nb\nc\rd")],
        vec![text("栖构"), text("1.20e-3"), text("\\N"), text("\u{feff}"), None],
    ];
    for format in ["csv", "json"] {
        let data = encode(format, &ExportOptions::new(&columns), &rows).unwrap();
        let (header, result) = decode(format, data.as_bytes()).unwrap();
        assert_eq!(header, columns);
        assert_eq!(result, rows);
    }
}

#[test]
fn empty_tables_preserve_columns_and_have_complete_documents() {
    let columns = names(&["a", "b"]);
    let mut options = ExportOptions::new(&columns);
    options.sql = Some(SqlOptions::new("t"));
    let csv = encode("csv", &options, &[]).unwrap();
    assert_eq!(csv, "\"a\",\"b\"\r\n");
    assert_eq!(decode("csv", csv.as_bytes()).unwrap(), (columns.clone(), vec![]));
    let json = encode("json", &options, &[]).unwrap();
    assert_eq!(json, "{\"columns\":[\"a\",\"b\"],\"rows\":[]}\n");
    assert_eq!(decode("json", json.as_bytes()).unwrap(), (columns.clone(), vec![]));
    assert_eq!(encode("sql", &options, &[]).unwrap(), "");
    assert_eq!(
        encode("xml", &options, &[]).unwrap(),
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<table><columns>\
         <column>a</column><column>b</column></columns><rows>\n</rows></table>\n"
    );
}

#[test]
fn zero_columns_and_zero_width_records_are_explicit() {
    let options = ExportOptions::new(&[]);
    for format in ["csv", "json"] {
        let data = encode(format, &options, &[]).unwrap();
        assert_eq!(decode(format, data.as_bytes()).unwrap(), (vec![], vec![]));
    }
    assert!(encode("csv", &options, &[vec![]]).is_err());
    let data = encode("json", &options, &[vec![]]).unwrap();
    assert_eq!(decode("json", data.as_bytes()).unwrap(), (vec![], vec![vec![]]));
    assert_eq!(decode("json", b"[]").unwrap(), (vec![], vec![]));
    assert!(encode("xml", &options, &[vec![]]).unwrap().contains("<row></row>"));
}

#[test]
fn csv_bare_empty_quoted_empty_and_trailing_delimiters_differ() {
    let source = "\u{feff}\"a\",b,c,d\r\n,\"\",NULL,\r1,\"2\"\"3\", 4 ,\n5,6,7,";
    let (header, rows) = decode("csv", source.as_bytes()).unwrap();
    assert_eq!(header, names(&["a", "b", "c", "d"]));
    assert_eq!(rows[0], [None, text(""), text("NULL"), None]);
    assert_eq!(rows[1], [text("1"), text("2\"3"), text(" 4 "), None]);
    assert_eq!(rows[2], [text("5"), text("6"), text("7"), None]);
    assert_eq!(rows.len(), 3);
    let data = encode("csv", &ExportOptions::new(&header), &rows[..1]).unwrap();
    assert!(data.ends_with(",\"\",\"NULL\",\r\n"));
}

#[test]
fn csv_first_character_can_share_a_bom_prefix_and_blank_line_is_one_null() {
    let (header, rows) = decode("csv", "Ａ\r\n\r\n\"\"\nlast".as_bytes()).unwrap();
    assert_eq!(header, names(&["Ａ"]));
    assert_eq!(rows, [vec![None], vec![text("")], vec![text("last")]]);
    assert_eq!(decode("csv", b"\xef\xbb\xbf").unwrap(), (vec![], vec![]));
}

#[test]
fn csv_rejects_broken_quotes_utf8_and_ragged_rows() {
    for bytes in [
        &b"h\na\"b"[..],
        b"h\n\"a\"x",
        b"h\n\"a\" ",
        b"h\n\"a\n",
        b"h\n\xff",
        b"a,b\n1",
        b"h\n1,2",
        b"\"h",
    ] {
        assert_eq!(decode("csv", bytes).unwrap_err().kind(), ErrorKind::InvalidData);
    }
}

#[test]
fn json_string_escapes_surrogates_and_raw_controls() {
    let json = br#" [ { "k" : "\"\\\/\b\f\n\r\t\u0000\u4e2d\ud83d\ude00" } ] "#;
    let (_, rows) = decode("json", json).unwrap();
    assert_eq!(rows, [vec![text("\"\\/\x08\x0c\n\r\t\0中😀")]]);
    let columns = names(&["\"\\\n"]);
    let control: String = (0..32).map(char::from).collect();
    let rows = vec![vec![text(&control)]];
    let data = encode("json", &ExportOptions::new(&columns), &rows).unwrap();
    assert!(data.contains(r#"\u0000\u0001"#));
    assert_eq!(decode("json", data.as_bytes()).unwrap(), (columns, rows));
}

#[test]
fn json_objects_follow_first_key_order_and_preserve_number_lexemes() {
    let input = "\u{feff} [ {\"z\": -0, \"a\":true, \"b\": null},\n\
                 {\"b\":-2.100E+3000, \"z\": 18446744073709551616, \"a\": false} ] ";
    let (header, rows) = decode("json", input.as_bytes()).unwrap();
    assert_eq!(header, names(&["z", "a", "b"]));
    assert_eq!(rows[0], [text("-0"), text("true"), None]);
    assert_eq!(rows[1], [text("18446744073709551616"), text("false"), text("-2.100E+3000")]);
    let data = encode("json", &ExportOptions::new(&header), &rows).unwrap();
    assert!(data.contains(r#"["-0","true",null]"#));
    assert_eq!(decode("json", data.as_bytes()).unwrap().1, rows);
}

#[test]
fn json_positional_accepts_whitespace_and_native_scalars() {
    let input = br#" { "columns" : [ "x", "x" ], "rows" : [ [0, null], [-0.1e-2, true] ] } "#;
    let (header, rows) = decode("json", input).unwrap();
    assert_eq!(header, names(&["x", "x"]));
    assert_eq!(rows, [vec![text("0"), None], vec![text("-0.1e-2"), text("true")]]);
}

#[test]
fn json_rejects_bad_escapes_and_invalid_scalars() {
    for scalar in [
        "+1", ".3", "0.", "01", "-01", "-", "1e", "1.e2", "1e+", "1E2x", "NaN",
        "Infinity", "truE", "None", "1 2", "[]", "{}", "", r#""\x20""#, r#""\u12zz""#,
        r#""\udfff""#, r#""\ud800\ud800""#, r#""\ud800\u0001""#, r#""\ud800""#, "\"a\n\"",
    ] {
        let data = format!(r#"[{{"a":{scalar}}}]"#);
        assert!(decode("json", data.as_bytes()).is_err(), "accepted {scalar:?}");
    }
    assert!(decode("json", b"[{\"x\":\"\xff\"}]").is_err());
}

#[test]
fn json_rejects_wrong_shape_trailing_data_and_inconsistent_objects() {
    for data in [
        "", "null", "{}", "[] []", "[{},]", "[{]", "[[]]", "[{\"a\":1,}]",
        r#"[{"a":1,"a":2}]"#,
        r#"[{"a":1},{"a":null,"a":2}]"#,
        r#"[{"a":1},{}]"#,
        r#"[{"a":1},{"b":1}]"#,
        r#"{"rows":[],"columns":[]}"#,
        r#"{"columns":[0],"rows":[]}"#,
        r#"{"columns":[],"rows":[[1]]}"#,
        r#"{"columns":["a"],"rows":[[]]}"#,
        r#"{"columns":["a"],"rows":[["x"],]}"#,
        r#"{"columns":["a"],"rows":[["x",]]}"#,
        r#"{"columns":["a"],"rows":[["x"]]"#,
        r#"{"columns":[],"rows":[],"extra":1}"#,
    ] {
        assert!(decode("json", data.as_bytes()).is_err(), "accepted {data:?}");
    }
}

#[test]
fn sql_quotes_each_identifier_and_keeps_typed_literals_distinct() {
    use SqlType::*;
    let columns = names(&["select", "a\"b", "n", "flag", "optional", "empty"]);
    let mut options = ExportOptions::new(&columns);
    options.sql = Some(SqlOptions {
        schema: "s\"1",
        table: "orders.2026",
        types: &[Text, Text, Number, Boolean, Number, Text],
    });
    let row = vec![
        text("001"), text("O'Brien\\\n栖构';--"), text("-12.30e+4"), text("TrUe"), None, text(""),
    ];
    let output = encode("sql", &options, &[row]).unwrap();
    assert_eq!(
        output,
        "INSERT INTO \"s\"\"1\".\"orders.2026\" (\"select\", \"a\"\"b\", \"n\", \"flag\", \
         \"optional\", \"empty\") VALUES ('001', 'O''Brien\\\n栖构'';--', -12.30e+4, TRUE, NULL, '');\n"
    );
}

#[test]
fn sql_defaults_to_text_and_handles_boolean_driver_spellings() {
    let columns = names(&["x"]);
    let mut options = ExportOptions::new(&columns);
    options.sql = Some(SqlOptions::new("t"));
    let rows = [vec![text("0")], vec![text("FALSE")], vec![text("NULL")]];
    let output = encode("sql", &options, &rows).unwrap();
    assert_eq!(
        output,
        "INSERT INTO \"t\" (\"x\") VALUES ('0');\n\
         INSERT INTO \"t\" (\"x\") VALUES ('FALSE');\n\
         INSERT INTO \"t\" (\"x\") VALUES ('NULL');\n"
    );
    options.sql.as_mut().unwrap().types = &[SqlType::Boolean];
    for (value, expected) in [
        ("0", "FALSE"), ("1", "TRUE"), ("f", "FALSE"), ("t", "TRUE"),
        ("F", "FALSE"), ("T", "TRUE"), ("False", "FALSE"), ("true", "TRUE"),
    ] {
        let output = encode("sql", &options, &[vec![text(value)]]).unwrap();
        assert!(output.ends_with(&format!("VALUES ({expected});\n")));
    }
}

#[test]
fn sql_rejects_invalid_typed_cells_before_writing_the_statement() {
    let columns = names(&["x"]);
    let mut options = ExportOptions::new(&columns);
    let registry = Registry::default();
    for (types, values) in [
        (&[SqlType::Number], &["1);--", "00", "1+1", " NaN", "0x11", "1e", "∞"][..]),
        (&[SqlType::Boolean], &["TRUE;", "2", "false ", "yes"][..]),
        (&[SqlType::Text], &["a\0b"][..]),
    ] {
        options.sql = Some(SqlOptions { types, ..SqlOptions::new("t") });
        for value in values {
            let mut out = Vec::new();
            let err = registry.export("sql", &options, [[text(value)]], &mut out).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            assert!(out.is_empty());
        }
    }
}

#[test]
fn sql_validates_targets_even_for_empty_exports() {
    let columns = names(&["x"]);
    let mut options = ExportOptions::new(&columns);
    assert_eq!(encode("sql", &options, &[]).unwrap_err().kind(), ErrorKind::InvalidInput);
    for table in ["", "bad\0table"] {
        options.sql = Some(SqlOptions::new(table));
        assert!(encode("sql", &options, &[]).is_err());
    }
    options.sql = Some(SqlOptions { types: &[SqlType::Text; 2], ..SqlOptions::new("t") });
    assert!(encode("sql", &options, &[]).is_err());
    for columns in [vec![], names(&[""]), names(&["x\0y"]), names(&["x", "x"])] {
        let mut options = ExportOptions::new(&columns);
        options.sql = Some(SqlOptions::new("t"));
        assert!(encode("sql", &options, &[]).is_err());
    }
}

#[test]
fn xml_entities_cr_null_and_empty_string_are_unambiguous() {
    let columns = names(&["a<&", "有 空格", "a<&"]);
    let rows = [vec![text("栖构<>&\"']]>🙂\r\n\t"), None, text("")]];
    let output = encode("xml", &ExportOptions::new(&columns), &rows).unwrap();
    assert_eq!(
        output,
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<table><columns>\
         <column>a&lt;&amp;</column><column>有 空格</column><column>a&lt;&amp;</column>\
         </columns><rows>\n<row><cell>栖构&lt;&gt;&amp;&quot;&apos;]]&gt;🙂&#13;\n\t</cell>\
         <cell null=\"true\"/><cell></cell></row>\n</rows></table>\n"
    );
}

#[test]
fn xml_rejects_illegal_characters_in_headers_and_cells() {
    for illegal in ["\0", "\u{8}", "\u{b}", "\u{1f}", "\u{fffe}", "\u{ffff}"] {
        let columns = names(&[illegal]);
        assert!(encode("xml", &ExportOptions::new(&columns), &[]).is_err());
        let columns = names(&["a"]);
        let result = encode("xml", &ExportOptions::new(&columns), &[vec![text(illegal)]]);
        assert_eq!(result.unwrap_err().kind(), ErrorKind::InvalidData);
    }
}

#[test]
fn structure_rows_keep_key_positions_and_index_definitions_as_data() {
    let headers = structure::headers();
    let mut options = ExportOptions::new(&headers);
    let rows = [
        structure::column("x", "decimal(20,5)", false, 2, true),
        structure::index("ix", true, "lower('A'), x < 2"),
    ];
    assert_eq!(rows[0][4], text("2"));
    assert_eq!(rows[0][6], None);
    assert_eq!(rows[1][4], None);
    assert_eq!(rows[1][6], text("true"));
    for format in ["csv", "json"] {
        let output = encode(format, &options, &rows).unwrap();
        let (columns, result) = decode(format, output.as_bytes()).unwrap();
        assert_eq!(columns, headers);
        assert_eq!(result, rows);
    }
    options.sql = Some(SqlOptions::new("metadata"));
    let sql = encode("sql", &options, &rows).unwrap();
    assert!(sql.contains("'lower(''A''), x < 2'"));
    let xml = encode("xml", &options, &rows).unwrap();
    assert!(xml.contains("lower(&apos;A&apos;), x &lt; 2"));
}

#[test]
fn sqlite_strategy_keeps_crlf_out_of_physical_script_lines() {
    let mut registry = Registry::default();
    registry.register_exporter("sql", Sql::Sqlite);
    let columns = names(&["x"]);
    let mut options = ExportOptions::new(&columns);
    options.sql = Some(SqlOptions::new("t"));
    let mut out = Vec::new();
    registry.export("sql", &options, [[text("a'\r\n栖构\n")]], &mut out).unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "INSERT INTO \"t\" (\"x\") VALUES ('a''' || char(13) || '' || char(10) || \
         '栖构' || char(10) || '');\n"
    );
}

#[test]
fn single_column_round_trip_preserves_blank_records_and_escape_combinations() {
    let columns = names(&["\u{feff}header"]);
    let parts = ["", "\"", ",", "\\", "\n", "\r", "\r\n", "\t", "栖", "🙂"];
    let mut rows = vec![vec![None]];
    for a in parts {
        for b in parts {
            for c in parts {
                rows.push(vec![Some(format!("{a}{b}{c}"))]);
            }
        }
    }
    rows.push(vec![None]);
    for format in ["csv", "json"] {
        let data = encode(format, &ExportOptions::new(&columns), &rows).unwrap();
        let (header, result) = decode(format, data.as_bytes()).unwrap();
        assert_eq!(header, columns);
        assert_eq!(result, rows);
    }
}
