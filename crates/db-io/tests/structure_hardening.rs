use db_io::structure::{
    column, headers, index, DefaultValue, Index, Structure, MAX_IDENTIFIER_BYTES, MAX_TEXT_BYTES,
};
use db_io::{ExportOptions, ImportSink, Importer, Registry, Row, Sql, SqlOptions, Xml};
use std::io::{self, BufRead, BufReader, ErrorKind};

fn extended_headers() -> Vec<String> {
    let mut names = headers().to_vec();
    names.extend(["has_default".into(), "default".into()]);
    names
}

fn field(name: &str, ty: &str) -> Row {
    column(name, ty, true, 0, false)
}

fn invalid(err: io::Error, details: &[&str]) {
    assert_eq!(err.kind(), ErrorKind::InvalidData, "{err}");
    let message = err.to_string();
    for detail in details {
        assert!(message.contains(detail), "missing {detail:?} in {message:?}");
    }
}

fn reject_export(table: &Structure, details: &[&str]) {
    let registry = Registry::default();
    for format in ["csv", "json", "xml", "xlsx", "sql"] {
        let sql = (format == "sql").then(|| SqlOptions::new("metadata"));
        let mut out = Vec::new();
        let err = table.export(&registry, format, sql, &mut out).unwrap_err();
        invalid(err, details);
        assert!(out.is_empty(), "{format} started writing before validation");
    }
}

fn encode(table: &Structure, registry: &Registry, format: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let sql = (format == "sql").then(|| SqlOptions::new("metadata"));
    let count = table.export(registry, format, sql, &mut out).unwrap();
    assert_eq!(count, table.columns.len() + table.indexes.len());
    out
}

fn round_trip(table: &Structure, registry: &Registry, format: &str) {
    let bytes = encode(table, registry, format);
    let mut input = BufReader::with_capacity(1, bytes.as_slice());
    let decoded = Structure::import(registry, format, &mut input).unwrap();
    assert_eq!(&decoded, table, "{format}");
    assert_eq!(encode(&decoded, registry, format), bytes, "{format}");
}

#[test]
fn header_only_import_accepts_both_layouts_and_reexports_eight_fields() {
    let mut registry = Registry::default();
    registry.register_importer("xml", Xml);
    let original_names = headers();
    for format in ["csv", "json", "xml", "xlsx"] {
        let mut original = Vec::new();
        let options = ExportOptions::new(&original_names);
        registry.export(format, &options, Vec::<Row>::new(), &mut original).unwrap();
        for names in [headers().to_vec(), extended_headers()] {
            let mut bytes = Vec::new();
            registry.export(format, &ExportOptions::new(&names), Vec::<Row>::new(), &mut bytes).unwrap();
            let table = Structure::import(&registry, format, &mut bytes.as_slice()).unwrap();
            assert_eq!(table, Structure::default());
            assert!(table.keys().is_empty());
            assert_eq!(encode(&table, &registry, format), original);
        }
    }
}

#[test]
fn missing_header_and_orphan_indexes_do_not_become_empty_tables() {
    let mut registry = Registry::default();
    registry.register_importer("sql", Sql::Standard);
    for (format, input) in [("csv", ""), ("json", "[]"), ("sql", "-- empty\n")] {
        let err = Structure::import(&registry, format, &mut input.as_bytes()).unwrap_err();
        invalid(err, &["header"]);
    }
    for names in [headers().to_vec(), extended_headers()] {
        let mut row = index("孤", true, "");
        row.resize(names.len(), None);
        let mut bytes = Vec::new();
        registry.export("json", &ExportOptions::new(&names), [row], &mut bytes).unwrap();
        let err = Structure::import(&registry, "json", &mut bytes.as_slice()).unwrap_err();
        invalid(err, &["row 1", "field kind", "without columns"]);
    }
    let mut table = Structure::default();
    table.indexes.push(Index { name: "孤".into(), unique: true, definition: String::new() });
    reject_export(&table, &["row 1", "without columns"]);
}

