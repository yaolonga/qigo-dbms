use db_io::{ExportOptions, Registry, Row, Xml};
use std::io::{self, BufRead, BufReader, ErrorKind, Read};

fn registry(columns: usize, value: usize, record: usize, raw: usize) -> Registry {
    let mut registry = Registry::empty();
    registry.register_importer("xml", Xml::with_import_limits(columns, value, record, raw as u64));
    registry.register_exporter("xml", Xml::with_limits(columns, value, record));
    registry.register_exporter("named", Xml::named_with_limits(columns, value, record));
    registry
}

fn failure(registry: &Registry, input: &mut dyn BufRead, completed: usize) -> io::Error {
    let mut calls = 0;
    let err = registry
        .import("xml", input, None, |_, _| {
            calls += 1;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(calls, completed, "{err}");
    err
}

fn invalid(err: io::Error, reason: &str) {
    assert_eq!(err.kind(), ErrorKind::InvalidData, "{err}");
    assert!(err.to_string().contains(reason), "expected {reason}, got {err}");
}

// Count calls across the strategy boundary, independent of wall time or disk I/O.
struct Counted<'a> {
    inner: BufReader<&'a [u8]>,
    fills: usize,
}

impl<'a> Counted<'a> {
    fn new(input: &'a [u8]) -> Self {
        Self { inner: BufReader::with_capacity(4096, input), fills: 0 }
    }

    fn check(&self, bound: usize) {
        eprintln!("fill_buf calls: {}", self.fills);
        assert!(self.fills < bound, "{} calls to fill_buf", self.fills);
    }
}

impl Read for Counted<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.inner.read(out)
    }
}

impl BufRead for Counted<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.fills += 1;
        self.inner.fill_buf()
    }

    fn consume(&mut self, amount: usize) {
        self.inner.consume(amount);
    }
}

#[test]
fn empty_input_reports_missing_root_but_a_partial_bom_is_a_truncated_token() {
    for bytes in [b"".as_slice(), b"\xef", b"\xef\xbb", b"\xef\xbb\xbf"] {
        let registry = registry(0, 0, 0, bytes.len());
        for limit in [None, Some(0)] {
            let err = registry.import("xml", &mut &bytes[..], limit, |_, _| panic!()).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            let reason = if bytes.is_empty() || bytes.len() == 3 {
                "unexpected end of XML before root"
            } else {
                "unexpected end of XML"
            };
            assert_eq!(err.to_string(), reason);
        }
    }
}

#[test]
fn rootless_whitespace_and_comments_scan_in_blocks_at_zero_text_budget() {
    let gap = " \t\r\n".repeat(8192);
    let note = "x<>&\t".repeat(8192);
    let prolog = format!("\u{feff}{gap}<!--{note}-雪-->{gap}");
    let mut reader = Counted::new(prolog.as_bytes());
    invalid(failure(&registry(0, 0, 0, prolog.len()), &mut reader, 0), "before root");
    reader.check(96);

    let xml = format!("{prolog}<rows/>");
    let mut input = xml.as_bytes();
    invalid(failure(&registry(0, 0, 0, prolog.len()), &mut input, 0), "input byte limit");
    assert_eq!(input, b"<rows/>");
    let report = registry(0, 0, 0, xml.len())
        .import("xml", &mut xml.as_bytes(), None, |_, _| panic!())
        .unwrap();
    assert!(report.columns.is_empty());
    assert_eq!(report.rows, 0);
}

#[test]
fn padded_decimal_and_hex_references_scan_in_blocks_and_charge_only_decoded_scalars() {
    let zeros = "0".repeat(32_768);
    let xml = format!(
        "<rows><row><a null='&#{zeros}102;alse'>&#{zeros}127;&#x{zeros}85;&#{zeros}1114111;</a>\
         <a null='tr&#x{zeros}75;e'/></row></rows>"
    );
    let mut input = Counted::new(xml.as_bytes());
    let report = registry(2, 7, 7, xml.len())
        .import("xml", &mut input, None, |names, row| {
            assert_eq!(names, ["a", "a"]);
            assert_eq!(row, [Some("\u{7f}\u{85}\u{10ffff}".into()), None]);
            Ok(())
        })
        .unwrap();
    assert_eq!(report.rows, 1);
    input.check(256);
}

#[test]
fn inferred_and_generated_duplicate_names_match_in_blocks_across_unicode_boundaries() {
    let name = format!("x{}名", "a".repeat(32_766));
    let row = format!("<row><{name}>-0</{name}><{name}/></row>");
    let xml = format!("<rows>{row}{row}</rows>");
    let registry = registry(2, name.len(), 2 * name.len(), usize::MAX);
    let mut named = Vec::new();
    let columns = [name.clone(), name];
    let rows = [[Some("-0".into()), Some(String::new())]];
    registry.export("named", &ExportOptions::new(&columns), &rows, &mut named).unwrap();
    for (bytes, n) in [(xml.as_bytes(), 2), (named.as_slice(), 1)] {
        let mut input = Counted::new(bytes);
        let report = registry.import("xml", &mut input, None, |names, row| {
            assert_eq!(names, columns);
            assert_eq!(row, rows[0]);
            Ok(())
        }).unwrap();
        assert_eq!(report.rows, n);
        input.check(384);
    }
}

