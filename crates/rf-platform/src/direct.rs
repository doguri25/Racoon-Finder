//! Reading and writing an open file on its disk itself, and not through the memory the system keeps of
//! files (XFER-03). What is copied through that memory is copied twice more than it has to be, pushes out
//! what was kept there for other programs, and is on the disk only some time after it was written.

use std::fmt;
use std::fs::File;
use std::io::{self, Seek, SeekFrom};
use std::ops::{Deref, DerefMut};

/// What is read and written so begins at a multiple of this in the file and in memory, and is as long as
/// a multiple of it: the sector of every disk there is, or a multiple of it.
pub(crate) const SECTOR: usize = 4096;

/// Memory for a [`Direct`]: it begins where such a file can be read to and written from.
pub struct Block {
    bytes: Vec<u8>,
    /// Where in `bytes` it begins, and how long it is.
    start: usize,
    size: usize,
}

impl Block {
    /// A block of zeros, `size` bytes long rounded up to whole sectors.
    pub fn new(size: usize) -> Block {
        let size = size.max(1).next_multiple_of(SECTOR);
        let bytes = vec![0; size + SECTOR];
        let start = bytes.as_ptr().align_offset(SECTOR);
        Block {
            bytes,
            // Never more than a sector for bytes; without it the file is read and written as any other.
            start: if start < SECTOR { start } else { 0 },
            size,
        }
    }
}

impl Deref for Block {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.bytes[self.start..self.start + self.size]
    }
}

impl DerefMut for Block {
    fn deref_mut(&mut self) -> &mut [u8] {
        &mut self.bytes[self.start..self.start + self.size]
    }
}

impl fmt::Debug for Block {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Block")
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

/// An open file that is read or written around the memory of the system, one piece after the other.
///
/// It takes only pieces that begin and end at sectors, from memory that does (see [`Block`]). With the
/// first other one, which the end of most files is, and where the system does not take one all the same,
/// it is over: the file is then where the last piece ended, and is read and written on like any file.
#[derive(Debug)]
pub struct Direct {
    around: imp::Around,
    at: u64,
}

impl Direct {
    /// Goes on with `file` from where it is, to write it if `writes` and else to read it.
    ///
    /// - Windows: the file is opened once more, with `FILE_FLAG_NO_BUFFERING`.
    /// - macOS: `F_NOCACHE`.
    /// - Linux: `O_DIRECT`.
    ///
    /// Fails where the file system has no such thing, or the file is not at a multiple of a sector.
    pub fn new(mut file: &File, writes: bool) -> io::Result<Direct> {
        let at = file.stream_position()?;
        if !is_whole(at) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(Direct {
            around: imp::Around::new(file, writes)?,
            at,
        })
    }

    /// Reads the next piece of `file`, the one this was made of. `None` when it is over.
    pub fn read(&mut self, file: &File, into: &mut [u8]) -> io::Result<Option<usize>> {
        if !self.takes(into) {
            return self.leave(file).map(|()| None);
        }
        let got = imp::read_at(self.around.file(file), into, self.at);
        self.went(file, got)
    }

    /// Writes `from` as the next piece of `file`, the one this was made of, and gives how much of it was
    /// written. `None` when it is over, and nothing was written.
    pub fn write(&mut self, file: &File, from: &[u8]) -> io::Result<Option<usize>> {
        if !self.takes(from) {
            return self.leave(file).map(|()| None);
        }
        let written = imp::write_at(self.around.file(file), from, self.at);
        self.went(file, written)
    }

    fn takes(&self, piece: &[u8]) -> bool {
        is_whole(self.at)
            && !piece.is_empty()
            && piece.len().is_multiple_of(SECTOR)
            && piece.as_ptr().addr().is_multiple_of(SECTOR)
    }

    fn went(&mut self, file: &File, went: io::Result<usize>) -> io::Result<Option<usize>> {
        match went {
            Ok(some) => {
                self.at += some as u64;
                Ok(Some(some))
            }
            // A disk with larger sectors, or a file system that says yes and does not.
            Err(error) if is_refusal(&error) => self.leave(file).map(|()| None),
            Err(error) => Err(error),
        }
    }