#[test]
fn a_single_missing_or_extra_header_field_is_never_an_alternate_layout() {
    let registry = Registry::default();
    let extended = extended_headers();
    for names in [headers().to_vec(), extended_headers()] {
        for pos in 0..=names.len() {
            let mut extra = names.clone();
            extra.insert(pos, "unexpected_input".into());
            let mut cases = vec![extra];
            if pos < names.len() {
                let mut short = names.clone();
                short.remove(pos);
                cases.push(short);
            }
            for bad in cases {
                let width = format!("got {}", bad.len());
                let detail = match extended.get(pos) {
                    Some(field) => format!("field {}: expected {field}", pos + 1),
                    None => "unexpected field 11".to_string(),
                };
                let details = ["header", &width, &detail];
                invalid(Structure::from_rows(&bad, []).unwrap_err(), &details);
                let csv = format!("{}\r\n", bad.join(","));
                let err = Structure::import(&registry, "csv", &mut csv.as_bytes()).unwrap_err();
                assert!(!err.to_string().contains("unexpected_input"));
                invalid(err, &details);
            }
        }
    }
}

#[test]
fn extended_rows_reject_missing_and_extra_cells_even_if_they_are_null() {
    let names = extended_headers();
    let mut col = field("x", "");
    col.extend([Some("true".into()), None]);
    let mut idx = index("x", false, "");
    idx.extend([None, None]);
    for row in [col, idx] {
        for width in [0, 7, 8, 9, 11] {
            let mut bad = row.clone();
            bad.resize(width, None);
            let err = Structure::from_rows(&names, [bad]).unwrap_err();
            invalid(err, &["row 1", "expected 10", &format!("got {width}")]);
        }
    }
    let prefix = format!("{}\ncolumn,first,int,false,0,false,,,false,\n", names.join(","));
    for (last, width) in [
        ("column,x,int,false,0,false,,,true", 9),
        ("column,x,int,false,0,false,,,true,,", 11),
        ("index,i,,,,,true,x,", 9),
        ("index,i,,,,,true,x,,,", 11),
    ] {
        let csv = format!("{prefix}{last}\nunread");
        let mut input = csv.as_bytes();
        let err = Structure::import(&Registry::default(), "csv", &mut input).unwrap_err();
        invalid(err, &["row 2", "expected 10", &format!("got {width}")]);
        assert_eq!(input, b"unread");
    }
}

#[test]
fn every_required_and_reserved_cell_is_checked_in_both_layouts() {
    for names in [headers().to_vec(), extended_headers()] {
        let mut col = field("x", "");
        let mut idx = index("i", false, "");
        if names.len() == 10 {
            col.extend([Some("false".into()), None]);
            idx.extend([None, None]);
        }
        for row in [col, idx] {
            for (pos, name) in names.iter().enumerate() {
                // With has_default=false every NULL is reserved and every
                // non-NULL field is required, even an explicit empty string.
                let mut bad = row.clone();
                bad[pos] = row[pos].is_none().then(String::new);
                let err = Structure::from_rows(&names, [bad]).unwrap_err();
                invalid(err, &["row 1", &format!("field {name}:")]);
            }
        }
    }
}

#[test]
fn extended_rows_without_defaults_canonicalize_to_the_original_wire_format() {
    let registry = Registry::default();
    let col = field("列", "");
    let idx = index("列", false, "");
    let mut extended_col = col.clone();
    extended_col.extend([Some("false".into()), None]);
    let mut extended_idx = idx.clone();
    extended_idx.extend([None, None]);
    let table = Structure::from_rows(&extended_headers(), [extended_idx, extended_col]).unwrap();
    assert_eq!(table.columns[0].default, None);
    for format in ["csv", "json", "xlsx"] {
        let mut old = Vec::new();
        registry.export(format, &ExportOptions::new(&headers()), [&col, &idx], &mut old).unwrap();
        assert_eq!(encode(&table, &registry, format), old);
    }
}

