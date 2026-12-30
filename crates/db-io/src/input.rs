use crate::invalid;
use std::io::{self, BufRead};

/// One byte of lookahead. Keep an initial non-BOM UTF-8 character intact even
/// if the reader splits it across buffers.
pub(crate) struct Input<'a> {
    source: &'a mut dyn BufRead,
    prefix: std::vec::IntoIter<u8>,
}

impl<'a> Input<'a> {
    pub(crate) fn new(source: &'a mut dyn BufRead) -> io::Result<Self> {
        let mut prefix = Default::default();
        if source.fill_buf()?.first() == Some(&0xef) {
            let mut bytes = [0; 3];
            source.read_exact(&mut bytes)?;
            if bytes != [0xef, 0xbb, 0xbf] {
                prefix = Vec::from(bytes).into_iter();
            }
        }
        Ok(Self { source, prefix })
    }

    pub(crate) fn peek(&mut self) -> io::Result<Option<u8>> {
        if let Some(&byte) = self.prefix.as_slice().first() {
            return Ok(Some(byte));
        }
        Ok(self.source.fill_buf()?.first().copied())
    }

    pub(crate) fn next(&mut self) -> io::Result<Option<u8>> {
        if let Some(byte) = self.prefix.next() {
            return Ok(Some(byte));
        }
        let byte = self.source.fill_buf()?.first().copied();
        if byte.is_some() {
            self.source.consume(1);
        }
        Ok(byte)
    }

    pub(crate) fn eat(&mut self, byte: u8) -> io::Result<bool> {
        if self.peek()? == Some(byte) {
            self.next()?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub(crate) fn byte(&mut self) -> io::Result<u8> {
        self.next()?.ok_or_else(|| invalid("unexpected end of input"))
    }
}