    /// Leaves `file` where the last piece ended, to be read and written like any file.
    pub fn leave(&self, mut file: &File) -> io::Result<()> {
        self.around.leave(file)?;
        file.seek(SeekFrom::Start(self.at)).map(drop)
    }
}

fn is_whole(at: u64) -> bool {
    at.is_multiple_of(SECTOR as u64)
}

/// Whether `error` says that the file cannot be read or written so, and not that it went wrong.
fn is_refusal(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
    )
}

#[cfg(windows)]
mod imp {
    #![allow(unsafe_code, reason = "ReOpenFile FFI")]

    use std::fs::File;
    use std::io;
    use std::os::windows::fs::FileExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle};

    use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, HANDLE};
    use windows::Win32::Storage::FileSystem::{
        FILE_FLAG_NO_BUFFERING, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, ReOpenFile,
    };

    /// The same file, opened once more to go around the cache.
    #[derive(Debug)]
    pub(super) struct Around(File);

    impl Around {
        pub(super) fn new(file: &File, writes: bool) -> io::Result<Around> {
            let access = if writes { GENERIC_WRITE } else { GENERIC_READ };
            let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
            // SAFETY: an open file, which stays open for the call.
            let again = unsafe {
                ReOpenFile(
                    HANDLE(file.as_raw_handle()),
                    access.0,
                    share,
                    FILE_FLAG_NO_BUFFERING,
                )
            }?;
            // SAFETY: a file that was just opened, and that nothing else closes.
            Ok(Around(unsafe { File::from_raw_handle(again.0) }))
        }

        pub(super) fn file<'a>(&'a self, _file: &'a File) -> &'a File {
            &self.0
        }

        #[expect(
            clippy::unused_self,
            clippy::unnecessary_wraps,
            reason = "as on the other systems"
        )]
        pub(super) fn leave(&self, _file: &File) -> io::Result<()> {
            Ok(())
        }
    }

    pub(super) fn read_at(file: &File, into: &mut [u8], at: u64) -> io::Result<usize> {
        file.seek_read(into, at)
    }

    pub(super) fn write_at(file: &File, from: &[u8], at: u64) -> io::Result<usize> {
        file.seek_write(from, at)
    }
}

#[cfg(unix)]
mod imp {
    use std::fs::File;
    use std::io;
    use std::os::unix::fs::FileExt;

    /// The file itself, which is told to go around the cache.
    #[derive(Debug)]
    pub(super) struct Around;

    impl Around {
        pub(super) fn new(file: &File, _writes: bool) -> io::Result<Around> {
            go_around(file, true)?;
            Ok(Around)
        }

        #[expect(clippy::unused_self, reason = "on Windows it is another handle")]
        pub(super) fn file<'a>(&'a self, file: &'a File) -> &'a File {
            file
        }

        #[expect(clippy::unused_self, reason = "on Windows it is another handle")]
        pub(super) fn leave(&self, file: &File) -> io::Result<()> {
            go_around(file, false)
        }
    }

    #[cfg(target_os = "macos")]
    fn go_around(file: &File, around: bool) -> io::Result<()> {
        Ok(rustix::fs::fcntl_nocache(file, around)?)
    }

    #[cfg(not(target_os = "macos"))]
    fn go_around(file: &File, around: bool) -> io::Result<()> {
        use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};