#[test]
fn json_objects_distinguish_missing_extra_duplicate_and_explicit_null_defaults() {
    let first = r#"{"kind":"column","name":"a","data_type":"","nullable":true,"pk":0,
        "read_only":false,"unique":null,"definition":null,"has_default":false,"default":null}"#;
    let second = r#"{"name":"b","kind":"column","pk":0,"data_type":"NULL","nullable":true,
        "unique":null,"definition":null,"read_only":true,"has_default":true"#;
    let read = |end: &str| {
        let json = format!("[{first},{second}{end}}}]");
        Structure::import(&Registry::default(), "json", &mut json.as_bytes())
    };
    let table = read(r#","default":null"#).unwrap();
    assert_eq!(table.columns[0].default, None);
    assert_eq!(table.columns[1].default, Some(DefaultValue::Null));
    assert_eq!(table.columns[1].data_type, "NULL");
    for (end, reason) in [
        ("", "missing JSON key"),
        (r#","default":null,"extra":null"#, "unknown JSON key"),
        (r#","default":null,"default":"x""#, "duplicate JSON key"),
    ] {
        invalid(read(end).unwrap_err(), &["row 2", reason]);
    }
}

#[test]
fn escaped_surrogate_pairs_count_as_decoded_utf8_in_both_namespaces() {
    let registry = Registry::default();
    let escaped = r#"\ud83d\udcc4"#.repeat(MAX_IDENTIFIER_BYTES / 4);
    let exact = "📄".repeat(MAX_IDENTIFIER_BYTES / 4);
    assert_eq!(exact.len(), 256);
    let read = |col: &str, idx: &str| {
        let json = format!(
            r#"[{{"kind":"column","name":"{col}","data_type":"型","nullable":false,"pk":0,
                "read_only":false,"unique":null,"definition":null}},
                {{"kind":"index","name":"{idx}","data_type":null,"nullable":null,"pk":null,
                "read_only":null,"unique":false,"definition":""}}]"#
        );
        let mut reader = BufReader::with_capacity(1, json.as_bytes());
        Structure::import(&registry, "json", &mut reader)
    };
    let table = read(&escaped, &escaped).unwrap();
    assert_eq!(table.columns[0].name, exact);
    assert_eq!(table.indexes[0].name, exact);
    round_trip(&table, &registry, "xlsx");
    let overflow = format!("x{escaped}");
    for (col, idx, row) in [(&overflow, &escaped, "row 1"), (&escaped, &overflow, "row 2")] {
        let err = read(col, idx).unwrap_err();
        invalid(err, &[row, "field name", "256 UTF-8 bytes"]);
    }
    let mut too_long = table.clone();
    too_long.columns[0].name.insert(0, 'x');
    reject_export(&too_long, &["row 1", "field name", "256 UTF-8 bytes"]);
    too_long = table;
    too_long.indexes[0].name.insert(0, 'x');
    reject_export(&too_long, &["row 2", "field name", "256 UTF-8 bytes"]);
}

#[test]
fn unicode_names_native_types_and_defaults_round_trip_without_normalization() {
    let composed = "Café";
    let decomposed = "Cafe\u{301}";
    let long_type = format!("ENUM('{}', '空', 'NULL')", "📄".repeat(100));
    let mut table = Structure::from_rows(&headers(), [
        column(composed, "", false, 2, false),
        index(decomposed, false, "length('📄')\r\n + 1"),
        column(decomposed, "\t\u{3000}", false, 1, true),
        field(" 名🧾 ", "  \"自定义\".\"Vector 型\"[]  "),
        index(composed, true, "  Café, Cafe\u{301}  "),
        field("名🧾", "dEcImAl(38,\r\n 17) UNSIGNED"),
        field("名\u{feff}🧾", &long_type),
        field("CAFÉ", "域<甲 & '乙', `丙`>"),
    ]).unwrap();
    assert_eq!(table.keys()[0].name, decomposed);
    assert_eq!(table.columns[0].data_type, "");
    assert_eq!(table.columns[1].data_type, "\t\u{3000}");
    assert_eq!(table.columns[2].data_type, "  \"自定义\".\"Vector 型\"[]  ");
    assert_eq!(table.columns[4].data_type, long_type);
    let text = |s: &str| Some(DefaultValue::Text(s.into()));
    table.columns[1].default = Some(DefaultValue::Null);
    table.columns[2].default = text("");
    table.columns[3].default = text("NULL");
    table.columns[4].default = text("000012345678901234567890");
    table.columns[5].default = text(" =\t'值',\\\"&<\r\n📄\u{301} ");

    let mut registry = Registry::default();
    registry.register_importer("xml", Xml);
    for format in ["csv", "json", "xml", "xlsx"] {
        round_trip(&table, &registry, format);
    }
    registry.register_exporter("xml", Xml::named());
    round_trip(&table, &registry, "xml");
    for dialect in [Sql::Standard, Sql::Mysql, Sql::Postgres, Sql::Sqlite] {
        registry.register_exporter("sql", dialect.batched(3).unwrap());
        registry.register_importer("sql", dialect);
        round_trip(&table, &registry, "sql");
    }
}

