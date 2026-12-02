//! The [`Sink`] a regular file offers: `pwrite` on unix, `seek_write` elsewhere.

use super::partial::Sink;
use anyhow::Result;

/// A [`Sink`] over an open file: `pwrite` on unix, `seek_write` elsewhere.
pub(crate) struct FileSink<'a>(&'a mut std::fs::File);

impl<'a> FileSink<'a> {
    /// A sink over `file`, which must be open for writing.
    pub(crate) fn new(file: &'a mut std::fs::File) -> FileSink<'a> {
        FileSink(file)
    }
}

#[cfg(unix)]
impl Sink for FileSink<'_> {
    fn write_at(&mut self, offset: u64, bytes: &[u8]) -> Result<()> {
        use std::os::unix::fs::FileExt;
        let mut written = 0;
        while written < bytes.len() {
            let n = self
                .0
                .write_at(&bytes[written..], offset + written as u64)?;
            if n == 0 {
                return Err(std::io::Error::from(std::io::ErrorKind::WriteZero).into());
            }
            written += n;
        }
        Ok(())
    }

    #[cfg(test)]
    fn write_all(&mut self, bytes: &[u8]) -> Result<()> {
        std::io::Write::write_all(self.0, bytes)?;
        Ok(())
    }

    fn sync(&mut self) -> Result<()> {
        self.0.sync_all()?;
        Ok(())
    }
}

#[cfg(not(unix))]
impl Sink for FileSink<'_> {
    fn write_at(&mut self, offset: u64, bytes: &[u8]) -> Result<()> {
        use std::os::windows::fs::FileExt;
        let mut written = 0;
        while written < bytes.len() {
            let n = self
                .0
                .seek_write(&bytes[written..], offset + written as u64)?;
            if n == 0 {
                return Err(std::io::Error::from(std::io::ErrorKind::WriteZero).into());
            }
            written += n;
        }
        Ok(())
    }

    #[cfg(test)]
    fn write_all(&mut self, bytes: &[u8]) -> Result<()> {
        std::io::Write::write_all(self.0, bytes)?;
        Ok(())
    }

    fn sync(&mut self) -> Result<()> {
        self.0.sync_all()?;
        Ok(())
    }
}
