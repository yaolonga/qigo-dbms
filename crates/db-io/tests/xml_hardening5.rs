use db_io::{ExportOptions, Registry, Xml};
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};

fn registry(columns: usize, value: usize, record: usize, raw: usize) -> Registry {
    let mut registry = Registry::empty();
    registry.register_importer("xml", Xml::with_import_limits(columns, value, record, raw as u64));
    registry
}

fn reject(registry: &Registry, input: &mut dyn BufRead, completed: usize, reason: &str) {
    let mut calls = 0;
    let error = registry
        .import("xml", input, None, |_, _| {
            calls += 1;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(calls, completed, "{error}");
    assert_eq!(error.kind(), ErrorKind::InvalidData, "{error}");
    assert!(error.to_string().contains(reason), "expected {reason}, got {error}");
}

struct Broken;

impl Read for Broken {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::new(ErrorKind::UnexpectedEof, "reader stopped"))
    }
}

fn stops_at(registry: &Registry, prefix: &str, tail: &str, completed: usize, reason: &str) {
    let mut input = prefix.as_bytes().chain(tail.as_bytes());
    reject(registry, &mut input, completed, reason);
    assert!(input.fill_buf().unwrap() == tail.as_bytes(), "read past {prefix}");

    let mut input = BufReader::with_capacity(1, prefix.as_bytes().chain(Broken));
    reject(registry, &mut input, completed, reason);
}

#[test]
fn impossible_keyword_prefixes_stop_before_padded_references() {
    let tail = format!("&#{}101;'/>", "0".repeat(65_536));
    let registry = registry(1, 1, 1, usize::MAX);
    for invalid in ["X", "n&#x61;M", "na&#127;", "nam\r"] {
        let prefix = format!("<table><columns/><rows format='{invalid}");
        stops_at(&registry, &prefix, &tail, 0, "rows format");
    }
    for invalid in ["tf", "faL", "fals&#x85;", "tr🙂", "t\r"] {
        let prefix = format!("<rows><row><x/></row><row><x null='{invalid}");
        stops_at(&registry, &prefix, &tail, 1, "cell attribute");
    }
}

#[test]
fn complete_null_keyword_only_allows_the_closing_quote() {
    let registry = registry(1, 1, 1, usize::MAX);
    let tail = format!("&#{}65;'/>", "0".repeat(65_536));
    for value in ["true", "tr&#117;e", "&#102;alse"] {
        let prefix = format!("<rows><row><x null='{value}");
        let mut input = prefix.as_bytes().chain(tail.as_bytes());
        reject(&registry, &mut input, 0, "cell attribute");
        assert!(input.fill_buf().unwrap() == tail.as_bytes(), "read past {prefix}");
    }
}

#[test]
fn invalid_declaration_order_or_value_stops_before_the_root() {
    let registry = registry(0, 0, 0, usize::MAX);
    for key in ["<?xml encoding", "<?xml version='1.0' standalone='no' encoding"] {
        let mut input = key.as_bytes().chain(b"=".as_slice()).chain(Broken);
        let mut input = BufReader::with_capacity(1, &mut input);
        reject(&registry, &mut input, 0, "declaration");
        assert_eq!(input.fill_buf().unwrap(), b"=");
    }
    for (prefix, reason) in [
        ("<?xml version='1.1'", "version"),
        ("<?xml version='1.0' encoding='UTF-16'", "encoding"),
        ("<?xml version='1.0' standalone=''", "declaration"),
    ] {
        stops_at(&registry, prefix, "?>", 0, reason);
    }
}

#[test]
fn excess_columns_stop_before_whitespace_and_padded_null_attributes() {
    let tail = format!("{}null='&#{}116;rue'/>", " ".repeat(8192), "0".repeat(65_536));
    let header = "<table><columns><column/><column/></columns><rows>";
    let row = "<row><cell/><cell/></row>";
    let extra = format!("{header}{row}<row><cell/><cell/><cell");
    for (prefix, width, calls, reason) in [
        ("<table><columns><column/><column", 1, 0, "column limit"),
        ("<rows><row><x/><x", 1, 0, "column limit"),
        (extra.as_str(), 2, 1, "column limit"),
        (extra.as_str(), 3, 1, "extra XML cell"),
    ] {
        let registry = registry(width, 2, 2, usize::MAX);
        let mut input = prefix.as_bytes().chain(tail.as_bytes());
        reject(&registry, &mut input, calls, reason);
        assert!(input.fill_buf().unwrap() == tail.as_bytes(), "read past {prefix}");
        let source = prefix.as_bytes().chain(b" ".as_slice()).chain(Broken);
        let mut input = BufReader::with_capacity(1, source);
        reject(&registry, &mut input, calls, reason);
        assert_eq!(input.fill_buf().unwrap(), b" ");
    }
}

