use db_io::{ExportOptions, Registry, Row, Xml};
use std::io::{self, BufRead, BufReader, ErrorKind, Read};

fn registry() -> Registry {
    let mut registry = Registry::default();
    registry.register_importer("xml", Xml);
    registry
}

fn rejected(input: &mut dyn BufRead, completed: usize) -> String {
    let mut calls = 0;
    let err = registry()
        .import("xml", input, None, |_, _| {
            calls += 1;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(calls, completed, "{err}");
    assert_eq!(err.kind(), ErrorKind::InvalidData, "{err}");
    err.to_string()
}

fn decode(xml: &[u8]) -> (Vec<String>, Vec<Row>) {
    let mut input = BufReader::with_capacity(1, xml);
    let mut rows = Vec::new();
    let report = registry()
        .import("xml", &mut input, None, |_, row| {
            rows.push(row);
            Ok(())
        })
        .unwrap();
    assert_eq!(report.rows, rows.len());
    (report.columns, rows)
}

struct ReadFailure;

impl Read for ReadFailure {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::new(ErrorKind::UnexpectedEof, "injected read failure"))
    }
}

fn failing_after(prefix: &str) -> impl BufRead + '_ {
    BufReader::with_capacity(1, prefix.as_bytes().chain(ReadFailure))
}

#[test]
fn external_and_layered_entity_declarations_stop_at_the_opener() {
    // A tiny nested fixture exercises the declaration boundary without
    // constructing a large expansion. All external identifiers are inert.
    for (subset, reference) in [
        ("<!ENTITY ext SYSTEM 'urn:example:xml-test'>", "&ext;"),
        (
            "<!ENTITY a 'x'><!ENTITY b '&a;&a;'><!ENTITY c '&b;&b;'>",
            "&c;",
        ),
    ] {
        let tail = format!("DOCTYPE rows [{subset}]><rows><row><v>{reference}</v></row></rows>");
        let xml = format!("<!--before--><!{tail}");
        let mut input = xml.as_bytes();
        assert!(rejected(&mut input, 0).contains("DTD"));
        assert_eq!(input, tail.as_bytes());
    }
    // No attempt to read even the second letter of a declaration.
    for (prefix, calls) in [
        ("<!D", 0),
        ("<table><columns><column><!E", 0),
        ("<rows><row><v/></row><row><v><![CDATA[]]><!D", 1),
        ("<rows><row v=''/></rows><!E", 1),
    ] {
        assert!(rejected(&mut failing_after(prefix), calls).contains("DTD"));
    }
}

#[test]
fn declarations_in_the_suffix_are_checked_only_on_full_import() {
    let start = "<rows><row id='1'/>";
    let suffix = "<!DOCTYPE rows SYSTEM 'urn:example:unused'></rows>";
    let xml = format!("{start}{suffix}");
    let mut input = xml.as_bytes();
    let report = registry().import("xml", &mut input, Some(1), |_, _| Ok(())).unwrap();
    assert_eq!(report.rows, 1);
    assert_eq!(input, suffix.as_bytes());
    assert!(rejected(&mut xml.as_bytes(), 1).contains("DTD"));
}

#[test]
fn impossible_entity_prefixes_stop_before_the_next_read() {
    // Once the name or number is impossible, even probing for ';' is unnecessary.
    for prefix in ["&z", "&ax", "&amx", "&ampX", "&quoT", "&ltx", "&gT"] {
        for start in ["<table><columns><column>", "<rows><row a='", "<rows><row><a>"] {
            let xml = format!("{start}{prefix}");
            assert!(rejected(&mut failing_after(&xml), 0).contains("entity"), "{xml}");
        }
    }
}

