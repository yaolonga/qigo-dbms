use db_io::{ExportOptions, Exporter, Registry, Row, Xml};
use std::io::{self, BufRead, BufReader, ErrorKind, Read};

fn registry() -> Registry {
    let mut registry = Registry::default();
    registry.register_importer("xml", Xml);
    registry
}

fn limited(columns: usize, value: usize, record: usize) -> Registry {
    let xml = Xml::with_limits(columns, value, record);
    let mut registry = Registry::empty();
    registry.register_importer("xml", xml);
    registry.register_exporter("xml", xml);
    registry
}

fn raw_limit(bytes: usize) -> Registry {
    let mut registry = Registry::empty();
    registry.register_importer("xml", Xml::with_import_limits(4, 32, 64, bytes as u64));
    registry
}

fn rejected(registry: &Registry, input: &mut dyn BufRead, delivered: usize) -> String {
    let mut calls = 0;
    let err = registry
        .import("xml", input, None, |_, _| {
            calls += 1;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidData, "{err}");
    assert_eq!(calls, delivered, "{err}");
    err.to_string()
}

fn decode(registry: &Registry, xml: &[u8]) -> (Vec<String>, Vec<Row>) {
    let mut reader = BufReader::with_capacity(1, xml);
    let mut rows = Vec::new();
    let report = registry
        .import("xml", &mut reader, None, |_, row| {
            rows.push(row);
            Ok(())
        })
        .unwrap();
    assert_eq!(report.rows, rows.len());
    (report.columns, rows)
}

#[test]
fn invalid_characters_never_start_a_header_or_the_offending_row() {
    let columns = ["x".into(), "y".into()];
    let good = [Some("ok".into()), None];
    for named in [false, true] {
        let mut registry = registry();
        if named {
            registry.register_exporter("xml", Xml::named());
        }
        let mut out = Vec::new();
        let bad_header = ["x".into(), "y\0".into()];
        let err = registry
            .export("xml", &ExportOptions::new(&bad_header), [&good], &mut out)
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
        assert!(out.is_empty());
        let bad_row = [None, Some("a&b\u{b}".into())];
        let err = registry
            .export("xml", &ExportOptions::new(&columns), [&good, &bad_row], &mut out)
            .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
        let xml = String::from_utf8(out).unwrap();
        assert!(xml.ends_with("</row>\n"));
        assert_eq!(xml.matches("<row>").count(), 1);
    }
}

#[test]
fn duplicate_unknown_and_mixed_attributes_fail_before_reading_their_value() {
    for (prefix, calls) in [
        ("<rows><row id='' id", 0),
        ("<rows><row id='' b=''/><row b='' b", 1),
        ("<rows><row id=''/><row other", 1),
        ("<rows><row><id/></row><row id", 1),
        ("<table><columns/><rows><row x", 0),
    ] {
        let xml = format!("{prefix}='unwanted'/>");
        let mut input = xml.as_bytes();
        rejected(&registry(), &mut input, calls);
        assert!(input.ends_with(b"='unwanted'/>"), "{prefix}");
    }
}

#[test]
fn positional_and_named_exporters_check_width_even_when_called_directly() {
    let columns = ["one".into()];
    let options = ExportOptions::new(&columns);
    let named = Xml::named();
    for strategy in [&Xml as &dyn Exporter, &named] {
        let mut out = Vec::new();
        for row in [vec![], vec![None, None]] {
            let err = strategy.write_row(&options, 0, &row, &mut out).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            assert!(out.is_empty());
        }
    }
}

struct Broken;

impl Read for Broken {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::new(ErrorKind::UnexpectedEof, "reader failed"))
    }
}

#[test]
fn transport_errors_are_distinct_from_truncated_bom_or_document() {
    for prefix in [&b""[..], b"\xef", b"\xef\xbb", b"<rows><row x='a'/>"] {
        let mut input = BufReader::with_capacity(1, prefix.chain(Broken));
        let err = registry().import("xml", &mut input, None, |_, _| Ok(())).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::UnexpectedEof);
        assert_eq!(err.to_string(), "reader failed");
        let mut truncated = prefix;
        rejected(&registry(), &mut truncated, usize::from(prefix.starts_with(b"<")));
    }
}

