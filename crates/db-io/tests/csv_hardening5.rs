use db_io::{Csv, ExportOptions, Exporter, Registry, Row};
use std::io::{self, ErrorKind, Read};

fn limited(columns: usize, field: usize, record: usize) -> Registry {
    let mut registry = Registry::empty();
    let csv = Csv::with_field_limits(columns, field, record);
    registry.register_importer("csv", csv);
    registry.register_exporter("csv", csv);
    registry
}

fn invalid(error: io::Error, message: &str) {
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert_eq!(error.to_string(), message);
}

fn rejected_header(registry: &Registry, columns: &[String], message: &str) {
    let rows = std::iter::from_fn(|| -> Option<Row> { panic!("polled past bad header") });
    let mut out = Vec::new();
    let error = registry
        .export("csv", &ExportOptions::new(columns), rows, &mut out)
        .unwrap_err();
    invalid(error, message);
    assert!(out.is_empty());
}

#[test]
fn an_extra_column_cannot_mask_earlier_bytes_of_a_duplicate_header() {
    let names = ["x", "x", "\"雪", "x"].map(String::from);
    let wire = "\"x\",\"x\",\"\"\"雪\",\"x\"\r\n".as_bytes();
    // The third name decodes a quote at byte 11 and 雪 at bytes 12..=14.
    // The comma at byte 16 must fit before there can be a fourth column.
    for (field, record, consumed, read, write) in [
        (1, 11, 12, "record exceeds 11 bytes (header, field 3)", "exceeds 11 bytes"),
        (1, 12, 12, "field exceeds 1 bytes (header, field 3)", "field 3 exceeds 1 bytes"),
        (4, 15, 16, "record exceeds 15 bytes (header, field 3)", "exceeds 15 bytes"),
        (4, 16, 16, "column limit 3 exceeded (header, field 4)", "exceeds column limit 3"),
    ] {
        let registry = limited(3, field, record);
        let mut input = wire;
        let error = registry.import("csv", &mut input, Some(0), |_, _| panic!()).unwrap_err();
        invalid(error, &format!("CSV line 1: {read}"));
        assert_eq!(input, &wire[consumed..]);
        rejected_header(&registry, &names, &format!("CSV header {write}"));
    }
}

#[test]
fn direct_null_row_at_max_index_charges_the_comma_before_the_extra_column() {
    let names = [String::new(), String::new()];
    for (record, read, write) in [
        (0, "record exceeds 0 bytes (row 1, field 1)", "exceeds 0 bytes"),
        (1, "column limit 1 exceeded (row 1, field 2)", "exceeds column limit 1"),
    ] {
        let mut input = &b"\n,"[..];
        let error = limited(1, 0, record)
            .import("csv", &mut input, None, |_, _| panic!())
            .unwrap_err();
        invalid(error, &format!("CSV line 2: {read}"));
        assert!(input.is_empty());

        let mut out = Vec::new();
        let error = Csv::with_field_limits(1, 0, record)
            .write_row(&ExportOptions::new(&names), usize::MAX, &[None, None], &mut out)
            .unwrap_err();
        invalid(error, &format!("CSV row {} {write}", usize::MAX));
        assert!(out.is_empty());
    }
}

#[test]
fn a_bom_lookalike_leaves_the_first_disallowed_column_unread() {
    let registry = limited(0, 0, 0);
    for name in ["Ａ", "\u{fefe}", "\u{fec0}"] {
        rejected_header(&registry, &[name.into()], "CSV header exceeds column limit 0");
        let data = format!("{name},x\r\n");
        for prefix in ["", "\u{feff}"] {
            let wire = format!("{prefix}{data}");
            let mut input = wire.as_bytes();
            let error = registry.import("csv", &mut input, Some(0), |_, _| panic!()).unwrap_err();
            invalid(error, "CSV line 1: column limit 0 exceeded (header, field 1)");
            assert_eq!(input, data.as_bytes());
        }
    }
}