#[test]
fn export_checks_earlier_columns_before_the_excess_column() {
    let registry = registry(2, 3, 4, usize::MAX);
    for format in ["xml", "named"] {
        for (first, second, reason) in [
            ("a", "\u{b}", "forbidden XML"),
            ("🙂", "b", "value byte limit"),
            ("名", "名", "record byte limit"),
            ("a", "a", "column limit"),
        ] {
            let columns = [first.into(), second.into(), "\0".into()];
            let mut out = Vec::new();
            let rows = std::iter::once_with(|| -> Row { panic!("polled after invalid header") });
            let err = registry.export(format, &ExportOptions::new(&columns), rows, &mut out);
            invalid(err.unwrap_err(), reason);
            assert!(out.is_empty());
        }
    }
}

#[test]
fn export_and_import_agree_on_forbidden_characters_around_the_first_overflowing_scalar() {
    let registry = registry(2, 5, 6, usize::MAX);
    let columns = ["x".into(), "x".into()];
    let options = ExportOptions::new(&columns);
    let good = [Some("ok".into()), None];
    let tail = "9".repeat(65_536);
    for (first, second, reason) in [
        ("12", "名\0", "forbidden XML"),
        ("12", "名1\u{ffff}", "forbidden XML"),
        ("", "名12\u{fffe}", "forbidden XML"),
        ("12", "名é\0", "record byte limit"),
        ("", "名123\0", "value byte limit"),
    ] {
        let xml = format!("<rows><row><x>{first}</x><x>{second}{tail}</x></row></rows>");
        invalid(failure(&registry, &mut xml.as_bytes(), 0), reason);
        let bad = [Some(first.into()), Some(format!("{second}{tail}"))];
        for format in ["xml", "named"] {
            let mut out = Vec::new();
            let err = registry.export(format, &options, [&good, &bad], &mut out).unwrap_err();
            invalid(err, reason);
            assert!(out.ends_with(b"</row>\n"));
            assert_eq!(out.windows(5).filter(|w| *w == b"<row>").count(), 1);
        }
    }
}

struct Broken;

impl Read for Broken {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::new(ErrorKind::UnexpectedEof, "reader stopped"))
    }
}

#[test]
fn every_cut_in_a_repeated_unicode_row_preserves_the_error_source_and_closed_row() {
    let key = "x.-09_名\u{b7}\u{300}\u{203f}\u{effff}";
    let start = format!("<rows><row><{key}/><{key}/></row>");
    let next = format!(
        "\r\n<!--abc-雪--><row><{key}>&#00000127;</{key}><{key} \
         null='false'><![CDATA[&<\"'>]]>&#x000080;</{key}></row>"
    );
    let xml = format!("{start}{next}</rows>");
    let exact = registry(2, key.len(), 2 * key.len(), xml.len());
    for cut in start.len()..start.len() + next.len() {
        let (head, tail) = xml.as_bytes().split_at(cut);
        invalid(failure(&exact, &mut &head[..], 1), "unexpected end of XML");
        let mut input = xml.as_bytes();
        let limited = registry(2, key.len(), 2 * key.len(), cut);
        invalid(failure(&limited, &mut input, 1), "input byte limit");
        assert_eq!(input, tail);
        let mut reader = BufReader::with_capacity(7, head.chain(Broken));
        let err = failure(&exact, &mut reader, 1);
        assert_eq!(err.kind(), ErrorKind::UnexpectedEof);
        assert_eq!(err.to_string(), "reader stopped");
    }
    let mut input = BufReader::with_capacity(1, xml.as_bytes());
    let mut rows = Vec::new();
    let report = exact.import("xml", &mut input, None, |_, row| {
        rows.push(row);
        Ok(())
    }).unwrap();
    assert_eq!(report.columns, [key, key]);
    assert_eq!(rows, [
        vec![Some(String::new()); 2],
        vec![Some("\u{7f}".into()), Some("&<\"'>\u{80}".into())],
    ]);
}

#[test]
fn long_tag_mismatches_leave_the_first_different_utf8_byte_unread() {
    let label = format!("{}名", "a".repeat(8192));
    let header = format!("<table><columns><column>{label}</column></columns><rows format='named'>");
    let tag = format!("c1_{label}");
    let first = format!("{header}<row><{tag}/></row>");
    let wrong = tag.replace('名', "同");
    let registry = registry(1, label.len(), label.len(), usize::MAX);
    for prefix in [format!("{first}<row><"), format!("{first}<row><{tag}>ok</")] {
        let xml = format!("{prefix}{wrong}></row></rows></table>");
        let tail = &xml.as_bytes()[prefix.len() + tag.len() - 1..];
        for capacity in [1, 4096, xml.len()] {
            let mut input = BufReader::with_capacity(capacity, xml.as_bytes());
            invalid(failure(&registry, &mut input, 1), "malformed XML markup");
            let mut rest = Vec::new();
            input.read_to_end(&mut rest).unwrap();
            assert_eq!(rest, tail);
        }
    }
}

