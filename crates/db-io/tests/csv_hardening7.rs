use db_io::{Csv, ExportOptions, Registry, Row};
use std::io::{self, BufReader, ErrorKind, Read, Write};

fn limited(columns: usize, field: usize, record: usize) -> Registry {
    let mut registry = Registry::empty();
    let csv = Csv::with_field_limits(columns, field, record);
    registry.register_importer("csv", csv);
    registry.register_exporter("csv", csv);
    registry
}

// Interrupt twice before each byte and before EOF. An extra read after
// EOF or a non-retryable error would belong to a different input.
struct Pauses<'a> {
    remaining: &'a [u8],
    retries: u8,
    failure: Option<ErrorKind>,
    finished: bool,
}

fn paused(bytes: &[u8], failure: Option<ErrorKind>) -> BufReader<Pauses<'_>> {
    BufReader::with_capacity(
        1,
        Pauses {
            remaining: bytes,
            retries: 2,
            failure,
            finished: false,
        },
    )
}

fn invalid(error: io::Error, expected: &str) {
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert_eq!(error.to_string(), expected);
}

impl Read for Pauses<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        assert!(!self.finished, "read past terminal result");
        if self.retries != 0 {
            self.retries -= 1;
            return Err(ErrorKind::Interrupted.into());
        }
        self.retries = 2;
        if self.remaining.is_empty() {
            self.finished = true;
            if let Some(kind) = self.failure {
                return Err(io::Error::new(kind, "terminal read"));
            }
        }
        self.remaining.read(out)
    }
}

#[test]
fn interrupted_empty_and_bom_only_inputs_still_end_at_the_first_eof() {
    let registry = limited(0, 0, 0);
    for bytes in [b"".as_slice(), b"\xef\xbb\xbf"] {
        for guarded in [false, true] {
            let mut source = paused(bytes, None);
            let report = if guarded {
                registry.import_text_with_limits(
                    "csv",
                    &mut source,
                    Some(0),
                    bytes.len() as u64,
                    bytes.len(),
                    |_, _| panic!(),
                )
            } else {
                registry.import("csv", &mut source, None, |_, _| panic!())
            }
            .unwrap();
            assert!(report.columns.is_empty());
            assert_eq!(report.rows, 0);
            assert!(source.get_ref().finished);
        }
    }
}

