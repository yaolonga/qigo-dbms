use db_io::{Cell, Csv, ExportOptions, Exporter, Registry, Row};
use std::cell::Cell as Counter;
use std::io::{self, BufReader, ErrorKind, Read, Write};

fn text(value: &str) -> Cell {
    Some(value.to_owned())
}

fn limited(field: usize, record: usize) -> Registry {
    let mut registry = Registry::empty();
    let csv = Csv::with_field_limits(2, field, record);
    registry.register_importer("csv", csv);
    registry.register_exporter("csv", csv);
    registry
}

fn invalid(error: io::Error, fragments: &[&str]) {
    assert_eq!(error.kind(), ErrorKind::InvalidData, "{error}");
    let message = error.to_string();
    for fragment in fragments {
        assert!(message.contains(fragment), "{message:?} lacks {fragment:?}");
    }
    assert!(!message.contains("sample"), "{message}");
}

#[test]
fn multiline_round_trip_at_every_buffer_split_including_bom_and_escapes() {
    let registry = Registry::default();
    let columns = ["名,\r\n\"称\"", "", "v", "v"].map(String::from);
    let rows = [
        [None, text(""), text("NULL"), text("甲,\r\n\r\n\"乙\"\r🙂\n")],
        [text("\u{feff}"), text(" "), text("\\N"), None],
    ];
    let expected = concat!(
        "\"名,\r\n\"\"称\"\"\",\"\",\"v\",\"v\"\r\n",
        ",\"\",\"NULL\",\"甲,\r\n\r\n\"\"乙\"\"\r🙂\n\"\r\n",
        "\"\u{feff}\",\" \",\"\\N\",\r\n"
    );
    let mut output = Vec::new();
    let count = registry.export("csv", &ExportOptions::new(&columns), &rows, &mut output).unwrap();
    assert_eq!(count, rows.len());
    assert_eq!(output, expected.as_bytes());

    let data = format!("\u{feff}{}", expected.strip_suffix("\r\n").unwrap());
    for split in 0..=data.len() {
        let (a, b) = data.as_bytes().split_at(split);
        let mut index = 0;
        let report = registry.import("csv", &mut a.chain(b), None, |names, row| {
            assert_eq!(names, columns);
            assert_eq!(row, rows[index], "split {split}");
            index += 1;
            Ok(())
        }).unwrap();
        assert_eq!(index, rows.len());
        assert_eq!(report.rows, index);
        assert_eq!(report.columns, columns);
    }
}

#[test]
fn only_a_complete_initial_bom_is_free_under_both_byte_limits() {
    for (prefix, name) in [
        ("\u{feff}\u{feff}", "\u{feff}"),
        ("\u{fefe}", "\u{fefe}"), // EF BB BE
        ("Ａ", "Ａ"),
    ] {
        let data = format!("{prefix}\n\u{feff}");
        let mut input = BufReader::with_capacity(1, data.as_bytes());
        let report = limited(3, 3).import("csv", &mut input, None, |names, row| {
            assert_eq!(names, [name]);
            assert_eq!(row, [text("\u{feff}")]);
            Ok(())
        }).unwrap();
        assert_eq!(report.rows, 1);
        for (registry, reason) in [
            (limited(2, 3), "field exceeds 2 bytes"),
            (limited(3, 2), "record exceeds 2 bytes"),
        ] {
            let err = registry.import("csv", &mut data.as_bytes(), Some(0), |_, _| panic!())
                .unwrap_err();
            invalid(err, &["line 1:", "header", "field 1", reason]);
        }
    }
}

#[test]
fn zero_field_bytes_preserve_blank_lines_and_quoted_empty_strings() {
    let registry = limited(0, 2);
    let mut input = &b"\xef\xbb\xbf\r\n\r\n\"\"\n\nunread"[..];
    let mut rows = Vec::new();
    let report = registry.import("csv", &mut input, Some(3), |_, row| {
        rows.push(row);
        Ok(())
    }).unwrap();
    assert_eq!(report.columns, [""]);
    assert_eq!(report.rows, 3);
    assert_eq!(rows, [vec![None], vec![text("")], vec![None]]);
    assert_eq!(input, b"unread");
    let mut out = Vec::new();
    registry.export("csv", &ExportOptions::new(&report.columns), rows, &mut out).unwrap();
    assert_eq!(out, b"\"\"\r\n\r\n\"\"\r\n\r\n");
    for mut bad in [b"\n ".as_slice(), b"\n\"\n", b"\nx"] {
        let err = registry.import("csv", &mut bad, None, |_, _| panic!()).unwrap_err();
        invalid(err, &["row 1", "field 1", "field exceeds 0 bytes"]);
    }
}

