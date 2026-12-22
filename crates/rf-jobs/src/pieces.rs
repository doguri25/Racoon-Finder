//! A file that is made as several of one size, so that it fits where a large one does not: on a
//! disc, in a mail, on a FAT disk.
//!
//! An archive goes back in what it has written, to say how large an item was, and to put its head in
//! front at the end. So the pieces are written, read and gone back in as one file. Few of them are
//! open at a time: there can be more than a program may open.

use std::fmt;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use rf_core::Result;
use rf_vfs::{MakeMode, MakeStream};

/// How many pieces are open at a time: the one being written, the first, and some around them.
const OPEN: usize = 6;

/// Opens the piece of the number given, from 0.
type Opener = Box<dyn FnMut(usize, MakeMode) -> Result<Box<dyn MakeStream>> + Send>;

/// Several files that are written as one.
pub struct Pieces {
    open: Opener,
    /// How large each is but the last. `None` for one file, whatever its size.
    size: Option<u64>,
    /// The open ones, the one used last at the end.
    held: Vec<Held>,
    /// How many there are, open or not.
    made: usize,
    at: u64,
    end: u64,
    count: PieceCount,
}

/// How many pieces hold what is written, the first of them even if nothing is. It can be asked when
/// the [`Pieces`] have gone into an archive. There can be more files than that when the end was cut
/// off: those are the caller's to delete.
#[derive(Clone, Debug)]
pub struct PieceCount(Arc<AtomicUsize>);

impl PieceCount {
    pub fn get(&self) -> usize {
        self.0.load(Ordering::Relaxed)
    }
}

struct Held {
    number: usize,
    file: Box<dyn MakeStream>,
    /// Where the file stands.
    at: u64,
}

impl fmt::Debug for Pieces {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pieces")
            .field("size", &self.size)
            .field("made", &self.made)
            .field("end", &self.end)
            .finish_non_exhaustive()
    }
}

/// An error of a file as one of a stream. What it was is kept for the ones that say more than a
/// kind: a full disk.
fn plain(error: rf_core::Error) -> io::Error {
    match error {
        rf_core::Error::Io { source, .. } => source,
        other => io::Error::other(other.to_string()),
    }
}

impl Pieces {
    /// A new file of pieces of `size` bytes, or of one piece. `open` is asked for each piece in
    /// turn, and again for one that is gone back to.
    pub fn new(open: Opener, size: Option<u64>) -> Pieces {
        Pieces {
            open,
            size: size.filter(|&size| size > 0),
            held: Vec::new(),
            made: 0,
            at: 0,
            end: 0,
            count: PieceCount(Arc::new(AtomicUsize::new(1))),
        }
    }

    pub fn count(&self) -> PieceCount {
        self.count.clone()
    }

    fn ends_at(&mut self, end: u64) {
        self.end = end;
        let count = self.size.map_or(1, |size| end.div_ceil(size).max(1));
        let count = usize::try_from(count).unwrap_or(usize::MAX);
        self.count.0.store(count, Ordering::Relaxed);
    }

    /// How many files were made.
    pub fn made(&self) -> usize {
        self.made
    }

    /// The piece at `at`, standing there, and how many bytes it has room for from there.
    fn piece(&mut self) -> io::Result<(&mut Held, u64)> {
        let (number, within, room) = match self.size {
            None => (0, self.at, u64::MAX),
            Some(size) => {
                let number = usize::try_from(self.at / size).map_err(io::Error::other)?;
                (number, self.at % size, size - self.at % size)
            }
        };
        let mut held = match self.held.iter().position(|held| held.number == number) {
            Some(at) => self.held.remove(at),
            None => self.open(number)?,
        };
        if held.at != within {
            held.file.seek(SeekFrom::Start(within))?;
            held.at = within;
        }
        self.held.push(held);
        Ok((self.held.last_mut().expect("just put there"), room))
    }

    fn open(&mut self, number: usize) -> io::Result<Held> {
        if self.held.len() >= OPEN {
            self.held.remove(0).file.finish().map_err(plain)?;
        }
        let mode = if number < self.made {
            MakeMode::Again
        } else {
            MakeMode::New
        };
        let file = (self.open)(number, mode).map_err(plain)?;
        self.made = self.made.max(number + 1);
        Ok(Held {
            number,
            file,
            at: 0,
        })
    }

    fn put(&mut self, buf: &[u8]) -> io::Result<usize> {
        let (held, room) = self.piece()?;
        let len = usize::try_from(room).map_or(buf.len(), |room| buf.len().min(room));
        let len = held.file.write(&buf[..len])?;
        held.at += len as u64;
        self.at += len as u64;
        self.ends_at(self.end.max(self.at));
        Ok(len)
    }
}

impl Read for Pieces {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.end.saturating_sub(self.at);
        if left == 0 || buf.is_empty() {
            return Ok(0);
        }
        let (held, room) = self.piece()?;
        let len = usize::try_from(room.min(left)).map_or(buf.len(), |most| buf.len().min(most));
        let len = held.file.read(&mut buf[..len])?;
        held.at += len as u64;
        self.at += len as u64;
        Ok(len)
    }
}

impl Write for Pieces {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        // A 7z begins after its head, which it writes at the end. Every piece in front is there
        // and full, whatever is left out.
        let to = self.at;
        while self.end < to {
            const ZEROS: [u8; 512] = [0; 512];
            self.at = self.end;
            let len = usize::try_from(to - self.end).map_or(ZEROS.len(), |len| len.min(512));
            self.put(&ZEROS[..len])?;
        }
        self.at = to;
        self.put(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.held.iter_mut().try_for_each(|held| held.file.flush())
    }
}

impl Seek for Pieces {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(by) => self.end.checked_add_signed(by),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
        };
        self.at = at.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}

