//! Reading a file back from the disk rather than from the memory it was just written through, so
//! that a copy can be compared with what the disk really keeps (XFER-08).

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// What the reads of an uncached file on Windows are multiples of, and where in memory they go: the
/// sector of every disk there is, or a multiple of it.
const SECTOR: usize = 4096;

/// How much one read takes at most: a multiple of [`SECTOR`].
const BLOCK: usize = 1 << 20;

/// A file that is read from its disk, from its start to its end. See [`open_uncached`].
#[derive(Debug)]
pub struct Uncached {
    file: File,
    path: PathBuf,
    /// Whether `file` is read as any file, because the system refused to go around its cache.
    plain: bool,
    /// How long the file is, and how much of it has been read.
    length: u64,
    read: u64,
    /// Holds a block that begins at a multiple of [`SECTOR`].
    buffer: Vec<u8>,
    /// How long that block is: a [`BLOCK`], or as many sectors as the whole file takes.
    block: usize,
    /// Where in `buffer` that block begins.
    start: usize,
    /// What of the block has not been given out yet.
    at: usize,
    end: usize,
}

/// Opens the regular file at `path`, whose content is on the disk already
/// ([`sync_file`](crate::sync_file)), to be read from the disk itself.
///
/// - Windows: the file is opened with `FILE_FLAG_NO_BUFFERING`, which goes around the system's
///   cache. A file system that cannot do that is read as any file.
/// - macOS: what the system keeps of the file in memory is dropped (`msync(MS_INVALIDATE)` on a
///   mapping of it), and what is read is not kept (`F_NOCACHE`).
/// - Linux: what the system keeps of the file is dropped (`posix_fadvise(POSIX_FADV_DONTNEED)`).
///
/// All of it is as good as the system makes it: a network share may answer from the memory of its
/// server, and a drive from its own. `path` is the native path (on Windows the extended-length form).
pub fn open_uncached(path: &Path) -> io::Result<Uncached> {
    let file = imp::open(path)?;
    let length = file.metadata()?.len();
    // A small file gets a small buffer: ten thousand of them are read back one after the other.
    let block = usize::try_from(length).map_or(BLOCK, |length| {
        length.clamp(1, BLOCK).next_multiple_of(SECTOR)
    });
    let buffer = vec![0; block + SECTOR];
    let start = buffer.as_ptr().align_offset(SECTOR);
    Ok(Uncached {
        file,
        path: path.to_path_buf(),
        plain: false,
        length,
        read: 0,
        // Never more than a sector for bytes; a block has no room behind it otherwise.
        start: if start < SECTOR { start } else { 0 },
        buffer,
        block,
        at: 0,
        end: 0,
    })
}

impl Read for Uncached {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        // Nothing is read from behind the end: such a read would begin inside a sector, which
        // Windows refuses.
        if self.at == self.end && self.read < self.length {
            let got = self.block()?;
            self.read += got as u64;
            (self.at, self.end) = (self.start, self.start + got);
        }
        let some = into.len().min(self.end - self.at);
        into[..some].copy_from_slice(&self.buffer[self.at..self.at + some]);
        self.at += some;
        Ok(some)
    }
}

impl Uncached {
    /// Reads the next block of the file. Where the system does not take the block as it is (a disk
    /// with larger sectors, a share that gave less than was asked for), the rest is read as of any
    /// file.
    fn block(&mut self) -> io::Result<usize> {
        let block = &mut self.buffer[self.start..self.start + self.block];
        match self.file.read(block) {
            Err(error) if error.kind() == io::ErrorKind::InvalidInput && !self.plain => {
                self.plain = true;
                self.file = crate::open_regular_file(&self.path)?;
                self.file.seek(SeekFrom::Start(self.read))?;
                self.file.read(block)
            }
            got => got,
        }
    }
}

#[cfg(windows)]
mod imp {
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::Path;

    use windows::Win32::Storage::FileSystem::{FILE_FLAG_NO_BUFFERING, FILE_FLAG_SEQUENTIAL_SCAN};

    pub(super) fn open(path: &Path) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_NO_BUFFERING.0 | FILE_FLAG_SEQUENTIAL_SCAN.0)
            .open(path)
            .or_else(|_| File::open(path))
    }
}

#[cfg(target_os = "macos")]
mod imp {
    #![allow(unsafe_code, reason = "mmap and msync FFI")]