#[test]
fn type_text_shares_the_byte_budget_with_prior_rows() {
    // The first row uses 4 bytes, the second name uses 4 more.
    let rows = |name| {
        let mut second = field(name, "");
        second[2] = Some("📄".repeat((MAX_TEXT_BYTES - 8) / 4));
        [field("a", "int"), second]
    };
    let mut table = Structure::from_rows(&headers(), rows("📄")).unwrap();
    assert_eq!(table.columns[1].data_type.len(), MAX_TEXT_BYTES - 8);
    table.columns[1].name.push('x');
    reject_export(&table, &["row 2", "field data_type", "text limit"]);
    drop(table);
    let err = Structure::from_rows(&headers(), rows("📄x")).unwrap_err();
    invalid(err, &["row 2", "field data_type", "text limit"]);
}

#[test]
fn decoded_type_rejects_non_text_controls_in_both_layouts() {
    for ch in ('\0'..='\u{1f}').chain('\u{7f}'..='\u{9f}') {
        if matches!(ch, '\t' | '\r' | '\n') {
            continue;
        }
        let ty = format!("原文{ch}型");
        for names in [headers().to_vec(), extended_headers()] {
            let mut row = field("x", &ty);
            if names.len() == 10 {
                row.extend([Some("false".into()), None]);
            }
            let err = Structure::from_rows(&names, [row]).unwrap_err();
            assert!(!err.to_string().contains("原文"));
            invalid(err, &["row 1", "field data_type", "control", &format!("U+{:04X}", ch as u32)]);
        }
    }
}

#[test]
fn escaped_type_control_aborts_json_before_a_broken_suffix() {
    let json = r#"[{"kind":"column","name":"a","data_type":"","nullable":true,"pk":0,
        "read_only":false,"unique":null,"definition":null},
        {"kind":"column","name":"b","data_type":"t\u0000ype","nullable":true,"pk":0,
        "read_only":false,"unique":null,"definition":null},broken]"#;
    let mut input = json.as_bytes();
    let err = Structure::import(&Registry::default(), "json", &mut input).unwrap_err();
    invalid(err, &["row 2", "field data_type", "consumed"]);
    assert_eq!(input, b",broken]");
}

#[test]
fn mutated_late_type_fails_before_any_format_writes() {
    let mut table = Structure::from_rows(&headers(), [field("x", "int"), field("y", "")]).unwrap();
    table.columns[1].data_type = "text\0".into();
    reject_export(&table, &["row 2", "field data_type"]);
    table.columns[0].default = Some(DefaultValue::Null);
    table.columns[1].data_type = "\u{85}int".into();
    reject_export(&table, &["row 2", "field data_type"]);
}

#[test]
fn duplicates_report_both_original_rows_in_the_correct_namespace() {
    let name = "列🧾";
    for (again, kind) in [
        (field(name, "other"), "duplicate column name from row 2"),
        (index(name, true, ""), "duplicate index name from row 1"),
    ] {
        let rows = [
            index(name, false, "a\nb"),
            field(name, "int"),
            field("other", "text"),
            again,
        ];
        let err = Structure::from_rows(&headers(), rows.clone()).unwrap_err();
        invalid(err, &["row 4", "field name", kind]);
        let registry = Registry::default();
        let mut csv = Vec::new();
        registry.export("csv", &ExportOptions::new(&headers()), rows, &mut csv).unwrap();
        let err = Structure::import(&registry, "csv", &mut csv.as_slice()).unwrap_err();
        invalid(err, &["row 4", "field name", kind]);
    }
    let mut table = Structure::from_rows(&headers(), [field(name, "i")]).unwrap();
    table.columns.push(table.columns[0].clone());
    reject_export(&table, &["row 2", "duplicate column name from row 1"]);
}

#[test]
fn importer_ignoring_a_rejected_record_cannot_return_a_partial_structure() {
    struct SkipsErrors;

    impl Importer for SkipsErrors {
        fn import(&self, _: &mut dyn BufRead, sink: &mut ImportSink<'_>) -> io::Result<()> {
            sink.set_columns(headers().to_vec())?;
            sink.push(field("first", "int"))?;
            let first = sink.push(field("first", "text")).unwrap_err();
            let later = sink.push(field("last", "text")).unwrap_err();
            assert_eq!(later.to_string(), first.to_string());
            Ok(())
        }
    }

    let mut registry = Registry::empty();
    registry.register_importer("custom", SkipsErrors);
    let err = Structure::import(&registry, "custom", &mut io::empty()).unwrap_err();
    invalid(err, &["row 2", "field name", "duplicate column"]);
}