#[test]
fn checked_empty_input_and_declaration_only_are_distinct_from_empty_tables() {
    for prolog in [
        "",
        "<?xml version='1.0' standalone='yes'?>",
        "\u{feff}<?xml version='1.0' encoding='UtF-8' standalone='no'?>\r\n<!--空-->",
    ] {
        for limit in [None, Some(0)] {
            let mut input = BufReader::with_capacity(1, prolog.as_bytes());
            let err = registry(0, 0, 0, prolog.len())
                .import_text_with_limits(
                    "xml", &mut input, limit, prolog.len() as u64, prolog.len(), |_, _| panic!(),
                )
                .unwrap_err();
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            assert!(err.to_string().contains("unexpected end of XML"), "{err}");

            let xml = format!("{prolog}<table><columns/><rows format='&#110;ame&#x64;'/></table>");
            let mut input = xml.as_bytes();
            let report = registry(0, 0, 0, xml.len())
                .import_text_with_limits(
                    "xml", &mut input, limit, xml.len() as u64, xml.len(), |_, _| panic!(),
                )
                .unwrap();
            assert!(report.columns.is_empty());
            assert_eq!(report.rows, 0);
            assert_eq!(input, if limit == Some(0) { "</table>" } else { "" }.as_bytes());
        }
    }
}

#[test]
fn viable_keyword_references_distinguish_truncation_raw_limits_and_io_errors() {
    let header = "<table><columns><column/><column/></columns><rows format=";
    let format = "'&#00110;&#x61;m&#101;d'";
    let first = "<row><c1_/><c2_/></row>";
    let null = "\"t&#114;&#x75;&#101;\"";
    let empty = "'&#x66;&#97;l&#x73;e'";
    let xml = format!(
        "{header}{format}>{first}<row><c1_ null={null}/><c2_ null={empty}/></row></rows></table>"
    );
    let exact = registry(2, 0, 0, xml.len());
    let mut input = BufReader::with_capacity(1, xml.as_bytes());
    let mut rows = Vec::new();
    let report = exact.import("xml", &mut input, None, |_, row| {
        rows.push(row);
        Ok(())
    }).unwrap();
    assert_eq!(report.columns, ["", ""]);
    assert_eq!(rows, [vec![Some(String::new()); 2], vec![None, Some(String::new())]]);

    for (token, completed) in [(format, 0), (null, 1), (empty, 1)] {
        let start = xml.find(token).unwrap();
        for cut in start..start + token.len() {
            let (prefix, tail) = xml.as_bytes().split_at(cut);
            reject(&exact, &mut &prefix[..], completed, "unexpected end of XML");
            let mut input = xml.as_bytes();
            reject(&registry(2, 0, 0, cut), &mut input, completed, "input byte limit");
            assert_eq!(input, tail);
            let mut input = BufReader::with_capacity(1, prefix.chain(Broken));
            let mut calls = 0;
            let err = exact.import("xml", &mut input, None, |_, _| {
                calls += 1;
                Ok(())
            }).unwrap_err();
            assert_eq!(calls, completed);
            assert_eq!(err.kind(), ErrorKind::UnexpectedEof);
            assert_eq!(err.to_string(), "reader stopped");
        }
    }
}

#[test]
fn supplementary_name_boundary_is_independent_of_the_character_reference_range() {
    let last = '\u{effff}';
    let first = format!("<rows><row><{last}>&#983040;</{last}><{last}>&#x10FFFF;</{last}></row>");
    let xml = format!("{first}<row><{last}>\u{f0000}</{last}><{last}>\u{10ffff}</{last}></row></rows>");
    let mut input = BufReader::with_capacity(1, xml.as_bytes());
    let report = registry(2, 4, 8, xml.len()).import("xml", &mut input, None, |names, row| {
        assert_eq!(names, ["\u{effff}", "\u{effff}"]);
        assert_eq!(row, [Some("\u{f0000}".into()), Some("\u{10ffff}".into())]);
        Ok(())
    }).unwrap();
    assert_eq!(report.rows, 2);
    for start in ["<rows><row><", "<rows><row "] {
        for invalid in ['\u{f0000}', '\u{10ffff}', '\u{85}'] {
            let prefix = format!("{start}{invalid}");
            stops_at(&registry(1, 4, 4, usize::MAX), &prefix, "unused", 0, "invalid XML name");
        }
    }
}

#[derive(Default)]
struct Output {
    bytes: Vec<u8>,
    largest: usize,
    calls: usize,
}

impl Write for Output {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        assert!(std::str::from_utf8(bytes).is_ok(), "split UTF-8 scalar");
        self.largest = self.largest.max(bytes.len());
        self.calls += 1;
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        panic!("the caller owns the stream")
    }
}

fn paired(named: bool) -> Registry {
    let mut registry = Registry::default();
    registry.register_importer("xml", Xml);
    if named {
        registry.register_exporter("xml", Xml::named());
    }
    registry
}

