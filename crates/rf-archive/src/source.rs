//! The bytes of an archive: one file, or the parts of one that was split.

use std::fmt;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use rf_core::{ArchiveProblem, Error, VPath};
use rf_vfs::{LocalProvider, Provider, ReadStream};

/// How much is read ahead for the many small reads of a list.
const BUFFER: usize = 32 << 10;

/// Bytes the app keeps for a while: an archive that is in another one, an item that is read back
/// and forth. In memory while they are few, then in a file of `temp` that has no name (or that the
/// system deletes with its last handle).
pub(crate) struct Spool {
    file: Mutex<tempfile::SpooledTempFile>,
    len: u64,
}

/// How many bytes a [`Spool`] keeps in memory before it goes to a file.
const SPOOL_IN_MEMORY: usize = 8 << 20;

impl Spool {
    /// Everything `from` gives.
    pub(crate) fn fill(from: &mut dyn Read, temp: &Path) -> io::Result<Spool> {
        let mut file = tempfile::spooled_tempfile_in(SPOOL_IN_MEMORY, temp);
        let len = io::copy(from, &mut file)?;
        Ok(Spool {
            file: Mutex::new(file),
            len,
        })
    }

    pub(crate) fn len(&self) -> u64 {
        self.len
    }

    /// Reads at `at` into `buf`; 0 at the end.
    pub(crate) fn read_at(&self, at: u64, buf: &mut [u8]) -> io::Result<usize> {
        // A panic between the seek and the read leaves nothing half done: each read seeks first.
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        file.seek(SeekFrom::Start(at))?;
        file.read(buf)
    }
}

impl fmt::Debug for Spool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Spool")
            .field("len", &self.len)
            .finish_non_exhaustive()
    }
}

/// Where one part of the bytes lies.
#[derive(Clone, Debug)]
pub(crate) enum Part {
    /// A file of a disk, as it was when the archive was listed.
    File {
        path: VPath,
        len: u64,
        modified: Option<SystemTime>,
    },
    Spooled(Arc<Spool>),
}

impl Part {
    fn len(&self) -> u64 {
        match self {
            Part::File { len, .. } => *len,
            Part::Spooled(spool) => spool.len(),
        }
    }
}

/// The bytes of an archive from its first to its last, whatever holds them, with nothing open.
#[derive(Clone, Debug)]
pub(crate) struct Parts(Arc<[Part]>);

impl Parts {
    pub(crate) fn new(parts: Vec<Part>) -> Parts {
        Parts(parts.into())
    }

    /// The bytes of `all`, one after the other.
    pub(crate) fn joined(all: &[Parts]) -> Parts {
        let parts = all.iter().flat_map(|parts| parts.0.iter().cloned());
        Parts(parts.collect())
    }

    pub(crate) fn len(&self) -> u64 {
        self.0.iter().map(Part::len).sum()
    }

    /// Where each part starts.
    pub(crate) fn starts(&self) -> Vec<u64> {
        let mut at = 0;
        self.0
            .iter()
            .map(|part| {
                let start = at;
                at += part.len();
                start
            })
            .collect()
    }

    /// A reader of its own, at the first byte.
    pub(crate) fn reader(&self) -> Source {
        Source {
            parts: self.clone(),
            len: self.len(),
            at: 0,
            open: None,
            ahead: Vec::new(),
            ahead_at: 0,
        }
    }
}

/// Reads [`Parts`] as one file. Nothing is open until the first read, and a drop closes what is.
///
/// A file that is not the one that was listed any more (another size or time) is refused as
/// [`ArchiveProblem::Changed`]: its list would name the wrong bytes. Each read looks, once it has
/// its bytes, for another program may write in the file while it is open here.
pub(crate) struct Source {
    parts: Parts,
    len: u64,
    at: u64,
    /// The part that is open, its first byte's place in the whole, and where its reader is.
    open: Option<(usize, u64, u64, Box<dyn ReadStream>)>,
    /// Bytes read ahead, and the place of the first of them.
    ahead: Vec<u8>,
    ahead_at: u64,
}

impl Source {
    /// Closes the file. The next read opens it again.
    pub(crate) fn close(&mut self) {
        self.open = None;
        self.ahead = Vec::new();
    }

    /// Reads at `self.at` straight from its part: up to the end of that part at most.
    fn read_part(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.at >= self.len || buf.is_empty() {
            return Ok(0);
        }
        let mut start = 0;
        let mut index = 0;
        while self.at >= start + self.parts.0[index].len() {
            start += self.parts.0[index].len();
            index += 1;
        }
        let part = &self.parts.0[index];
        let left = start + part.len() - self.at;
        let want = usize::try_from(left).map_or(buf.len(), |left| left.min(buf.len()));
        let buf = &mut buf[..want];
        let within = self.at - start;
        let read = match part {
            Part::Spooled(spool) => spool.read_at(within, buf)?,
            Part::File {
                path,
                len,
                modified,
            } => {
                if self.open.as_ref().is_none_or(|open| open.0 != index) {
                    let file = open_same(path, *len, *modified)?;
                    self.open = Some((index, start, 0, file));
                }
                let Some((_, _, at, file)) = &mut self.open else {
                    return Ok(0);
                };
                if *at != within {
                    file.seek(SeekFrom::Start(within))?;
                    *at = within;
                }
                let read = file.read(buf)?;
                *at += u64::try_from(read).unwrap_or(0);
                must_be(&**file, *len, *modified)?;
                read
            }
        };
        if read == 0 {
            // The file is shorter than it was when it was opened.
            return Err(ArchiveProblem::Changed.into());
        }
        Ok(read)
    }
}

