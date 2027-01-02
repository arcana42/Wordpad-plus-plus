//! What `jxl-oxide` and `jxl-jbr` name of the Brotli decoder. They use it for
//! the details that can be next to a JPEG XL picture, such as the camera's or
//! the way back to a JPEG. Wordpad++ gives them just the picture itself
//! (`codestream` in src/jxl.rs), so the real one, mostly a dictionary of
//! 120 KB, would never be called.
use std::io::{Error, ErrorKind, Result, Write};

pub struct DecompressorWriter<W: Write>(W);

impl<W: Write> DecompressorWriter<W> {
    pub fn new(to: W, _buffer: usize) -> Self {
        Self(to)
    }
    pub fn get_ref(&self) -> &W {
        &self.0
    }
    pub fn close(&mut self) -> Result<()> {
        Ok(())
    }
    pub fn into_inner(self) -> std::result::Result<W, W> {
        Ok(self.0)
    }
}
impl<W: Write> Write for DecompressorWriter<W> {
    fn write(&mut self, _: &[u8]) -> Result<usize> {
        Err(Error::from(ErrorKind::Unsupported))
    }
    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}
