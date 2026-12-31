use db_io::{ExportOptions, Json, Registry, Row};
use std::io::{self, BufRead, BufReader, ErrorKind, Read};

fn limited(columns: usize, value: usize, record: usize) -> Registry {
    let json = Json::with_limits(columns, value, record);
    let mut registry = Registry::empty();
    registry.register_importer("json", json);
    registry.register_exporter("json", json);
    registry
}

fn rejected(registry: &Registry, input: &mut dyn BufRead, delivered: usize) -> String {
    let mut count = 0;
    let err = registry
        .import("json", input, None, |_, _| {
            count += 1;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidData, "{err}");
    assert_eq!(count, delivered, "{err}");
    err.to_string()
}

fn decode(registry: &Registry, bytes: &[u8], columns: &[&str]) -> (Vec<String>, Vec<Row>) {
    let mut rows = Vec::new();
    let mut input = BufReader::with_capacity(3, bytes);
    let report = registry
        .import("json", &mut input, None, |names, row| {
            assert_eq!(names, columns);
            rows.push(row);
            Ok(())
        })
        .unwrap();
    assert_eq!(report.columns, columns);
    assert_eq!(report.rows, rows.len());
    (report.columns, rows)
}

fn round_trip(registry: &Registry, data: &str, columns: &[&str], rows: &[Row]) -> String {
    let (names, decoded) = decode(registry, data.as_bytes(), columns);
    assert_eq!(decoded, rows);
    let mut out = Vec::new();
    let count = registry
        .export("json", &ExportOptions::new(&names), &decoded, &mut out)
        .unwrap();
    assert_eq!(count, rows.len());
    assert_eq!(decode(registry, &out, columns), (names, decoded));
    String::from_utf8(out).unwrap()
}

#[test]
fn truncated_scalars_point_to_the_missing_byte_in_both_layouts() {
    let registry = Registry::default();
    for (first_lines, row) in [
        ("[\n{\"中\":null},", r#"{"中": "#),
        ("{\"columns\":[\"中\"],\"rows\":[\r[null],", "[ "),
    ] {
        let prefix = format!("\u{feff}{first_lines}\r\n{row}");
        for scalar in [
            "-0.1230E+0042",
            "1e-09",
            "true",
            "false",
            "null",
            r#""中😀\u0000\uD800\uDC00\\""#,
        ] {
            let data = format!("{prefix}{scalar}");
            // Include cuts inside UTF-8, escapes, and after a complete scalar
            // whose enclosing row still needs a closing delimiter.
            for len in 0..=scalar.len() {
                let bytes = &data.as_bytes()[..prefix.len() + len];
                let mut input = BufReader::with_capacity(1, bytes);
                let error = rejected(&registry, &mut input, 1);
                let column = row.len() + len + 1;
                assert!(error.contains("unexpected end of JSON"), "{error}");
                assert!(error.ends_with(&format!("line 3, column {column}, row 2")), "{error}");
            }
        }
    }
}

#[test]
fn every_cut_in_an_escaped_envelope_reports_the_exact_byte_column() {
    let registry = Registry::default();
    let first = r#"{"\u0063olumns":["字段"],"ro\u0077s":[[false]"#;
    let second = r#",[-0.125E-03]"#;
    let data = format!("{first}{second}]}}");
    for end in 0..data.len() {
        let delivered =
            usize::from(end >= first.len()) + usize::from(end >= first.len() + second.len());
        let error = rejected(&registry, &mut &data.as_bytes()[..end], delivered);
        let location = format!("unexpected end of JSON at line 1, column {}", end + 1);
        assert_eq!(error.split(", row ").next(), Some(location.as_str()), "{error}");
    }
}

#[test]
fn limit_locations_and_unread_suffixes_are_independent_of_buffer_size() {
    let registry = limited(1, 12, 12);
    for (before, excess, rest) in [
        (r#"{"x":-12.345E+000"#, "", "1tail"),
        (r#"{"x":"abcdefghijkl"#, "z", "tail"),
        (r#"{"x":"abcdefgh\ud83d\ude00"#, "中", "tail"),
        (r#"{"x":"123456789"#, r#"\ud800\udc00"#, "tail"),
    ] {
        let data = format!("\u{feff}[\r\n{before}{excess}{rest}");
        let column = before.len() + 1;
        for capacity in 1..=data.len() {
            let mut input = BufReader::with_capacity(capacity, data.as_bytes());
            let error = rejected(&registry, &mut input, 0);
            assert_eq!(
                error,
                format!("JSON value byte limit exceeded at line 2, column {column}, row 1")
            );
            let mut unread = String::new();
            input.read_to_string(&mut unread).unwrap();
            assert_eq!(unread, rest);
        }
    }
}

#[test]
fn eof_before_a_field_is_not_a_column_overflow() {
    let registry = limited(1, 1, 1);
    for (data, in_row) in [
        (r#"{"columns":["x", "#, false),
        (r#"{"columns":["x"],"rows":[[0, "#, true),
        (r#"[{"x":0, "#, true),
    ] {
        let error = rejected(&registry, &mut data.as_bytes(), 0);
        let context = if in_row { ", row 1" } else { "" };
        assert_eq!(
            error,
            format!("unexpected end of JSON at line 1, column {}{context}", data.len() + 1)
        );
    }
}

#[test]
fn impossible_scalar_prefixes_stop_before_the_offending_byte() {
    let registry = limited(1, 8, 8);
    for (valid_prefix, bad_byte) in [
        ("0", "1"),
        ("-0", "0"),
        ("-", "."),
        ("1.", "e"),
        ("1e+", "-"),
        ("1E-2", "."),
        ("", "+"),
        ("", "N"),
        ("fals", "E"),
        ("true", "0"),
        ("null", "x"),
    ] {
        let suffix = format!("{bad_byte}unread_payload");
        let data = format!(r#"[{{"x":{valid_prefix}{suffix}"#);
        let mut input = data.as_bytes();
        let error = rejected(&registry, &mut input, 0);
        assert!(error.ends_with("line 1, column 7, row 1"), "{error}");
        assert!(!error.contains("payload"));
        assert_eq!(input, suffix.as_bytes());
    }
}

#[test]
fn repeated_envelope_keys_are_identified_before_their_values() {
    let registry = Registry::default();
    for (prefix, key, delivered) in [
        (r#"{"columns":[],"#, r#""\u0063olumns""#, 0),
        (r#"{"columns":[],"rows":[[]],"#, r#""ro\u0077s""#, 1),
        (r#"{"columns":[],"rows":[],"#, r#""columns""#, 0),
    ] {
        let data = format!("{prefix}\n {key}:unread");
        let mut input = data.as_bytes();
        let error = rejected(&registry, &mut input, delivered);
        assert_eq!(error, "duplicate JSON key at line 2, column 2");
        assert_eq!(input, b":unread");
    }
}

#[test]
fn deep_cells_are_rejected_without_consuming_even_the_first_opener() {
    let registry = Registry::default();
    for (open, close) in [("[", "]"), (r#"{"k":"#, "}")] {
        let nested = format!("{}0{}", open.repeat(65_536), close.repeat(65_536));
        for (first, second, end) in [
            (r#"[{"v":null}"#, r#"{"v":"#, "}]"),
            (r#"{"columns":["v"],"rows":[[null]"#, "[", "]]}"),
        ] {
            let data = format!("{first},\r\n{second}{nested}{end}");
            let mut input = data.as_bytes();
            let error = rejected(&registry, &mut input, 1);
            assert_eq!(
                error,
                format!("nested JSON cell at line 2, column {}, row 2", second.len() + 1)
            );
            assert_eq!(input.len(), nested.len() + end.len());

            let mut input = data.as_bytes();
            let report = registry.import("json", &mut input, Some(1), |_, _| Ok(())).unwrap();
            assert_eq!(report.rows, 1);
            assert_eq!(input, &data.as_bytes()[first.len()..]);
        }
    }
}

#[test]
fn escaped_keys_collide_with_raw_keys_before_the_colon_even_for_null_slots() {
    let registry = Registry::default();
    for (key, escaped) in [
        ("😀", r#"\ud83D\uDe00"#),
        (r#"\t"#, r#"\u0009"#),
        ("/", r#"\/"#),
        ("", ""),
    ] {
        for delivered in [0, 1] {
            let first = format!(r#"{{"{key}":null,"x":0}},"#).repeat(delivered);
            let data = format!("[{first}{{\"{key}\":null,\n  \"{escaped}\":unread");
            let mut input = data.as_bytes();
            let error = rejected(&registry, &mut input, delivered);
            assert_eq!(
                error,
                format!("duplicate JSON key at line 2, column 3, row {}", delivered + 1)
            );
            assert_eq!(input, b":unread");
        }
    }
}

#[test]
fn object_alignment_uses_decoded_code_points_without_normalization() {
    // Precomposed é and e followed by U+0301 are distinct keys.
    let data = r#"[{"é":null,"e\u0301":"","\ud83d\ude00":"001","A":true},
                   {"A":false,"😀":"null","é":null,"\u00e9":"\u0000"}]"#;
    round_trip(
        &Registry::default(),
        data,
        &["é", "e\u{301}", "😀", "A"],
        &[
            vec![None, Some("".into()), Some("001".into()), Some("true".into())],
            vec![Some("\0".into()), None, Some("null".into()), Some("false".into())],
        ],
    );
}

#[test]
fn empty_tables_and_zero_width_rows_keep_their_distinct_shapes_with_zero_budgets() {
    let zero = limited(0, 0, 0);
    for (data, count) in [
        ("[]", 0),
        (r#"{"columns":[],"rows":[]}"#, 0),
        ("[{}, {}, {}]", 3),
        (r#"{"columns":[],"rows":[[],[],[]]}"#, 3),
    ] {
        let json = round_trip(&zero, data, &[], &vec![vec![]; count]);
        let values = if count == 0 { "" } else { "[],[],[]" };
        assert_eq!(json, format!("{{\"columns\":[],\"rows\":[{values}]}}\n"));
    }
    let two = limited(2, 0, 0);
    let names = ["", ""];
    round_trip(&two, r#"{"columns":["",""],"rows":[]}"#, &names, &[]);
    round_trip(
        &two,
        r#"{"columns":["",""],"rows":[[null,""],["",null]]}"#,
        &names,
        &[vec![None, Some("".into())], vec![Some("".into()), None]],
    );
}

#[test]
fn long_integer_fraction_and_exponent_retain_every_digit_and_sign() {
    let digits = "9876543210".repeat(4096);
    let zeros = "0".repeat(32_768);
    let padded = format!("{zeros}123");
    let decimal = format!("-0.{digits}00E+{zeros}4000");
    let data = format!(
        r#"[{{"a":"{padded}","b":{digits},"c":{decimal}}},
            {{"c":1e-0007,"a":-0,"b":-0.00E+000}}]"#
    );
    let registry = limited(3, decimal.len(), padded.len() + digits.len() + decimal.len());
    let json = round_trip(
        &registry,
        &data,
        &["a", "b", "c"],
        &[
            vec![Some(padded), Some(digits), Some(decimal)],
            vec![Some("-0".into()), Some("-0.00E+000".into()), Some("1e-0007".into())],
        ],
    );
    assert!(json.contains(r#"["-0","-0.00E+000","1e-0007"]"#));
}

#[test]
fn invalid_numbers_are_rejected_at_the_token_start_in_both_layouts() {
    let registry = Registry::default();
    for bad in [
        "00", "01", "-00", "-01e2", "00.5", "+0", "0.", "-.1", "-", "1.e2",
        "1e", "1e-", "1E+", "1e++2", "1E-0.1", "1e2e3", "1_0", "0x1", "NaN", "∞",
    ] {
        for (prefix, end) in [
            (r#"{"columns":["x"],"rows":[["#, "]]}"),
            (r#"[{"x":"#, "}]"),
        ] {
            let data = format!("{prefix}\r\n  {bad}{end}");
            let error = rejected(&registry, &mut data.as_bytes(), 0);
            assert_eq!(error, "invalid JSON scalar at line 2, column 3, row 1", "{bad}");
        }
    }
}

#[test]
fn escaped_controls_and_surrogate_pairs_charge_decoded_bytes_once() {
    let controls: String = (0u8..32).map(char::from).collect();
    let escaped: String = (0u8..32).map(|b| format!("\\u{b:04x}")).collect();
    let key = format!("{controls}\u{10000}");
    let text = format!("{controls}\u{10ffff}");
    let data = format!(r#"[{{"{escaped}\uD800\uDC00":"{escaped}\uDBFF\uDFFF"}}]"#);
    let registry = limited(1, 36, 36);
    let json = round_trip(&registry, &data, &[&key], &[vec![Some(text)]]);
    assert_eq!(json.matches(&escaped).count(), 2);
    assert!(json.trim_end_matches('\n').bytes().all(|b| b >= 32));
    for (value_limit, record_limit, reason) in [(35, 36, "value"), (36, 35, "record")] {
        let small = limited(1, value_limit, record_limit);
        for prefix in [r#"[{""#, r#"[{"x":""#, r#"{"columns":["x"],"rows":[[""#] {
            let input = format!("{prefix}{escaped}\\uD800\\uDC00unread");
            let mut rest = input.as_bytes();
            let error = rejected(&small, &mut rest, 0);
            let column = prefix.len() + escaped.len() + 1;
            assert!(error.contains(&format!("{reason} byte limit")), "{error}");
            assert!(error.ends_with(&format!("column {column}, row 1")), "{error}");
            assert_eq!(rest, b"unread");
        }
    }
}

#[test]
fn raw_controls_and_broken_pairs_fail_in_a_later_positional_row() {
    let registry = Registry::default();
    let prefix = "{\"columns\":[\"x\"],\"rows\":[[null],\n[\"中";
    for (bad, column) in [
        ("\0", 6),
        ("\r", 6),
        ("\n", 6),
        (r#"\uDC00"#, 7),
        (r#"\uD800x"#, 12),
        (r#"\uD800\q"#, 13),
        (r#"\uD800\uD800"#, 14),
        (r#"\uD800\uDC0z"#, 17),
    ] {
        let data = format!("{prefix}{bad}\"]]}}");
        let mut input = BufReader::with_capacity(1, data.as_bytes());
        let error = rejected(&registry, &mut input, 1);
        assert!(error.ends_with(&format!("line 2, column {column}, row 2")), "{error}");
    }
}

#[test]
fn default_object_column_limit_applies_before_an_extra_key() {
    let registry = Registry::default();
    let fields = (0..16_384)
        .map(|i| format!(r#""{i}":null"#))
        .collect::<Vec<_>>()
        .join(",");
    let valid = format!("[{{{fields}}}]");
    let report = registry
        .import("json", &mut valid.as_bytes(), None, |names, row| {
            assert_eq!(names.len(), 16_384);
            assert_eq!(names[16_383], "16383");
            assert_eq!(row.len(), 16_384);
            assert!(row.iter().all(Option::is_none));
            Ok(())
        })
        .unwrap();
    assert_eq!(report.rows, 1);
    let over = format!("[{{{fields}, \"extra\":null}}]");
    let mut input = over.as_bytes();
    let error = rejected(&registry, &mut input, 0);
    assert!(error.contains("column limit"), "{error}");
    assert_eq!(input, br#""extra":null}]"#);
}

// Generate two 8 MiB fields without keeping a second large input in memory.
fn large_row(last: &[u8]) -> impl BufRead + '_ {
    let size = Json::DEFAULT_MAX_VALUE_BYTES as u64;
    BufReader::new(
        br#"{"columns":["v","v",""],"rows":[[""#
            .as_slice()
            .chain(io::repeat(b'0').take(size - 4))
            .chain(br#"\ud83d\ude00",-0.1E+"#.as_slice())
            .chain(io::repeat(b'0').take(size - 7))
            .chain(b"7,".as_slice())
            .chain(last),
    )
}

#[test]
fn default_string_number_and_record_limits_are_inclusive_in_both_directions() {
    let registry = Registry::default();
    let size = Json::DEFAULT_MAX_VALUE_BYTES;
    let report = registry
        .import("json", &mut large_row(b"null]]}"), None, |names, mut row| {
            assert_eq!(names, ["v", "v", ""]);
            let text = row[0].as_deref().unwrap();
            let number = row[1].as_deref().unwrap();
            assert_eq!(text.len(), size);
            assert!(text.ends_with('😀'));
            assert_eq!(number.len(), size);
            assert!(number.starts_with("-0.1E+") && number.ends_with('7'));
            assert_eq!(text.len() + number.len(), Json::DEFAULT_MAX_RECORD_BYTES);
            assert_eq!(row[2], None);
            let options = ExportOptions::new(names);
            assert_eq!(registry.export("json", &options, [&row], &mut io::sink())?, 1);

            // No part of an invalid row should reach the writer.
            for (index, reason) in [(2, "record"), (0, "value")] {
                row[index].get_or_insert_default().push('0');
                let mut out = Vec::new();
                let error = registry.export("json", &options, [&row], &mut out).unwrap_err();
                assert_eq!(error.kind(), ErrorKind::InvalidData);
                assert!(error.to_string().contains(reason), "{error}");
                assert_eq!(out, br#"{"columns":["v","v",""],"rows":["#);
                row[index].as_mut().unwrap().pop();
            }
            Ok(())
        })
        .unwrap();
    assert_eq!(report.rows, 1);

    let mut input = large_row(b"0]]}");
    let error = rejected(&registry, &mut input, 0);
    assert!(error.contains("record byte limit"), "{error}");
    let mut rest = Vec::new();
    input.read_to_end(&mut rest).unwrap();
    assert_eq!(rest, b"0]]}");
}

#[test]
fn overlong_number_stops_before_the_first_excess_digit() {
    let registry = Registry::default();
    let size = Json::DEFAULT_MAX_VALUE_BYTES;
    let stream = br#"[{"x":"#
        .as_slice()
        .chain(io::repeat(b'9').take(size as u64 + 1))
        .chain(b"unread".as_slice());
    let mut input = BufReader::new(stream);
    let error = rejected(&registry, &mut input, 0);
    assert_eq!(
        error,
        format!("JSON value byte limit exceeded at line 1, column {}, row 1", size + 7)
    );
    let mut rest = Vec::new();
    input.read_to_end(&mut rest).unwrap();
    assert_eq!(rest, b"9unread");
}

#[test]
fn reader_failure_at_an_incomplete_token_is_not_a_syntax_error() {
    struct Failure;
    impl Read for Failure {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::new(ErrorKind::UnexpectedEof, "synthetic read failure"))
        }
    }

    let registry = Registry::default();
    for tail in ["-0.1e+", "true", "nul", r#""\uD800\"#, r#""\uD800\uDC"#] {
        let prefix = format!(r#"[{{"v":{tail}"#);
        let mut reader = BufReader::new(prefix.as_bytes().chain(Failure));
        let error = registry
            .import("json", &mut reader, None, |_, _| panic!())
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnexpectedEof);
        assert_eq!(error.to_string(), "synthetic read failure");
    }
}