    use std::fs::File;
    use std::io;
    use std::os::fd::AsRawFd;
    use std::path::Path;

    pub(super) fn open(path: &Path) -> io::Result<File> {
        let file = crate::open_regular_file(path)?;
        forget(&file);
        // Best effort, as all of this: a file system without it reads as ever.
        let _ = rustix::fs::fcntl_nocache(&file, true);
        Ok(file)
    }

    /// Drops what the system keeps of `file` in memory.
    fn forget(file: &File) {
        let Some(length) = file
            .metadata()
            .ok()
            .and_then(|now| usize::try_from(now.len()).ok())
            .filter(|&length| length > 0)
        else {
            return;
        };
        // SAFETY: a new mapping, at a place the system chooses, of an open file; nothing ever reads
        // through it.
        let mapped = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                length,
                libc::PROT_READ,
                libc::MAP_SHARED,
                file.as_raw_fd(),
                0,
            )
        };
        if mapped == libc::MAP_FAILED {
            return;
        }
        // SAFETY: the whole of the mapping just made. A refusal changes nothing.
        let _ = unsafe { libc::msync(mapped, length, libc::MS_INVALIDATE) };
        // SAFETY: the whole of the mapping just made, which nothing uses any more.
        let _ = unsafe { libc::munmap(mapped, length) };
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use std::fs::File;
    use std::io;
    use std::path::Path;

    use rustix::fs::{Advice, fadvise};

    pub(super) fn open(path: &Path) -> io::Result<File> {
        let file = crate::open_regular_file(path)?;
        // Best effort: a file system without it reads as ever.
        let _ = fadvise(&file, 0, None, Advice::DontNeed);
        Ok(file)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::{BLOCK, SECTOR, open_uncached};

    /// `length` bytes, no two sectors of them alike.
    fn bytes(length: usize) -> Vec<u8> {
        (0..length)
            .map(|i| u8::try_from((i ^ (i >> 8) ^ (i >> 16)) & 0xff).unwrap())
            .collect()
    }

    #[test]
    fn an_uncached_reader_gives_every_byte() {
        let folder = tempfile::tempdir().unwrap();
        let sizes = [
            0,
            1,
            SECTOR - 1,
            SECTOR,
            SECTOR + 1,
            BLOCK,
            BLOCK + 1,
            3 * BLOCK + 1,
        ];
        for size in sizes {
            let path = folder.path().join(format!("{size}.bin"));
            let content = bytes(size);
            std::fs::write(&path, &content).unwrap();
            crate::sync_file(&std::fs::OpenOptions::new().write(true).open(&path).unwrap())
                .unwrap();
            let mut read = Vec::new();
            open_uncached(&path)
                .unwrap()
                .read_to_end(&mut read)
                .unwrap();
            assert_eq!(read.len(), size);
            assert!(read == content, "{size} bytes read back otherwise");
        }
    }

    #[test]
    fn the_buffer_is_no_larger_than_the_file_needs() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.bin");
        for (size, block) in [
            (0, SECTOR),
            (1, SECTOR),
            (SECTOR, SECTOR),
            (SECTOR + 1, 2 * SECTOR),
            (BLOCK - 1, BLOCK),
            (2 * BLOCK, BLOCK),
        ] {
            std::fs::write(&path, bytes(size)).unwrap();
            let file = open_uncached(&path).unwrap();
            assert_eq!(
                (file.block, file.buffer.len()),
                (block, block + SECTOR),
                "{size}"
            );
        }
    }

    #[test]
    fn small_reads_lose_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.bin");
        let content = bytes(2 * BLOCK + 77);
        std::fs::write(&path, &content).unwrap();
        let mut reader = open_uncached(&path).unwrap();
        let mut read = Vec::new();
        let mut some = [0; 1000];
        loop {
            let got = reader.read(&mut some).unwrap();
            if got == 0 {
                break;
            }
            read.extend_from_slice(&some[..got]);
        }
        assert_eq!(read.len(), content.len());
        assert!(read == content);
        assert_eq!(reader.read(&mut some).unwrap(), 0, "the end stays the end");
    }

    #[test]
    fn what_is_not_there_is_not_found() {
        let folder = tempfile::tempdir().unwrap();
        let error = open_uncached(&folder.path().join("none")).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    }
}