#[test]
fn interrupted_lookahead_keeps_exact_budgets_and_stops_before_the_suffix() {
    let header = "\u{feff}值,值\r";
    let record = "雪,\"\u{10ffff}\"\"\r\n\t\"";
    let data = format!("{header}{record}\r\n\0tail");
    let registry = limited(2, 8, record.len());
    let mut input = paused(data.as_bytes(), None);
    let report = registry
        .import_text_with_limits(
            " .CSV ",
            &mut input,
            Some(1),
            (header.len() + record.len() + 2) as u64,
            11,
            |names, row| {
                assert_eq!(names, ["值", "值"]);
                assert_eq!(row, [Some("雪".into()), Some("\u{10ffff}\"\r\n\t".into())]);
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(report.rows, 1);
    assert_eq!(input.get_ref().remaining, b"\0tail");
    assert_eq!(input.get_ref().retries, 2);
}

#[test]
fn only_clean_eof_can_complete_a_cut_bare_number_or_lone_cr() {
    const HEAD: &str = "n,n\r\n,\r\n1,";
    const NUMBER: &str = "-1.25e-324";
    let data = format!("{HEAD}{NUMBER}\r\n");
    let bytes = data.as_bytes();
    let registry = Registry::default();
    for cut in HEAD.len()..bytes.len() {
        let mut seen = Vec::new();
        let mut input = paused(&bytes[..cut], None);
        let report = registry
            .import("csv", &mut input, None, |_, row| {
                seen.push(row);
                Ok(())
            })
            .unwrap();
        let text = data[HEAD.len()..cut].trim_end_matches('\r');
        assert_eq!(report.rows, 2);
        assert_eq!(seen[0], [None, None]);
        assert_eq!(seen[1], [Some("1".into()), (!text.is_empty()).then(|| text.into())]);

        for transport in [true, false] {
            let mut source = if transport {
                paused(&bytes[..cut], Some(ErrorKind::UnexpectedEof))
            } else {
                paused(bytes, None)
            };
            let mut calls = 0;
            let error = registry
                .import_text_with_limits("csv", &mut source, Some(2), cut as u64, 32, |_, row| {
                    assert_eq!(row, [None, None]);
                    calls += 1;
                    Ok(())
                })
                .unwrap_err();
            assert_eq!(calls, 1);
            if transport {
                assert_eq!(error.kind(), ErrorKind::UnexpectedEof);
                assert_eq!(error.to_string(), "terminal read");
            } else {
                let reason = format!("input byte limit {cut} exceeded at input byte {}", cut + 1);
                invalid(error, &reason);
                assert_eq!(source.buffer(), &bytes[cut..cut + 1]);
                assert_eq!(source.get_ref().remaining, &bytes[cut + 1..]);
            }
        }
    }
}

#[test]
fn interrupted_refills_preserve_control_and_limit_priority_on_the_same_byte() {
    let value = "\u{10ffff}\r\nabcdef\u{9f}";
    let data = format!("x,x\n,\n,\"{value}\"\r\ntail");
    let at = data.find('\u{9f}').unwrap() + 1; // second UTF-8 byte
    assert_eq!(at, 21);
    let registry = limited(2, 13, 15);
    for (total, line, reason) in [
        (21, 7, "input byte limit 21 exceeded"),
        (22, 7, "physical line byte limit 7 exceeded"),
        (22, 8, "control character in text input"),
    ] {
        let mut input = paused(data.as_bytes(), None);
        let mut calls = 0;
        let error = registry
            .import_text_with_limits("csv", &mut input, None, total, line, |_, row| {
                assert_eq!(row, [None, None]);
                calls += 1;
                Ok(())
            })
            .unwrap_err();
        invalid(error, &format!("{reason} at input byte 22"));
        assert_eq!(calls, 1);
        assert_eq!(input.buffer(), b"\x9f");
        assert_eq!(input.get_ref().remaining, b"\"\r\ntail");
    }

    for (record, reason) in [(15, "record exceeds 15 bytes"), (16, "field exceeds 13 bytes")] {
        let mut input = paused(data.as_bytes(), None);
        let error = limited(2, 13, record)
            .import("csv", &mut input, None, |_, _| Ok(()))
            .unwrap_err();
        invalid(error, &format!("CSV line 4: {reason} (row 2, field 2)"));
        assert!(input.buffer().is_empty());
        assert_eq!(input.get_ref().remaining, b"\"\r\ntail");
    }
    let mut input = paused(data.as_bytes(), None);
    let mut rows = Vec::new();
    limited(2, 14, 17)
        .import("csv", &mut input, Some(2), |_, row| {
            rows.push(row);
            Ok(())
        })
        .unwrap();
    assert_eq!(rows[1], [None, Some(value.into())]);
    assert_eq!(input.get_ref().remaining, b"tail");
}

#[test]
fn interrupted_callbacks_and_row_sources_are_terminal() {
    let registry = Registry::default();
    let mut input = paused(b"x\n0\r\nnext", None);
    let mut calls = 0;
    let error = registry
        .import("csv", &mut input, None, |_, _| {
            calls += 1;
            Err(io::Error::new(ErrorKind::Interrupted, "sink stopped"))
        })
        .unwrap_err();
    assert_eq!(calls, 1);
    assert_eq!(error.kind(), ErrorKind::Interrupted);
    assert_eq!(error.to_string(), "sink stopped");
    assert_eq!(input.get_ref().remaining, b"next");

    let rows = [
        Ok([Some("0".to_owned())]),
        Err(io::Error::new(ErrorKind::Interrupted, "source stopped")),
    ];
    let rows = rows
        .into_iter()
        .chain(std::iter::from_fn(|| panic!("extra row poll")));
    let mut out = Vec::new();
    let error = registry
        .try_export("csv", &ExportOptions::new(&["x".into()]), rows, &mut out)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Interrupted);
    assert_eq!(error.to_string(), "source stopped");
    assert_eq!(out, b"\"x\"\r\n\"0\"\r\n");
}

#[derive(Default)]
struct Writes {
    bytes: Vec<u8>,
    calls: usize,
}

impl Write for Writes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        assert!(!bytes.is_empty() && bytes.len() <= 8192);
        std::str::from_utf8(bytes).expect("full request splits a scalar");
        self.calls += 1;
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        panic!("the caller owns flushing")
    }
}

