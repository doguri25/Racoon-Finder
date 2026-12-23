//! Reading one item: what a format gives, held to what its list says.

use std::fmt;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::Arc;

use rf_core::ArchiveProblem;
use rf_vfs::{CancelToken, MakeStream, Packing, Password, ReadStream};

use crate::pass::{Run, Way};
use crate::source::Spool;
use crate::write::Anew;

/// The items of an archive that is open: each format has one.
pub(crate) trait Backend: Send + Sync + fmt::Debug {
    /// The bytes of the item `at` of the list, from its first. `passwords` are the ones given for
    /// this archive, the likeliest first.
    ///
    /// A locked item is [`ArchiveProblem::PasswordNeeded`] without any, and
    /// [`ArchiveProblem::PasswordWrong`] when none of them is right.
    fn open(&self, at: usize, passwords: &[Password]) -> io::Result<Box<dyn Read + Send>>;

    /// Where the item `at` is: by itself, or in a run with others.
    fn way(&self, at: usize) -> Way {
        let _ = at;
        Way::Alone
    }

    /// Starts to go through the run `run`, in front of its first item.
    fn start(&self, run: usize, passwords: &[Password]) -> io::Result<Box<dyn Run>> {
        let _ = (run, passwords);
        Err(io::ErrorKind::Unsupported.into())
    }

    /// Whether [`repack`](Self::repack) can be asked for.
    fn repacks(&self) -> bool {
        false
    }

    /// Makes the archive again in `into` as `anew` says, up to where new items go.
    fn repack(
        &self,
        into: Box<dyn MakeStream>,
        anew: &mut Anew<'_>,
    ) -> io::Result<Box<dyn Packing>> {
        let _ = (into, anew);
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// A reader that ends with an error when it is cancelled.
pub(crate) struct Stoppable<R>(pub(crate) R, pub(crate) CancelToken);

impl<R: Read> Read for Stoppable<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.1.is_cancelled() {
            // Not `Interrupted`: a copy tries that again.
            return Err(io::Error::other("cancelled"));
        }
        self.0.read(buf)
    }
}

impl<R: Seek> Seek for Stoppable<R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.0.seek(to)
    }
}

/// How much can come out of a file that does not say how much it holds, whatever its size.
const LARGE: u64 = 10 << 30;
/// How many times its size can come out of it past that.
const TIMES: u64 = 1000;

/// The bytes that come out of a file that is packed as a whole, which nothing says the number of. It
/// fails as [`ArchiveProblem::Swells`] past what a file somebody packed holds.
pub(crate) struct Bounded<R> {
    from: R,
    left: u64,
}

impl<R> Bounded<R> {
    /// The bytes `from` gives, which come out of `packed` bytes.
    pub(crate) fn new(from: R, packed: u64) -> Bounded<R> {
        Bounded {
            from,
            left: packed.saturating_mul(TIMES).max(LARGE),
        }
    }
}

impl<R: Read> Read for Bounded<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.from.read(buf)?;
        let left = self.left.checked_sub(u64::try_from(read).unwrap_or(0));
        self.left = left.ok_or(ArchiveProblem::Swells)?;
        Ok(read)
    }
}

/// What `open` gives for the first of `passwords` that is right. Without any it is
/// [`ArchiveProblem::PasswordNeeded`], and [`ArchiveProblem::PasswordWrong`] when none is.
pub(crate) fn unlocked<P, T>(
    passwords: impl IntoIterator<Item = P>,
    mut open: impl FnMut(P) -> io::Result<T>,
) -> io::Result<T> {
    let mut problem = ArchiveProblem::PasswordNeeded;
    for password in passwords {
        match open(password) {
            Err(error) if ArchiveProblem::of(&error) == Some(ArchiveProblem::PasswordWrong) => {
                problem = ArchiveProblem::PasswordWrong;
            }
            opened => return opened,
        }
    }
    Err(problem.into())
}

/// An error of a decoder, as what it tells of the archive. An error of the file it reads (the
/// drive is gone, the archive changed) stays what it is.
pub(crate) fn damaged(error: io::Error) -> io::Error {
    let of_the_file = ArchiveProblem::of(&error).is_some()
        || error.raw_os_error().is_some()
        || matches!(
            error.kind(),
            io::ErrorKind::Unsupported | io::ErrorKind::Interrupted | io::ErrorKind::OutOfMemory
        );
    if of_the_file {
        error
    } else {
        ArchiveProblem::Damaged.into()
    }
}

/// Opens an item again, from its first byte.
pub(crate) type Reopen = Arc<dyn Fn() -> io::Result<Box<dyn Read + Send>> + Send + Sync>;