#[test]
fn each_text_context_batches_ordinary_punctuation_but_stops_at_its_own_delimiters() {
    for (open, fragment, close) in [
        ("<rows><row a='", "\"]]> >\"", "'/></rows>"),
        ("<rows><row a=\"", "']]>'", "\"/></rows>"),
        ("<rows><row><a>", "'\">>>", "</a></row></rows>"),
        ("<rows><row><a><![CDATA[", "&<>\"'", "]]></a></row></rows>"),
    ] {
        let value = fragment.repeat(8192);
        let xml = format!("{open}{value}{close}");
        let mut input = Counted::new(xml.as_bytes());
        let report = registry(1, value.len(), value.len(), xml.len())
            .import("xml", &mut input, None, |_, row| {
                assert_eq!(row[0].as_ref(), Some(&value));
                Ok(())
            })
            .unwrap();
        assert_eq!(report.rows, 1);
        input.check(128);
        let mut input = xml.as_bytes();
        let short = registry(1, value.len() - 1, value.len(), xml.len());
        invalid(failure(&short, &mut input, 0), "value byte limit");
        assert_eq!(input, close.as_bytes());
    }
}

#[test]
fn long_scans_stop_at_illegal_comment_text_and_unescaped_cdata_close() {
    let padding = "a".repeat(8192);
    let registry = registry(1, usize::MAX, usize::MAX, usize::MAX);
    for (open, bad, reason) in [
        ("<!--", "\u{1f}", "forbidden XML"),
        ("<!--", "\u{ffff}", "forbidden XML"),
        ("<row><a>", "]]>", "unexpected ]]>"),
        ("<row><a><![CDATA[", "\0", "forbidden XML"),
    ] {
        let prefix = format!("<rows><row><a/></row>{open}{padding}{bad}");
        let mut reader = BufReader::with_capacity(4096, prefix.as_bytes().chain(Broken));
        invalid(failure(&registry, &mut reader, 1), reason);
    }
}

#[test]
fn zero_padded_numbers_still_reject_illegal_scalars_and_stop_at_the_overflow_digit() {
    let zeros = "0".repeat(8192);
    for (radix, number, tail, reason) in [
        ("", "0;", "rest", "illegal XML character"),
        ("x", "D800;", "rest", "illegal XML character"),
        ("x", "FFFE;", "rest", "illegal XML character"),
        ("", "1114112", "9;rest", "out of range"),
        ("x", "110000", ";rest", "out of range"),
    ] {
        let prefix = format!("<rows><row x=''/><row x='&#{radix}{zeros}{number}");
        let xml = format!("{prefix}{tail}");
        let mut input = xml.as_bytes();
        let limited = registry(1, 4, 4, prefix.len());
        invalid(failure(&limited, &mut input, 1), reason);
        assert_eq!(input, tail.as_bytes());
    }
}

#[test]
fn fragmented_signed_and_unsigned_128_bit_boundaries_and_long_decimals_stay_text() {
    let fraction = "9".repeat(65_537);
    let values = [
        "-170141183460469231731687303715884105729".to_owned(),
        i128::MIN.to_string(),
        i128::MAX.to_string(),
        "170141183460469231731687303715884105728".to_owned(),
        u128::MAX.to_string(),
        format!("+000.{fraction}e-000324"),
    ];
    let mut xml = String::from("<rows><row>");
    for value in &values {
        let (sign_or_digit, rest) = value.split_at(1);
        xml.push_str(&format!("<n>&#{};<![CDATA[{rest}]]></n>", sign_or_digit.as_bytes()[0]));
    }
    xml.push_str("</row></rows>");
    let record = values.iter().map(String::len).sum::<usize>();
    let max = values.last().unwrap().len();
    let expected = values.map(Some);
    let exact = registry(expected.len(), max, record, usize::MAX);
    let report = exact.import("xml", &mut xml.as_bytes(), None, |names, row| {
        assert_eq!(names, ["n"; 6]);
        assert_eq!(row, expected);
        for format in ["xml", "named"] {
            let options = ExportOptions::new(names);
            let mut out = Vec::new();
            exact.export(format, &options, [&row], &mut out)?;
            let result = exact.import_text_with_limits(
                "xml", &mut out.as_slice(), None, out.len() as u64, out.len(), |_, cells| {
                    assert_eq!(cells, expected);
                    Ok(())
                },
            )?;
            assert_eq!(result.columns, names);
            assert_eq!(result.rows, 1);
            for (field, total, reason) in [
                (max - 1, record, "value byte limit"),
                (max, record - 1, "record byte limit"),
            ] {
                let short = registry(names.len(), field, total, usize::MAX);
                let mut partial = Vec::new();
                invalid(short.export(format, &options, [&row], &mut partial).unwrap_err(), reason);
                assert!(!partial.windows(5).any(|w| w == b"<row>"));
            }
        }
        Ok(())
    }).unwrap();
    assert_eq!(report.rows, 1);
}
