use db_io::{structure, Cell, ExportOptions, Exporter, Registry, Row, Xml};
use std::io::{self, BufReader, ErrorKind, Read, Write};

fn text(value: &str) -> Cell {
    Some(value.to_owned())
}

fn registry() -> Registry {
    let mut registry = Registry::default();
    registry.register_importer(" .XML ", Xml);
    registry
}

fn encode(named: bool, columns: &[String], rows: &[Row]) -> io::Result<String> {
    let mut registry = Registry::default();
    if named {
        registry.register_exporter(".xml", Xml::named());
    }
    let mut bytes = Vec::new();
    let count = registry.export("XML", &ExportOptions::new(columns), rows, &mut bytes)?;
    assert_eq!(count, rows.len());
    Ok(String::from_utf8(bytes).unwrap())
}

// Every multi-byte scalar, reference, delimiter, BOM and CRLF crosses buffers.
fn decode(bytes: &[u8]) -> io::Result<(Vec<String>, Vec<Row>)> {
    let mut input = BufReader::with_capacity(1, bytes);
    let mut rows = Vec::new();
    let report = registry().import("xml", &mut input, None, |names, row| {
        assert_eq!(names.len(), row.len());
        rows.push(row);
        Ok(())
    })?;
    assert_eq!(report.rows, rows.len());
    Ok((report.columns, rows))
}

fn invalid(xml: &str) {
    let error = decode(xml.as_bytes()).expect_err(xml);
    assert_eq!(error.kind(), ErrorKind::InvalidData, "{xml:?}: {error}");
    assert!(!error.to_string().is_empty());
}

#[test]
fn default_registry_keeps_legacy_direction_and_import_registration_is_independent() {
    let mut registry = Registry::default();
    let data = b"<rows><row><id>001</id></row></rows>";
    let mut input = data.as_slice();
    let err = registry.import("xml", &mut input, None, |_, _| panic!()).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Unsupported);
    assert_eq!(input, data);
    registry.register_importer("xml", Xml);
    let mut rows = Vec::new();
    let report = registry.import(".Xml", &mut input, None, |names, row| {
        assert_eq!(names, ["id"]);
        rows.push(row);
        Ok(())
    }).unwrap();
    assert_eq!(rows, [vec![text("001")]]);
    let mut out = Vec::new();
    registry.export("xml", &ExportOptions::new(&report.columns), rows, &mut out).unwrap();
    assert!(String::from_utf8(out).unwrap().contains("<row><cell>001</cell></row>"));
}

#[test]
fn named_tags_handle_empty_duplicate_unsafe_and_colliding_labels() {
    let columns = ["", "9 id", "9 id", "9_id", "a:b", "xml", "中文.名-1", "<'&🙂>"]
        .map(String::from);
    let rows = [vec![None, text(""), text("1"), text("2"), None, None, text("名"), None]];
    let xml = encode(true, &columns, &rows).unwrap();
    assert!(xml.contains("<column>&lt;&apos;&amp;🙂&gt;</column>"));
    assert!(xml.contains(concat!(
        "<rows format=\"named\">\n<row><c1_ null=\"true\"/><c2_9_id></c2_9_id>",
        "<c3_9_id>1</c3_9_id><c4_9_id>2</c4_9_id><c5_a_b null=\"true\"/>",
        "<c6_xml null=\"true\"/><c7_中文.名-1>名</c7_中文.名-1><c8______ null=\"true\"/></row>"
    )));
    assert_eq!(decode(xml.as_bytes()).unwrap(), (columns.to_vec(), rows.to_vec()));
    invalid(&xml.replace("c3_9_id", "c2_9_id"));
    invalid(&xml.replace(" format=\"named\"", ""));
}