        let mut flags = fcntl_getfl(file)?;
        flags.set(OFlags::DIRECT, around);
        Ok(fcntl_setfl(file, flags)?)
    }

    pub(super) fn read_at(file: &File, into: &mut [u8], at: u64) -> io::Result<usize> {
        file.read_at(into, at)
    }

    pub(super) fn write_at(file: &File, from: &[u8], at: u64) -> io::Result<usize> {
        file.write_at(from, at)
    }
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::io::{Read, Seek, SeekFrom, Write};

    use super::{Block, Direct, SECTOR};

    /// `length` bytes, no two sectors of them alike.
    fn bytes(length: usize) -> Vec<u8> {
        (0..length)
            .map(|i| u8::try_from((i ^ (i >> 8) ^ (i >> 16)) & 0xff).unwrap())
            .collect()
    }

    /// The sizes at which something could go wrong with blocks of `block` bytes.
    fn sizes(block: usize) -> [usize; 9] {
        [
            0,
            1,
            SECTOR - 1,
            SECTOR,
            SECTOR + 1,
            block - 1,
            block,
            block + 1,
            3 * block + 77,
        ]
    }

    /// Reads all of `file`, around the cache as long as it goes.
    fn read_all(mut file: &File, block: usize) -> Vec<u8> {
        let mut direct = Direct::new(file, false).ok();
        let mut block = Block::new(block);
        let mut all = Vec::new();
        loop {
            let around = match &mut direct {
                Some(direct) => direct.read(file, &mut block).unwrap(),
                None => None,
            };
            let got = around.unwrap_or_else(|| {
                direct = None;
                file.read(&mut block).unwrap()
            });
            if got == 0 {
                return all;
            }
            all.extend_from_slice(&block[..got]);
        }
    }

    /// Writes `content` to `file`, around the cache as long as it goes.
    fn write_all(mut file: &File, content: &[u8], block: usize) {
        let mut direct = Direct::new(file, true).ok();
        let mut block = Block::new(block);
        for piece in content.chunks(block.len()) {
            block[..piece.len()].copy_from_slice(piece);
            let mut left = &block[..piece.len()];
            while !left.is_empty() {
                let around = match &mut direct {
                    Some(direct) => direct.write(file, left).unwrap(),
                    None => None,
                };
                let written = around.unwrap_or_else(|| {
                    direct = None;
                    file.write(left).unwrap()
                });
                left = &left[written..];
            }
        }
    }

    #[test]
    fn a_direct_file_loses_nothing() {
        const BLOCK: usize = 4 * SECTOR;
        let folder = tempfile::tempdir().unwrap();
        for size in sizes(BLOCK) {
            let path = folder.path().join(format!("{size}.bin"));
            let content = bytes(size);
            let file = File::create_new(&path).unwrap();
            write_all(&file, &content, BLOCK);
            drop(file);
            assert!(std::fs::read(&path).unwrap() == content, "written: {size}");
            assert!(
                read_all(&File::open(&path).unwrap(), BLOCK) == content,
                "read: {size}"
            );
        }
    }

    /// The file is gone on with from where it is, and refused where no sector begins.
    #[test]
    fn it_goes_on_from_where_the_file_is() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.bin");
        let content = bytes(5 * SECTOR + 9);
        std::fs::write(&path, &content[..2 * SECTOR]).unwrap();
        let mut file = File::options().write(true).open(&path).unwrap();
        file.seek(SeekFrom::End(0)).unwrap();
        write_all(&file, &content[2 * SECTOR..], SECTOR);
        drop(file);
        assert!(std::fs::read(&path).unwrap() == content);

        let mut file = File::open(&path).unwrap();
        file.seek(SeekFrom::Start(SECTOR as u64)).unwrap();
        assert!(read_all(&file, 2 * SECTOR) == content[SECTOR..]);
        file.seek(SeekFrom::Start(7)).unwrap();
        Direct::new(&file, false).unwrap_err();
        assert!(read_all(&file, 2 * SECTOR) == content[7..]);
    }

    /// Where it is known to work it does: on the disks of Windows and macOS.
    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn a_disk_takes_whole_sectors() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.bin");
        let mut block = Block::new(2 * SECTOR);
        block.copy_from_slice(&bytes(2 * SECTOR));
        let file = File::create_new(&path).unwrap();
        let mut direct = Direct::new(&file, true).unwrap();
        assert_eq!(direct.write(&file, &block).unwrap(), Some(2 * SECTOR));
        drop((direct, file));
        let file = File::open(&path).unwrap();
        let mut direct = Direct::new(&file, false).unwrap();
        let mut read = Block::new(2 * SECTOR);
        assert_eq!(direct.read(&file, &mut read).unwrap(), Some(2 * SECTOR));
        assert!(read[..] == block[..]);
    }

    #[test]
    fn a_block_is_made_of_whole_sectors() {
        for (asked, size) in [
            (0, SECTOR),
            (1, SECTOR),
            (SECTOR, SECTOR),
            (SECTOR + 1, 2 * SECTOR),
        ] {
            let mut block = Block::new(asked);
            assert_eq!(block.len(), size);
            assert!(block.as_ptr().addr().is_multiple_of(SECTOR));
            block[size - 1] = 1;
            assert_eq!(block[size - 1], 1);
        }
    }
}