#[test]
fn attributes_and_children_keep_distinct_whitespace_and_null_semantics() {
    let attrs = "<rows><row null='true' x='a\r\n\t&#13;&#10;&#9;'/>\
        <row x='&lt;![CDATA[z]]&gt;' null=''/></rows>";
    let (names, rows) = decode(&registry(), attrs.as_bytes());
    assert_eq!(names, ["null", "x"]);
    assert_eq!(rows[0], [Some("true".into()), Some("a  \r\n\t".into())]);
    assert_eq!(rows[1], [Some("".into()), Some("<![CDATA[z]]>".into())]);
    let children = "<rows><row><null null='tr&#117;e'><!--ok--><![CDATA[]]></null>\
        <x>a\r\n\t&#13;&#10;&#9;</x><x null='false'/></row></rows>";
    let (names, rows) = decode(&registry(), children.as_bytes());
    assert_eq!(names, ["null", "x", "x"]);
    assert_eq!(rows[0], [None, Some("a\n\t\r\n\t".into()), Some("".into())]);
}

#[test]
fn dtd_external_and_custom_entities_are_rejected_before_resolution() {
    let registry = registry();
    // Inert test identifiers. Parsing must stop before even reading the identifier.
    for declaration in [
        "<!DOCTYPE rows SYSTEM 'urn:example:external'>",
        "<!DOCTYPE rows PUBLIC 'test' 'urn:example:public'>",
        "<!DOCTYPE rows [<!ENTITY x SYSTEM 'urn:example:entity'>]>",
        "<!DOCTYPE rows [<!ENTITY % d SYSTEM 'urn:example:part'>%d;]>",
        "<!DOCTYPE rows [<!ENTITY x '&x;'>]>",
        "<!ENTITY x 'text'>",
    ] {
        let xml = format!("\u{feff}<?xml version='1.0'?><!--ok-->{declaration}<rows/>");
        let mut input = xml.as_bytes();
        rejected(&registry, &mut input, 0);
        assert_eq!(input, &format!("{declaration}<rows/>").as_bytes()[2..]);
    }
    for xml in [
        "<rows><row x='&x;'/></rows>",
        "<rows><row><x>&x;</x></row></rows>",
        "<table><columns><column>&x;</column></columns><rows/></table>",
        "<rows><row><x><!DOCTYPE rows></x></row></rows>",
        "<rows><row xmlns='urn:example:ns'/></rows>",
        "<rows><row><p:x/></row></rows>",
        "<rows><?xml-stylesheet href='urn:example:style'?></rows>",
        "<rows><row><x><?instruction?></x></row></rows>",
    ] {
        rejected(&registry, &mut xml.as_bytes(), 0);
    }
    let literal = "<rows><row><x><![CDATA[<!DOCTYPE x>&x;]]>&amp;x;</x></row></rows>";
    let (_, rows) = decode(&registry, literal.as_bytes());
    assert_eq!(rows[0][0].as_deref(), Some("<!DOCTYPE x>&x;&x;"));
}

#[test]
fn cdata_delimiters_never_consume_data_budget_or_join_across_boundaries() {
    for count in [0, 1, 2, 3, 8, 255, 256, 4096] {
        let brackets = "]".repeat(count);
        let text = format!("{brackets}>&amp;\n{brackets}");
        let xml = format!(
            "<rows><row><x><![CDATA[{brackets}]]><![CDATA[>&amp;\r\n{brackets}]]>\
             <!--not data--><![CDATA[]]></x></row></rows>"
        );
        let exact = limited(1, text.len(), text.len());
        assert_eq!(decode(&exact, xml.as_bytes()).1[0][0], Some(text.clone()));
        let short = limited(1, text.len() - 1, text.len());
        assert!(rejected(&short, &mut xml.as_bytes(), 0).contains("value byte limit"));
    }
    for body in ["]]<!--ok-->>", "]]&gt;", "&#93;]>", "]]<![CDATA[>]]>", "]]<![CDATA[]]>>"] {
        let xml = format!("<rows><row><x>{body}</x></row></rows>");
        assert_eq!(decode(&limited(1, 3, 3), xml.as_bytes()).1[0][0].as_deref(), Some("]]>"));
    }
    for body in ["]]>", "<![CDATA[unterminated]]", "<![cdata[x]]>", "&#xDFFF;", "&amp; &bogus;"] {
        let xml = format!("<rows><row><x>{body}</x></row></rows>");
        rejected(&registry(), &mut xml.as_bytes(), 0);
    }
}

