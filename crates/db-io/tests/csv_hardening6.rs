use db_io::{Csv, ExportOptions, Registry, Row};
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};

fn limited(field: usize, record: usize) -> Registry {
    let mut registry = Registry::empty();
    let csv = Csv::with_field_limits(2, field, record);
    registry.register_importer("csv", csv);
    registry.register_exporter("csv", csv);
    registry
}

fn invalid(error: io::Error, message: &str) {
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert_eq!(error.to_string(), message);
}

struct CountReads<'a> {
    reader: BufReader<&'a [u8]>,
    fills: usize,
}

impl Read for CountReads<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.reader.read(out)
    }
}

impl BufRead for CountReads<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.fills += 1;
        self.reader.fill_buf()
    }

    fn consume(&mut self, n: usize) {
        self.reader.consume(n);
    }
}

#[derive(Default)]
struct CountWrites {
    bytes: Vec<u8>,
    calls: usize,
    largest: usize,
}

impl Write for CountWrites {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        std::str::from_utf8(bytes).expect("split a scalar between full writes");
        self.calls += 1;
        self.largest = self.largest.max(bytes.len());
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

const REPEATS: usize = 8192;
const PLAIN: &str = "雪\"\r\n\"\0🙂";
const WIRE: &str = "雪\"\"\r\n\"\"\0🙂";

#[test]
fn quoted_runs_do_not_refill_per_escape() {
    let record = format!("\"\",\"{}\"", WIRE.repeat(REPEATS));
    let data = format!("\"x\",\"x\"\r\n{record}\r\nunread");
    let value = PLAIN.repeat(REPEATS);
    let mut input = CountReads {
        reader: BufReader::with_capacity(4096, data.as_bytes()),
        fills: 0,
    };
    let report = limited(value.len(), record.len())
        .import("csv", &mut input, Some(1), |names, row| {
            assert_eq!(names, ["x", "x"]);
            assert_eq!(row[0].as_deref(), Some(""));
            assert_eq!(row[1].as_deref(), Some(value.as_str()));
            Ok(())
        })
        .unwrap();
    assert_eq!(report.rows, 1);
    eprintln!("quoted input: {} calls to fill_buf", input.fills);
    assert!(input.fills < 128, "{} calls to fill_buf", input.fills);
    assert_eq!(input.reader.fill_buf().unwrap(), b"unread");
}

#[test]
fn short_spans_and_doubled_quotes_share_write_requests() {
    let record = format!("\"\",\"{}\"", WIRE.repeat(REPEATS));
    let expected = format!("\"x\",\"x\"\r\n{record}\r\n");
    let value = PLAIN.repeat(REPEATS);
    let columns = ["x".into(), "x".into()];
    let mut out = CountWrites::default();
    let registry = limited(value.len(), record.len());
    let rows = [[Some(String::new()), Some(value)]];
    registry
        .export("csv", &ExportOptions::new(&columns), rows, &mut out)
        .unwrap();
    assert!(out.bytes == expected.as_bytes());
    eprintln!("escaped output: {} writes, largest {}", out.calls, out.largest);
    assert!(out.largest <= 8192);
    assert!(out.calls < 64, "{} writes", out.calls);
}

#[test]
fn unescaped_names_and_protected_numbers_use_bounded_utf8_writes() {
    // The first 8192 bytes of a name would end inside a four-byte scalar.
    let name = format!("x{}", "🙂".repeat(8192));
    let columns = [name.clone(), name.clone()];
    let number = format!("0.{}1e+2147483648", "0".repeat(32_768));
    let expected = format!("\"{name}\",\"{name}\"\r\n\"'-{number}\",\"{number}\"\r\n");
    let rows = [[Some(format!("-{number}")), Some(number)]];
    let mut registry = Registry::default();
    registry.register_exporter("csv", Csv::spreadsheet());
    let mut out = CountWrites::default();
    registry
        .export("csv", &ExportOptions::new(&columns), &rows, &mut out)
        .unwrap();
    assert!(out.bytes == expected.as_bytes());
    eprintln!("plain output: {} writes, largest {}", out.calls, out.largest);
    assert!(out.largest <= 8192, "largest write was {}", out.largest);

    let mut input = out.bytes.as_slice();
    let total = expected.len() as u64;
    let report = registry
        .import_text_with_limits("csv", &mut input, None, total, 65_573, |names, row| {
            assert_eq!(names, columns);
            assert_eq!(row[0].as_deref().unwrap().strip_prefix('\''), rows[0][0].as_deref());
            assert_eq!(row[1], rows[0][1]);
            Ok(())
        })
        .unwrap();
    assert_eq!(report.rows, 1);
    assert!(input.is_empty());
}

#[test]
fn long_spans_between_escapes_keep_their_order_across_duplicate_names() {
    let span = "雪".repeat(5462);
    let name = format!("\"{span}\"{span}");
    let escaped = format!("\"\"\"{span}\"\"{span}\"");
    let expected = format!("{escaped},{escaped}\r\n\"a\"\"\",\"\"\"b\"\r\n");
    let columns = [name.clone(), name];
    let rows = [[Some("a\"".into()), Some("\"b".into())]];
    let mut out = CountWrites::default();
    let registry = limited(columns[0].len(), 2 * escaped.len() + 1);
    registry
        .export("csv", &ExportOptions::new(&columns), &rows, &mut out)
        .unwrap();
    assert!(out.bytes == expected.as_bytes());
    assert!(out.largest <= 8192);
    let mut input = BufReader::with_capacity(8192, out.bytes.as_slice());
    let report = registry
        .import("csv", &mut input, None, |names, row| {
            assert!(names == columns);
            assert_eq!(row, rows[0]);
            Ok(())
        })
        .unwrap();
    assert_eq!(report.rows, 1);
}

const COMPLETE: &[u8] = b"\"x\",\"x\"\r\n,\r\n";

// A quote between CR and LF makes them two physical breaks. Each group
// takes six decoded bytes and eight wire bytes, including two escapes.
fn multiline() -> ([String; 2], [Row; 2], Vec<u8>) {
    let value = format!("{}\"🙂", "é\"\r\"\n".repeat(1024));
    let record = format!(",\"{}\"\"🙂\"\r\n", "é\"\"\r\"\"\n".repeat(1024));
    assert_eq!(value.len(), 6149);
    assert_eq!(record.len(), 8201 + 2);
    let rows = [vec![None, None], vec![None, Some(value)]];
    let wire = [COMPLETE, record.as_bytes()].concat();
    (["x".into(), "x".into()], rows, wire)
}

#[test]
fn a_pair_after_8192_wire_bytes_obeys_both_limits_even_across_buffers() {
    let (names, rows, wire) = multiline();
    let options = ExportOptions::new(&names);
    let mut out = Vec::new();
    limited(6149, 8201).export("csv", &options, &rows, &mut out).unwrap();
    assert!(out == wire);

    // The last escape occupies bytes 8195 and 8196. Only its second
    // byte counts against the field. The emoji occupies 8197..=8200.
    for (field, record, consumed, kind) in [
        (6144, 8194, 8195, "record"),
        (6144, 8195, 8196, "record"),
        (6144, 8196, 8196, "field"),
        (6147, 8199, 8199, "field"),
        (6149, 8200, 8201, "record"),
    ] {
        let registry = limited(field, record);
        let mut out = Vec::new();
        let error = registry.export("csv", &options, &rows, &mut out).unwrap_err();
        let (limit, label) = if kind == "record" {
            (record, "")
        } else {
            (field, " field 2")
        };
        invalid(error, &format!("CSV row 2{label} exceeds {limit} bytes"));
        assert_eq!(out, COMPLETE);
        for split in [8194, 8195, 8196, 8198, 8203] {
            let (a, b) = wire.split_at(COMPLETE.len() + split);
            let mut input = a.chain(b);
            let mut seen = 0;
            let error = registry
                .import("csv", &mut input, None, |_, row| {
                    assert_eq!(row, rows[0]);
                    seen += 1;
                    Ok(())
                })
                .unwrap_err();
            let reason = format!("{kind} exceeds {limit} bytes");
            invalid(error, &format!("CSV line 2051: {reason} (row 2, field 2)"));
            assert_eq!(seen, 1);
            let mut rest = Vec::new();
            input.read_to_end(&mut rest).unwrap();
            assert_eq!(rest, &wire[COMPLETE.len() + consumed..]);
        }
    }
}

#[test]
fn short_output_can_end_on_an_apparent_closing_quote_or_a_partial_scalar() {
    let (names, rows, wire) = multiline();
    let registry = limited(6149, 8201);
    for cut in 0..=6 {
        let stop = COMPLETE.len() + 8194 + cut;
        let mut bytes = vec![0; stop];
        let source = rows.iter().chain(std::iter::from_fn(|| panic!("polled after WriteZero")));
        let error = registry
            .export("csv", &ExportOptions::new(&names), source, &mut bytes.as_mut_slice())
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::WriteZero);
        assert!(bytes == wire[..stop]);

        let mut seen = Vec::new();
        let result = registry.import("csv", &mut bytes.as_slice(), None, |_, row| {
            seen.push(row);
            Ok(())
        });
        assert_eq!(seen[0], rows[0]);
        if cut == 1 {
            // EOF after the first half of the escape is valid CSV.
            assert_eq!(result.unwrap().rows, 2);
            assert_eq!(seen[1], [None, Some("é\"\r\"\n".repeat(1024))]);
        } else {
            let reason = if (3..=5).contains(&cut) {
                "invalid UTF-8"
            } else {
                "unterminated CSV quote"
            };
            invalid(result.unwrap_err(), &format!("CSV line 2051: {reason} (row 2, field 2)"));
            assert_eq!(seen.len(), 1);
        }
    }
}

