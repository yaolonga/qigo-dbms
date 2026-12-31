use db_io::{ExportOptions, Registry, Row, Xml};
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};

fn registry(columns: usize, value: usize, record: usize, raw: usize) -> Registry {
    let mut registry = Registry::empty();
    registry.register_importer("xml", Xml::with_import_limits(columns, value, record, raw as u64));
    registry.register_exporter("xml", Xml::with_limits(columns, value, record));
    registry.register_exporter("named", Xml::named_with_limits(columns, value, record));
    registry
}

fn failure(registry: &Registry, input: &mut dyn BufRead, completed: usize) -> io::Error {
    let mut calls = 0;
    let err = registry.import("xml", input, None, |_, _| {
        calls += 1;
        Ok(())
    }).unwrap_err();
    assert_eq!(calls, completed, "{err}");
    err
}

fn invalid(err: io::Error, reason: &str) {
    assert_eq!(err.kind(), ErrorKind::InvalidData, "{err}");
    assert!(err.to_string().contains(reason), "expected {reason}, got {err}");
}

// Count calls across the strategy interface, independent of elapsed time.
struct Counted<'a> {
    inner: BufReader<&'a [u8]>,
    fills: usize,
}

impl<'a> Counted<'a> {
    fn new(xml: &'a str) -> Self {
        Self { inner: BufReader::with_capacity(4096, xml.as_bytes()), fills: 0 }
    }
}

impl Read for Counted<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.inner.read(bytes)
    }
}

impl BufRead for Counted<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.fills += 1;
        self.inner.fill_buf()
    }

    fn consume(&mut self, n: usize) {
        self.inner.consume(n);
    }
}

#[test]
fn empty_document_after_a_multilingual_comment_still_needs_a_root() {
    let note = "字🙂e\u{301}\u{85}".repeat(4096);
    let prolog = format!("\u{feff}<!--{note}-->");
    let mut input = Counted::new(&prolog);
    let empty = registry(0, 0, 0, prolog.len());
    let err = empty.import("xml", &mut input, Some(0), |_, _| panic!()).unwrap_err();
    invalid(err, "before root");
    eprintln!("comment fills: {}", input.fills);
    assert!(input.fills < 160);

    let xml = format!("{prolog}<rows/>");
    let mut input = xml.as_bytes();
    invalid(failure(&empty, &mut input, 0), "input byte limit");
    assert_eq!(input, b"<rows/>");
    let report = registry(0, 0, 0, xml.len())
        .import("xml", &mut xml.as_bytes(), None, |_, _| panic!()).unwrap();
    assert_eq!(report.rows, 0);
    assert!(report.columns.is_empty());
}

#[test]
fn long_unicode_attribute_names_and_values_scan_in_blocks_when_reordered() {
    let key = "名\u{301}\u{203f}\u{effff}".repeat(4096);
    let value = "语\u{7f}\u{9f}\u{feff}\u{10ffff}".repeat(4096);
    let xml = format!(
        "<rows><row {key}='{value}' a='1'/><row a='2' {key}=\"{value}\"/></rows>"
    );
    let mut input = Counted::new(&xml);
    let max = value.len().max(key.len());
    let mut n = 0;
    let report = registry(2, max, max + 1, xml.len())
        .import("xml", &mut input, None, |columns, row| {
            n += 1;
            assert_eq!(columns, [key.as_str(), "a"]);
            assert_eq!(row[0].as_ref(), Some(&value));
            assert_eq!(row[1], Some(n.to_string()));
            Ok(())
        }).unwrap();
    assert_eq!(report.rows, 2);
    eprintln!("attribute fills: {}", input.fills);
    assert!(input.fills < 512);
}

#[test]
fn duplicate_unicode_children_keep_text_and_cdata_distinct_at_exact_limits() {
    let key = "字\u{b7}\u{300}\u{2040}".repeat(4096);
    let part = "🙂\u{200d}界\u{7f}".repeat(4096);
    let value = format!("{part}]>&<\n{part}]");
    let xml = format!(
        "<rows><row><{key}>{part}]&gt;<![CDATA[&<\r\n{part}]]]></{key}>\
         <{key} null='true'/></row></rows>"
    );
    let mut input = Counted::new(&xml);
    let report = registry(2, value.len(), value.len(), xml.len())
        .import("xml", &mut input, None, |names, row| {
            assert_eq!(names, [key.as_str(); 2]);
            assert_eq!(row[0].as_ref(), Some(&value));
            assert_eq!(row[1], None);
            Ok(())
        }).unwrap();
    assert_eq!(report.rows, 1);
    eprintln!("child fills: {}", input.fills);
    assert!(input.fills < 512);
}