#[test]
fn forbidden_xml_scalars_are_rejected_in_comments_attributes_headers_and_nulls() {
    let registry = registry();
    for ch in ('\0'..='\u{1f}')
        .filter(|ch| !matches!(ch, '\t' | '\n' | '\r'))
        .chain(['\u{fffe}', '\u{ffff}'])
    {
        for xml in [
            format!("<!--{ch}--><rows/>"),
            format!("<rows><row x='{ch}'/></rows>"),
            format!("<rows><row x='&#x{:X};'/></rows>", ch as u32),
            format!("<rows><row><x null='true'><!--{ch}--></x></row></rows>"),
            format!("<table><columns><column><![CDATA[{ch}]]></column></columns><rows/></table>"),
            format!("<table><columns><column>&#{};</column></columns><rows/></table>", ch as u32),
        ] {
            rejected(&registry, &mut xml.as_bytes(), 0);
        }
    }
    for reference in ["&#;", "&#x;", "&#X9;", "&#xD800;", "&#x110000;", "&#4294967330;", "&#-9;"] {
        let xml = format!("<rows><row a='{reference}'/></rows>");
        rejected(&registry, &mut xml.as_bytes(), 0);
    }
}

#[test]
fn missing_duplicate_and_mixed_fields_never_deliver_a_partial_row() {
    let registry = registry();
    for (first, invalid) in [
        ("<row a='' b=''/>", "<row a=''/>"),
        ("<row a='' b=''/>", "<row a='' a=''/>"),
        ("<row a='' b=''/>", "<row a='' B=''/>"),
        ("<row a='' b=''/>", "<row a='' b=''>text</row>"),
        ("<row a='' b=''/>", "<row a='' b=''><![CDATA[ ]]></row>"),
        ("<row a='' b=''/>", "<row a='' b=''><a/></row>"),
        ("<row a='' b=''/>", "<row/>"),
        ("<row><x/><x/></row>", "<row><x/></row>"),
        ("<row><x/><y/></row>", "<row><x/><x/></row>"),
        ("<row><x/><y/></row>", "<row><x/><y/><y/></row>"),
        ("<row><x/></row>", "<row><xx/></row>"),
        ("<row><x/></row>", "<row><x></xx></row>"),
        ("<row><x/></row>", "<row><x null='true'>&#32;</x></row>"),
        ("<row><x/></row>", "<row><x null='true'><![CDATA[&]]></x></row>"),
        ("<row><x/></row>", "<row><x null='false' null='false'/></row>"),
        ("<row><row/></row>", "<row><row a='1' b='2'/></row>"),
        ("<row/>", "<row><x/></row>"),
    ] {
        let xml = format!("<rows>{first}{invalid}</rows>");
        rejected(&registry, &mut xml.as_bytes(), 1);
    }
    let header = "<table><columns><column>x</column><column>x</column></columns>";
    for (format, bad) in [
        ("", "<cell/>"),
        ("", "<cell/><cell/><cell/>"),
        (" format='named'", "<c1_x/><c1_x/>"),
        (" format='named'", "<c2_x/><c1_x/>"),
        (" format='named'", "<c1_x/>"),
        (" format='named'", "<c1_x/><c2_x/><c3_x/>"),
    ] {
        let xml = format!("{header}<rows{format}><row>{bad}</row></rows></table>");
        rejected(&registry, &mut xml.as_bytes(), 0);
    }
}