impl MakeStream for Pieces {
    /// The pieces behind the end stay as they are: see [`PieceCount`].
    fn cut(&mut self) -> io::Result<()> {
        if self.at < self.end {
            let (held, _) = self.piece()?;
            held.file.cut()?;
            self.ends_at(self.at);
        }
        Ok(())
    }

    fn finish(mut self: Box<Self>) -> Result<()> {
        if self.made == 0 {
            self.held.push(Held {
                number: 0,
                file: (self.open)(0, MakeMode::New)?,
                at: 0,
            });
        }
        self.held
            .into_iter()
            .try_for_each(|held| held.file.finish())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use rf_core::VPath;
    use rf_vfs::{LocalProvider, Provider};

    use super::*;

    struct Bench {
        dir: tempfile::TempDir,
        /// How each piece was opened.
        opened: Arc<Mutex<Vec<(usize, MakeMode)>>>,
    }

    impl Bench {
        fn new() -> Bench {
            Bench {
                dir: tempfile::tempdir().expect("a folder"),
                opened: Arc::default(),
            }
        }

        fn pieces(&self, size: Option<u64>) -> Pieces {
            let dir = VPath::local(self.dir.path()).expect("a path");
            let opened = Arc::clone(&self.opened);
            let open = move |number: usize, mode| {
                opened.lock().expect("held").push((number, mode));
                let path = dir.join(number.to_string()).expect("a name");
                LocalProvider::new().open_make(&path, mode)
            };
            Pieces::new(Box::new(open), size)
        }

        fn read(&self, number: usize) -> Vec<u8> {
            std::fs::read(self.dir.path().join(number.to_string())).expect("there")
        }
    }

    #[test]
    fn pieces_are_one_file() {
        let bench = Bench::new();
        let mut pieces = bench.pieces(Some(10));
        let bytes: Vec<u8> = (0..95).collect();
        pieces.write_all(&bytes).expect("written");
        assert_eq!((pieces.count().get(), pieces.made()), (10, 10));
        // Over the border of two pieces, in front of all that are open.
        pieces.seek(SeekFrom::Start(8)).expect("there");
        pieces.write_all(b"abcd").expect("written");
        assert_eq!(pieces.stream_position().expect("known"), 12);
        pieces.seek(SeekFrom::End(-90)).expect("there");
        let mut read = Vec::new();
        pieces.read_to_end(&mut read).expect("read");
        assert_eq!(&read[..8], [5, 6, 7, b'a', b'b', b'c', b'd', 12]);
        assert_eq!(read[8..], bytes[13..]);
        // Goes on where it ended.
        pieces.write_all(b"end").expect("written");
        Box::new(pieces).finish().expect("on the disk");

        assert_eq!(bench.read(0), [0, 1, 2, 3, 4, 5, 6, 7, b'a', b'b']);
        assert_eq!(bench.read(1)[..3], [b'c', b'd', 12]);
        assert_eq!(bench.read(9), [90, 91, 92, 93, 94, b'e', b'n', b'd']);
        let opened = bench.opened.lock().expect("held");
        let new = opened.iter().filter(|(_, mode)| *mode == MakeMode::New);
        assert!(new.map(|(number, _)| *number).eq(0..10), "{opened:?}");
    }

    #[test]
    fn what_is_left_out_is_empty() {
        let bench = Bench::new();
        let mut pieces = bench.pieces(Some(10));
        pieces.seek(SeekFrom::Start(32)).expect("there");
        pieces.write_all(b"body").expect("written");
        pieces.seek(SeekFrom::Start(0)).expect("there");
        pieces.write_all(b"head").expect("written");
        assert_eq!(pieces.count().get(), 4);
        Box::new(pieces).finish().expect("on the disk");
        assert_eq!(bench.read(0), b"head\0\0\0\0\0\0");
        assert_eq!(bench.read(2), [0; 10]);
        assert_eq!(bench.read(3), b"\0\0body");
    }

    #[test]
    fn a_cut_leaves_pieces_to_delete() {
        let bench = Bench::new();
        let mut pieces = bench.pieces(Some(10));
        pieces.write_all(&[1; 35]).expect("written");
        pieces.seek(SeekFrom::Start(12)).expect("there");
        pieces.cut().expect("cut");
        assert_eq!((pieces.count().get(), pieces.made()), (2, 4));
        let mut byte = [0];
        assert_eq!(pieces.read(&mut byte).expect("the end"), 0);
        // What comes later goes over what was cut off.
        pieces.write_all(&[2; 10]).expect("written");
        assert_eq!((pieces.count().get(), pieces.made()), (3, 4));
        Box::new(pieces).finish().expect("on the disk");
        assert_eq!(bench.read(1), [1, 1, 2, 2, 2, 2, 2, 2, 2, 2]);
        assert_eq!(bench.read(2)[..2], [2, 2]);
    }

    #[test]
    fn one_file_is_one_piece() {
        let bench = Bench::new();
        let mut pieces = bench.pieces(None);
        pieces.write_all(&[7; 1000]).expect("written");
        assert_eq!(pieces.count().get(), 1);
        Box::new(pieces).finish().expect("on the disk");
        assert_eq!(bench.read(0), [7; 1000]);
        // An empty one is there too.
        let bench = Bench::new();
        Box::new(bench.pieces(Some(5))).finish().expect("made");
        assert_eq!(bench.read(0), b"");
    }

    #[test]
    fn a_piece_that_is_there_is_never_written_over() {
        let bench = Bench::new();
        std::fs::write(bench.dir.path().join("1"), b"mine").expect("written");
        let mut pieces = bench.pieces(Some(10));
        let error = pieces.write_all(&[1; 15]).expect_err("taken");
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(bench.read(1), b"mine");
    }
}
