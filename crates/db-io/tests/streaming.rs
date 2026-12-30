use db_io::{Cell, Csv, ExportOptions, Exporter, ImportSink, Importer, Registry, Row, SqlOptions};
use std::cell::Cell as Counter;
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};

struct Lines;

impl Importer for Lines {
    fn import(&self, input: &mut dyn BufRead, sink: &mut ImportSink<'_>) -> io::Result<()> {
        sink.set_columns(vec!["line".into()])?;
        while !sink.is_full() {
            let mut line = String::new();
            if input.read_line(&mut line)? == 0 {
                break;
            }
            sink.push(vec![Some(line.trim_end().to_owned())])?;
        }
        Ok(())
    }
}

impl Exporter for Lines {
    fn write_row(
        &self,
        _: &ExportOptions<'_>,
        _: usize,
        row: &[Cell],
        out: &mut dyn Write,
    ) -> io::Result<()> {
        writeln!(out, "{}", row[0].as_deref().unwrap_or_default())
    }
}

#[test]
fn custom_strategies_register_and_replace_each_direction_independently() {
    let mut registry = Registry::empty();
    registry.register_exporter(".TXT", Lines);
    registry.register_importer("txt", Lines);
    let mut rows = Vec::new();
    let report = registry.import(" Txt ", &mut &b"x\ny\n"[..], Some(1), |columns, row| {
        assert_eq!(columns, ["line"]);
        rows.push(row);
        Ok(())
    }).unwrap();
    let options = ExportOptions::new(&report.columns);
    let mut bytes = Vec::new();
    registry.export("txt", &options, &rows, &mut bytes).unwrap();
    assert_eq!(bytes, b"x\n");
    registry.register_exporter("txt", Csv);
    bytes.clear();
    registry.export("TXT", &options, &rows, &mut bytes).unwrap();
    assert_eq!(bytes, b"\"line\"\r\n\"x\"\r\n");
    let result = registry.import("txt", &mut &b"z"[..], None, |_, _| Ok(())).unwrap();
    assert_eq!(result.rows, 1);
}

#[test]
fn unsupported_directions_and_xlsx_never_touch_the_stream() {
    let registry = Registry::default();
    for format in ["xlsx", "sql", "xml", "unknown"] {
        let mut input = &b"unused"[..];
        let err = registry.import(format, &mut input, None, |_, _| panic!()).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Unsupported);
        assert_eq!(input, b"unused");
    }
    for format in ["xlsx", "unknown"] {
        let mut data = Vec::new();
        let rows = std::iter::from_fn(|| -> Option<Row> { panic!("unexpected poll") });
        let err = registry.export(format, &ExportOptions::new(&[]), rows, &mut data).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Unsupported);
        assert!(data.is_empty());
    }
}

struct CountingWriter<'a>(&'a Counter<usize>);

impl Write for CountingWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.set(self.0.get() + bytes.len());
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn every_export_writes_between_polls_and_stops_exactly_at_limit() {
    let registry = Registry::default();
    let columns = vec!["x".into()];
    let mut options = ExportOptions::new(&columns);
    options.limit = Some(1001);
    options.sql = Some(SqlOptions::new("t"));
    for format in ["csv", "json", "xml", "sql"] {
        let bytes = Counter::new(0);
        let mut previous = None;
        let source = (0..).map(|i| {
            assert!(i < 1001, "iterator over-read for {format}");
            if let Some(before) = previous {
                assert!(bytes.get() > before, "{format} buffered all rows");
            }
            previous = Some(bytes.get());
            [Some(i.to_string())]
        });
        let count = registry.export(format, &options, source, &mut CountingWriter(&bytes)).unwrap();
        assert_eq!(count, 1001);
    }
}

#[test]
fn zero_export_limit_matches_empty_table_without_polling() {
    let registry = Registry::default();
    let columns = vec!["x".into()];
    for format in ["csv", "json", "xml", "sql"] {
        let mut options = ExportOptions::new(&columns);
        options.sql = Some(SqlOptions::new("t"));
        let mut empty = vec![];
        registry.export(format, &options, std::iter::empty::<Row>(), &mut empty).unwrap();
        options.limit = Some(0);
        let source = std::iter::from_fn(|| -> Option<Row> { panic!("unexpected poll") });
        let mut limited = vec![];
        assert_eq!(registry.export(format, &options, source, &mut limited).unwrap(), 0);
        assert_eq!(limited, empty);
    }
}