#[test]
fn deeply_nested_input_stops_at_the_first_illegal_child() {
    let rest = "<x>".repeat(65_536);
    for (prefix, calls) in [
        ("<table><columns><column>", 0),
        ("<table><columns><column>x</column></columns><rows><row><cell>", 0),
        ("<rows><row><x/></row><row><x>", 1),
        ("<rows><row x=''/> <row x=''>", 1),
    ] {
        let xml = format!("{prefix}{rest}");
        let mut input = xml.as_bytes();
        rejected(&registry(), &mut input, calls);
        assert_eq!(input.len(), rest.len() - 1);
    }
}

#[test]
fn inferred_names_and_decoded_values_have_separate_inclusive_budgets() {
    let registry = limited(2, 4, 5);
    for xml in [
        "<rows><row 名='&#x1F642;' id='&amp;'/><row id='&amp;' 名='🙂'/></rows>",
        "<rows><row><名>🙂</名><id>&amp;</id></row>\
         <row><名><![CDATA[🙂]]></名><id>&#38;</id></row></rows>",
        "<table><columns><column>名</column><column><![CDATA[i]]>d</column></columns>\
         <rows format='na&#109;ed'><row><c1_名>🙂</c1_名><c2_id>&amp;</c2_id></row>\
         <row><c1_名>&#128578;</c1_名><c2_id>&#x26;</c2_id></row></rows></table>",
    ] {
        let (names, rows) = decode(&registry, xml.as_bytes());
        assert_eq!(names, ["名", "id"]);
        assert_eq!(rows, vec![vec![Some("🙂".into()), Some("&".into())]; 2]);
    }
    for xml in [
        "<rows><row 名字='2'/></rows>",
        "<rows><row><abcde/></row></rows>",
        "<rows><row a='&amp;&#x1f642;'/></rows>",
        "<rows><row><a>a<![CDATA[🙂]]></a></row></rows>",
        "<table><columns><column>名&amp;x</column></columns><rows/></table>",
    ] {
        assert!(rejected(&registry, &mut xml.as_bytes(), 0).contains("value byte limit"));
    }
    for xml in [
        "<rows><row 名='' 字=''/></rows>",
        "<rows><row><abc/><def/></row></rows>",
        "<table><columns><column>名</column><column>字</column></columns><rows/></table>",
        "<rows><row x='名' y='字'/></rows>",
        "<rows><row><x>名</x><y><![CDATA[字]]></y></row></rows>",
    ] {
        assert!(rejected(&registry, &mut xml.as_bytes(), 0).contains("record byte limit"));
    }
}

#[test]
fn overlong_fields_stop_at_the_offending_scalar_across_buffer_sizes() {
    let registry = limited(2, 4, 6);
    for prefix in [
        "<rows><row a='&amp;&#x1f642;",
        "<rows><row><a>&amp;<![CDATA[🙂",
        "<rows><row><a>1<!--x-->&#128578;",
        "<rows><row><abcde",
        "<rows><row abcde",
        "<table><columns><column>1🙂",
    ] {
        let xml = format!("{prefix}untouched");
        for capacity in 1..=xml.len() {
            let mut input = BufReader::with_capacity(capacity, xml.as_bytes());
            assert!(rejected(&registry, &mut input, 0).contains("value byte limit"));
            let mut rest = String::new();
            input.read_to_string(&mut rest).unwrap();
            assert_eq!(rest, "untouched");
        }
    }
}

#[test]
fn raw_limit_includes_bom_markup_comments_and_trailing_space_at_every_cut() {
    let prefix = "\u{feff}<?xml version='1.0'?>\r\n<!--前--><rows><row x='&#000000065;'/>";
    let xml = format!("{prefix}\r\n</rows><!--尾--> ");
    let bytes = xml.as_bytes();
    assert_eq!(decode(&raw_limit(bytes.len()), bytes).1[0][0].as_deref(), Some("A"));
    for len in 0..bytes.len() {
        let mut input = bytes;
        let message = rejected(&raw_limit(len), &mut input, usize::from(len >= prefix.len()));
        assert!(message.contains("input byte limit"), "cut {len}: {message}");
        assert_eq!(input, &bytes[len..]);
    }
    for start in ["<!--", "<rows> ", "<rows><row a='&#", "<rows><row><x><![CDATA["] {
        let filler = if start.ends_with('#') { "0" } else { " " };
        let xml = format!("{start}{}", filler.repeat(65_536));
        let mut input = xml.as_bytes();
        let mut registry = Registry::empty();
        registry.register_importer("xml", Xml::with_import_limits(1, 512, 512, 512));
        let message = rejected(&registry, &mut input, 0);
        assert!(message.contains("input byte limit"), "{start}: {message}");
        assert_eq!(input.len(), xml.len() - 512);
    }
}

