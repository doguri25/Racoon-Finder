//! The bytes of an open file, read where they are wanted.

use std::io::{Cursor, Read as _, Seek as _, SeekFrom};
use std::time::SystemTime;

use rf_vfs::ReadStream;

use super::TextError;

/// What a system says of its own files (`/proc`, `/sys`) is no length: 0, or this. A file that is
/// said to have no more is read to see.
const UNTOLD: u64 = 4096;
/// The most that is read of such a file.
const MOST_UNTOLD: u64 = 16 * 1024 * 1024;

/// An open file as it was when it was opened. It is read through its handle and never mapped into
/// memory: a mapped file that another program cuts short would take the app down.
#[derive(Debug)]
pub(super) struct Source {
    stream: Box<dyn ReadStream>,
    length: u64,
    changed: Option<SystemTime>,
    stale: bool,
}

impl Source {
    pub(super) fn new(mut stream: Box<dyn ReadStream>) -> Result<Source, TextError> {
        let (mut length, mut changed) = match stream.size_and_time() {
            Ok(Some(told)) => told,
            _ => (
                stream.seek(SeekFrom::End(0)).map_err(|_| TextError::Gone)?,
                None,
            ),
        };
        if length <= UNTOLD {
            let mut bytes = Vec::new();
            let read = stream
                .seek(SeekFrom::Start(0))
                .and_then(|_| stream.by_ref().take(MOST_UNTOLD).read_to_end(&mut bytes));
            let has = super::wide(bytes.len());
            if read.is_ok() && has != length {
                (length, changed) = (has, None);
                stream = Box::new(Cursor::new(bytes));
            }
        }
        Ok(Source {
            stream,
            length,
            changed,
            stale: false,
        })
    }

    pub(super) fn length(&self) -> u64 {
        self.length
    }

    /// Whether another program has written to the file since it was opened, as far as the reads
    /// so far tell.
    pub(super) fn is_stale(&self) -> bool {
        self.stale
    }

    /// The bytes from `from` on: `most` of them, or up to `end` or the end the file had.
    pub(super) fn read(&mut self, from: u64, end: u64, most: usize) -> Result<Vec<u8>, TextError> {
        let left = usize::try_from(end.min(self.length).saturating_sub(from)).unwrap_or(usize::MAX);
        let mut bytes = vec![0; left.min(most)];
        let read = self
            .stream
            .seek(SeekFrom::Start(from))
            .and_then(|_| self.stream.read_exact(&mut bytes));
        if let Ok(Some(now)) = self.stream.size_and_time() {
            self.stale |= now != (self.length, self.changed);
        }
        match read {
            Ok(()) => Ok(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                self.stale = true;
                Err(TextError::Changed)
            }
            Err(_) => Err(TextError::Gone),
        }
    }
}