#[test]
fn both_layouts_preserve_numeric_text_line_breaks_null_and_whitespace() {
    let columns = ["值", "值", "''<>&\"\t\r\n", "null", "cell", "row"].map(String::from);
    let rows = [
        vec![text("001"), text("-0"), text("1.200E+3000"), text("NULL"), text(""), None],
        vec![
            text("18446744073709551616"),
            text(" -12.00 "),
            text("栖构🙂<&>\"'\r\n\t\r]]>"),
            text("\u{feff}"),
            text("\t \n"),
            text("&#13;&amp;"),
        ],
    ];
    for named in [false, true] {
        let xml = encode(named, &columns, &rows).unwrap();
        assert!(!xml.contains('\r'));
        assert!(xml.contains("&#13;\n\t&#13;]]&gt;"));
        assert_eq!(decode(xml.as_bytes()).unwrap(), (columns.to_vec(), rows.to_vec()));
    }
}

#[test]
fn empty_tables_zero_width_rows_and_structure_round_trip() {
    let columns = structure::headers();
    let rows = [
        structure::column("a\rb", "decimal(20,5)", true, 2, false),
        structure::index("ix", true, "x < 2 AND lower('A')"),
    ];
    for named in [false, true] {
        for data in [&rows[..0], &rows[..]] {
            let xml = encode(named, &columns, data).unwrap();
            assert_eq!(decode(xml.as_bytes()).unwrap(), (columns.to_vec(), data.to_vec()));
        }
        let xml = encode(named, &[], &[vec![], vec![]]).unwrap();
        assert_eq!(decode(xml.as_bytes()).unwrap(), (vec![], vec![vec![], vec![]]));
    }
    assert_eq!(decode(b"<rows/>").unwrap(), (vec![], vec![]));
    assert_eq!(decode(b"<table><columns/><rows/></table>").unwrap(), (vec![], vec![]));
    assert_eq!(decode(b"<rows><row/></rows>").unwrap(), (vec![], vec![vec![]]));
}

#[test]
fn bom_comments_cdata_entities_and_newlines_decode_once_in_header_and_body() {
    let xml = "\u{feff}<?xml version = '1.0' encoding='utf-8' standalone=\"yes\"?>\r\n\
        <!--表头--><table> <columns><column>a<![CDATA[<&]]>&gt;</column>\
        <column>&#x540D;&#13;</column></columns><rows>\
        <row><cell> A<!--备注--><![CDATA[<b>&amp;\r\nx\ry]]><![CDATA[]]>B&amp;lt; </cell>\
        <cell>&amp;&lt;&gt;&apos;&quot;&#128578;&#x1F642;&#13;\r\n\r&#9;]]&gt;</cell></row>\
        </rows> </table ><!--结束-->";
    let (names, rows) = decode(xml.as_bytes()).unwrap();
    assert_eq!(names, ["a<&>", "名\r"]);
    assert_eq!(rows, [vec![
        text(" A<b>&amp;\nx\nyB&lt; "),
        text("&<>'\"🙂🙂\r\n\n\t]]>"),
    ]]);
}

#[test]
fn legal_scalar_boundaries_and_fragmented_cdata_are_preserved() {
    let scalars = "\u{20}\u{7f}\u{85}\u{d7ff}\u{e000}\u{fffd}\u{10000}\u{10ffff}";
    let columns = [scalars.to_owned()];
    let rows = [vec![text(scalars)]];
    let xml = encode(true, &columns, &rows).unwrap();
    assert_eq!(decode(xml.as_bytes()).unwrap(), (columns.to_vec(), rows.to_vec()));
    let xml = "<rows><row><x>]]<![CDATA[>A]]]]>&gt;&#93;]>\
        &#x000000000041;&#000000065;&#x10ffff;</x></row></rows>";
    assert_eq!(decode(xml.as_bytes()).unwrap().1, [vec![text("]]>A]]>]]>AA\u{10ffff}")]]);
}

#[test]
fn inferred_child_order_preserves_duplicates_empty_elements_and_explicit_nulls() {
    let xml = "<rows><row><名/><名 null='true'></名><id null='false'>01</id></row>\
        <row><名><![CDATA[ ]]></名><名></名><id null='true'/></row></rows>";
    let (names, rows) = decode(xml.as_bytes()).unwrap();
    assert_eq!(names, ["名", "名", "id"]);
    assert_eq!(rows, [
        vec![text(""), None, text("01")],
        vec![text(" "), text(""), None],
    ]);
}