#[test]
fn long_plain_text_and_generated_tags_have_bounded_write_sizes() {
    let name = "名".repeat(21_846);
    let columns = [name.clone(), name];
    let row = [Some("🙂".repeat(16_384)), None];
    for named in [false, true] {
        let registry = paired(named);
        let mut out = Output::default();
        registry.export("xml", &ExportOptions::new(&columns), [&row], &mut out).unwrap();
        assert!(out.largest <= 8192, "largest write was {}", out.largest);
        let report = registry.import("xml", &mut out.bytes.as_slice(), None, |names, cells| {
            assert_eq!(names, columns);
            assert_eq!(cells, row);
            Ok(())
        }).unwrap();
        assert_eq!(report.rows, 1);
    }
}

#[test]
fn dense_escapes_are_batched_without_changing_bytes() {
    let text = "\r\u{7f}\u{85}\u{9f}<&>\"'🙂".repeat(4096);
    let encoded = "&#13;&#127;&#133;&#159;&lt;&amp;&gt;&quot;&apos;🙂".repeat(4096);
    let columns = [text.clone()];
    for named in [false, true] {
        let registry = paired(named);
        let mut out = Output::default();
        let row = [Some(text.clone())];
        registry.export("xml", &ExportOptions::new(&columns), [&row], &mut out).unwrap();
        assert!(out.calls < 128, "{} writes for {} bytes", out.calls, out.bytes.len());
        assert!(out.largest <= 8192);
        assert_eq!(std::str::from_utf8(&out.bytes).unwrap().matches(&encoded).count(), 2);
        let report = registry.import_text_with_limits(
            "xml", &mut out.bytes.as_slice(), None, out.bytes.len() as u64, usize::MAX,
            |names, cells| {
                assert_eq!(names, columns);
                assert_eq!(cells, row);
                Ok(())
            },
        ).unwrap();
        assert_eq!(report.rows, 1);
    }
}

#[test]
fn numeric_text_in_duplicate_columns_crosses_two_digit_ordinals_without_conversion() {
    let exponent = format!("-0.0001E+{}309", "0".repeat(32_768));
    let values = [
        "9007199254740991", "9007199254740992", "9007199254740993",
        "-9223372036854775809", "-9223372036854775808", "9223372036854775808",
        "18446744073709551615", "18446744073709551616",
        "340282366920938463463374607431768211456", "-0.00", "5e-324", &exponent,
    ];
    let columns = vec!["数".to_owned(); values.len()];
    let row = values.map(|s| Some(s.to_owned()));
    let record = values.iter().map(|s| s.len()).sum();
    for named in [false, true] {
        let mut out = Vec::new();
        paired(named).export("xml", &ExportOptions::new(&columns), [&row], &mut out).unwrap();
        if named {
            assert!(std::str::from_utf8(&out).unwrap().contains("<c10_数>-0.00</c10_数>"));
        }
        let mut input = BufReader::with_capacity(17, out.as_slice());
        let report = registry(values.len(), exponent.len(), record, out.len())
            .import("xml", &mut input, None, |names, cells| {
                assert_eq!(names, columns);
                assert_eq!(cells, row);
                Ok(())
            })
            .unwrap();
        assert_eq!(report.rows, 1);
        for (value, total, reason) in [
            (exponent.len() - 1, record, "value byte limit"),
            (exponent.len(), record - 1, "record byte limit"),
        ] {
            let mut input = out.as_slice();
            reject(&registry(values.len(), value, total, out.len()), &mut input, 0, reason);
            let close = if named { "</c12_数>" } else { "</cell>" };
            assert!(input.starts_with(close.as_bytes()));
        }
    }
}

#[test]
fn failure_after_partial_chunk_keeps_exact_prefix_and_stops_the_source() {
    struct ShortWriter {
        bytes: Vec<u8>,
        stop: usize,
    }

    impl Write for ShortWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.bytes.len() == self.stop {
                return Err(io::Error::new(ErrorKind::BrokenPipe, "output stopped"));
            }
            let n = bytes.len().min(31).min(self.stop - self.bytes.len());
            self.bytes.extend_from_slice(&bytes[..n]);
            Ok(n)
        }

        fn flush(&mut self) -> io::Result<()> {
            panic!("unexpected flush")
        }
    }

    let columns = ["名".repeat(4096)];
    let options = ExportOptions::new(&columns);
    let rows = [[None], [Some("🙂&\r\u{85}".repeat(2048))]];
    for named in [false, true] {
        let registry = paired(named);
        let mut full = Vec::new();
        registry.export("xml", &options, &rows, &mut full).unwrap();
        let xml = std::str::from_utf8(&full).unwrap();
        let second = xml.rfind("<row>").unwrap();
        let value = xml.find('🙂').unwrap();
        for stop in [second + 8192, value + 8191, value + 8192, value + 8193] {
            let mut writer = ShortWriter { bytes: Vec::new(), stop };
            let source = rows.iter().chain(std::iter::once_with(|| panic!("polled past failure")));
            let err = registry.export("xml", &options, source, &mut writer).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::BrokenPipe);
            assert_eq!(err.to_string(), "output stopped");
            assert!(writer.bytes == full[..stop]);
            reject(&registry, &mut writer.bytes.as_slice(), 1, "unexpected end of XML");
        }
    }
}
