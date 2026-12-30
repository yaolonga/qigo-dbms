use crate::{input::Input, invalid, Cell, ExportOptions, Exporter, ImportSink, Importer, Row};
use std::collections::HashMap;
use std::io::{self, BufRead, Write};

/// Positional columns and rows preserve duplicate labels and empty tables.
pub struct Json;

impl Exporter for Json {
    fn begin(&self, options: &ExportOptions<'_>, out: &mut dyn Write) -> io::Result<()> {
        out.write_all(b"{\"columns\":")?;
        write_array(out, options.columns.iter().map(|name| Some(name.as_str())))?;
        out.write_all(b",\"rows\":[")
    }

    fn write_row(
        &self,
        _: &ExportOptions<'_>,
        index: usize,
        row: &[Cell],
        out: &mut dyn Write,
    ) -> io::Result<()> {
        if index != 0 {
            out.write_all(b",")?;
        }
        write_array(out, row.iter().map(Option::as_deref))
    }

    fn finish(&self, out: &mut dyn Write) -> io::Result<()> {
        out.write_all(b"]}\n")
    }
}

fn write_array<'a>(
    out: &mut dyn Write,
    fields: impl Iterator<Item = Option<&'a str>>,
) -> io::Result<()> {
    out.write_all(b"[")?;
    for (index, field) in fields.enumerate() {
        if index != 0 {
            out.write_all(b",")?;
        }
        let Some(text) = field else {
            out.write_all(b"null")?;
            continue;
        };
        out.write_all(b"\"")?;
        let mut start = 0;
        for (i, byte) in text.bytes().enumerate() {
            if matches!(byte, b'"' | b'\\' | 0..=31) {
                out.write_all(&text.as_bytes()[start..i])?;
                match byte {
                    b'"' | b'\\' => out.write_all(&[b'\\', byte])?,
                    _ => write!(out, "\\u{byte:04x}")?,
                }
                start = i + 1;
            }
        }
        out.write_all(&text.as_bytes()[start..])?;
        out.write_all(b"\"")?;
    }
    out.write_all(b"]")
}

impl Importer for Json {
    fn import(&self, input: &mut dyn BufRead, sink: &mut ImportSink<'_>) -> io::Result<()> {
        let mut input = Input::new(input)?;
        space(&mut input)?;
        match input.byte()? {
            b'{' => positional(&mut input, sink)?,
            b'[' => objects(&mut input, sink)?,
            _ => return Err(invalid("expected a JSON table or array of objects")),
        }
        if !sink.is_full() {
            space(&mut input)?;
            if input.peek()?.is_some() {
                return Err(invalid("trailing data after JSON table"));
            }
        }
        Ok(())
    }
}

fn space(input: &mut Input<'_>) -> io::Result<()> {
    while matches!(input.peek()?, Some(b' ' | b'\t' | b'\r' | b'\n')) {
        input.next()?;
    }
    Ok(())
}

fn expect(input: &mut Input<'_>, byte: u8) -> io::Result<()> {
    space(input)?;
    if input.byte()? != byte {
        return Err(invalid("unexpected JSON token"));
    }
    Ok(())
}

fn positional(input: &mut Input<'_>, sink: &mut ImportSink<'_>) -> io::Result<()> {
    if string(input)? != "columns" {
        return Err(invalid("expected JSON columns before rows"));
    }
    expect(input, b':')?;
    sink.set_columns(array(input, string)?)?;
    expect(input, b',')?;
    if string(input)? != "rows" {
        return Err(invalid("expected JSON rows"));
    }
    expect(input, b':')?;
    expect(input, b'[')?;
    let mut first = true;
    while !sink.is_full() {
        space(input)?;
        if input.eat(b']')? {
            return expect(input, b'}');
        }
        if !first {
            expect(input, b',')?;
        }
        sink.push(array(input, scalar)?)?;
        first = false;
    }
    Ok(())
}

