use db_io::{ExportOptions, Registry, Xml};
use std::io::{self, BufRead, BufReader, ErrorKind, Read};

fn limited(columns: usize, value: usize, record: usize, raw: usize) -> Registry {
    let mut registry = Registry::empty();
    let xml = Xml::with_import_limits(columns, value, record, raw as u64);
    registry.register_importer("xml", xml);
    registry
}

fn paired(named: bool, value: usize, record: usize) -> Registry {
    let mut registry = Registry::empty();
    let xml = Xml::with_limits(2, value, record);
    registry.register_importer("xml", xml);
    if named {
        registry.register_exporter("xml", Xml::named_with_limits(2, value, record));
    } else {
        registry.register_exporter("xml", xml);
    }
    registry
}

fn failure(registry: &Registry, input: &mut dyn BufRead, completed: usize) -> io::Error {
    let mut calls = 0;
    let error = registry
        .import("xml", input, None, |_, _| {
            calls += 1;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(calls, completed, "{error}");
    error
}

struct ReadFailure;

impl Read for ReadFailure {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::new(ErrorKind::UnexpectedEof, "reader stopped"))
    }
}

#[test]
fn impossible_utf8_prefixes_stop_before_the_next_read() {
    let registry = limited(2, 64, 64, 1024);
    let invalid: &[&[u8]] = &[
        b"\x80", b"\xbf", b"\xc0", b"\xc1", b"\xf5", b"\xf7", b"\xff",
        b"\xe0\x9f", b"\xed\xa0", b"\xf0\x8f", b"\xf4\x90", b"\xe2<", b"\xf0\x90&",
    ];
    for (start, completed) in [
        ("<rows><row><x/></row><row><x>", 1),
        ("<rows><row a=''/><row a='", 1),
        ("<rows><row><x><![CDATA[", 0),
        ("<rows><row/></rows><!--", 1),
        ("<rows><row><", 0),
        ("<rows><row ", 0),
        ("<table><columns><column>", 0),
    ] {
        for &bad in invalid {
            let prefix = [start.as_bytes(), bad].concat();
            let mut input = BufReader::with_capacity(1, prefix.as_slice().chain(ReadFailure));
            let err = failure(&registry, &mut input, completed);
            assert_eq!(err.kind(), ErrorKind::InvalidData, "{start} {bad:x?}");
            assert!(err.to_string().contains("invalid UTF-8"), "{err}");

            let bytes = [prefix.as_slice(), b"untouched"].concat();
            let mut input = bytes.as_slice();
            let err = failure(&registry, &mut input, completed);
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            assert_eq!(input, b"untouched", "{start} {bad:x?}");
        }
    }
}

#[test]
fn checked_text_import_round_trips_del_and_c1_in_both_layouts() {
    let controls: String = ('\u{7f}'..='\u{9f}').collect();
    let label = format!("名{controls}");
    let columns = [label.clone(), label.clone()];
    let row = [Some(label.clone()), Some("&#127;".into())];
    for named in [false, true] {
        let registry = paired(named, label.len(), 2 * label.len());
        let mut out = Vec::new();
        registry.export("xml", &ExportOptions::new(&columns), [&row], &mut out).unwrap();
        let xml = std::str::from_utf8(&out).unwrap();
        let longest = xml.lines().map(str::len).max().unwrap();
        let total = out.len() as u64;
        let mut input = BufReader::with_capacity(1, out.as_slice());
        let report = registry
            .import_text_with_limits("xml", &mut input, None, total, longest, |names, cells| {
                assert_eq!(names, columns);
                assert_eq!(cells, row);
                Ok(())
            })
            .unwrap();
        assert_eq!(report.rows, 1);
        assert!(!xml.contains(|ch| matches!(ch, '\u{7f}'..='\u{9f}')));

        for (bytes, line, reason) in [
            (total - 1, longest, "input byte limit"),
            (total, longest - 1, "physical line byte limit"),
        ] {
            let mut input = out.as_slice();
            let err = registry
                .import_text_with_limits("xml", &mut input, None, bytes, line, |_, _| Ok(()))
                .unwrap_err();
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            assert!(err.to_string().contains(reason), "{err}");
            if bytes < total {
                assert_eq!(input, b"\n");
            }
        }
    }
}

#[test]
fn exhausted_budgets_reject_references_before_scanning_padded_digits() {
    let tail = format!("#{}65;", "0".repeat(65_536));
    for (prefix, value, record, reason) in [
        ("<table><columns><column>名&", 3, 8, "value byte limit"),
        ("<rows><row x='abc&", 3, 8, "value byte limit"),
        ("<rows><row><x>abc</x><y>&", 8, 3, "record byte limit"),
        ("<rows><row><x null='true'>&", 8, 8, "NULL cell"),
    ] {
        let registry = limited(2, value, record, prefix.len() + tail.len());
        let xml = format!("{prefix}{tail}");
        let mut input = xml.as_bytes();
        let err = failure(&registry, &mut input, 0);
        assert_eq!(err.kind(), ErrorKind::InvalidData);
        assert!(err.to_string().contains(reason), "{err}");
        assert_eq!(input.len(), tail.len(), "{prefix}");
        let mut reader = BufReader::with_capacity(1, prefix.as_bytes().chain(ReadFailure));
        let err = failure(&registry, &mut reader, 0);
        assert_eq!(err.kind(), ErrorKind::InvalidData);
        assert!(err.to_string().contains(reason), "{err}");
    }
}