/// Opens the file at `path`, which must still be as long and as old as it was.
fn open_same(
    path: &VPath,
    len: u64,
    modified: Option<SystemTime>,
) -> io::Result<Box<dyn ReadStream>> {
    let file = LocalProvider::new().open_read(path).map_err(into_io)?;
    must_be(&*file, len, modified)?;
    Ok(file)
}

/// Fails when the open `file` is not as long and as old as it was.
fn must_be(file: &dyn ReadStream, len: u64, modified: Option<SystemTime>) -> io::Result<()> {
    let now = file.size_and_time().map_err(into_io)?;
    if now == Some((len, modified)) {
        Ok(())
    } else {
        Err(ArchiveProblem::Changed.into())
    }
}

/// The I/O error in `error`, or one that says what it says.
fn into_io(error: Error) -> io::Error {
    match error {
        Error::Io { source, .. } => source,
        other => io::Error::other(other),
    }
}

impl fmt::Debug for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Source")
            .field("parts", &self.parts)
            .field("at", &self.at)
            .finish_non_exhaustive()
    }
}

impl Read for Source {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.at >= self.len {
            return Ok(0);
        }
        let ahead_end = self.ahead_at + u64::try_from(self.ahead.len()).unwrap_or(0);
        if self.at < self.ahead_at || self.at >= ahead_end {
            if buf.len() >= BUFFER {
                let read = self.read_part(buf)?;
                self.at += u64::try_from(read).unwrap_or(0);
                return Ok(read);
            }
            let mut ahead = std::mem::take(&mut self.ahead);
            ahead.resize(BUFFER, 0);
            let read = self.read_part(&mut ahead)?;
            ahead.truncate(read);
            self.ahead = ahead;
            self.ahead_at = self.at;
        }
        let from = usize::try_from(self.at - self.ahead_at).unwrap_or(0);
        let ready = &self.ahead[from..];
        let read = ready.len().min(buf.len());
        buf[..read].copy_from_slice(&ready[..read]);
        self.at += u64::try_from(read).unwrap_or(0);
        Ok(read)
    }
}

impl Seek for Source {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let to = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
            SeekFrom::End(by) => self.len.checked_add_signed(by),
        };
        self.at = to.ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        Ok(self.at)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn part(dir: &Path, name: &str, bytes: &[u8]) -> Part {
        let path = dir.join(name);
        std::fs::write(&path, bytes).expect("written");
        let path = VPath::local(path).expect("a path");
        let entry = LocalProvider::new().stat_target(&path).expect("there");
        Part::File {
            path,
            len: entry.size,
            modified: entry.modified,
        }
    }

    #[test]
    fn parts_read_as_one_file() {
        let dir = tempfile::tempdir().expect("a folder");
        let all: Vec<u8> = (0..200_000_u32).map(|n| (n % 251) as u8).collect();
        let spool = Spool::fill(&mut &all[70_000..70_010], dir.path()).expect("kept");
        let parts = Parts::new(vec![
            part(dir.path(), "a", &all[..70_000]),
            Part::Spooled(Arc::new(spool)),
            part(dir.path(), "empty", b""),
            part(dir.path(), "b", &all[70_010..]),
        ]);
        assert_eq!(parts.len(), 200_000);
        assert_eq!(parts.starts(), [0, 70_000, 70_010, 70_010]);
        let mut source = parts.reader();
        let mut read = Vec::new();
        source.read_to_end(&mut read).expect("read");
        assert_eq!(read, all);
        // Small reads anywhere, over the ends of the parts too.
        for at in [0_usize, 69_998, 70_008, 70_010, 199_997] {
            source.seek(SeekFrom::Start(at as u64)).expect("sought");
            let mut few = [0; 3];
            source.read_exact(&mut few).expect("read");
            assert_eq!(few, all[at..at + 3]);
        }
        source.seek(SeekFrom::End(5)).expect("past the end");
        assert_eq!(source.read(&mut [0; 4]).expect("read"), 0);
        assert!(source.seek(SeekFrom::Current(-1_000_000)).is_err());
    }

    #[test]
    fn a_file_that_changed_is_not_read() {
        let dir = tempfile::tempdir().expect("a folder");
        let parts = Parts::new(vec![part(dir.path(), "a", b"first")]);
        std::fs::write(dir.path().join("a"), b"second!").expect("written");
        let error = parts.reader().read(&mut [0; 4]).expect_err("changed");
        assert_eq!(ArchiveProblem::of(&error), Some(ArchiveProblem::Changed));
    }

    #[test]
    fn a_file_that_changes_while_it_is_read_is_not_read_on() {
        let dir = tempfile::tempdir().expect("a folder");
        let old = vec![b'a'; 3 * BUFFER];
        let mut source = Parts::new(vec![part(dir.path(), "a", &old)]).reader();
        source.read_exact(&mut vec![0; BUFFER]).expect("read");
        // As long as before, in the same file.
        let file = std::fs::File::options()
            .write(true)
            .open(dir.path().join("a"))
            .expect("there");
        (&file).write_all(&vec![b'b'; 3 * BUFFER]).expect("written");
        let later = SystemTime::now() + std::time::Duration::from_secs(5);
        file.set_modified(later).expect("a time");
        let error = source.read_to_end(&mut Vec::new()).expect_err("changed");
        assert_eq!(ArchiveProblem::of(&error), Some(ArchiveProblem::Changed));
    }
}