#[test]
fn a_split_bom_probe_consumes_only_unavoidable_lookahead_at_zero_byte_limits() {
    // U+FEFE shares EF BB with the BOM. Only a buffer ending in a still
    // possible BOM prefix has to be consumed to inspect the next byte.
    let wire = "\u{fefe}x\n".as_bytes();
    for (registry, reason) in [
        (limited(1, 0, 8), "field exceeds 0 bytes"),
        (limited(1, 8, 0), "record exceeds 0 bytes"),
    ] {
        for split in 0..=wire.len() {
            let (a, b) = wire.split_at(split);
            let mut input = a.chain(b);
            let error = registry.import("csv", &mut input, None, |_, _| panic!()).unwrap_err();
            invalid(error, &format!("CSV line 1: {reason} (header, field 1)"));
            let mut rest = Vec::new();
            input.read_to_end(&mut rest).unwrap();
            let consumed = if split == 2 { 2 } else { 1 };
            assert_eq!(rest, &wire[consumed..], "split at {split}");
        }
    }
}

#[test]
fn zero_csv_budgets_distinguish_empty_input_from_a_bom_cut_by_the_raw_limit() {
    let registry = limited(0, 0, 0);
    let bom = b"\xef\xbb\xbf";
    for len in 0..=3 {
        for budget in 0..=3 {
            let mut input = &bom[..len];
            let result = registry.import_text_with_limits(
                "csv", &mut input, Some(0), budget as u64, 3, |_, _| panic!(),
            );
            if budget < len {
                let at = budget + 1;
                let message = format!("input byte limit {budget} exceeded at input byte {at}");
                invalid(result.unwrap_err(), &message);
                assert_eq!(input, &bom[budget..len]);
            } else if len == 1 || len == 2 {
                let message = format!("truncated UTF-8 sequence at input byte {}", len + 1);
                invalid(result.unwrap_err(), &message);
                assert!(input.is_empty());
            } else {
                let report = result.unwrap();
                assert!(report.columns.is_empty());
                assert_eq!(report.rows, 0);
                assert!(input.is_empty());
            }
        }
    }
}

#[test]
fn a_split_near_bom_replays_only_the_matched_part_before_a_control_or_truncation() {
    for tail in [b"".as_slice(), b"\0", b"\x7f", b"\r\n", b"\""] {
        let bytes = [b"\xef\xbb".as_slice(), tail].concat();
        for split in 0..=bytes.len() {
            let (a, b) = bytes.split_at(split);
            let mut input = a.chain(b);
            let error = limited(1, 3, 3)
                .import("csv", &mut input, Some(0), |_, _| panic!())
                .unwrap_err();
            invalid(error, "CSV line 1: invalid UTF-8 (header, field 1)");
            let mut rest = Vec::new();
            input.read_to_end(&mut rest).unwrap();
            assert_eq!(rest, if tail == b"\r\n" { b"\n".as_slice() } else { b"" });
        }
    }
}

#[test]
fn raw_c1_rejection_and_csv_field_overflow_meet_inside_a_protected_number() {
    let columns = ["n".into(), "n".into()];
    let rows = [
        vec![None, None],
        vec![None, Some("\u{9f}\u{feff}－0".into())],
    ];
    let mut registry = limited(2, 10, 13);
    registry.register_exporter("csv", Csv::spreadsheet_with_limits(2, 10, 13));
    let mut bytes = Vec::new();
    registry.export("csv", &ExportOptions::new(&columns), &rows, &mut bytes).unwrap();
    let prefix = b"\"n\",\"n\"\r\n,\r\n,\"'";
    let value = "\u{9f}\u{feff}－0\"\r\n".as_bytes();
    assert_eq!(bytes, [prefix.as_slice(), value].concat());
    let mut expected = [None, Some("'\u{9f}\u{feff}－0")].into_iter();
    let report = registry
        .import("csv", &mut bytes.as_slice(), None, |names, row| {
            assert_eq!(names, ["n", "n"]);
            assert!(row[0].is_none());
            assert_eq!(row[1].as_deref(), expected.next().unwrap());
            Ok(())
        })
        .unwrap();
    assert_eq!(report.rows, 2);

    // C2 9F is recognized as a control only on its second byte.
    for field in [1, 2] {
        let mut input = bytes.as_slice();
        let mut seen = 0;
        let error = limited(2, field, 13)
            .import_text_with_limits("csv", &mut input, None, u64::MAX, 13, |_, row| {
                assert_eq!(row, rows[0]);
                seen += 1;
                Ok(())
            })
            .unwrap_err();
        assert_eq!(seen, 1);
        assert_eq!(input, &value[1..]);
        if field == 1 {
            invalid(error, "CSV line 3: field exceeds 1 bytes (row 2, field 2)");
        } else {
            invalid(error, "control character in text input at input byte 17");
        }
    }
}

