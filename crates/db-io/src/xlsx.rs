use crate::{Cell, ExportOptions, Exporter, ImportSink, Importer};
use std::io::{self, BufRead, ErrorKind, Write};

/// Reserved workbook strategy. Replace it via Registry when a backend is available.
pub struct Xlsx;

fn unavailable() -> io::Result<()> {
    Err(io::Error::new(
        ErrorKind::Unsupported,
        "xlsx support is unavailable in this offline build",
    ))
}

impl Exporter for Xlsx {
    fn begin(&self, _: &ExportOptions<'_>, _: &mut dyn Write) -> io::Result<()> {
        unavailable()
    }

    fn write_row(
        &self,
        _: &ExportOptions<'_>,
        _: usize,
        _: &[Cell],
        _: &mut dyn Write,
    ) -> io::Result<()> {
        unavailable()
    }
}

impl Importer for Xlsx {
    fn import(&self, _: &mut dyn BufRead, _: &mut ImportSink<'_>) -> io::Result<()> {
        unavailable()
    }
}