#[test]
fn inferred_attributes_reorder_by_name_and_normalize_only_literal_whitespace() {
    let xml = "<rows><row id='09' 名=\"x\r\n\t&#9;&#10;&#xD;&apos;&quot;>\"></row>\
        <row 名='' id='&lt;&amp;'/></rows>";
    let (names, rows) = decode(xml.as_bytes()).unwrap();
    assert_eq!(names, ["id", "名"]);
    assert_eq!(rows, [
        vec![text("09"), text("x  \t\n\r'\">")],
        vec![text("<&"), text("")],
    ]);
}

#[test]
fn forbidden_xml_characters_are_rejected_in_headers_values_and_references() {
    let forbidden = ('\0'..='\u{1f}')
        .filter(|ch| !matches!(ch, '\t' | '\r' | '\n'))
        .chain(['\u{fffe}', '\u{ffff}']);
    for ch in forbidden {
        let value = ch.to_string();
        for named in [false, true] {
            let result = encode(named, std::slice::from_ref(&value), &[]);
            assert_eq!(result.unwrap_err().kind(), ErrorKind::InvalidData);
            let result = encode(named, &["x".into()], &[vec![text(&value)]]);
            assert_eq!(result.unwrap_err().kind(), ErrorKind::InvalidData);
        }
        invalid(&format!("<rows><row><x>{ch}</x></row></rows>"));
        invalid(&format!("<rows><row><x><![CDATA[{ch}]]></x></row></rows>"));
        invalid(&format!("<rows><row x='&#{};'/></rows>", ch as u32));
        invalid(&format!("<rows><row><x>&#x{:x};</x></row></rows>", ch as u32));
    }
}

#[test]
fn malformed_references_invalid_utf8_and_nested_markup_are_errors() {
    for body in [
        "&", "&;", "&amp", "&Amp;", "&lt ;", "&unknown;", "&amp;amp&", "&#;", "&#x;",
        "&#-1;", "&#X41;", "&#x+1;", "&#xD800;", "&#x110000;", "&#4294967361;",
        "&#x100000041;", "&#xGG;", "]]>", "<y/>", "<![CDATA[no end", "<!--x--x-->",
        "<!DOCTYPE x>", "<?pi?>", "</wrong>",
    ] {
        invalid(&format!("<rows><row><x>{body}</x></row></rows>"));
    }
    for bytes in [
        &b"\xef"[..],
        b"\xef\xbb",
        &b"<rows><row><x>\xff</x></row></rows>"[..],
        b"<rows><row x='\xc0\xaf'/></rows>",
        b"<rows><row><x><![CDATA[\xed\xa0\x80]]></x></row></rows>",
        b"<rows><!--\xf0\x80\x80\x80--></rows>",
        b"<rows><row><x>\xe4\xb8",
    ] {
        assert_eq!(decode(bytes).unwrap_err().kind(), ErrorKind::InvalidData);
    }
}