#[test]
fn export_rejects_ragged_rows_for_every_format() {
    let columns = vec!["x".into()];
    let mut options = ExportOptions::new(&columns);
    options.sql = Some(SqlOptions::new("t"));
    for format in ["csv", "json", "xml", "sql"] {
        let rows = vec![vec![None], vec![None, None]];
        let err = Registry::default().export(format, &options, rows, &mut io::sink()).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData);
        assert!(err.to_string().contains("row 2"));
    }
}

#[test]
fn limit_leaves_invalid_suffix_unconsumed_after_one_logical_row() {
    let registry = Registry::default();
    for (format, prefix) in [
        ("csv", "x\r\n\"a\nb\"\r\n"),
        ("json", r#"{"columns":["x"],"rows":[["a\nb"]"#),
        ("json", r#"[{"x":"a\nb"}"#),
    ] {
        let bytes = format!("{prefix}invalid\"");
        let mut input = bytes.as_bytes();
        let report = registry.import(format, &mut input, Some(1), |columns, row| {
            assert_eq!(columns, ["x"]);
            assert_eq!(row, [Some("a\nb".into())]);
            Ok(())
        }).unwrap();
        assert_eq!(report.rows, 1);
        assert_eq!(input, b"invalid\"");
        assert!(registry.import(format, &mut bytes.as_bytes(), None, |_, _| Ok(())).is_err());
    }
}

#[test]
fn zero_import_limit_reads_only_explicit_headers() {
    let registry = Registry::default();
    for (format, prefix, columns) in [
        ("csv", "x\n", vec!["x"]),
        ("json", r#"{"columns":["x"],"rows":["#, vec!["x"]),
        ("json", "[", vec![]),
    ] {
        let bytes = format!("{prefix}invalid");
        let mut input = bytes.as_bytes();
        let report = registry.import(format, &mut input, Some(0), |_, _| panic!()).unwrap();
        assert_eq!(report.rows, 0);
        assert_eq!(report.columns, columns);
        assert_eq!(input, b"invalid");
    }
}

#[test]
fn callback_can_abort_before_the_next_record_or_delimiter() {
    for (format, data, rest) in [
        ("csv", "h\n1\n2\n", "2\n"),
        ("json", r#"[{"h":1},{"h":2}]"#, r#",{"h":2}]"#),
    ] {
        let mut input = data.as_bytes();
        let err = Registry::default().import(format, &mut input, None, |_, _| {
            Err(io::Error::other("stop"))
        }).unwrap_err();
        assert_eq!(err.to_string(), "stop");
        assert_eq!(input, rest.as_bytes());
    }
}

struct Broken;

impl Read for Broken {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("reader failed"))
    }
}

impl Write for Broken {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::new(ErrorKind::BrokenPipe, "writer failed"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn completed_row_reaches_callback_before_later_reader_error() {
    for (format, prefix) in [("csv", "h\n1\n"), ("json", r#"[{"h":1}"#)] {
        let mut reader = BufReader::new(prefix.as_bytes().chain(Broken));
        let mut count = 0;
        let err = Registry::default().import(format, &mut reader, None, |_, _| {
            count += 1;
            Ok(())
        }).unwrap_err();
        assert_eq!(count, 1);
        assert_eq!(err.to_string(), "reader failed");
    }
}

#[test]
fn export_propagates_source_and_writer_errors_without_extra_polls() {
    let registry = Registry::default();
    let columns = vec!["x".into()];
    let options = ExportOptions::new(&columns);
    let mut output = Vec::new();
    let rows = [Ok([None]), Err(io::Error::other("source failed"))];
    let err = registry.try_export("json", &options, rows, &mut output).unwrap_err();
    assert_eq!(err.to_string(), "source failed");
    assert!(output.ends_with(b"[null]"));
    let rows = std::iter::from_fn(|| -> Option<Row> { panic!("unexpected poll") });
    let err = registry.export("csv", &options, rows, &mut Broken).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::BrokenPipe);
}