/// An item as a file: it gives as many bytes as the list says, or fails.
///
/// A packed item reads one way. Going back starts it over, and going back once more keeps the
/// whole item in a [`Spool`]: a look at its start and then the reading costs little, and a reader
/// that jumps about unpacks it twice at most.
pub(crate) struct ItemStream {
    reopen: Reopen,
    size: u64,
    /// Where the reader of this stream is.
    at: u64,
    from: From,
    restarted: bool,
    temp: PathBuf,
    /// Ends it: what lies far on takes long to come to.
    cancel: CancelToken,
}

enum From {
    Start,
    /// The reader, and how much it has given.
    Packed(Box<dyn Read + Send>, u64),
    Kept(Spool),
}

impl ItemStream {
    pub(crate) fn open(
        reopen: Reopen,
        size: u64,
        temp: PathBuf,
        cancel: CancelToken,
    ) -> io::Result<ItemStream> {
        // Now, so that a wrong password fails the open and not the first read.
        let packed = reopen()?;
        let mut stream = ItemStream {
            reopen,
            size,
            at: 0,
            from: From::Packed(packed, 0),
            restarted: false,
            temp,
            cancel,
        };
        if size == 0 {
            stream.check_end()?;
        }
        Ok(stream)
    }

    /// Reads on from the packed bytes, up to the size the list says. The read that gives the last
    /// of them has checked that nothing follows, and with it the sum of the item: a reader that
    /// stops there has a whole item.
    fn read_packed(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.is_cancelled() {
            return Err(io::Error::other("cancelled"));
        }
        let From::Packed(packed, given) = &mut self.from else {
            return Ok(0);
        };
        let left = self.size - *given;
        let want = usize::try_from(left).map_or(buf.len(), |left| left.min(buf.len()));
        if want == 0 {
            return Ok(0);
        }
        let read = loop {
            match packed.read(&mut buf[..want]) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                read => break read.map_err(damaged)?,
            }
        };
        if read == 0 {
            // Less than the list says.
            return Err(ArchiveProblem::Damaged.into());
        }
        *given += u64::try_from(read).unwrap_or(0);
        if *given == self.size {
            self.check_end()?;
        }
        Ok(read)
    }

    /// Fails when more follows than the list says, or when the sum of the item is wrong.
    fn check_end(&mut self) -> io::Result<()> {
        let From::Packed(packed, _) = &mut self.from else {
            return Ok(());
        };
        loop {
            match packed.read(&mut [0; 1]) {
                Ok(0) => return Ok(()),
                Ok(_) => return Err(ArchiveProblem::Swells.into()),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(damaged(error)),
            }
        }
    }

    /// Brings the packed bytes to `self.at`.
    fn catch_up(&mut self) -> io::Result<()> {
        let back = match &self.from {
            From::Start => true,
            From::Packed(_, given) => *given > self.at,
            From::Kept(_) => return Ok(()),
        };
        if back {
            let again = matches!(self.from, From::Packed(..));
            if again && self.restarted {
                self.from = From::Start;
                let whole = Checked((self.reopen)()?, self.size);
                let mut whole = Stoppable(whole, self.cancel.clone());
                self.from = From::Kept(Spool::fill(&mut whole, &self.temp)?);
                return Ok(());
            }
            self.restarted |= again;
            self.from = From::Start;
            self.from = From::Packed((self.reopen)()?, 0);
        }
        let mut skipped = [0; 16 << 10];
        while let From::Packed(_, given) = &self.from {
            let left = self.at - *given;
            if left == 0 {
                break;
            }
            let want = usize::try_from(left).map_or(skipped.len(), |left| left.min(skipped.len()));
            self.read_packed(&mut skipped[..want])?;
        }
        Ok(())
    }
}

/// An item's bytes, held to its size, for a copy of all of them.
struct Checked(Box<dyn Read + Send>, u64);

impl Read for Checked {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.0.read(buf).map_err(damaged)?;
        let left = u64::try_from(read)
            .ok()
            .and_then(|read| self.1.checked_sub(read));
        match left {
            None => Err(ArchiveProblem::Swells.into()),
            Some(left) if read == 0 && left > 0 && !buf.is_empty() => {
                Err(ArchiveProblem::Damaged.into())
            }
            Some(left) => {
                self.1 = left;
                Ok(read)
            }
        }
    }
}

impl fmt::Debug for ItemStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ItemStream")
            .field("size", &self.size)
            .field("at", &self.at)
            .finish_non_exhaustive()
    }
}

impl Read for ItemStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.at >= self.size {
            return Ok(0);
        }
        self.catch_up()?;
        let read = match &self.from {
            From::Kept(spool) => spool.read_at(self.at, buf)?,
            From::Start | From::Packed(..) => self.read_packed(buf)?,
        };
        self.at += u64::try_from(read).unwrap_or(0);
        Ok(read)
    }
}