#[test]
fn row_limit_and_callback_stop_without_peeking_beyond_the_exact_byte_limit() {
    for (prefix, limit) in [
        ("<rows>", 0),
        ("<table><columns><column>a</column></columns><rows>", 0),
        ("<rows><row a='x'/>", 1),
        ("<rows><row><a>y</a></row>", 1),
    ] {
        let registry = raw_limit(prefix.len());
        let mut input = BufReader::with_capacity(1, prefix.as_bytes().chain(Broken));
        let report = registry.import("xml", &mut input, Some(limit), |_, _| Ok(())).unwrap();
        assert_eq!(report.rows, limit);
        let xml = format!("{prefix}<!--unread-->");
        let mut input = xml.as_bytes();
        if limit != 0 {
            let err = registry
                .import("xml", &mut input, None, |_, _| Err(io::Error::other("stop")))
                .unwrap_err();
            assert_eq!(err.to_string(), "stop");
            assert_eq!(input, b"<!--unread-->");
        }
        assert!(rejected(&registry, &mut xml.as_bytes(), limit).contains("input byte limit"));
    }
}

#[test]
fn both_layouts_round_trip_raw_labels_empty_null_and_literal_markup() {
    let columns = ["", "", "9_x", "9 x", "名\r\n&", "名\r\n&", "<:\"'🙂>"].map(String::from);
    let values = [
        None,
        Some(""),
        Some("NULL"),
        Some("000012345678901234567890.000"),
        Some("&amp;&#13;<![CDATA[]]>]]>"),
        Some(" \t\n\r\r\n\u{feff}\u{d7ff}\u{e000}\u{fffd}\u{10ffff}"),
        Some("<row null=\"true\">'&名🙂</row>"),
    ];
    let rows: Vec<Row> = (0..values.len())
        .map(|i| {
            let mut row = values.map(|s| s.map(String::from));
            row.rotate_left(i);
            row.to_vec()
        })
        .collect();
    let value = rows[0].iter().flatten().map(String::len).max().unwrap();
    let record = rows[0].iter().flatten().map(String::len).sum();
    let mut registry = limited(columns.len(), value, record);
    for named in [false, true] {
        if named {
            registry.register_exporter("xml", Xml::named_with_limits(columns.len(), value, record));
        }
        let mut bytes = Vec::new();
        let count = registry
            .export("xml", &ExportOptions::new(&columns), &rows, &mut bytes)
            .unwrap();
        assert_eq!(count, rows.len());
        let xml = std::str::from_utf8(&bytes).unwrap();
        assert!(!xml.contains(['\r', '\0']));
        assert!(xml.contains("&amp;amp;&amp;#13;&lt;![CDATA[]]&gt;]]&gt;"));
        assert!(xml.contains("&lt;row null=&quot;true&quot;&gt;&apos;&amp;"));
        assert!(xml.contains("&#13;&#13;\n"));
        let (actual_columns, actual_rows) = decode(&registry, &bytes);
        assert_eq!(actual_columns, columns);
        assert_eq!(actual_rows, rows);
    }
}

