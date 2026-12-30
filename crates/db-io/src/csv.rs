use crate::{input::Input, invalid, Cell, ExportOptions, Exporter, ImportSink, Importer, Row};
use std::io::{self, BufRead, Write};

/// UTF-8 CSV. A bare empty field is NULL. Every exported string is quoted.
pub struct Csv;

impl Exporter for Csv {
    fn begin(&self, options: &ExportOptions<'_>, out: &mut dyn Write) -> io::Result<()> {
        if !options.columns.is_empty() {
            record(out, options.columns.iter().map(|name| Some(name.as_str())))?;
        }
        Ok(())
    }

    fn write_row(
        &self,
        _: &ExportOptions<'_>,
        _: usize,
        row: &[Cell],
        out: &mut dyn Write,
    ) -> io::Result<()> {
        if row.is_empty() {
            return Err(invalid("CSV cannot represent a zero-width data row"));
        }
        record(out, row.iter().map(Option::as_deref))
    }
}

fn record<'a>(
    out: &mut dyn Write,
    fields: impl Iterator<Item = Option<&'a str>>,
) -> io::Result<()> {
    for (index, field) in fields.enumerate() {
        if index != 0 {
            out.write_all(b",")?;
        }
        if let Some(text) = field {
            out.write_all(b"\"")?;
            for (i, part) in text.split('"').enumerate() {
                if i != 0 {
                    out.write_all(b"\"\"")?;
                }
                out.write_all(part.as_bytes())?;
            }
            out.write_all(b"\"")?;
        }
    }
    out.write_all(b"\r\n")
}

impl Importer for Csv {
    fn import(&self, input: &mut dyn BufRead, sink: &mut ImportSink<'_>) -> io::Result<()> {
        let mut input = Input::new(input)?;
        let header = read_record(&mut input)?.unwrap_or_default();
        sink.set_columns(header.into_iter().map(Option::unwrap_or_default).collect())?;
        while !sink.is_full() {
            let Some(row) = read_record(&mut input)? else {
                break;
            };
            sink.push(row)?;
        }
        Ok(())
    }
}

fn read_record(input: &mut Input<'_>) -> io::Result<Option<Row>> {
    if input.peek()?.is_none() {
        return Ok(None);
    }
    let mut row = Vec::new();
    loop {
        let mut field = Vec::new();
        let quoted = input.eat(b'"')?;
        if quoted {
            loop {
                match input.next()? {
                    Some(b'"') if input.eat(b'"')? => field.push(b'"'),
                    Some(b'"') => break,
                    Some(byte) => field.push(byte),
                    None => return Err(invalid("unterminated CSV quote")),
                }
            }
        } else {
            while let Some(byte) = input.peek()? {
                match byte {
                    b',' | b'\r' | b'\n' => break,
                    b'"' => return Err(invalid("quote inside unquoted CSV field")),
                    _ => field.push(input.byte()?),
                }
            }
        }
        row.push(if quoted || !field.is_empty() {
            Some(String::from_utf8(field).map_err(|_| invalid("invalid UTF-8 in CSV"))?)
        } else {
            None
        });
        match input.next()? {
            Some(b',') => continue,
            Some(b'\r') => {
                input.eat(b'\n')?;
            }
            Some(b'\n') | None => {}
            _ => return Err(invalid("unexpected character after CSV quote")),
        }
        return Ok(Some(row));
    }
}