#[test]
fn numeric_extremes_stay_positional_text_even_with_maximum_limits() {
    let values = [
        "0009007199254740993", "18446744073709551616", "340282366920938463463374607431768211456",
        "-9223372036854775809", "-0.000", "+0001", "1.7976931348623157e+308",
        "1e309", "4.9406564584124654e-324", "1e-999999", "NaN", "Infinity",
    ];
    let columns = vec![String::from("n"); values.len()];
    let row = values.map(|s| Some(s.to_owned()));
    let data = format!("{}\n{}", columns.join(","), values.join(","));
    let mut registry = limited(usize::MAX, usize::MAX, usize::MAX);
    let limit = Some(usize::MAX);
    let report = registry
        .import("csv", &mut data.as_bytes(), limit, |names, cells| {
            assert_eq!(names, columns);
            assert_eq!(cells, row);
            Ok(())
        })
        .unwrap();
    assert_eq!(report.rows, 1);

    let mut options = ExportOptions::new(&columns);
    options.limit = limit;
    for protect in [false, true] {
        if protect {
            let csv = Csv::spreadsheet_with_limits(usize::MAX, usize::MAX, usize::MAX);
            registry.register_exporter("csv", csv);
        }
        let mut bytes = Vec::new();
        assert_eq!(registry.export("csv", &options, [&row], &mut bytes).unwrap(), 1);
        let mut expected = row.clone();
        if protect {
            for i in [3, 4, 5] {
                expected[i] = Some(format!("'{}", values[i]));
            }
        }
        let report = registry.import_text_with_limits(
            "csv", &mut bytes.as_slice(), limit, u64::MAX, usize::MAX, |names, cells| {
                assert_eq!(names, columns);
                assert_eq!(cells, expected);
                Ok(())
            },
        ).unwrap();
        assert_eq!(report.rows, 1);
    }
}

#[test]
fn a_long_decimal_hits_the_field_limit_before_a_later_duplicate_column() {
    let number = format!("-0.{}1e-99", "0".repeat(65_528));
    assert_eq!(number.len(), 65_536);
    let names = [number.clone(), number.clone()];
    let mut registry = limited(1, 65_536, 65_540);
    registry.register_exporter("csv", Csv::spreadsheet_with_limits(1, 65_536, 65_540));
    rejected_header(&registry, &names, "CSV header field 1 exceeds 65536 bytes");
    let wire = format!("\"'{number}\",\"'{number}\"\r\n");
    let mut input = wire.as_bytes();
    let error = registry.import("csv", &mut input, Some(0), |_, _| panic!()).unwrap_err();
    invalid(error, "CSV line 1: field exceeds 65536 bytes (header, field 1)");
    assert!(input == &wire.as_bytes()[65_538..]);

    let mut exact = limited(2, 65_537, 131_079);
    exact.register_exporter("csv", Csv::spreadsheet_with_limits(2, 65_537, 131_079));
    let mut bytes = Vec::new();
    let rows = [[None, Some(number)]];
    exact.export("csv", &ExportOptions::new(&names), &rows, &mut bytes).unwrap();
    assert!(bytes.starts_with(wire.as_bytes()));
    let guarded = format!("'{}", names[0]);
    let report = exact
        .import("csv", &mut bytes.as_slice(), None, |columns, row| {
            assert!(columns == [guarded.as_str(), guarded.as_str()]);
            assert_eq!(row[0], None);
            assert!(row[1].as_ref() == Some(&guarded));
            Ok(())
        })
        .unwrap();
    assert_eq!(report.rows, 1);
}