#[test]
fn zero_limits_allow_empty_headers_nulls_and_zero_width_rows_in_both_layouts() {
    for named in [false, true] {
        for width in [0, 2] {
            let mut registry = limited(width, 0, 0);
            if named {
                registry.register_exporter("xml", Xml::named_with_limits(width, 0, 0));
            }
            let columns = vec![String::new(); width];
            let rows = vec![vec![None; width], vec![Some(String::new()); width]];
            let mut out = Vec::new();
            registry.export("xml", &ExportOptions::new(&columns), &rows, &mut out).unwrap();
            assert_eq!(decode(&registry, &out), (columns, rows));
        }
    }
    let registry = limited(1, 0, 0);
    let xml = "<table><columns><column><![CDATA[]]></column></columns>\
        <rows><row><cell null='true'><!--x--><![CDATA[]]></cell></row></rows></table>";
    assert_eq!(decode(&registry, xml.as_bytes()).1, [vec![None]]);
    for xml in [
        "<rows><row a=''/></rows>",
        "<rows><row><a/></row></rows>",
        "<table><columns><column> </column></columns><rows/></table>",
        "<table><columns><column/></columns><rows><row><cell>&#9;</cell></row></rows></table>",
    ] {
        assert!(rejected(&registry, &mut xml.as_bytes(), 0).contains("value byte limit"));
    }
}

#[test]
fn export_checks_column_value_and_record_limits_before_writing_any_bad_data() {
    let mut registry = limited(2, 3, 4);
    for named in [false, true] {
        if named {
            registry.register_exporter("xml", Xml::named_with_limits(2, 3, 4));
        }
        for columns in [
            vec!["".into(), "".into(), "".into()],
            vec!["🙂".into()],
            vec!["名".into(), "字".into()],
        ] {
            let mut out = Vec::new();
            let err = registry
                .export("xml", &ExportOptions::new(&columns), Vec::<Row>::new(), &mut out)
                .unwrap_err();
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            assert!(err.to_string().contains("limit"));
            assert!(out.is_empty());
        }
        let columns = ["名".into(), "&".into()];
        let options = ExportOptions::new(&columns);
        let good = [Some("名".into()), Some("\r".into())];
        let mut complete = Vec::new();
        registry.export("xml", &options, [&good], &mut complete).unwrap();
        assert_eq!(decode(&registry, &complete).1[0], good);
        for bad in [[Some("🙂".into()), None], [Some("名".into()), Some("&&".into())]] {
            let mut out = Vec::new();
            let err = registry.export("xml", &options, [&good, &bad], &mut out).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::InvalidData);
            assert!(err.to_string().contains("limit"));
            assert_eq!(out, complete.strip_suffix(b"</rows></table>\n").unwrap());
        }
    }
}

#[test]
fn default_limits_accept_eight_mib_per_value_and_sixteen_per_row_then_reject_one_more() {
    let size = 8 * 1024 * 1024;
    assert_eq!(Xml::DEFAULT_MAX_VALUE_BYTES, size);
    assert_eq!(Xml::DEFAULT_MAX_RECORD_BYTES, size * 2);
    assert_eq!(Xml::DEFAULT_MAX_INPUT_BYTES, 256 * 1024 * 1024);
    let registry = registry();
    let data = || io::repeat(b'a').take(size as u64);
    let document = |end: &'static [u8]| {
        let stream = b"<rows><row><a>"
            .as_slice()
            .chain(data())
            .chain(b"</a><b><![CDATA[".as_slice())
            .chain(data())
            .chain(b"]]></b><c>".as_slice())
            .chain(end);
        BufReader::new(stream)
    };
    let mut input = document(b"</c></row></rows>");
    let report = registry
        .import("xml", &mut input, None, |columns, row| {
            assert_eq!(row[0].as_ref().unwrap().len(), size);
            assert_eq!(row[1], row[0]);
            assert_eq!(row[2].as_deref(), Some(""));
            let options = ExportOptions::new(columns);
            registry.export("xml", &options, [&row], &mut io::sink())?;
            let mut row = row;
            row[2] = Some("&".into());
            let err = registry.export("xml", &options, [&row], &mut io::sink()).unwrap_err();
            assert!(err.to_string().contains("record byte limit"));
            row[0].as_mut().unwrap().push('!');
            let err = registry.export("xml", &options, [&row], &mut io::sink()).unwrap_err();
            assert!(err.to_string().contains("value byte limit"));
            Ok(())
        })
        .unwrap();
    assert_eq!(report.rows, 1);
    let message = rejected(&registry, &mut document(b"&amp;</c></row></rows>"), 0);
    assert!(message.contains("record byte limit"));
    let stream = b"<rows><row a='".as_slice().chain(data()).chain(b"x'/>".as_slice());
    let mut input = BufReader::new(stream);
    assert!(rejected(&registry, &mut input, 0).contains("value byte limit"));
    assert_eq!(input.fill_buf().unwrap(), b"'/>");
}

