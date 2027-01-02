//! In-memory storage for a single call. Rewind is required for WAV and FLAC headers.
use super::JOB;
use std::io::{self, Cursor, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;

pub(crate) fn read(path: &str) -> io::Result<Arc<[u8]>> {
    JOB.with_borrow(|job| job.inputs.get(path).cloned())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Missing browser snapshot"))
}

pub(crate) fn write(_: &Path, bytes: Vec<u8>) -> io::Result<()> {
    if bytes.len() > 268435456 {
        return Err(io::Error::other("Output exceeds 256 MiB"));
    }
    JOB.with_borrow_mut(|job| job.output = bytes);
    Ok(())
}

pub(crate) struct File(Cursor<Vec<u8>>);
impl File {
    pub(crate) fn create(_: &Path) -> io::Result<Self> {
        Ok(Self(Cursor::new(Vec::new())))
    }
}
impl Write for File {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.0.position().saturating_add(buf.len() as u64) > 268435456 {
            return Err(io::Error::other("Output exceeds 256 MiB"));
        }
        self.0.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Seek for File {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.0.seek(pos)
    }
}
impl Drop for File {
    fn drop(&mut self) {
        JOB.with_borrow_mut(|job| job.output = std::mem::take(self.0.get_mut()));
    }
}