#[test]
fn invalid_utf8_points_to_the_first_bad_byte_not_the_closing_quote() {
    let registry = Registry::default();
    for (data, line, record, delivered) in [
        (b"a,\"sample\xff\r\nmore\ntext\"".as_slice(), 1, "header", 0),
        (b"a,b\n1,\"a\r\nb\rc\nsample\xe4\r\nmore\"", 5, "row 1", 0),
        (b"a,b\r\n1,\"x\ny\"\r2,\"sample\xff\n\xfe\"", 4, "row 2", 1),
    ] {
        for capacity in [1, 3, 16, 128] {
            let mut input = BufReader::with_capacity(capacity, data);
            let mut calls = 0;
            let error = registry.import("csv", &mut input, None, |_, _| {
                calls += 1;
                Ok(())
            }).unwrap_err();
            assert_eq!(calls, delivered);
            invalid(error, &[&format!("line {line}:"), record, "field 2", "invalid UTF-8"]);
        }
    }
}

struct ReadFailure;

impl Read for ReadFailure {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::new(ErrorKind::UnexpectedEof, "synthetic reader failure"))
    }
}

#[test]
fn bom_probe_preserves_io_errors_and_rejects_truncated_utf8() {
    let registry = Registry::default();
    for prefix in [b"".as_slice(), b"\xef", b"\xef\xbb", b"\xef\xbb\xbf"] {
        let mut reader = BufReader::with_capacity(1, prefix.chain(ReadFailure));
        let err = registry.import("csv", &mut reader, Some(0), |_, _| panic!()).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::UnexpectedEof);
        assert_eq!(err.to_string(), "synthetic reader failure");
    }
    for mut bytes in [b"\xef".as_slice(), b"\xef\xbb"] {
        let err = registry.import("csv", &mut bytes, Some(0), |_, _| panic!()).unwrap_err();
        invalid(err, &["line 1:", "header", "field 1", "UTF-8"]);
    }
}

#[test]
fn ragged_rows_identify_first_missing_or_extra_field_after_multiline_records() {
    let registry = Registry::default();
    for (bad, count, field) in [
        ("\r\n", 1, "missing field 2"),
        ("\"sample\r\ntext\",\n", 2, "missing field 3"),
        (",\"x\r\ny\",,\r", 4, "extra field 4"),
        (",,,,", 5, "extra field 4"),
    ] {
        let data = format!("\u{feff}\"h\nh\",b,c\r\n1,\"a\r\nb\rc\",3\n{bad}");
        let mut input = BufReader::with_capacity(1, data.as_bytes());
        let mut calls = 0;
        let err = registry.import("csv", &mut input, None, |_, _| {
            calls += 1;
            Ok(())
        }).unwrap_err();
        assert_eq!(calls, 1);
        invalid(err, &[&format!("line 6: row 2: expected 3 cells, got {count}"), field]);
    }
}

#[test]
fn direct_exporter_rejects_ragged_rows_before_writing() {
    let columns = ["a".into(), "b".into()];
    let options = ExportOptions::new(&columns);
    let limited = Csv::with_field_limits(4, 8, 64);
    for csv in [&Csv as &dyn Exporter, &limited] {
        for row in [vec![text("sample")], vec![None, None, None]] {
            let mut out = Vec::new();
            let err = csv.write_row(&options, 2, &row, &mut out).unwrap_err();
            invalid(err, &[&format!("row 3: expected 2 cells, got {}", row.len())]);
            assert!(out.is_empty());
        }
    }
}