#[test]
fn malformed_documents_declarations_and_unsupported_constructs_are_errors() {
    for xml in [
        "", " \n ", "plain", "<wrong/>", "</rows>", "<rows>", "<rows></table>",
        "<rows></rows>tail", "<rows/><rows/>", "<rows/> <!--", "<!--bad---><rows/>",
        "<rows><x/></rows>", "<rows>text</rows>", "<rows><row>text</row></rows>",
        "<table/>", "<table><rows/></table>", "<table><columns/></table>",
        "<table><columns/><columns/><rows/></table>", "<table><columns/><rows/><x/></table>",
        "<table><columns><column null='true'/></columns><rows/></table>",
        "<table><columns/><rows format='other'/></table>",
        "<rows xmlns='other'/>", "<rows><row><q:x/></row></rows>",
        "<rows><row><1bad/></row></rows>", "<rows><row><a b/></row></rows>",
        "<rows><row id=1/></rows>", "<rows><row a='1'b='2'/></rows>",
        "<rows><row a='<'/></rows>", "<rows><row a='&bad;'/></rows>",
        "<rows><row / ></rows>", "<rows><row></ row></rows>",
        "<?xml?><rows/>", " <?xml version='1.0'?><rows/>",
        "<?xml version='1.1'?><rows/>", "<?xml version='1.0' encoding='utf-16'?><rows/>",
        "<?xml version='1.0' version='1.0'?><rows/>",
        "<?xml version='1.0' standalone='no' encoding='UTF-8'?><rows/>",
        "<?xml version='1.&#48;'?><rows/>", "<rows/><?xml version='1.0'?>",
        "<!DOCTYPE rows [<!ENTITY a 'x'>]><rows><row><x>&a;</x></row></rows>",
    ] {
        invalid(xml);
    }
}

#[test]
fn every_incomplete_prefix_of_an_export_is_rejected() {
    let columns = ["名<&".into(), "名<&".into()];
    for named in [false, true] {
        let xml = encode(named, &columns, &[vec![text("🙂\r\n"), None]]).unwrap();
        for end in 0..xml.trim_end().len() {
            assert!(decode(&xml.as_bytes()[..end]).is_err(), "accepted prefix of {end} bytes");
        }
    }
}

#[test]
fn mixed_or_ragged_records_and_conflicting_null_data_are_rejected() {
    for body in [
        "<row a='1' a='2'/>",
        "<row a='1' b='2'/><row b='3' b='4'/>",
        "<row a='1'/><row a='2' extra='3'/>",
        "<row a='1' b='2'/><row a='3'/>",
        "<row a='1'><b>2</b></row>",
        "<row a='1'/><row><a>1</a></row>",
        "<row><a>1</a></row><row a='1'/>",
        "<row><a/><b/></row><row><b/><a/></row>",
        "<row><a/><b/></row><row><a/></row>",
        "<row><a/></row><row><a/><b/></row>",
        "<row><a null='true'> </a></row>",
        "<row><a null='true'><![CDATA[0]]></a></row>",
        "<row><a null='true' null='false'/></row>",
        "<row><a null='1'/></row>",
        "<row><a value='x'/></row>",
    ] {
        invalid(&format!("<rows>{body}</rows>"));
    }
    for row in ["<row/>", "<row x='1'/>", "<row><x/></row>", "<row><cell/><cell/></row>"] {
        invalid(&format!("<table><columns><column>x</column></columns><rows>{row}</rows></table>"));
    }
}

#[test]
fn import_limits_leave_the_exact_suffix_and_skip_later_validation() {
    let registry = registry();
    for (prefix, limit, columns) in [
        ("<rows>", 0, vec![]),
        ("<table><columns><column>x</column></columns><rows>", 0, vec!["x"]),
        ("<rows><row x='1'/>", 1, vec!["x"]),
        ("<rows><row><x>1</x></row><row><x>2</x></row>", 2, vec!["x"]),
        ("<table><columns><column>x</column></columns><rows><row><cell>1</cell></row>", 1, vec!["x"]),
    ] {
        let xml = format!("{prefix} \n<broken");
        let mut input = xml.as_bytes();
        let mut calls = 0;
        let report = registry.import("xml", &mut input, Some(limit), |names, row| {
            calls += 1;
            assert_eq!(names, ["x"]);
            assert_eq!(row, [Some(calls.to_string())]);
            Ok(())
        }).unwrap();
        assert_eq!(report.columns, columns);
        assert_eq!(report.rows, limit);
        assert_eq!(calls, limit);
        assert_eq!(input, b" \n<broken");
        invalid(&xml);
    }
}

