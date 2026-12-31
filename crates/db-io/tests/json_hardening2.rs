use db_io::{ExportOptions, Json, Registry, Row};
use std::io::{BufRead, BufReader, ErrorKind, Read};

fn rejected(input: &mut dyn BufRead, delivered: usize) -> String {
    let mut count = 0;
    let err = Registry::default()
        .import("json", input, None, |_, _| {
            count += 1;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidData, "{err}");
    assert_eq!(count, delivered, "{err}");
    err.to_string()
}

// Split every escape and multi-byte character across reads. Apply both the
// raw text checks and the JSON strategy's decoded limits on each pass.
fn decode(registry: &Registry, data: &[u8]) -> (Vec<String>, Vec<Row>) {
    let mut input = BufReader::with_capacity(1, data);
    let mut rows = Vec::new();
    let report = registry
        .import_text_with_limits("json", &mut input, None, data.len() as u64, data.len(), |_, row| {
            rows.push(row);
            Ok(())
        })
        .unwrap();
    assert_eq!(report.rows, rows.len());
    (report.columns, rows)
}

fn round_trip(registry: &Registry, data: &str, names: &[&str], rows: &[Row]) -> String {
    let table = decode(registry, data.as_bytes());
    assert_eq!(table.0, names);
    assert_eq!(table.1, rows);
    let mut out = Vec::new();
    let count = registry
        .export("json", &ExportOptions::new(&table.0), &table.1, &mut out)
        .unwrap();
    assert_eq!(count, rows.len());
    assert_eq!(decode(registry, &out), table);
    String::from_utf8(out).unwrap()
}

#[test]
fn escaped_del_and_c1_in_names_and_values_survive_checked_reimport() {
    let controls: String = (127u8..=159).map(char::from).collect();
    let escapes: String = (127u8..=159).map(|n| format!("\\u{n:04x}")).collect();
    let text = format!("中{controls}\u{a0}🙂");
    let encoded = format!("中{escapes}\u{a0}🙂");
    let data = format!(r#"[{{"{encoded}":"{encoded}"}}]"#);
    let json = Json::with_limits(1, text.len(), text.len());
    let mut registry = Registry::empty();
    registry.register_importer("json", json);
    registry.register_exporter("json", json);
    let out = round_trip(&registry, &data, &[&text], &[vec![Some(text.clone())]]);
    assert_eq!(out.matches(&encoded).count(), 2);
}

#[test]
fn impossible_utf8_prefixes_are_invalid_even_if_the_stream_ends_there() {
    let prefix = "[{\"键\":null},\r\n{\"键\":\"中";
    for bad in [[0xe0, 0x9f], [0xed, 0xa0], [0xf0, 0x8f], [0xf4, 0x90]] {
        for suffix in ["", "unread"] {
            let data = [prefix.as_bytes(), &bad, suffix.as_bytes()].concat();
            for size in [1, data.len()] {
                let mut input = BufReader::with_capacity(size, data.as_slice());
                assert_eq!(
                    rejected(&mut input, 1),
                    "invalid JSON UTF-8 at line 2, column 12, row 2"
                );
                let mut rest = String::new();
                input.read_to_string(&mut rest).unwrap();
                assert_eq!(rest, suffix);
            }
        }
    }
}

#[test]
fn impossible_surrogate_prefixes_do_not_request_another_hex_digit() {
    let prefix = "{\"columns\":[\"x\"],\"rows\":[[null],\r[\"中";
    for (bad, reason, column) in [
        (r"\udC", "invalid JSON Unicode", 7),
        (r"\uDF", "invalid JSON Unicode", 7),
        (r"\uD800\u0", "invalid JSON low surrogate", 14),
        (r"\uDBFF\ue", "invalid JSON low surrogate", 14),
        (r"\uD800\uDb", "invalid JSON low surrogate", 14),
    ] {
        for suffix in ["", "00unread"] {
            let data = format!("{prefix}{bad}{suffix}");
            let mut input = data.as_bytes();
            assert_eq!(
                rejected(&mut input, 1),
                format!("{reason} at line 2, column {column}, row 2")
            );
            assert_eq!(input, suffix.as_bytes());
        }
    }
}

#[test]
fn eof_between_rows_does_not_blame_an_empty_or_already_delivered_row() {
    for (start, row) in [("[", "{}"), (r#"{"columns":[],"rows":["#, "[]")] {
        for (tail, delivered, context) in [
            ("", 0, ""),
            (row, 1, ""),
            (&format!("{row},{row}"), 2, ""),
            (&format!("{row},"), 1, ", row 2"),
        ] {
            let data = format!("\u{feff}{start}{tail}\r\n \t");
            let mut input = BufReader::with_capacity(1, data.as_bytes());
            assert_eq!(
                rejected(&mut input, delivered),
                format!("unexpected end of JSON at line 2, column 3{context}")
            );
        }
    }
}

#[test]
fn valid_prefixes_of_raw_and_escaped_keys_point_to_the_missing_byte() {
    // Valid second bytes immediately adjacent to the four illegal prefixes.
    let raw = "\u{800}\u{d7ff}\u{10000}\u{10ffff}";
    let escaped = r"\u0800\uD7ff\uD800\udc00\uDbFf\udFFF";
    let prefix = format!("\u{feff}[{{\"{raw}\":null}},\r\n {{\"");
    for key in [raw, escaped] {
        let data = format!("{prefix}{key}");
        for len in 0..=key.len() {
            let mut input = BufReader::with_capacity(1, &data.as_bytes()[..prefix.len() + len]);
            assert_eq!(
                rejected(&mut input, 1),
                format!("unexpected end of JSON at line 2, column {}, row 2", 4 + len)
            );
        }
    }
}

#[test]
fn surrogate_prefixes_cover_all_four_high_and_low_lead_bytes() {
    let mut text = String::new();
    for high in [0, 0x100, 0x200, 0x3ff] {
        for low in [0, 0x1ff, 0x200, 0x3ff] {
            text.push(char::from_u32(0x10000 + (high << 10) + low).unwrap());
        }
    }
    let escapes: String = text.encode_utf16().map(|u| format!("\\u{u:04X}")).collect();
    let data = format!(r#"[{{"{escapes}":"{text}"}},{{"{text}":"{escapes}"}}]"#);
    let rows = vec![vec![Some(text.clone())]; 2];
    round_trip(&Registry::default(), &data, &[&text], &rows);
}

fn rejected_at_limit(input: &mut &[u8], bytes: usize, delivered: usize) -> String {
    let mut count = 0;
    let err = Registry::default()
        .import_text_with_limits("json", input, None, bytes as u64, bytes, |_, _| {
            count += 1;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidData);
    assert_eq!(count, delivered);
    err.to_string()
}

#[test]
fn nested_cells_stop_at_the_opener_even_at_the_raw_input_limit() {
    for (start, row) in [
        (r#"[{"v":"\u005b\u007b"},"#, r#"{"v":"#),
        (r#"{"columns":["v"],"rows":[["\u005b\u007b"],"#, "["),
    ] {
        for nested in ["[]", "{}"] {
            let data = format!("{start}\r\n{row}{nested}");
            let mut input = data.as_bytes();
            let err = rejected_at_limit(&mut input, data.len() - 1, 1);
            assert_eq!(err, format!("nested JSON cell at line 2, column {}, row 2", row.len() + 1));
            assert_eq!(input, nested.as_bytes());
        }
    }
}

#[test]
fn a_literal_backslash_u_is_decoded_once_and_collides_before_the_colon() {
    // The first two keys decode to NUL and six printable characters.
    let start = r#"[{"\u0000":null,"\\u0000":null},{"\u0000":null,"\\u0000":null,"#;
    let prefix = format!("{start}\n  \"\\u005cu0000\"");
    let data = format!("{prefix}:null}}]");
    let mut input = data.as_bytes();
    let err = rejected_at_limit(&mut input, prefix.len(), 1);
    assert_eq!(err, "duplicate JSON key at line 2, column 3, row 2");
    assert_eq!(input, b":null}]");
}

#[test]
fn omitting_a_previously_null_field_is_detected_after_reordering() {
    let start = r#"[{"":null,"键":null},{"键":"null","":""}"#;
    let registry = Registry::default();
    let rows = [vec![None, None], vec![Some("".into()), Some("null".into())]];
    round_trip(&registry, &format!("{start}]"), &["", "键"], &rows);
    for partial in [r#"{"":null"#, r#"{"\u952e":null"#, "{"] {
        let data = format!("{start},\n{partial}}}]");
        let mut input = data.as_bytes();
        let col = partial.len() + 1;
        assert_eq!(
            rejected(&mut input, 2),
            format!("missing JSON key at line 2, column {col}, row 3")
        );
        assert_eq!(input, b"}]");
    }
}

#[test]
fn empty_rows_count_toward_the_limit_before_a_change_of_shape() {
    for (start, tail, reason) in [
        ("[{},{}", r#",{"x":null}]"#, "unknown JSON key"),
        (r#"{"columns":[],"rows":[[],[]"#, ",[null]]}", "JSON row exceeds header width"),
    ] {
        let data = format!("{start}{tail}");
        let mut input = data.as_bytes();
        let report = Registry::default()
            .import("json", &mut input, Some(2), |columns, row| {
                assert!(columns.is_empty() && row.is_empty());
                Ok(())
            })
            .unwrap();
        assert!(report.columns.is_empty());
        assert_eq!(report.rows, 2);
        assert_eq!(input, tail.as_bytes());
        let err = rejected(&mut data.as_bytes(), 2);
        assert!(err.starts_with(reason) && err.ends_with(", row 3"), "{err}");
    }
}

#[test]
fn adjacent_integers_and_rounding_boundaries_remain_distinct_in_both_layouts() {
    let values = [
        "9007199254740992", "9007199254740993",
        "9223372036854775807", "9223372036854775808",
        "-9223372036854775808", "-9223372036854775809",
        "18446744073709551615", "18446744073709551616",
        "340282366920938463463374607431768211456",
        "1.0000000000000001", "1.0000000000000002",
        "4.9406564584124654e-324", "1e-325", "1.7976931348623159E+308",
    ];
    let rows: Vec<Row> = values.iter().map(|&n| vec![Some(n.to_owned())]).collect();
    let objects = values.map(|n| format!(r#"{{"n":{n}}}"#)).join(",");
    let arrays = values.map(|n| format!("[{n}]")).join(",");
    let strings = values.map(|n| format!(r#"["{n}"]"#)).join(",");
    let expected = format!("{{\"columns\":[\"n\"],\"rows\":[{strings}]}}\n");
    for data in [format!("[{objects}]"), format!(r#"{{"columns":["n"],"rows":[{arrays}]}}"#)] {
        let out = round_trip(&Registry::default(), &data, &["n"], &rows);
        assert_eq!(out, expected);
    }
}