impl Seek for ItemStream {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let to = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
            SeekFrom::End(by) => self.size.checked_add_signed(by),
        };
        self.at = to.ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        Ok(self.at)
    }
}

impl ReadStream for ItemStream {}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// A stream of `bytes` that the list says are `size` long, and how often it was opened.
    fn stream(bytes: &'static [u8], size: u64) -> (io::Result<ItemStream>, Arc<AtomicUsize>) {
        let opened = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&opened);
        let reopen: Reopen = Arc::new(move || {
            count.fetch_add(1, Ordering::Relaxed);
            Ok(Box::new(bytes))
        });
        let cancel = CancelToken::new();
        (
            ItemStream::open(reopen, size, std::env::temp_dir(), cancel),
            opened,
        )
    }

    /// Bytes without an end, which `cancel` is cancelled in the midst of.
    struct Endless(CancelToken, u32);

    impl Read for Endless {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.1 += 1;
            assert!(self.1 <= 20, "it goes on");
            if self.1 == 20 {
                self.0.cancel();
            }
            Ok(buf.len())
        }
    }

    #[test]
    fn a_long_way_ends_when_it_is_cancelled() {
        let far = SeekFrom::Start(1 << 40);
        // On the way to what lies far on, and while the whole of it is kept.
        for steps_back in [0, 2] {
            let cancel = CancelToken::new();
            let of = cancel.clone();
            let reopen: Reopen = Arc::new(move || Ok(Box::new(Endless(of.clone(), 0))));
            let mut stream =
                ItemStream::open(reopen, 1 << 41, std::env::temp_dir(), cancel).expect("open");
            for _ in 0..steps_back {
                stream.read_exact(&mut [0; 4]).expect("read");
                stream.rewind().expect("sought");
            }
            if steps_back == 0 {
                stream.seek(far).expect("sought");
            }
            let error = stream.read(&mut [0; 4]).expect_err("stopped");
            assert_eq!(ArchiveProblem::of(&error), None, "{error}");
        }
    }

    #[test]
    fn it_goes_back_and_forth() {
        let (stream, opened) = stream(b"0123456789", 10);
        let mut stream = stream.expect("open");
        assert_eq!(stream.seek(SeekFrom::End(0)).expect("sought"), 10);
        assert_eq!(stream.read(&mut [0; 4]).expect("the end"), 0);
        stream.rewind().expect("sought");
        let mut four = [0; 4];
        stream.read_exact(&mut four).expect("read");
        assert_eq!((&four, opened.load(Ordering::Relaxed)), (b"0123", 1));
        for (at, expected, opens) in [(1, b"1234", 2), (6, b"6789", 2), (0, b"0123", 3)] {
            stream.seek(SeekFrom::Start(at)).expect("sought");
            stream.read_exact(&mut four).expect("read");
            assert_eq!(&four, expected);
            assert_eq!(opened.load(Ordering::Relaxed), opens, "at {at}");
        }
        // Kept by now: it goes anywhere without unpacking again.
        for at in [5, 2, 6, 0] {
            stream.seek(SeekFrom::Start(at)).expect("sought");
            stream.read_exact(&mut four).expect("read");
            assert_eq!(u64::from(four[0] - b'0'), at);
        }
        assert_eq!(opened.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn what_does_not_say_its_size_has_a_limit() {
        let mut bounded = Bounded {
            from: io::repeat(0).take(20),
            left: 16,
        };
        bounded.read_exact(&mut [0; 16]).expect("read");
        let error = bounded.read(&mut [0; 1]).expect_err("too much");
        assert_eq!(ArchiveProblem::of(&error), Some(ArchiveProblem::Swells));
        assert_eq!(Bounded::new(io::empty(), 5).left, 10 << 30);
        assert_eq!(Bounded::new(io::empty(), 1 << 30).left, 1000 << 30);
    }

    #[test]
    fn it_is_as_long_as_the_list_says() {
        let problem = |bytes, size| {
            let error = match stream(bytes, size).0 {
                Ok(mut stream) => stream.read_to_end(&mut Vec::new()).expect_err("refused"),
                Err(error) => error,
            };
            ArchiveProblem::of(&error)
        };
        assert_eq!(problem(b"0123", 3), Some(ArchiveProblem::Swells));
        assert_eq!(problem(b"0123", 0), Some(ArchiveProblem::Swells));
        assert_eq!(problem(b"0123", 5), Some(ArchiveProblem::Damaged));
        // A reader that takes exactly the bytes it was told of hears of it as well.
        let mut stream = stream(b"0123", 3).0.expect("open");
        assert!(stream.read_exact(&mut [0; 3]).is_err());
    }
}