#[test]
fn full_attribute_row_leaves_the_first_excess_key_unread() {
    let key = "名\u{301}".repeat(8192);
    let prefix = format!("<rows><row x='' {key}=''/><row {key}='' x='' ");
    for tail in [key.as_str(), "x='duplicate'/>", "新", "新='\u{1f}'/>"] {
        let xml = format!("{prefix}{tail}");
        for (columns, reason) in [(2, "column limit"), (3, "extra XML attribute")] {
            // Only the first byte of the excess key is available for lookahead.
            let limits = registry(columns, key.len(), key.len() + 1, prefix.len() + 1);
            let mut input = xml.as_bytes();
            invalid(failure(&limits, &mut input, 1), reason);
            assert!(input == tail.as_bytes());
        }
    }
}

#[derive(Default)]
struct Output {
    bytes: Vec<u8>,
    writes: usize,
}

impl Write for Output {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        assert!(bytes.len() <= 8192);
        let chunk = std::str::from_utf8(bytes).unwrap();
        if let Some((_, reference)) = chunk.rsplit_once('&') {
            assert!(reference.contains(';'), "split XML reference");
        }
        self.writes += 1;
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        panic!("caller owns the writer")
    }
}

#[test]
fn wide_duplicate_headers_and_short_cells_share_bounded_writes() {
    let columns = vec!["名\u{85}".to_owned(); 1024];
    let row: Row = [None, Some(String::new()), Some("🙂&".into()), Some("9".into())]
        .into_iter().cycle().take(columns.len()).collect();
    let registry = registry(columns.len(), 5, columns.len() * 5, usize::MAX);
    let mut counts = Vec::new();
    for format in ["xml", "named"] {
        let mut out = Output::default();
        registry.export(format, &ExportOptions::new(&columns), [&row], &mut out).unwrap();
        let xml = std::str::from_utf8(&out.bytes).unwrap();
        assert_eq!(xml.matches("<column>名&#133;</column>").count(), columns.len());
        if format == "named" {
            assert!(xml.contains("<c1000_名_>9</c1000_名_>"));
        }
        let report = registry.import_text_with_limits(
            "xml", &mut out.bytes.as_slice(), None, out.bytes.len() as u64, out.bytes.len(),
            |names, cells| {
                assert_eq!(names, columns);
                assert_eq!(cells, row);
                Ok(())
            },
        ).unwrap();
        assert_eq!(report.rows, 1);
        eprintln!("{format}: {} writes for {} bytes", out.writes, out.bytes.len());
        counts.push(out.writes);
    }
    assert!(counts.iter().all(|&n| n < 20));
}

struct Broken;

impl Read for Broken {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::new(ErrorKind::UnexpectedEof, "reader stopped"))
    }
}

#[test]
fn every_cut_in_reordered_attributes_preserves_the_source_and_the_closed_row() {
    let key = "名\u{301}\u{2040}\u{effff}";
    let first = format!("<rows><row a='' {key}=''/>");
    let second = format!(
        "<row {key}=\"界🙂\t字\r\n語&#13;&#x85;\" a='&#9;值'><!--好🙂--></row>"
    );
    let xml = format!("{first}{second}</rows>");
    let value = "界🙂 字 語\r\u{85}";
    let exact = registry(2, value.len(), value.len() + 4, xml.len());
    for cut in first.len()..first.len() + second.len() {
        let (head, tail) = xml.as_bytes().split_at(cut);
        invalid(failure(&exact, &mut &head[..], 1), "unexpected end of XML");
        let mut input = xml.as_bytes();
        let short = registry(2, value.len(), value.len() + 4, cut);
        invalid(failure(&short, &mut input, 1), "input byte limit");
        assert_eq!(input, tail);

        let mut broken = BufReader::with_capacity(7, head.chain(Broken));
        let err = failure(&exact, &mut broken, 1);
        assert_eq!(err.kind(), ErrorKind::UnexpectedEof);
        assert_eq!(err.to_string(), "reader stopped");

        let mut rows = Vec::new();
        let report = exact.import("xml", &mut head.chain(tail), None, |_, row| {
            rows.push(row);
            Ok(())
        }).unwrap();
        assert_eq!(report.columns, ["a", key]);
        assert_eq!(rows, [
            vec![Some(String::new()); 2],
            vec![Some("\t值".into()), Some(value.into())],
        ]);
    }
    eprintln!("attribute splits: {}", second.len());
}

