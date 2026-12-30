use db_io::{structure, Cell, ExportOptions, Exporter, Json, Registry, Row};
use std::io::{self, BufReader, ErrorKind, Read};

fn text(value: &str) -> Cell {
    Some(value.to_owned())
}

fn limited(columns: usize, value: usize, record: usize) -> Registry {
    let strategy = Json::with_limits(columns, value, record);
    let mut registry = Registry::empty();
    registry.register_importer(".JSON", strategy);
    registry.register_exporter("json", strategy);
    registry
}

fn encode(registry: &Registry, columns: &[String], rows: &[Row]) -> String {
    let mut out = Vec::new();
    let count = registry.export("json", &ExportOptions::new(columns), rows, &mut out).unwrap();
    assert_eq!(count, rows.len());
    String::from_utf8(out).unwrap()
}

// Force signatures, UTF-8 sequences, surrogate pairs and CRLF across buffers.
fn decode(registry: &Registry, data: &[u8]) -> (Vec<String>, Vec<Row>) {
    let mut input = BufReader::with_capacity(1, data);
    let mut rows = Vec::new();
    let report = registry.import(" .JsOn ", &mut input, None, |columns, row| {
        assert_eq!(columns.len(), row.len());
        rows.push(row);
        Ok(())
    }).unwrap();
    assert_eq!(report.rows, rows.len());
    (report.columns, rows)
}

fn rejected(registry: &Registry, data: &[u8], delivered: usize) -> String {
    let mut calls = 0;
    let mut input = BufReader::with_capacity(1, data);
    let error = registry.import("json", &mut input, None, |_, _| {
        calls += 1;
        Ok(())
    }).unwrap_err();
    assert_eq!(calls, delivered, "{error}");
    assert_eq!(error.kind(), ErrorKind::InvalidData, "{error}");
    let message = error.to_string();
    assert!(message.contains("line ") && message.contains("column "), "{message}");
    message
}

#[test]
fn positional_export_keeps_repeated_and_empty_labels_and_never_infers_types() {
    let registry = Registry::default();
    let columns = ["", "值", "值", "", "值", "ok"].map(String::from);
    let rows = [
        vec![None, text(""), text("null"), text("NULL"), text("001"), text("true")],
        vec![text("-0"), text("1.00E+99"), text(" 2 "), text("false"), text("0"), None],
    ];
    let data = encode(&registry, &columns, &rows);
    assert_eq!(data, concat!(
        r#"{"columns":["","值","值","","值","ok"],"rows":["#,
        r#"[null,"","null","NULL","001","true"],"#,
        r#"["-0","1.00E+99"," 2 ","false","0",null]]}"#, "\n"
    ));
    assert_eq!(decode(&registry, data.as_bytes()), (columns.to_vec(), rows.to_vec()));
}

