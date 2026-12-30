use crate::{invalid, Cell, ExportOptions, Exporter};
use std::io::{self, Write};

/// XML 1.0. Names are text content so arbitrary and duplicate labels are safe.
pub struct Xml;

impl Exporter for Xml {
    fn begin(&self, options: &ExportOptions<'_>, out: &mut dyn Write) -> io::Result<()> {
        out.write_all(b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<table><columns>")?;
        for name in options.columns {
            out.write_all(b"<column>")?;
            escaped(out, name)?;
            out.write_all(b"</column>")?;
        }
        out.write_all(b"</columns><rows>\n")
    }

    fn write_row(
        &self,
        _: &ExportOptions<'_>,
        _: usize,
        row: &[Cell],
        out: &mut dyn Write,
    ) -> io::Result<()> {
        out.write_all(b"<row>")?;
        for cell in row {
            if let Some(value) = cell {
                out.write_all(b"<cell>")?;
                escaped(out, value)?;
                out.write_all(b"</cell>")?;
            } else {
                out.write_all(b"<cell null=\"true\"/>")?;
            }
        }
        out.write_all(b"</row>\n")
    }

    fn finish(&self, out: &mut dyn Write) -> io::Result<()> {
        out.write_all(b"</rows></table>\n")
    }
}

fn escaped(out: &mut dyn Write, text: &str) -> io::Result<()> {
    let mut start = 0;
    for (i, ch) in text.char_indices() {
        let entity = match ch {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '"' => "&quot;",
            '\'' => "&apos;",
            // XML normalizes literal CR and CRLF to LF before parsing.
            '\r' => "&#13;",
            '\t' | '\n' => continue,
            '\0'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => {
                return Err(invalid("forbidden XML 1.0 character"));
            }
            _ => continue,
        };
        out.write_all(&text.as_bytes()[start..i])?;
        out.write_all(entity.as_bytes())?;
        start = i + ch.len_utf8();
    }
    out.write_all(&text.as_bytes()[start..])
}