#[test]
fn out_of_range_references_stop_before_more_digits_or_a_semicolon() {
    for prefix in ["&#1114112", "&#x110000", "&#0001114112", "&#x000FFFFFF"] {
        let xml = format!("<rows><row a='ok'/><row a='{prefix}");
        assert!(rejected(&mut failing_after(&xml), 1).contains("character reference"));
    }
    // A forbidden scalar prefix can still become a legal value with another digit.
    let xml = "<rows><row a='&#xD8000;&#xFFFF0;&#x10FFFF;&#1114111;'/></rows>";
    let report = registry()
        .import("xml", &mut xml.as_bytes(), None, |_, row| {
            assert_eq!(row[0].as_deref(), Some("\u{d8000}\u{ffff0}\u{10ffff}\u{10ffff}"));
            Ok(())
        })
        .unwrap();
    assert_eq!(report.rows, 1);
}

#[test]
fn every_truncation_reports_eof_and_delivers_only_closed_rows() {
    for (start, first, second, end) in [
        (
            "\u{feff}<?xml version='1.0'?><!--头--><rows>",
            "<row 编号='&#13;' 备注=''/>",
            "<row 备注='&quot;🙂&apos;' 编号='&#x41;'></row>",
            "</rows>",
        ),
        (
            "<rows>",
            "<row><名/><空 null='true'/></row>",
            "<row><名><![CDATA[🙂\r\n]]]]><![CDATA[>]]></名><空><!--注--></空></row>",
            "</rows>",
        ),
        (
            "<table><columns><column><![CDATA[名]]></column></columns><rows format='named'>",
            "<row><c1_名 null='false'/></row>",
            "<row><c1_名>&amp;&lt;&gt;</c1_名></row>",
            "</rows></table>",
        ),
    ] {
        let xml = format!("{start}{first}{second}{end}");
        let first_end = start.len() + first.len();
        let second_end = first_end + second.len();
        let report = registry().import("xml", &mut xml.as_bytes(), None, |_, _| Ok(())).unwrap();
        assert_eq!(report.rows, 2);
        for cut in 0..xml.len() {
            let completed = usize::from(cut >= first_end) + usize::from(cut >= second_end);
            let mut input = BufReader::with_capacity(1, &xml.as_bytes()[..cut]);
            let error = rejected(&mut input, completed);
            assert!(error.contains("unexpected end of XML"), "byte {cut} of {xml:?}: {error}");
        }
    }
}

#[test]
fn truncated_tokens_preserve_underlying_io_errors() {
    for token in ["<", "<!", "<!--x-", "<![CDATA[x]]", "&am", "&#x1", "</名"] {
        let prefix = format!("<rows><row><名>{token}");
        let err = registry()
            .import("xml", &mut failing_after(&prefix), None, |_, _| panic!())
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::UnexpectedEof, "{token}");
        assert_eq!(err.to_string(), "injected read failure");
    }
}

#[test]
fn split_cdata_and_escaped_forbidden_references_stay_literal_on_reexport() {
    let xml = concat!(
        "<table><columns><column><![CDATA[p:id]]></column><column>&amp;#0;</column>",
        "</columns><rows format='named'><row><c1_p_id>",
        "<![CDATA[<![CDATA[&#xD800;]]]]><![CDATA[>]]><!--gap-->&amp;#x110000;",
        "</c1_p_id><c2___0_>&#38;#1;<![CDATA[&#xFFFF;]]></c2___0_></row></rows></table>"
    );
    let (columns, rows) = decode(xml.as_bytes());
    assert_eq!(columns, ["p:id", "&#0;"]);
    assert_eq!(rows[0][0].as_deref(), Some("<![CDATA[&#xD800;]]>&#x110000;"));
    assert_eq!(rows[0][1].as_deref(), Some("&#1;&#xFFFF;"));
    let mut registry = registry();
    for named in [false, true] {
        if named {
            registry.register_exporter("xml", Xml::named());
        }
        let mut out = Vec::new();
        registry.export("xml", &ExportOptions::new(&columns), &rows, &mut out).unwrap();
        let encoded = std::str::from_utf8(&out).unwrap();
        assert!(encoded.contains("&lt;![CDATA[&amp;#xD800;]]&gt;&amp;#x110000;"));
        assert!(encoded.contains("&amp;#1;&amp;#xFFFF;"));
        assert!(!encoded.contains("&#"));
        let (names, values) = decode(&out);
        assert_eq!(names, columns);
        assert_eq!(values, rows);
    }
}