#[test]
fn a_read_error_after_the_first_quote_cannot_complete_the_row() {
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::new(ErrorKind::UnexpectedEof, "source interrupted"))
        }
    }

    let (_, rows, wire) = multiline();
    for cut in 0..=6 {
        let prefix = &wire[..COMPLETE.len() + 8194 + cut];
        let mut input = prefix.chain(BufReader::new(Broken));
        let mut seen = 0;
        let error = limited(6149, 8201)
            .import("csv", &mut input, None, |_, row| {
                assert_eq!(row, rows[0]);
                seen += 1;
                Ok(())
            })
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnexpectedEof);
        assert_eq!(error.to_string(), "source interrupted");
        assert_eq!(seen, 1);
    }
}

#[test]
fn c1_split_at_the_raw_buffer_edge_after_consecutive_escapes() {
    let prefix = format!(",\"0{}", "\"\"".repeat(4088));
    let data = [COMPLETE, prefix.as_bytes(), b"\xc2\x85\"\r\n"].concat();
    assert_eq!(COMPLETE.len() + prefix.len(), 8191);
    let registry = limited(4091, 8182);
    let value = format!("0{}\u{85}", "\"".repeat(4088));
    let mut seen = 0;
    registry
        .import("csv", &mut data.as_slice(), None, |_, row| {
            if seen == 1 {
                assert_eq!(row[1].as_deref(), Some(value.as_str()));
            }
            seen += 1;
            Ok(())
        })
        .unwrap();
    assert_eq!(seen, 2);

    // The lead byte is in the first text check span. The second byte
    // either exceeds the raw budget or completes the forbidden control.
    for (total, reason) in [
        (8192, "input byte limit 8192 exceeded"),
        (8193, "control character in text input"),
    ] {
        let mut input = data.as_slice();
        let mut delivered = 0;
        let error = registry
            .import_text_with_limits("csv", &mut input, None, total, 8182, |_, row| {
                assert_eq!(row, [None, None]);
                delivered += 1;
                Ok(())
            })
            .unwrap_err();
        invalid(error, &format!("{reason} at input byte 8193"));
        assert_eq!(delivered, 1);
        assert_eq!(input, b"\x85\"\r\n");
    }
}

#[test]
fn zero_capacity_output_distinguishes_an_empty_table_from_a_failed_header() {
    let registry = limited(0, 5);
    let mut bytes = [];
    for columns in [&[][..], &[String::new(), String::new()][..]] {
        let mut options = ExportOptions::new(columns);
        options.limit = Some(0);
        let source = std::iter::from_fn(|| -> Option<Row> { panic!("unexpected row") });
        let result = registry.export("csv", &options, source, &mut bytes.as_mut_slice());
        if columns.is_empty() {
            assert_eq!(result.unwrap(), 0);
        } else {
            assert_eq!(result.unwrap_err().kind(), ErrorKind::WriteZero);
        }
        // The same empty input cannot tell the caller which export succeeded.
        let report = registry
            .import_text_with_limits("csv", &mut bytes.as_slice(), None, 0, 0, |_, _| panic!())
            .unwrap();
        assert!(report.columns.is_empty());
        assert_eq!(report.rows, 0);
    }
}