#[test]
fn viable_utf8_prefixes_distinguish_truncation_io_and_raw_limits() {
    let start = "<rows><row a='ok'/><row a='";
    for ch in [
        '\u{80}', '\u{7ff}', '\u{800}', '\u{d7ff}', '\u{e000}', '\u{fffd}',
        '\u{10000}', '\u{10ffff}',
    ] {
        let xml = format!("{start}{ch}'/></rows>");
        let bytes = xml.as_bytes();
        let registry = limited(1, 4, 4, bytes.len());
        let mut reader = BufReader::with_capacity(1, bytes);
        let mut cells = Vec::new();
        registry.import("xml", &mut reader, None, |_, row| {
            cells.push(row);
            Ok(())
        }).unwrap();
        assert_eq!(cells, [vec![Some("ok".into())], vec![Some(ch.to_string())]]);
        for cut in start.len() + 1..start.len() + ch.len_utf8() {
            let err = failure(&registry, &mut &bytes[..cut], 1);
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            assert!(err.to_string().contains("unexpected end of XML"), "{err}");

            let mut reader = BufReader::with_capacity(1, bytes[..cut].chain(ReadFailure));
            let err = failure(&registry, &mut reader, 1);
            assert_eq!(err.kind(), ErrorKind::UnexpectedEof);
            assert_eq!(err.to_string(), "reader stopped");

            let mut input = bytes;
            let err = failure(&limited(1, 4, 4, cut), &mut input, 1);
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            assert!(err.to_string().contains("input byte limit"), "{err}");
            assert_eq!(input, &bytes[cut..]);
        }
    }
}

#[test]
fn empty_prologs_still_require_a_root_with_zero_row_and_text_limits() {
    for prolog in [
        "", "\u{feff}", " \r\n\t", "<!--空-->",
        "\u{feff}<?xml version='1.0'?>\r\n<!--🙂--><!-- -->\t",
    ] {
        for limit in [None, Some(0)] {
            let registry = limited(0, 0, 0, prolog.len());
            let err = registry
                .import("xml", &mut prolog.as_bytes(), limit, |_, _| panic!())
                .unwrap_err();
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            assert!(err.to_string().contains("unexpected end of XML"), "{err}");
            for root in ["<rows/>", "<table><columns/><rows format='named'/></table>"] {
                let xml = format!("{prolog}{root}");
                let mut input = xml.as_bytes();
                let report = limited(0, 0, 0, xml.len())
                    .import("xml", &mut input, limit, |_, _| panic!())
                    .unwrap();
                assert_eq!(report.rows, 0);
                assert!(report.columns.is_empty());
                let tail = if limit == Some(0) && root.starts_with("<table>") {
                    "</table>"
                } else {
                    ""
                };
                assert_eq!(input, tail.as_bytes());
            }
        }
    }
}

#[test]
fn trailing_comment_truncation_does_not_retract_a_positional_row() {
    let prefix = "<table><columns><column/></columns><rows><row><cell/></row>";
    let end = "</rows></table>\r\n";
    let comment = "<!--尾🙂-->";
    let xml = format!("{prefix}{end}{comment}");
    let registry = limited(1, 0, 0, xml.len());
    for n in 0..=comment.len() {
        let cut = prefix.len() + end.len() + n;
        let mut input = BufReader::with_capacity(1, &xml.as_bytes()[..cut]);
        if n == 0 || n == comment.len() {
            let report = registry.import("xml", &mut input, None, |_, _| Ok(())).unwrap();
            assert_eq!(report.rows, 1);
        } else {
            let err = failure(&registry, &mut input, 1);
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            assert!(err.to_string().contains("unexpected end of XML"), "cut {n}: {err}");
        }
    }
    for bad in ["<!--x--y-->", "<!--\0-->", "\u{feff}", "<?xml version='1.0'?>"] {
        let xml = format!("{prefix}{end}{bad}");
        let registry = limited(1, 0, 0, xml.len());
        let mut input = xml.as_bytes();
        let report = registry.import("xml", &mut input, Some(1), |_, _| Ok(())).unwrap();
        assert_eq!(report.rows, 1);
        assert_eq!(input, &xml.as_bytes()[prefix.len()..]);
        let err = failure(&registry, &mut xml.as_bytes(), 1);
        assert_eq!(err.kind(), ErrorKind::InvalidData);
    }
}