#[test]
fn native_scalars_preserve_lexemes_and_objects_align_by_decoded_key() {
    let registry = Registry::default();
    let objects = br#"[
        {"z":-0,"a":true,"":null,"n":18446744073709551617},
        {"n":-1.2300E+4000,"":"", "\u0061":false,"z":"-0"}
    ]"#;
    let positional = br#"{
        "\u0063olumns":["z","a","","n"],"r\u006fws":[
            [-0,true,null,18446744073709551617],["-0",false,"",-1.2300E+4000]
        ]}"#;
    let (columns, rows) = decode(&registry, objects);
    assert_eq!(columns, ["z", "a", "", "n"]);
    assert_eq!(rows, [
        vec![text("-0"), text("true"), None, text("18446744073709551617")],
        vec![text("-0"), text("false"), text(""), text("-1.2300E+4000")],
    ]);
    let data = encode(&registry, &columns, &rows);
    assert!(data.contains(r#"[["-0","true",null,"18446744073709551617"],"#));
    assert!(data.contains(r#"["-0","false","","-1.2300E+4000"]"#));
    assert_eq!(decode(&registry, positional), (columns.clone(), rows.clone()));
    assert_eq!(decode(&registry, data.as_bytes()), (columns, rows));
}

#[test]
fn empty_tables_zero_width_records_and_structure_metadata_round_trip() {
    let registry = Registry::default();
    let columns = structure::headers();
    let rows = [
        structure::column("号", "decimal(20,5)", true, 2, false),
        structure::index("ix", true, "lower('A')"),
    ];
    for records in [&rows[..0], &rows[..]] {
        let data = encode(&registry, &columns, records);
        assert_eq!(decode(&registry, data.as_bytes()), (columns.to_vec(), records.to_vec()));
    }
    assert_eq!(decode(&registry, b"[]"), (vec![], vec![]));
    let empty_rows = vec![vec![], vec![]];
    let data = encode(&registry, &[], &empty_rows);
    assert_eq!(decode(&registry, data.as_bytes()), (vec![], empty_rows.clone()));
    assert_eq!(decode(&registry, b"[{},{}]"), (vec![], empty_rows));
}

#[test]
fn missing_extra_and_repeated_keys_are_distinct_even_when_null_or_escaped() {
    let registry = Registry::default();
    for (data, delivered, reason) in [
        (r#"[{"a":null,"\u0061":2}]"#, 0, "duplicate"),
        (r#"[{"a":1},{"a":null,"a":null}]"#, 1, "duplicate"),
        (r#"[{"a":1,"b":null},{"b":null}]"#, 1, "missing"),
        (r#"[{"a":null},{}]"#, 1, "missing"),
        (r#"[{},{"a":null}]"#, 1, "unknown"),
        (r#"[{"a":null},{"a":null,"b":0}]"#, 1, "unknown"),
        (r#"[{"a":1},{"A":1}]"#, 1, "unknown"),
    ] {
        let error = rejected(&registry, data.as_bytes(), delivered);
        assert!(error.contains(reason), "{error}");
        assert!(error.ends_with(&format!("row {}", delivered + 1)), "{error}");
    }
    for prefix in [r#"[{"a":1,"a""#, r#"[{"a":1},{"a":1,"other""#] {
        let data = format!("{prefix}:unread");
        let mut input = data.as_bytes();
        assert!(registry.import("json", &mut input, None, |_, _| Ok(())).is_err());
        assert_eq!(input, b":unread");
    }
}

#[test]
fn nested_cells_stop_at_opening_token_but_json_inside_a_string_is_text() {
    let registry = Registry::default();
    for prefix in [r#"[{"v":"#, r#"{"columns":["v"],"rows":[["#] {
        for nested in ["[]", r#"{"k":[0]}"#, "[[[[", "{{{{"] {
            let input = format!("{prefix}{nested}");
            let mut rest = input.as_bytes();
            let error = registry.import("json", &mut rest, None, |_, _| panic!()).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidData);
            assert!(error.to_string().contains("nested JSON cell"));
            assert_eq!(rest, nested.as_bytes());
        }
    }
    let (_, rows) = decode(&registry, br#"[{"v":"{\"k\":[0]}"},{"v":"[]"}]"#);
    assert_eq!(rows, [vec![text(r#"{"k":[0]}"#)], vec![text("[]")]]);
}

#[test]
fn requires_one_document_and_strict_envelope_and_row_shapes() {
    let registry = Registry::default();
    for data in [
        "", "null", "42", r#"{"x":1}"#, "{\"x\":1}\n{\"x\":2}", "[[1]]",
        r#"{"rows":[],"columns":[]}"#, r#"{"columns":[null],"rows":[]}"#,
        r#"{"columns":[],"columns":[],"rows":[]}"#, r#"{"columns":[],"rows":[{}]}"#,
        r#"{"columns":[],"rows":[],"other":1}"#, r#"{"columns":[],"rows":[],}"#,
        r#"{"columns":["a"],"rows":[[]]}"#, r#"{"columns":["a"],"rows":[[1,2]]}"#,
        r#"{"columns":["a"],"rows":[[1,]]}"#, r#"[{"x":1,}]"#, "[1]", "[] []",
    ] {
        rejected(&registry, data.as_bytes(), 0);
    }
    for data in [
        r#"[{"a":1},]"#, "[{}]\n[{}]", r#"{"columns":[],"rows":[[]]}!"#,
        r#"{"columns":["a"],"rows":[[1],[]]}"#, r#"{"columns":["a"],"rows":[[1],[2,3]]}"#,
    ] {
        rejected(&registry, data.as_bytes(), 1);
    }
}

#[test]
fn invalid_unquoted_scalars_are_never_coerced() {
    let registry = Registry::default();
    for value in [
        "", "n", "nul", "nullx", "TRUE", "FALSE", "true0", "NaN", "Infinity", "+1",
        "-", "01", "-00", ".1", "1.", "1e", "1e+", "0x10", "1 2", "1_000", "1/*x*/",
    ] {
        let data = format!(r#"[{{"v":{value}}}]"#);
        let message = rejected(&registry, data.as_bytes(), 0);
        assert!(message.ends_with("row 1"), "{message}");
    }
}

#[test]
fn split_bom_escapes_and_unicode_boundaries_decode_once() {
    let registry = Registry::default();
    let data = concat!(
        "\u{feff}",
        r#"[{"\u4E2D\uD83D\uDE03":"\"\\\/\b\f\n\r\t\u0000\\u0000"},"#,
        r#"{"中😃":"\u007F\u0080\u07FF\u0800\uD7FF\uE000\uFFFF\uD800\uDC00\uDBFF\uDFFF"}]"#
    );
    let (columns, rows) = decode(&registry, data.as_bytes());
    assert_eq!(columns, ["中😃"]);
    assert_eq!(rows[0], [text("\"\\/\x08\x0c\n\r\t\0\\u0000")]);
    let boundaries = "\u{7f}\u{80}\u{7ff}\u{800}\u{d7ff}\u{e000}\u{ffff}\u{10000}\u{10ffff}";
    assert_eq!(rows[1], [text(boundaries)]);
    let raw = encode(&registry, &columns, &rows);
    assert_eq!(decode(&registry, raw.as_bytes()), (columns, rows));
}

#[test]
fn all_c0_controls_are_escaped_on_output_and_rejected_raw_in_names_and_values() {
    let registry = Registry::default();
    let controls: String = (0u8..32).map(char::from).collect();
    let columns = [format!("\"\\{controls}")];
    let rows = [vec![text(&controls)]];
    let data = encode(&registry, &columns, &rows);
    assert!(data.trim_end_matches('\n').bytes().all(|b| b >= 32));
    for byte in 0u8..32 {
        assert_eq!(data.matches(&format!("\\u{byte:04x}")).count(), 2);
        for prefix in [r#"[{""#, r#"[{"a":""#, r#"{"columns":[""#] {
            let bad = format!("{prefix}{}\"", char::from(byte));
            let error = rejected(&registry, bad.as_bytes(), 0);
            assert!(error.contains("unescaped control"), "{error}");
        }
    }
    assert_eq!(decode(&registry, data.as_bytes()), (columns.to_vec(), rows.to_vec()));
}

#[test]
fn rejects_malformed_unicode_escapes_utf8_and_bom_prefixes() {
    let registry = Registry::default();
    for bad in [
        r#"\0"#, r#"\x41"#, r#"\uXYZW"#, r#"\u000"#, r#"\uD800"#, r#"\uDC00"#,
        r#"\uDFFF"#, r#"\uD800\uD800"#, r#"\uD800\uE000"#, r#"\uDBFFx\uDC00"#,
        r#"\uD800\Udc00"#, r#"\uDD00\uD800"#,
    ] {
        for data in [format!(r#"[{{"{bad}":1}}]"#), format!(r#"[{{"x":"{bad}"}}]"#)] {
            rejected(&registry, data.as_bytes(), 0);
        }
    }
    for bytes in [
        &b"\x80"[..], b"\xc0\xaf", b"\xc2x", b"\xe0\x80\x80", b"\xed\xa0\x80",
        b"\xf0\x80\x80\x80", b"\xf4\x90\x80\x80", b"\xf5\x80\x80\x80", b"\xff",
    ] {
        let bad = [br#"[{"x":"\u0061"#.as_slice(), bytes, br#""}]"#].concat();
        let error = rejected(&registry, &bad, 0);
        assert!(error.contains("UTF-8") && error.contains("column 14,"), "{error}");
    }
    for bytes in [&b"\xef"[..], b"\xef\xbb", b"\xef\xbb\xbf", b"\xef\xbb\xbf\xef\xbb\xbf[]"] {
        assert!(rejected(&registry, bytes, 0).ends_with("line 1, column 1"));
    }
}

#[test]
fn errors_locate_physical_lines_byte_columns_and_logical_rows_without_echoing_data() {
    let registry = Registry::default();
    for newline in ["\n", "\r", "\r\n"] {
        let prefix = format!("\u{feff}[{newline}{{\"中\":0}},{newline}");
        for (bad, column) in [
            (r#"{"中": [1]}"#, 9),
            (r#"{"中": -01}"#, 9),
            (r#"{"中": "\q"}"#, 11),
            (r#"{"中": "\u12zz"}"#, 14),
            (r#"{"中": "x"#, 12),
            (r#"{"中" 1}"#, 8),
            (r#"{"unknown_field":123}"#, 2),
            (r#"{}"#, 2),
        ] {
            let data = format!("{prefix}{bad}]");
            let error = rejected(&registry, data.as_bytes(), 1);
            assert!(!error.contains("unknown_field"));
            assert!(error.ends_with(&format!("line 3, column {column}, row 2")), "{error}");
        }
    }
    for (data, location, delivered) in [
        (" \n\t!", "line 2, column 2", 0),
        ("[]\r\n  xyz", "line 2, column 3", 0),
        ("{\n \"rows\":[]}", "line 2, column 2", 0),
        ("{\"columns\":[\"a\"],\n\"rows\":[[0],\n []]}", "line 3, column 3, row 2", 1),
        ("[{\n \"x\":\"abc", "line 2, column 10, row 1", 0),
        ("[{}]\n\0", "line 2, column 1", 1),
    ] {
        let error = rejected(&registry, data.as_bytes(), delivered);
        assert!(error.ends_with(location), "{error}");
    }
}

#[test]
fn all_incomplete_prefixes_fail_even_after_a_delivered_row() {
    let registry = Registry::default();
    for (first, second, suffix) in [
        ("\u{feff}[{\"中\":\"\\uD83D\\uDE00\"}", r#",{"中":"😃"}"#, "]"),
        (r#"{"columns":["x"],"rows":[[null]"#, r#",["a\"b"]"#, "]}"),
    ] {
        let document = format!("{first}{second}{suffix}");
        let first_end = first.len();
        let second_end = first.len() + second.len();
        assert_eq!(decode(&registry, document.as_bytes()).1.len(), 2);
        for end in 0..document.len() {
            let delivered = usize::from(end >= first_end) + usize::from(end >= second_end);
            rejected(&registry, &document.as_bytes()[..end], delivered);
        }
    }
}

#[test]
fn default_width_accepts_16384_and_refuses_the_next_column_before_writing() {
    let registry = Registry::default();
    assert_eq!(Json::DEFAULT_MAX_COLUMNS, 16_384);
    let mut columns = vec!["x".to_owned(); Json::DEFAULT_MAX_COLUMNS];
    let data = encode(&registry, &columns, &[vec![None; columns.len()]]);
    let (header, rows) = decode(&registry, data.as_bytes());
    assert_eq!(header, columns);
    assert_eq!(rows[0], vec![None; columns.len()]);
    columns.push("x".into());
    let mut out = Vec::new();
    let never = std::iter::from_fn(|| -> Option<Row> { panic!("polled a row") });
    let error = registry.export("json", &ExportOptions::new(&columns), never, &mut out).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert!(out.is_empty());
    let wide = format!(r#"{{"columns":[{}"x"],"rows":[]}}"#, "\"x\",".repeat(16_384));
    assert!(rejected(&registry, wide.as_bytes(), 0).contains("column limit"));
    let custom = limited(16_385, 1, 16_385);
    assert_eq!(decode(&custom, wide.as_bytes()), (columns, vec![]));
}

#[test]
fn width_and_column_limits_stop_before_the_first_excess_field() {
    for (max, prefix, error) in [
        (1, r#"{"columns":["x", "#, "column limit"),
        (1, r#"[{"x":null, "#, "column limit"),
        (1, r#"{"columns":["x"],"rows":[[0, "#, "column limit"),
        (2, r#"{"columns":["x"],"rows":[[0, "#, "header width"),
        (2, r#"{"columns":[],"rows":[["#, "header width"),
        (0, r#"[{"#, "column limit"),
    ] {
        let data = format!("{prefix}unread");
        let mut input = data.as_bytes();
        let err = limited(max, 8, 8).import("json", &mut input, None, |_, _| panic!()).unwrap_err();
        assert!(err.to_string().contains(error), "{err}");
        assert_eq!(input, b"unread");
    }
    let zero = limited(0, 0, 0);
    for data in ["[{}]", r#"{"columns":[],"rows":[[]]}"#] {
        assert_eq!(decode(&zero, data.as_bytes()), (vec![], vec![vec![]]));
    }
}

#[test]
fn value_limit_counts_decoded_utf8_and_preserved_scalar_spelling() {
    let registry = limited(2, 4, 8);
    let data = br#"[{"\ud83d\ude00":"\u4e2d\u000a","n":true},{"n":1e+2,"\ud83d\ude00":null}]"#;
    let (names, rows) = decode(&registry, data);
    assert_eq!(names, ["😀", "n"]);
    assert_eq!(rows, [vec![text("中\n"), text("true")], vec![None, text("1e+2")]]);
    let output = encode(&registry, &names, &rows);
    assert_eq!(decode(&registry, output.as_bytes()), (names, rows));
    for bad in [
        r#"[{"😀a":1}]"#, r#"{"columns":["\u4e2d12"],"rows":[]}"#,
        r#"[{"x":"\ud83d\ude00x"}]"#, r#"[{"x":"a😀"}]"#, r#"[{"x":false}]"#,
        r#"[{"x":12345}]"#, r#"{"columns":["x"],"rows":[["12345"]]}"#,
    ] {
        let error = rejected(&registry, bad.as_bytes(), 0);
        assert!(error.contains("value byte limit"), "{error}");
    }
    let zero = limited(2, 0, 0);
    let data = encode(&zero, &["".into(), "".into()], &[vec![None, text("")]]);
    assert_eq!(decode(&zero, data.as_bytes()).1, [vec![None, text("")]]);
    assert!(rejected(&zero, br#"[{"":0}]"#, 0).contains("value byte limit"));
}

#[test]
fn overlong_tokens_and_strings_fail_without_scanning_to_a_delimiter() {
    let registry = limited(1, 4, 8);
    for (prefix, unread) in [
        (r#"[{"x":"12345"#, "rest"),
        (r#"[{"x":1234"#, "5rest"),
        (r#"[{"12345"#, "rest"),
        (r#"{"columns":["12345"#, "rest"),
        (r#"{"columns":["x"],"rows":[["1234\u0000"#, "rest"),
    ] {
        let data = format!("{prefix}{unread}");
        let mut input = data.as_bytes();
        let error = registry.import("json", &mut input, None, |_, _| panic!()).unwrap_err();
        assert!(error.to_string().contains("value byte limit"));
        assert_eq!(input, unread.as_bytes());
    }
}

#[test]
fn default_value_limit_stops_a_streamed_unterminated_string() {
    assert_eq!(Json::DEFAULT_MAX_VALUE_BYTES, 8 * 1024 * 1024);
    assert_eq!(Json::DEFAULT_MAX_RECORD_BYTES, 16 * 1024 * 1024);
    let prefix = br#"[{"x":""#;
    let bytes = io::repeat(b'x').take(Json::DEFAULT_MAX_VALUE_BYTES as u64 + 2);
    let mut input = BufReader::new(prefix.as_slice().chain(bytes));
    let error = Registry::default().import("json", &mut input, None, |_, _| panic!()).unwrap_err();
    assert!(error.to_string().contains("value byte limit"));
    assert_eq!(input.bytes().collect::<io::Result<Vec<_>>>().unwrap(), b"x");
}

#[test]
fn cumulative_budget_is_independent_for_each_header_key_set_and_data_row() {
    let registry = limited(3, 4, 5);
    let data = br#"[{"abc":true,"de":0},{"de":null,"abc":"1234"},{"abc":12,"de":345}]"#;
    let (columns, rows) = decode(&registry, data);
    assert_eq!(rows.len(), 3);
    let output = encode(&registry, &columns, &rows);
    assert_eq!(decode(&registry, output.as_bytes()), (columns, rows));
    for (bad, delivered) in [
        (r#"[{"abc":1,"def":0}]"#, 0),
        (r#"{"columns":["abc","def"],"rows":[]}"#, 0),
        (r#"{"columns":["a","b"],"rows":[[true,10]]}"#, 0),
        (r#"[{"a":"中","b":"\u4e2d"}]"#, 0),
        (r#"[{"a":1,"b":2},{"b":123,"a":456}]"#, 1),
    ] {
        let error = rejected(&registry, bad.as_bytes(), delivered);
        assert!(error.contains("record byte limit"), "{error}");
    }
}

#[test]
fn export_validates_each_record_before_its_prefix_and_direct_calls_check_width() {
    let registry = limited(2, 4, 5);
    for names in [vec!["12345".into()], vec!["abc".into(), "def".into()]] {
        let mut out = Vec::new();
        let options = ExportOptions::new(&names);
        let error = registry.export("json", &options, Vec::<Row>::new(), &mut out).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert!(out.is_empty());
    }
    let names = ["a".into(), "b".into()];
    let options = ExportOptions::new(&names);
    for bad in [vec![None, text("x😀")], vec![text("123"), text("456")]] {
        let mut out = Vec::new();
        let rows = [vec![None, text("")], bad];
        let error = registry.export("json", &options, rows, &mut out).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert_eq!(out, br#"{"columns":["a","b"],"rows":[[null,""]"#);
    }
    let mut out = Vec::new();
    assert!(Json.write_row(&options, 1, &[None], &mut out).is_err());
    assert!(out.is_empty());
}

#[test]
fn row_limits_leave_unvalidated_bytes_untouched_in_both_layouts() {
    let registry = limited(2, 4, 5);
    for (prefix, limit, names) in [
        ("[", 0, vec![]),
        (r#"{"columns":["x","x"],"rows":["#, 0, vec!["x", "x"]),
        (r#"[{"x":0},{"x":1}"#, 2, vec!["x"]),
        (r#"{"columns":["x"],"rows":[[0],[1]"#, 2, vec!["x"]),
    ] {
        let data = format!("{prefix} , broken");
        let mut input = data.as_bytes();
        let mut calls = 0;
        let report = registry.import("json", &mut input, Some(limit), |header, row| {
            assert_eq!(header, names);
            assert_eq!(row, [Some(calls.to_string())]);
            calls += 1;
            Ok(())
        }).unwrap();
        assert_eq!(calls, limit);
        assert_eq!(report.columns, names);
        assert_eq!(report.rows, limit);
        assert_eq!(input, b" , broken");
        rejected(&registry, data.as_bytes(), limit);
    }
}

#[test]
fn limited_export_closes_the_document_without_polling_past_the_last_row() {
    let registry = limited(1, 4, 5);
    let columns = ["x".into()];
    for limit in [0, 2] {
        let mut options = ExportOptions::new(&columns);
        options.limit = Some(limit);
        let rows = (0..).map(|i| {
            assert!(i < limit);
            [Some(i.to_string())]
        });
        let mut out = Vec::new();
        assert_eq!(registry.export("json", &options, rows, &mut out).unwrap(), limit);
        let (header, rows) = decode(&registry, &out);
        assert_eq!(header, columns);
        assert_eq!(rows.len(), limit);
    }
}

#[test]
fn callback_errors_keep_their_original_kind_and_do_not_consume_separators() {
    let registry = Registry::default();
    for prefix in [r#"[{"x":null}"#, r#"{"columns":["x"],"rows":[[null]"#] {
        let data = format!("{prefix} , more");
        let mut input = data.as_bytes();
        let error = registry.import("json", &mut input, None, |_, _| {
            Err(io::Error::new(ErrorKind::InvalidData, "callback stopped"))
        }).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
        assert_eq!(error.to_string(), "callback stopped");
        assert_eq!(input, b" , more");
    }
}

struct FailedReader(ErrorKind);

impl Read for FailedReader {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::new(self.0, "source stopped"))
    }
}

#[test]
fn reader_errors_remain_distinct_from_corrupt_input_even_during_bom_detection() {
    let registry = Registry::default();
    for (prefix, calls) in [
        (&b""[..], 0),
        (b"\xef", 0),
        (br#"[{"x":1},{"x":"\u00"#, 1),
        (br#"{"columns":["x"],"rows":[["a"],["b"#, 1),
    ] {
        for kind in [ErrorKind::InvalidData, ErrorKind::UnexpectedEof] {
            let mut reader = BufReader::new(prefix.chain(FailedReader(kind)));
            let mut delivered = 0;
            let error = registry.import("json", &mut reader, None, |_, _| {
                delivered += 1;
                Ok(())
            }).unwrap_err();
            assert_eq!(delivered, calls);
            assert_eq!(error.kind(), kind);
            assert_eq!(error.to_string(), "source stopped");
        }
    }
}

#[test]
fn writer_errors_propagate_before_polling_the_next_row() {
    let registry = Registry::default();
    let columns = ["x".into()];
    let options = ExportOptions::new(&columns);
    let prefix = br#"{"columns":["x"],"rows":[["#;
    let mut storage = vec![0; prefix.len()];
    let mut out = storage.as_mut_slice();
    let mut polls = 0;
    let source = std::iter::from_fn(|| {
        polls += 1;
        assert_eq!(polls, 1);
        Some([text("abc")])
    });
    let err = registry.export("json", &options, source, &mut out).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::WriteZero);
    assert_eq!(storage, prefix);
}