#[test]
fn short_duplicate_columns_share_writes_even_across_nulls_and_formula_prefixes() {
    const GROUPS: usize = Csv::DEFAULT_MAX_COLUMNS / 4;
    let columns: Vec<_> = ["", "", "+0", "'+0"]
        .into_iter()
        .cycle()
        .take(GROUPS * 4)
        .map(String::from)
        .collect();
    let row: Row = [None, Some(""), Some("\"🙂"), Some("\u{2060}-0")]
        .into_iter()
        .cycle()
        .take(columns.len())
        .map(|s| s.map(String::from))
        .collect();
    let header = ["\"\",\"\",\"'+0\",\"'+0\""; GROUPS].join(",");
    let record = [",\"\",\"\"\"🙂\",\"'\u{2060}-0\""; GROUPS].join(",");
    let mut registry = limited(columns.len(), 6, record.len());
    let csv = Csv::spreadsheet_with_limits(columns.len(), 6, record.len());
    registry.register_exporter("csv", csv);
    let mut out = Writes::default();
    registry
        .export("csv", &ExportOptions::new(&columns), [&row], &mut out)
        .unwrap();
    assert!(out.bytes == format!("{header}\r\n{record}\r\n").as_bytes());
    eprintln!("wide output: {} bytes in {} writes", out.bytes.len(), out.calls);
    assert!(out.calls < 32, "{} writes", out.calls);
    let report = registry
        .import("csv", &mut out.bytes.as_slice(), None, |names, cells| {
            for group in names.chunks_exact(4) {
                assert_eq!(group, ["", "", "'+0", "'+0"]);
            }
            for group in cells.chunks_exact(4) {
                assert_eq!(group[..3], row[..3]);
                assert_eq!(group[3].as_deref(), Some("'\u{2060}-0"));
            }
            Ok(())
        })
        .unwrap();
    assert_eq!(report.columns.len(), columns.len());
    assert_eq!(report.rows, 1);
}