#[test]
fn decoded_field_and_encoded_record_budgets_are_independent_in_both_directions() {
    let value = "名\"\r\n,";
    let wire = ",\"名\"\"\r\n,\"";
    assert_eq!((value.len(), wire.len()), (7, 11));
    let columns = ["a".into(), "b".into()];
    let options = ExportOptions::new(&columns);
    let rows = [[text("ok"), None], [None, text(value)]];
    let data = format!("\"a\",\"b\"\r\n\"ok\",\r\n{wire}\r\n");
    let exact = limited(7, 11);
    let mut out = Vec::new();
    assert_eq!(exact.export("csv", &options, &rows, &mut out).unwrap(), 2);
    assert_eq!(out, data.as_bytes());
    let mut input = BufReader::with_capacity(1, out.as_slice());
    let mut i = 0;
    let report = exact.import("csv", &mut input, None, |_, row| {
        assert_eq!(row, rows[i]);
        i += 1;
        Ok(())
    }).unwrap();
    assert_eq!(report.rows, 2);

    for (registry, read_error, write_error) in [
        (limited(6, 11), "field exceeds 6 bytes", "row 2 field 2 exceeds 6 bytes"),
        (limited(7, 10), "record exceeds 10 bytes", "row 2 exceeds 10 bytes"),
    ] {
        let mut calls = 0;
        let err = registry.import("csv", &mut data.as_bytes(), None, |_, _| {
            calls += 1;
            Ok(())
        }).unwrap_err();
        assert_eq!(calls, 1);
        invalid(err, &["line 4:", "row 2", "field 2", read_error]);
        out.clear();
        let err = registry.export("csv", &options, &rows, &mut out).unwrap_err();
        invalid(err, &[write_error]);
        assert_eq!(out, b"\"a\",\"b\"\r\n\"ok\",\r\n");
    }
}

#[test]
fn oversized_header_fails_before_polling_or_writing_anything() {
    let registry = limited(3, 128);
    let columns = ["a".into(), "🙂".into()];
    let rows = std::iter::from_fn(|| -> Option<Row> { panic!("polled past bad header") });
    let mut out = Vec::new();
    let err = registry.export("csv", &ExportOptions::new(&columns), rows, &mut out).unwrap_err();
    invalid(err, &["header field 2 exceeds 3 bytes"]);
    assert!(out.is_empty());

    let mut bytes = "\u{feff}a,\"🙂\"\r\nx,y".as_bytes();
    let err = registry.import("csv", &mut bytes, Some(0), |_, _| panic!()).unwrap_err();
    invalid(err, &["line 1:", "header", "field 2", "field exceeds 3 bytes"]);
    assert_eq!(bytes, b"\"\r\nx,y");
}

#[test]
fn first_excess_decoded_byte_stops_even_inside_an_escape_or_utf8_sequence() {
    let registry = limited(3, 64);
    for (bad, line) in [
        ("abcd", 2),
        ("\"abc\"\"", 2),
        ("\"a\r\nx", 3),
        ("\"a,,\n", 2),
        ("\"🙂", 2),
    ] {
        let data = format!("a,b\n,{bad}unread");
        for capacity in [1, 4, 64] {
            let mut input = BufReader::with_capacity(capacity, data.as_bytes());
            let err = registry.import("csv", &mut input, None, |_, _| panic!()).unwrap_err();
            invalid(err, &[&format!("line {line}:"), "row 1", "field 2", "field exceeds 3 bytes"]);
            let mut rest = Vec::new();
            input.read_to_end(&mut rest).unwrap();
            assert_eq!(rest, b"unread");
        }
    }
}

#[test]
fn stream_a_long_quoted_field_then_stop_in_an_unterminated_one() {
    const MAX: usize = 64 * 1024;
    let registry = limited(MAX, MAX * 2);
    let source = b"x\n\"".as_slice()
        .chain(io::repeat(b'a').take((MAX - 3) as u64))
        .chain(b"\r\n\"\"\"\r\n\"".as_slice())
        .chain(io::repeat(b'b').take((MAX + 1) as u64))
        .chain(b"remaining".as_slice());
    let mut input = BufReader::with_capacity(257, source);
    let mut calls = 0;
    let err = registry.import("csv", &mut input, None, |_, row| {
        let field = row[0].as_deref().unwrap();
        assert_eq!(field.len(), MAX);
        assert!(field.strip_suffix("\r\n\"").unwrap().bytes().all(|b| b == b'a'));
        calls += 1;
        Ok(())
    }).unwrap_err();
    assert_eq!(calls, 1);
    invalid(err, &["line 4:", "row 2", "field 1", "field exceeds 65536 bytes"]);
    let mut rest = String::new();
    input.read_to_string(&mut rest).unwrap();
    assert_eq!(rest, "remaining");
}