#[test]
fn column_limit_checks_header_children_and_attributes_before_reading_excess_values() {
    let mut registry = registry();
    registry.register_importer("xml", Xml::with_column_limit(1));
    let report = registry.import("xml", &mut &b"<rows><row x='1'/></rows>"[..], None, |_, _| {
        Ok(())
    }).unwrap();
    assert_eq!(report.columns, ["x"]);
    for (prefix, rest) in [
        ("<table><columns><column/><column>", "excess"),
        ("<rows><row><x/><y>", "excess"),
        ("<rows><row x='1' ", "y='excess'/>"),
        ("<table><columns><column/></columns><rows><row><cell/><cell>", "excess"),
    ] {
        let data = format!("{prefix}{rest}");
        let mut input = data.as_bytes();
        let err = registry.import("xml", &mut input, None, |_, _| panic!()).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
        assert!(err.to_string().contains("limit"));
        assert_eq!(input, rest.as_bytes());
    }
    registry.register_importer("xml", Xml::with_column_limit(0));
    let mut input = &b"<rows><row/></rows>"[..];
    assert_eq!(registry.import("xml", &mut input, None, |_, _| Ok(())).unwrap().rows, 1);
    let mut input = &b"<rows><row><x/></row></rows>"[..];
    assert!(registry.import("xml", &mut input, None, |_, _| panic!()).is_err());
}

#[test]
fn default_column_limit_allows_exactly_16384_columns_and_can_be_overridden() {
    assert_eq!(Xml::DEFAULT_MAX_COLUMNS, 16_384);
    let mut registry = registry();
    let table = |n| format!("<table><columns>{}</columns><rows/></table>", "<column/>".repeat(n));
    let exact = table(16_384);
    let report = registry.import("xml", &mut exact.as_bytes(), None, |_, _| panic!()).unwrap();
    assert_eq!(report.columns.len(), 16_384);
    let wider = table(16_385);
    let err = registry.import("xml", &mut wider.as_bytes(), None, |_, _| panic!()).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidData);
    registry.register_importer("xml", Xml::with_column_limit(16_385));
    let report = registry.import("xml", &mut wider.as_bytes(), None, |_, _| panic!()).unwrap();
    assert_eq!(report.columns.len(), 16_385);
}

struct Broken;

impl Read for Broken {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("reader stopped"))
    }
}

impl Write for Broken {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::new(ErrorKind::BrokenPipe, "writer stopped"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn callback_errors_stop_immediately_and_completed_rows_precede_reader_errors() {
    let registry = registry();
    let mut input = &b"<rows><row><x>1</x></row>\n<row/>"[..];
    let err = registry.import("xml", &mut input, None, |_, _| {
        Err(io::Error::other("callback stopped"))
    }).unwrap_err();
    assert_eq!(err.to_string(), "callback stopped");
    assert_eq!(input, b"\n<row/>");

    let mut reader = BufReader::new(b"<rows><row id='1'/>".as_slice().chain(Broken));
    let mut calls = 0;
    let err = registry.import("xml", &mut reader, None, |_, row| {
        assert_eq!(row, [text("1")]);
        calls += 1;
        Ok(())
    }).unwrap_err();
    assert_eq!(calls, 1);
    assert_eq!(err.to_string(), "reader stopped");
}

#[test]
fn named_export_limits_width_and_writer_errors_are_observable() {
    let mut registry = registry();
    registry.register_exporter("xml", Xml::named());
    let columns = ["x".into()];
    let mut options = ExportOptions::new(&columns);
    for limit in [0, 2] {
        options.limit = Some(limit);
        let rows = (0..).map(|i| {
            assert!(i < limit, "polled beyond export limit");
            [Some(i.to_string())]
        });
        let mut out = Vec::new();
        assert_eq!(registry.export("xml", &options, rows, &mut out).unwrap(), limit);
        let (headers, imported) = decode(&out).unwrap();
        assert_eq!(headers, columns);
        assert_eq!(imported.len(), limit);
    }
    let source = std::iter::from_fn(|| -> Option<Row> { panic!("unexpected poll") });
    let err = registry.export("xml", &options, source, &mut Broken).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::BrokenPipe);
    let err = Xml::named().write_row(&options, 0, &[None, None], &mut Vec::new()).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidData);
}