#[test]
fn attribute_and_child_with_the_same_name_never_merge_or_override() {
    for name in ["id", "编号", "null"] {
        let first = format!("<row {name}=''/>");
        for previous in ["", first.as_str()] {
            let tail = format!("{name} null='true'/></row></rows>");
            let xml = format!("<rows>{previous}<row {name}='1'>\n<!--gap--><{tail}");
            let mut input = xml.as_bytes();
            let err = rejected(&mut input, usize::from(!previous.is_empty()));
            assert!(err.contains("cannot mix"), "{err}");
            assert_eq!(input, tail.as_bytes());
        }
    }
    let xml = "<rows><row id='&lt;id/&gt;'><!--<id/>--></row></rows>";
    assert_eq!(decode(xml.as_bytes()).1, [vec![Some("<id/>".into())]]);
}

#[test]
fn namespace_bindings_and_qualified_names_fail_before_attribute_values() {
    for start in [
        "<table xmlns:p",
        "<table><columns><column xmlns",
        "<table><columns/><rows format='named' xmlns",
        "<rows><row id='' xmlns:p",
        "<rows><row xml:lang",
        "<rows><row p:id",
        "<rows><row><x xmlns",
        "<rows><row><x p:null",
        "<rows><row><x null='false' xmlns:p",
    ] {
        let xml = format!("{start}='urn:example:unread'/>");
        let mut input = xml.as_bytes();
        rejected(&mut input, 0);
        assert!(input.ends_with(b"='urn:example:unread'/>"), "{start}");
    }
    for xml in [
        "<rows><row xmlns=''/></rows>",
        "<rows><row><p:id/></row></rows>",
        "<rows><row p:id='1'/></rows>",
    ] {
        assert!(rejected(&mut xml.as_bytes(), 0).contains("namespaces"));
    }
    for second in [
        "<p:row><id/></p:row>",
        "<row><id:x/></row>",
        "<row><id></id:x></row>",
        "<row><id xml:space='preserve'/></row>",
    ] {
        let xml = format!("<rows><row><id/></row>{second}</rows>");
        rejected(&mut xml.as_bytes(), 1);
    }
    let xml = "<rows><row xmlns_note='p:id' XMLNS='xmlns:p'/></rows>";
    let (columns, rows) = decode(xml.as_bytes());
    assert_eq!(columns, ["xmlns_note", "XMLNS"]);
    assert_eq!(rows, [vec![Some("p:id".into()), Some("xmlns:p".into())]]);
}

#[test]
fn empty_header_and_cell_spellings_align_with_explicit_nulls() {
    let header = "<table><columns><column/><column></column><column><!--x--></column></columns>";
    for (format, a, b, c) in [
        ("", "cell", "cell", "cell"),
        (" format='named'", "c1_", "c2_", "c3_"),
    ] {
        let xml = format!(
            "{header}<rows{format}>\
             <row><{a}/><{b} null='false'></{b}><{c} null='true'/></row>\
             <row><{a} null='true'><![CDATA[]]></{a}><{b}><!--x--></{b}><{c} /></row>\
             </rows></table>"
        );
        let (columns, rows) = decode(xml.as_bytes());
        assert_eq!(columns, ["", "", ""]);
        let empty = Some(String::new());
        assert_eq!(rows[0], [empty.clone(), empty.clone(), None]);
        assert_eq!(rows[1], [None, empty.clone(), empty]);
    }
}

#[test]
fn forbidden_references_in_keywords_and_after_cdata_abort_the_current_row() {
    for bad in ["&#000;", "&#x000B;", "&#55296;", "&#xFFFE;", "&#x110000;"] {
        let xml = format!("<table><columns/><rows format='na{bad}med'/></table>");
        assert!(rejected(&mut xml.as_bytes(), 0).contains("character reference"));
        for cell in [
            format!("<x null='tr{bad}ue'/>"),
            format!("<x><![CDATA[{bad}]]>{bad}</x>"),
        ] {
            let xml = format!("<rows><row><x/></row><row>{cell}</row></rows>");
            assert!(rejected(&mut xml.as_bytes(), 1).contains("character reference"));
        }
    }
}