#[test]
fn unicode_runs_stop_at_the_first_forbidden_or_invalid_scalar() {
    let padding = "界\u{300}\u{effff}".repeat(1024);
    let limits = registry(1, usize::MAX, usize::MAX, usize::MAX);
    for (open, completed) in [
        ("<rows><row/><!--", 1),
        ("<table><columns><column>", 0),
        ("<rows><row a=''/><row a='", 1),
        ("<rows><row><x/></row><row><x>", 1),
        ("<rows><row><x/></row><row><x><![CDATA[", 1),
    ] {
        for (bad, reason) in [
            (b"\x1f".as_slice(), "forbidden XML"),
            ("\u{fffe}".as_bytes(), "forbidden XML"),
            ("\u{ffff}".as_bytes(), "forbidden XML"),
            (b"\xed\xa0", "invalid UTF-8"),
            (b"\xf0\x90<", "invalid UTF-8"),
        ] {
            let prefix = [open.as_bytes(), padding.as_bytes(), bad].concat();
            let xml = [prefix.as_slice(), b"unread"].concat();
            let mut input = xml.as_slice();
            invalid(failure(&limits, &mut input, completed), reason);
            assert_eq!(input, b"unread");
            let mut reader = BufReader::with_capacity(4093, prefix.as_slice().chain(Broken));
            invalid(failure(&limits, &mut reader, completed), reason);
        }
    }
}

#[test]
fn name_continuations_do_not_accept_all_xml_text_scalars() {
    let key = "字\u{301}\u{203f}\u{effff}".repeat(1024);
    let limits = registry(1, key.len() + 4, key.len() + 4, usize::MAX);
    for open in ["<rows><row><", "<rows><row "] {
        for end in ['\u{85}', '\u{37e}', '\u{2041}', '\u{f0000}', '\u{10ffff}'] {
            let xml = format!("{open}{key}{end}unused");
            let mut input = xml.as_bytes();
            invalid(failure(&limits, &mut input, 0), "invalid XML name");
            assert_eq!(input, b"unused");
        }
        let xml = format!("{open}{key}:unused");
        let mut input = xml.as_bytes();
        invalid(failure(&limits, &mut input, 0), "namespaces");
        assert_eq!(input, b":unused");
    }
}

#[test]
fn decoded_limits_inside_a_four_byte_scalar_still_consume_only_that_scalar() {
    let text = "名🙂é".repeat(4096);
    let max = text.len() + 4;
    for (open, tail) in [
        ("<rows><row a='1' b='", "'/></rows>"),
        ("<rows><row><a>1</a><b>", "</b></row></rows>"),
        ("<rows><row><a>1</a><b><![CDATA[", "]]></b></row></rows>"),
    ] {
        let xml = format!("{open}{text}\u{10ffff}{tail}");
        for missing in 1..=4 {
            for (field, record, reason) in [
                (max - missing, max + 1, "value byte limit"),
                (max, max + 1 - missing, "record byte limit"),
                (max - missing, max + 1 - missing, "value byte limit"),
            ] {
                let limits = registry(2, field, record, xml.len());
                let mut input = xml.as_bytes();
                invalid(failure(&limits, &mut input, 0), reason);
                assert_eq!(input, tail.as_bytes());
            }
            // An incomplete raw scalar cannot be charged as a decoded value.
            let cut = xml.len() - tail.len() - missing;
            let limits = registry(2, max - missing, max + 1, cut);
            let mut input = xml.as_bytes();
            invalid(failure(&limits, &mut input, 0), "input byte limit");
            assert_eq!(input, &xml.as_bytes()[cut..]);
        }
    }
}