#[test]
fn padded_references_charge_raw_digits_and_decoded_bytes_separately() {
    let zeros = "0".repeat(65_536);
    let head = format!("<rows><row a='&amp;&#x{zeros}1F642");
    let tail = ";'/></rows>";
    let xml = format!("{head}{tail}");
    let exact = limited(1, 5, 5, xml.len());
    let mut reader = BufReader::with_capacity(31, xml.as_bytes());
    let report = exact.import("xml", &mut reader, None, |_, row| {
        assert_eq!(row, [Some("&🙂".into())]);
        Ok(())
    }).unwrap();
    assert_eq!(report.rows, 1);
    for (value, record, raw, reason, rest) in [
        (5, 5, head.len(), "input byte limit", tail),
        (4, 5, xml.len(), "value byte limit", &tail[1..]),
        (5, 4, xml.len(), "record byte limit", &tail[1..]),
    ] {
        let mut input = xml.as_bytes();
        let err = failure(&limited(1, value, record, raw), &mut input, 0);
        assert_eq!(err.kind(), ErrorKind::InvalidData);
        assert!(err.to_string().contains(reason), "{err}");
        assert_eq!(input, rest.as_bytes());
    }
}

#[test]
fn duplicate_long_labels_count_twice_but_generated_tags_cost_no_text_bytes() {
    let size = 65_536;
    let tail = "\u{feff}🙂\u{85}&\r";
    let label = "a".repeat(size - tail.len()) + tail;
    let columns = [label.clone(), label.clone()];
    let options = ExportOptions::new(&columns);
    let row = [Some(label.clone()), Some(label.clone())];
    for named in [false, true] {
        let registry = paired(named, size, 2 * size);
        let mut out = Vec::new();
        registry.export("xml", &options, [&row], &mut out).unwrap();
        let mut input = BufReader::with_capacity(4093, out.as_slice());
        let report = registry.import("xml", &mut input, None, |names, values| {
            assert_eq!(names, columns);
            assert_eq!(values, row);
            Ok(())
        }).unwrap();
        assert_eq!(report.rows, 1);
        for (value, record, reason) in [
            (size - 1, 2 * size, "value byte limit"),
            (size, 2 * size - 1, "record byte limit"),
        ] {
            let short = paired(named, value, record);
            let err = failure(&short, &mut out.as_slice(), 0);
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            assert!(err.to_string().contains(reason), "{err}");
            let mut output = Vec::new();
            let rows = std::iter::once_with(|| -> db_io::Row { panic!("polled a row") });
            let err = short.export("xml", &options, rows, &mut output).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            assert!(err.to_string().contains(reason), "{err}");
            assert!(output.is_empty());
        }
    }
}

#[test]
fn inferred_unicode_attributes_compare_exact_scalars_before_reading_values() {
    let first = "<rows><row é='1' e\u{301}='2'/>";
    let xml = format!("{first}<row e\u{301}='3' é='4'/></rows>");
    let mut input = BufReader::with_capacity(1, xml.as_bytes());
    let mut rows = Vec::new();
    let report = limited(2, 3, 5, xml.len()).import("xml", &mut input, None, |_, row| {
        rows.push(row);
        Ok(())
    }).unwrap();
    assert_eq!(report.columns, ["é", "e\u{301}"]);
    assert_eq!(rows[0], [Some("1".into()), Some("2".into())]);
    assert_eq!(rows[1], [Some("4".into()), Some("3".into())]);

    for name in ["é", "e\u{301}"] {
        for (prefix, completed) in [("<rows>", 0), (first, 1)] {
            let xml = format!("{prefix}<row {name}='' {name}='unused'/></rows>");
            let mut input = xml.as_bytes();
            let err = failure(&limited(2, 3, 6, xml.len()), &mut input, completed);
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            assert!(err.to_string().contains("duplicate XML attribute"), "{err}");
            assert_eq!(input, b"='unused'/></rows>");
        }
    }
}

#[test]
fn distinct_header_spellings_can_decode_to_the_same_named_column() {
    let header = "<table><columns><column>é</column><column>&#xE9;</column>\
        <column><![CDATA[🙂]]></column></columns><rows format='named'>";
    let good = "<row><c1__/><c2__ null='true'/><c3__>3</c3__></row>";
    let end = "</rows></table>";
    let xml = format!("{header}{good}{end}");
    let registry = limited(3, 4, 8, 1024);
    let report = registry.import("xml", &mut xml.as_bytes(), None, |names, row| {
        assert_eq!(names, ["é", "é", "🙂"]);
        assert_eq!(row, [Some(String::new()), None, Some("3".into())]);
        Ok(())
    }).unwrap();
    assert_eq!(report.rows, 1);
    for wrong in ["c1__", "c3__", "c2_", "c2___"] {
        let bad = good.replace("c2__", wrong);
        let xml = format!("{header}{good}{bad}{end}");
        let mut input = xml.as_bytes();
        let err = failure(&registry, &mut input, 1);
        assert_eq!(err.kind(), ErrorKind::InvalidData);
        assert!(input.ends_with(b" null='true'/><c3__>3</c3__></row></rows></table>"));
    }
}