fn array<T>(
    input: &mut Input<'_>,
    read: fn(&mut Input<'_>) -> io::Result<T>,
) -> io::Result<Vec<T>> {
    expect(input, b'[')?;
    let mut values = Vec::new();
    space(input)?;
    if !input.eat(b']')? {
        loop {
            values.push(read(input)?);
            space(input)?;
            if input.eat(b']')? {
                break;
            }
            expect(input, b',')?;
        }
    }
    Ok(values)
}

// Object arrays take their column order from the first record. Later objects
// may reorder keys but must have exactly the same set of names.
fn objects(input: &mut Input<'_>, sink: &mut ImportSink<'_>) -> io::Result<()> {
    let mut positions = HashMap::new();
    let mut first = true;
    while !sink.is_full() {
        space(input)?;
        if input.eat(b']')? {
            break;
        }
        if !first {
            expect(input, b',')?;
        }
        expect(input, b'{')?;
        let mut names = Vec::new();
        let mut slots = vec![None; positions.len()];
        space(input)?;
        if !input.eat(b'}')? {
            loop {
                let key = string(input)?;
                expect(input, b':')?;
                let value = scalar(input)?;
                if first {
                    if positions.insert(key.clone(), names.len()).is_some() {
                        return Err(invalid("duplicate JSON key"));
                    }
                    names.push(key);
                    slots.push(Some(value));
                } else {
                    let &i = positions.get(&key).ok_or_else(|| invalid("unknown JSON key"))?;
                    if slots[i].replace(value).is_some() {
                        return Err(invalid("duplicate JSON key"));
                    }
                }
                space(input)?;
                if input.eat(b'}')? {
                    break;
                }
                expect(input, b',')?;
            }
        }
        if first {
            sink.set_columns(names)?;
            first = false;
        }
        let row = slots.into_iter().collect::<Option<Row>>();
        sink.push(row.ok_or_else(|| invalid("missing JSON key"))?)?;
    }
    if first {
        sink.set_columns(Vec::new())?;
    }
    Ok(())
}

fn scalar(input: &mut Input<'_>) -> io::Result<Cell> {
    space(input)?;
    if input.peek()? == Some(b'"') {
        return string(input).map(Some);
    }
    let mut token = Vec::new();
    while let Some(byte) = input.peek()? {
        match byte {
            b',' | b']' | b'}' | b' ' | b'\t' | b'\n' | b'\r' => break,
            b'[' | b'{' => return Err(invalid("nested JSON cell")),
            _ => token.push(input.byte()?),
        }
    }
    if token == b"null" {
        return Ok(None);
    }
    if token != b"true" && token != b"false" && !valid_number(&token) {
        return Err(invalid("invalid JSON scalar"));
    }
    String::from_utf8(token).map(Some).map_err(|_| invalid("invalid JSON UTF-8"))
}

// Validate syntax without rounding, overflow or accepting non-finite constants.
// Also used to whitelist unquoted numeric literals for SQL.
pub(crate) fn valid_number(bytes: &[u8]) -> bool {
    let mut bytes = bytes.strip_prefix(b"-").unwrap_or(bytes);
    fn digits(bytes: &[u8]) -> &[u8] {
        let n = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
        &bytes[n..]
    }
    bytes = match bytes.first() {
        Some(b'0') => &bytes[1..],
        Some(b'1'..=b'9') => digits(bytes),
        _ => return false,
    };
    if let Some(fraction) = bytes.strip_prefix(b".") {
        bytes = digits(fraction);
        if bytes.len() == fraction.len() {
            return false;
        }
    }
    if let Some((b'e' | b'E', exponent)) = bytes.split_first() {
        let exponent = match exponent {
            [b'+' | b'-', rest @ ..] => rest,
            _ => exponent,
        };
        return !exponent.is_empty() && digits(exponent).is_empty();
    }
    bytes.is_empty()
}

fn string(input: &mut Input<'_>) -> io::Result<String> {
    expect(input, b'"')?;
    let mut bytes = Vec::new();
    loop {
        match input.byte()? {
            b'"' => return String::from_utf8(bytes).map_err(|_| invalid("invalid JSON UTF-8")),
            0..=31 => return Err(invalid("unescaped control in JSON string")),
            b'\\' => match input.byte()? {
                b @ (b'"' | b'/' | b'\\') => bytes.push(b),
                b'b' => bytes.push(8),
                b'f' => bytes.push(12),
                b'n' => bytes.push(b'\n'),
                b'r' => bytes.push(b'\r'),
                b't' => bytes.push(b'\t'),
                b'u' => {
                    let mut code = hex4(input)?;
                    if (0xd800..=0xdbff).contains(&code) {
                        if input.byte()? != b'\\' || input.byte()? != b'u' {
                            return Err(invalid("missing JSON low surrogate"));
                        }
                        let low = hex4(input)?;
                        if !(0xdc00..=0xdfff).contains(&low) {
                            return Err(invalid("invalid JSON low surrogate"));
                        }
                        code = 0x10000 + ((code - 0xd800) << 10) + low - 0xdc00;
                    }
                    let ch = char::from_u32(code).ok_or_else(|| invalid("invalid JSON Unicode"))?;
                    bytes.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes());
                }
                _ => return Err(invalid("invalid JSON escape")),
            },
            byte => bytes.push(byte),
        }
    }
}

fn hex4(input: &mut Input<'_>) -> io::Result<u32> {
    let mut value = 0;
    for _ in 0..4 {
        let digit = (input.byte()? as char)
            .to_digit(16)
            .ok_or_else(|| invalid("invalid JSON Unicode escape"))?;
        value = value * 16 + digit;
    }
    Ok(value)
}