#[test]
fn binary64_boundary_spellings_survive_both_layouts_and_tight_record_limits() {
    // Include decimal neighbors around half the smallest subnormal, the
    // normal/subnormal transition and the overflow threshold. Never parse them.
    let numbers = [
        "2.4703282292062327e-324", "2.4703282292062328e-324",
        "4.9406564584124654e-324", "2.2250738585072011e-308",
        "2.2250738585072014e-308", "-1.7976931348623157E+308",
        "+1.7976931348623159E+308", "-0.000000000000000000E-0000",
    ];
    let columns = vec!["数\u{7f}".to_owned(); numbers.len()];
    let max = numbers.iter().map(|n| n.len()).max().unwrap();
    let total: usize = numbers.iter().map(|n| n.len()).sum();
    let expected = numbers.map(|n| Some(n.to_owned()));
    let exact = registry(columns.len(), max, total, usize::MAX);
    let short = registry(columns.len(), max, total - 1, usize::MAX);
    let options = ExportOptions::new(&columns);
    let first = vec![None; columns.len()];
    for format in ["xml", "named"] {
        let rows = [first.as_slice(), expected.as_slice()];
        let mut out = Vec::new();
        exact.export(format, &options, rows, &mut out).unwrap();
        let mut reader = BufReader::with_capacity(3, out.as_slice());
        let mut seen = 0;
        let report = exact.import_text_with_limits(
            "xml", &mut reader, None, out.len() as u64, out.len(), |names, cells| {
                assert_eq!(names, columns);
                assert_eq!(cells, rows[seen]);
                seen += 1;
                Ok(())
            },
        ).unwrap();
        assert_eq!(report.rows, 2);
        let mut input = out.as_slice();
        invalid(failure(&short, &mut input, 1), "record byte limit");
        let close = if format == "named" { "</c8_数_>" } else { "</cell>" };
        assert!(input.starts_with(close.as_bytes()));

        let mut partial = Vec::new();
        invalid(short.export(format, &options, rows, &mut partial).unwrap_err(), "record byte limit");
        let start = std::str::from_utf8(&out).unwrap().rfind("<row>").unwrap();
        assert_eq!(partial, out[..start]);
    }
    eprintln!("numeric max: {max}, total: {total}");
}

#[test]
fn controls_at_a_batch_boundary_never_split_a_replacement_or_change_bytes() {
    let columns = ["名".to_owned()];
    let registry = registry(1, 8192, 8192, usize::MAX);
    for (format, tag) in [("xml", "cell"), ("named", "c1_名")] {
        let prefix = format!("<row><{tag}>");
        for room in 0..=7 {
            let padding = "a".repeat(8192 - prefix.len() - room);
            let row = [Some(format!("{padding}\u{9f}🙂\r'"))];
            let mut output = Output::default();
            registry.export(format, &ExportOptions::new(&columns), [&row], &mut output).unwrap();
            let xml = std::str::from_utf8(&output.bytes).unwrap();
            let body = format!("{prefix}{padding}&#159;🙂&#13;&apos;</{tag}></row>\n");
            assert!(xml.contains(&body));
            let report = registry.import("xml", &mut output.bytes.as_slice(), None, |_, cells| {
                assert_eq!(cells, row);
                Ok(())
            }).unwrap();
            assert_eq!(report.rows, 1);
        }
    }
}

struct Stalled {
    bytes: Vec<u8>,
    stop: usize,
    interrupt: bool,
    stalled: bool,
}

impl Write for Stalled {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        assert!(!self.stalled, "retried after WriteZero");
        if self.interrupt {
            self.interrupt = false;
            return Err(ErrorKind::Interrupted.into());
        }
        self.interrupt = true;
        let n = bytes.len().min(17).min(self.stop - self.bytes.len());
        self.bytes.extend_from_slice(&bytes[..n]);
        self.stalled = n == 0;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        panic!("unexpected flush")
    }
}

#[test]
fn interrupted_short_writes_then_zero_preserve_the_prefix_without_a_drop_retry() {
    let columns = vec!["名".into(); 512];
    let options = ExportOptions::new(&columns);
    let registry = registry(columns.len(), 6, 6 * columns.len(), usize::MAX);
    let first = vec![None; columns.len()];
    let second = vec![Some("🙂\u{85}".into()); columns.len()];
    for format in ["xml", "named"] {
        let mut full = Vec::new();
        registry.export(format, &options, [&first, &second], &mut full).unwrap();
        let xml = std::str::from_utf8(&full).unwrap();
        let start = xml.rfind("<row>").unwrap();
        let end = xml.rfind("</row>").unwrap() + "</row>".len();
        for (stop, completed, polls) in [
            (8192, 0, 0),
            (start + 8191, 1, 2),
            (start + 8192, 1, 2),
            (start + 8193, 1, 2),
            (end - 1, 1, 2),
            (end, 2, 2),
        ] {
            let mut out = Stalled { bytes: Vec::new(), stop, interrupt: true, stalled: false };
            let mut polled = 0;
            let rows = [&first, &second].into_iter().inspect(|_| polled += 1)
                .chain(std::iter::once_with(|| panic!("polled after a failed row")));
            let err = registry.export(format, &options, rows, &mut out).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::WriteZero);
            assert_eq!(polled, polls);
            assert!(out.stalled);
            assert!(out.bytes == full[..stop]);
            invalid(failure(&registry, &mut out.bytes.as_slice(), completed), "unexpected end of XML");
        }
    }
}