#[test]
fn structural_names_and_keywords_are_bounded_independently_of_data_limits() {
    let registry = limited(usize::MAX, usize::MAX, usize::MAX);
    let xml = "<?xml version='1.0' encoding='UTF-8' standalone='no'?>\
        <table><columns><column>一</column></columns>\
        <rows format='named'><row><c1_一 null='true'/></row></rows></table>";
    assert_eq!(decode(&registry, xml.as_bytes()).1, [vec![None]]);
    for (prefix, calls) in [
        ("<?xml version='1.0' encoding='", 0),
        ("<?xml version='1.0' ", 0),
        ("<rows><row><x null='", 0),
        ("<table><columns/><rows format='", 0),
        ("<rows><row><x></x", 0),
        ("<rows><row><x/></row><row><x", 1),
        ("<table><columns/><rows><row><cell", 0),
        ("<rows><row><x null='true'>", 0),
    ] {
        let xml = format!("{prefix}{}", "a".repeat(65_536));
        let mut input = xml.as_bytes();
        rejected(&registry, &mut input, calls);
        assert!(input.len() >= 65_536 - 11, "read too far after {prefix}");
    }
}

#[test]
fn buffered_ascii_preserves_delimiters_and_fails_at_the_same_byte_as_scalar_reads() {
    let body = "0123456789 ABCDEFGHIJ";
    let xml = format!(
        "<rows><row><a>{body}]]&gt;{body}<![CDATA[{body}]]]>\r\n</a></row></rows>"
    );
    let expected = format!("{body}]]>{body}{body}]\n");
    let registry = limited(1, expected.len(), expected.len());
    for capacity in 1..=xml.len() {
        let mut reader = BufReader::with_capacity(capacity, xml.as_bytes());
        let report = registry
            .import("xml", &mut reader, None, |_, row| {
                assert_eq!(row[0].as_deref(), Some(expected.as_str()));
                Ok(())
            })
            .unwrap();
        assert_eq!(report.rows, 1);
    }
    for start in ["<rows><row a='", "<rows><row><a>", "<rows><row><a><![CDATA["] {
        let xml = format!("{start}{body}Xrest");
        for capacity in 1..=xml.len() {
            for (registry, suffix, error) in [
                (raw_limit(start.len() + body.len()), "Xrest", "input byte limit"),
                (limited(1, body.len(), 64), "rest", "value byte limit"),
                (limited(1, 64, body.len()), "rest", "record byte limit"),
            ] {
                let mut reader = BufReader::with_capacity(capacity, xml.as_bytes());
                assert!(rejected(&registry, &mut reader, 0).contains(error));
                let mut rest = String::new();
                reader.read_to_string(&mut rest).unwrap();
                assert_eq!(rest, suffix);
            }
        }
    }
}

#[test]
fn legacy_wide_exports_still_round_trip_with_an_explicit_import_width() {
    let width = Xml::DEFAULT_MAX_COLUMNS + 1;
    let columns = vec![String::new(); width];
    for named in [false, true] {
        let mut registry = registry();
        if named {
            registry.register_exporter("xml", Xml::named());
        }
        let mut out = Vec::new();
        registry
            .export("xml", &ExportOptions::new(&columns), [vec![None; width]], &mut out)
            .unwrap();
        assert!(rejected(&registry, &mut out.as_slice(), 0).contains("column limit"));
        registry.register_importer("xml", Xml::with_column_limit(width));
        let report = registry
            .import("xml", &mut out.as_slice(), None, |_, row| {
                assert_eq!(row.len(), width);
                assert!(row.iter().all(Option::is_none));
                Ok(())
            })
            .unwrap();
        assert_eq!(report.columns, columns);
        assert_eq!(report.rows, 1);
    }
}
