use db_io::{ExportOptions, Registry, Xml};
use std::io::{self, BufRead, BufReader, ErrorKind, Read};

fn registry(named: bool, value: usize, record: usize) -> Registry {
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

fn rejected(registry: &Registry, input: &mut dyn BufRead, completed: usize, reason: &str) {
    let mut calls = 0;
    let err = registry
        .import("xml", input, None, |_, _| {
            calls += 1;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(calls, completed, "{err}");
    assert_eq!(err.kind(), ErrorKind::InvalidData, "{err}");
    assert!(err.to_string().contains(reason), "expected {reason}, got {err}");
}

// A second read after the first EOF must not change the outcome of this import.
struct Stop {
    eof: bool,
}

impl Read for Stop {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        if std::mem::take(&mut self.eof) {
            Ok(0)
        } else {
            Err(io::Error::new(ErrorKind::UnexpectedEof, "extra read"))
        }
    }
}

#[test]
fn first_eof_after_the_root_is_final_even_at_the_raw_limit() {
    let body = "<rows><row a='&#x85;'/></rows>";
    for tail in ["", " \r\n", "<!--尾-->\t"] {
        let xml = format!("{body}{tail}");
        for raw in [xml.len() as u64, u64::MAX] {
            let mut registry = Registry::empty();
            registry.register_importer("xml", Xml::with_import_limits(1, 2, 2, raw));
            let mut reader = BufReader::with_capacity(1, xml.as_bytes().chain(Stop { eof: true }));
            let report = registry
                .import("xml", &mut reader, None, |_, row| {
                    assert_eq!(row[0].as_deref(), Some("\u{85}"));
                    Ok(())
                })
                .unwrap();
            assert_eq!(report.rows, 1);
        }
    }
}

#[test]
fn first_eof_in_markup_or_ascii_runs_stays_a_document_error() {
    let registry = registry(false, 64, 64);
    for (prefix, completed) in [
        ("<?xml version='", 0),
        ("<!--prolog--> ", 0),
        ("<table><columns><column>", 0),
        ("<rows><row a='1'/><row a='&amp;", 1),
        ("<rows><row><x/></row><row><x><![CDATA[", 1),
        ("<rows><row><x/></row><row><x><!--gap-->", 1),
        ("<rows><row/>\n", 1),
        ("<rows><row/></rows ", 1),
    ] {
        let mut reader = BufReader::with_capacity(1, prefix.as_bytes().chain(Stop { eof: true }));
        rejected(&registry, &mut reader, completed, "unexpected end of XML");
    }
}

#[test]
fn duplicate_declaration_keys_leave_the_entire_assignment_unread() {
    let registry = registry(false, 0, 0);
    for (attrs, duplicate) in [
        ("version='1.0'", "version"),
        ("version='1.0' encoding='utf-8'", "encoding"),
        ("version='1.0' standalone='no'", "standalone"),
    ] {
        let prefix = format!("<?xml {attrs}\r\n{duplicate}");
        let rest = b"\t= 'unused'?><rows/>";
        let mut reader = prefix.as_bytes().chain(rest.as_slice());
        rejected(&registry, &mut reader, 0, "duplicate XML attribute");
        assert_eq!(reader.fill_buf().unwrap(), rest);
        let input = format!("{prefix}=");
        let mut reader = BufReader::with_capacity(1, input.as_bytes().chain(Stop { eof: false }));
        rejected(&registry, &mut reader, 0, "duplicate XML attribute");
    }
}

#[test]
fn extra_syntax_attributes_stop_before_the_key_or_padded_reference() {
    let registry = registry(false, 4, 4);
    let assignment = format!("='&#{}65;'/>", "0".repeat(65_536));
    for (prefix, key, completed, reason) in [
        (
            "<?xml version='1.0' encoding='UTF-8' standalone='yes' ",
            "standalone",
            0,
            "invalid XML declaration",
        ),
        ("<table><columns/><rows format='na&#109;ed' ", "format", 0, "malformed XML"),
        ("<rows><row><x/></row><row><x null='tr&#117;e' ", "null", 1, "malformed XML"),
    ] {
        let rest = format!("{key}{assignment}");
        let mut input = prefix.as_bytes().chain(rest.as_bytes());
        rejected(&registry, &mut input, completed, reason);
        assert_eq!(input.fill_buf().unwrap(), rest.as_bytes());
    }
}

#[test]
fn over_budget_cr_stops_before_looking_for_a_line_feed() {
    for (prefix, reason) in [
        ("<table><columns><column>ab\r", "value byte limit"),
        ("<rows><row a='ab\r", "value byte limit"),
        ("<rows><row><a>ab\r", "value byte limit"),
        ("<rows><row><a>a</a><b><![CDATA[b\r", "record byte limit"),
        ("<rows><row><a null='true'>\r", "NULL cell"),
    ] {
        let registry = registry(false, 2, 2);
        let mut reader = BufReader::with_capacity(1, prefix.as_bytes().chain(Stop { eof: false }));
        rejected(&registry, &mut reader, 0, reason);
        let mut input = prefix.as_bytes().chain(b"\nrest".as_slice());
        rejected(&registry, &mut input, 0, reason);
        assert_eq!(input.fill_buf().unwrap(), b"\nrest");
    }
}

#[test]
fn both_directions_report_the_first_exhausted_decoded_limit() {
    let columns = ["a".into(), "b".into()];
    let options = ExportOptions::new(&columns);
    let good = [Some("ok".into()), None];
    for named in [false, true] {
        let wide = registry(named, 8, 16);
        let mut complete = Vec::new();
        wide.export("xml", &options, [&good], &mut complete).unwrap();
        for (value, record, reason) in [
            (3, 4, "record byte limit"),
            (3, 5, "value byte limit"),
            (3, 6, "value byte limit"),
        ] {
            let short = registry(named, value, record);
            for data in ["abcd", "🙂", "a名", "\r\u{85}\u{7f}"] {
                let bad = [Some("12".into()), Some(data.into())];
                let mut out = Vec::new();
                let err = short.export("xml", &options, [&good, &bad], &mut out).unwrap_err();
                assert_eq!(err.kind(), ErrorKind::InvalidData);
                assert!(err.to_string().contains(reason), "{data:?}: {err}");
                assert_eq!(out, complete.strip_suffix(b"</rows></table>\n").unwrap());
                let mut bytes = Vec::new();
                wide.export("xml", &options, [&good, &bad], &mut bytes).unwrap();
                rejected(&short, &mut bytes.as_slice(), 1, reason);
            }
        }
    }
}

#[test]
fn long_header_combines_brackets_crlf_and_a_final_four_byte_scalar() {
    let brackets = "]".repeat(65_536);
    let decoded = format!("&{brackets}\n🙂");
    let columns = ["12".into(), decoded.clone()];
    let n = decoded.len();
    let end = "</column></columns><rows/></table>";
    for last in ["&#128578;", "&#x1F642;", "🙂"] {
        let xml = format!(
            "<table><columns><column>12</column><column>&amp;<![CDATA[{brackets}\r\n]]>{last}{end}"
        );
        let mut reader = BufReader::with_capacity(31, xml.as_bytes());
        let report = registry(false, n, n + 2)
            .import("xml", &mut reader, None, |_, _| panic!())
            .unwrap();
        assert_eq!(report.columns, columns);
        for (value, record, reason) in [
            (n - 1, n, "record byte limit"),
            (n - 2, n, "value byte limit"),
            (n - 2, n + 1, "value byte limit"),
        ] {
            let mut input = xml.as_bytes();
            rejected(&registry(false, value, record), &mut input, 0, reason);
            assert_eq!(input, end.as_bytes());
        }
    }
    for named in [false, true] {
        let mut out = Vec::new();
        let rows = std::iter::once_with(|| -> db_io::Row { panic!("unexpected row poll") });
        let err = registry(named, n - 1, n)
            .export("xml", &ExportOptions::new(&columns), rows, &mut out)
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
        assert!(err.to_string().contains("record byte limit"), "{err}");
        assert!(out.is_empty());
    }
}

#[test]
fn cr_lookahead_preserves_reference_and_cdata_boundaries_at_exact_limits() {
    let raw = "\r&#10;\r\n&#13;\n\t\r\r\n";
    for (xml, expected) in [
        (format!("<rows><row a='{raw}'/></rows>"), " \n \r    "),
        (format!("<rows><row><a>{raw}</a></row></rows>"), "\n\n\n\r\n\t\n\n"),
        (
            "<rows><row><a><![CDATA[\r]]>&#10;<![CDATA[\r\n]]>&#13;\n\t\r\r\n</a></row></rows>"
                .into(),
            "\n\n\n\r\n\t\n\n",
        ),
    ] {
        let registry = registry(false, expected.len(), expected.len());
        for cut in 0..=xml.len() {
            let (left, right) = xml.as_bytes().split_at(cut);
            let mut reader = left.chain(right);
            let report = registry
                .import("xml", &mut reader, None, |_, row| {
                    assert_eq!(row[0].as_deref(), Some(expected));
                    Ok(())
                })
                .unwrap();
            assert_eq!(report.rows, 1);
        }
    }
}

#[test]
fn invalid_utf8_cannot_turn_into_a_delimiter_after_cr_or_pending_brackets() {
    let registry = registry(false, 32, 32);
    for prefix in [
        "<rows><row a='1'/><row a='&amp;\r",
        "<rows><row><a/></row><row><a>&#13;\r\n",
        "<rows><row><a/></row><row><a><![CDATA[]]",
    ] {
        for bad in [b"\xc2\r".as_slice(), b"\xe2\x82]", b"\xf0\x9f\x99&"] {
            let bytes = [prefix.as_bytes(), bad, b"tail"].concat();
            for cut in prefix.len()..=prefix.len() + bad.len() {
                let (left, right) = bytes.split_at(cut);
                let mut reader = left.chain(right);
                rejected(&registry, &mut reader, 1, "invalid UTF-8");
                let mut rest = Vec::new();
                reader.read_to_end(&mut rest).unwrap();
                assert_eq!(rest, b"tail");

                // The optional text filter stops before the offending byte.
                let mut reader = left.chain(right);
                let mut calls = 0;
                let err = registry
                    .import_text_with_limits("xml", &mut reader, None, 128, 128, |_, _| {
                        calls += 1;
                        Ok(())
                    })
                    .unwrap_err();
                assert_eq!(err.kind(), ErrorKind::InvalidData);
                assert!(err.to_string().contains("invalid UTF-8"), "{err}");
                assert_eq!(calls, 1);
                rest.clear();
                reader.read_to_end(&mut rest).unwrap();
                assert_eq!(rest, &bytes[prefix.len() + bad.len() - 1..]);
            }
        }
    }
}

#[test]
fn short_writes_inside_escaped_controls_preserve_only_complete_rows() {
    let value = "前\r\u{7f}\u{85}\u{9f}&🙂";
    let encoded = "前&#13;&#127;&#133;&#159;&amp;🙂";
    let columns = [value.into()];
    let options = ExportOptions::new(&columns);
    let rows = [[None], [Some(value.into())]];
    for named in [false, true] {
        let registry = registry(named, value.len(), value.len());
        let mut bytes = Vec::new();
        registry.export("xml", &options, &rows, &mut bytes).unwrap();
        let xml = std::str::from_utf8(&bytes).unwrap();
        assert_eq!(xml.matches(encoded).count(), 2);
        for (completed, (start, _)) in xml.match_indices(encoded).enumerate() {
            for cut in start..start + encoded.len() {
                let mut prefix = vec![0; cut];
                let err = registry
                    .export("xml", &options, &rows, &mut prefix.as_mut_slice())
                    .unwrap_err();
                assert_eq!(err.kind(), ErrorKind::WriteZero);
                assert_eq!(prefix, &bytes[..cut]);
                let source = prefix.as_slice().chain(Stop { eof: true });
                let mut input = BufReader::with_capacity(1, source);
                rejected(&registry, &mut input, completed, "unexpected end of XML");
            }
        }
        let mut restored = Vec::new();
        let report = registry
            .import_text_with_limits(
                "xml",
                &mut bytes.as_slice(),
                None,
                bytes.len() as u64,
                bytes.len(),
                |_, row| {
                    restored.push(row);
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(report.columns, columns);
        assert_eq!(restored, rows);
    }
}