#[test]
fn signed_128_and_subnormal_boundaries_keep_the_last_exponent_digit() {
    let columns = vec!["数".to_owned(); 8];
    let options = ExportOptions::new(&columns);
    let header = format!("{}\r\n", ["\"数\""; 8].join(","));
    let values = [
        "-170141183460469231731687303715884105729".into(),
        i128::MIN.to_string(),
        i128::MAX.to_string(),
        "170141183460469231731687303715884105728".into(),
        "2.225073858507201e-308".into(),
        "2.2250738585072014e-308".into(),
        "2.4703282292062327e-324".into(),
        format!("-2.4703282292062328e-{}324", "0".repeat(65_536)),
    ];
    let row = values.map(Some);
    for (protect, field, record) in [(false, 65_560, 65_809), (true, 65_561, 65_812)] {
        let strategy = |f, r| {
            let mut registry = limited(8, f, r);
            if protect {
                registry.register_exporter("csv", Csv::spreadsheet_with_limits(8, f, r));
            }
            registry
        };
        let registry = strategy(field, record);
        let mut expected = row.clone();
        if protect {
            for i in [0, 1, 7] {
                expected[i].as_mut().unwrap().insert(0, '\'');
            }
        }
        let mut out = Writes::default();
        registry.export("csv", &options, [&row], &mut out).unwrap();
        assert_eq!(out.bytes.len(), header.len() + record + 2);
        let mut input = BufReader::with_capacity(8191, out.bytes.as_slice());
        let total = out.bytes.len() as u64;
        let report = registry
            .import_text_with_limits("csv", &mut input, None, total, record, |names, cells| {
                assert_eq!(names, columns);
                assert!(cells == expected);
                Ok(())
            })
            .unwrap();
        assert_eq!(report.rows, 1);

        for (f, r, suffix) in [(field - 1, record, "\"\r\n"), (field, record - 1, "\r\n")] {
            let registry = strategy(f, r);
            let (export, import) = if f < field {
                (format!("field 8 exceeds {f} bytes"), format!("field exceeds {f} bytes"))
            } else {
                (format!("exceeds {r} bytes"), format!("record exceeds {r} bytes"))
            };
            let mut prefix = Vec::new();
            let error = registry.export("csv", &options, [&row], &mut prefix).unwrap_err();
            invalid(error, &format!("CSV row 1 {export}"));
            assert_eq!(prefix, header.as_bytes());
            let mut bytes = out.bytes.as_slice();
            let error = registry.import("csv", &mut bytes, None, |_, _| panic!()).unwrap_err();
            invalid(error, &format!("CSV line 2: {import} (row 1, field 8)"));
            assert_eq!(bytes, suffix.as_bytes());
        }
    }
}

// Interrupt every short write once. A terminal failure must never trigger
// another drain, even if there are still bytes pending in this record.
struct ShortWrites {
    bytes: Vec<u8>,
    stop: usize,
    interrupt: bool,
    failed: bool,
}

impl Write for ShortWrites {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        assert!(!self.failed);
        self.interrupt = !self.interrupt;
        if self.interrupt {
            return Err(ErrorKind::Interrupted.into());
        }
        if self.bytes.len() == self.stop {
            self.failed = true;
            return Err(io::Error::new(ErrorKind::BrokenPipe, "terminal write"));
        }
        let n = bytes.len().min(13).min(self.stop - self.bytes.len());
        self.bytes.extend_from_slice(&bytes[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        panic!("unexpected flush")
    }
}

#[test]
fn interrupted_short_writes_never_replay_a_prefix_or_poll_past_a_failure() {
    let header = "\"x\",\"x\"\r\n";
    let span = "z".repeat(8188);
    let wire = format!("{header},\"{span}🙂\"\"\"\r\n");
    let row = [None, Some(format!("{span}🙂\""))];
    let columns = ["x".into(), "x".into()];
    let registry = Registry::default();
    let mut cuts = vec![0, header.len() - 1, header.len()];
    cuts.extend(header.len() + 8190..=wire.len());
    for stop in cuts {
        let mut out = ShortWrites { bytes: Vec::new(), stop, interrupt: false, failed: false };
        let mut polls = 0;
        let rows = std::iter::from_fn(|| {
            polls += 1;
            assert!(polls == 1 || stop == wire.len());
            (polls == 1).then_some(&row)
        });
        let result = registry.export("csv", &ExportOptions::new(&columns), rows, &mut out);
        assert!(out.bytes == wire.as_bytes()[..stop]);
        if stop == wire.len() {
            assert_eq!(result.unwrap(), 1);
            assert_eq!(polls, 2);
        } else {
            let error = result.unwrap_err();
            assert_eq!(error.kind(), ErrorKind::BrokenPipe);
            assert_eq!(error.to_string(), "terminal write");
            assert_eq!(polls, usize::from(stop >= header.len()));
        }
    }
}