#[test]
fn column_cap_reports_record_start_without_pulling_the_extra_field() {
    let registry = limited(8, 64);
    for (prefix, at) in [
        ("\"a\nb\",c,", "line 1:"),
        ("a,b\r\n\"1\r\n2\",,", "line 2:"),
    ] {
        let data = format!("{prefix}unread");
        let mut bytes = data.as_bytes();
        let err = registry.import("csv", &mut bytes, None, |_, _| panic!()).unwrap_err();
        invalid(err, &[at, "field 3", "column limit 2"]);
        assert_eq!(bytes, b"unread");
    }
}

#[test]
fn malformed_quotes_report_current_line_and_logical_field() {
    for (bad, line, reason) in [
        ("sample\"", 4, "quote inside"),
        ("\"sample\r\n\"\"text\"x", 5, "unexpected character"),
        ("\"sample\r\n\n\"\"", 6, "unterminated"),
    ] {
        let data = format!("a,b\r\n,\"x\ny\"\r\n,{bad}");
        for size in [1, 2, 128] {
            let mut reader = BufReader::with_capacity(size, data.as_bytes());
            let mut calls = 0;
            let err = Registry::default().import("csv", &mut reader, None, |_, _| {
                calls += 1;
                Ok(())
            }).unwrap_err();
            assert_eq!(calls, 1);
            invalid(err, &[&format!("line {line}:"), "row 2", "field 2", reason]);
        }
    }
}

const ROWS: usize = 4096;
const HEADER: &[u8] = b"\"a\",\"b\"\r\n";
const DATA: &[u8] = b"\"x,\r\n\"\"y\"\"\",\r\n";

// Serve exactly one logical row per refill. A second refill before the
// callback or any read past the limit fails, even if no row is delivered.
struct Source<'a> {
    sent: usize,
    delivered: &'a Counter<usize>,
}

impl Read for Source<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        assert_eq!(self.sent, self.delivered.get());
        assert!(self.sent < ROWS);
        buf[..DATA.len()].copy_from_slice(DATA);
        self.sent += 1;
        Ok(DATA.len())
    }
}

#[test]
fn import_delivers_each_logical_row_before_refilling() {
    let delivered = Counter::new(0);
    let source = Source { sent: 0, delivered: &delivered };
    let mut input = HEADER.chain(BufReader::with_capacity(DATA.len(), source));
    let report = Registry::default().import("csv", &mut input, Some(ROWS), |names, row| {
        assert_eq!(names, ["a", "b"]);
        assert_eq!(row, [text("x,\r\n\"y\""), None]);
        delivered.set(delivered.get() + 1);
        Ok(())
    }).unwrap();
    assert_eq!(report.rows, ROWS);
    assert_eq!(delivered.get(), ROWS);
    assert_eq!(input.get_ref().1.get_ref().sent, ROWS);
}

// Force short writes and check the wire bytes without collecting the file.
struct Output<'a>(&'a Counter<usize>);

impl Write for Output<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let pos = self.0.get();
        let count = buf.len().min(2);
        for (i, byte) in buf[..count].iter().enumerate() {
            let offset = pos + i;
            let expected = if offset < HEADER.len() {
                HEADER[offset]
            } else {
                DATA[(offset - HEADER.len()) % DATA.len()]
            };
            assert_eq!(*byte, expected, "byte {offset}");
        }
        self.0.set(pos + count);
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn export_finishes_each_row_before_polling_again_even_with_short_writes() {
    let written = Counter::new(0);
    let columns = ["a".into(), "b".into()];
    let mut options = ExportOptions::new(&columns);
    options.limit = Some(ROWS);
    let rows = (0..).map(|i| {
        assert!(i < ROWS);
        assert_eq!(written.get(), HEADER.len() + i * DATA.len());
        [text("x,\r\n\"y\""), None]
    });
    let count = Registry::default().export("csv", &options, rows, &mut Output(&written)).unwrap();
    assert_eq!(count, ROWS);
    assert_eq!(written.get(), HEADER.len() + ROWS * DATA.len());
}
