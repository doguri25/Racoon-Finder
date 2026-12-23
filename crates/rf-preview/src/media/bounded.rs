//! A file that is read here and there, so much of it and no more.

use std::io::{self, Read, Seek, SeekFrom};
use std::time::{Duration, Instant};

use rf_vfs::CancelToken;

/// How much is read at once: what comes next is nearly always near.
const PIECE: usize = 16 * 1024;
/// The most that is read at once. Between two readings it is seen whether it may go on, and one of a
/// share that is slow takes its time.
const LARGEST_PIECE: usize = 256 * 1024;

/// How much of a file may be read.
#[derive(Clone, Copy)]
pub(super) struct Limit {
    /// How many bytes, for how long.
    pub(super) most: u64,
    pub(super) latest: Duration,
    /// What lies further on than this is not read.
    pub(super) reach: u64,
}

/// A file of `length` bytes, of which so much is read as `limit` says, until `cancel` is cancelled.
/// Past that every reading fails.
pub(super) struct Bounded<'a, R> {
    from: &'a mut R,
    length: u64,
    /// Where the next byte is read.
    at: u64,
    /// The bytes read last, and where they begin.
    piece: Vec<u8>,
    begins: u64,
    limit: Limit,
    since: Instant,
    cancel: &'a CancelToken,
}

impl<'a, R: Read + Seek> Bounded<'a, R> {
    pub(super) fn new(from: &'a mut R, length: u64, limit: Limit, cancel: &'a CancelToken) -> Self {
        Bounded {
            from,
            length,
            at: 0,
            piece: Vec::new(),
            begins: 0,
            limit,
            since: Instant::now(),
            cancel,
        }
    }

    pub(super) fn length(&self) -> u64 {
        self.length
    }

    /// The first `count` bytes, or fewer when there are no more.
    pub(super) fn first(&mut self, count: usize) -> Vec<u8> {
        self.at = 0;
        let mut first = vec![0; count];
        let mut read = 0;
        while let Ok(more @ 1..) = self.read(&mut first[read..]) {
            read += more;
        }
        first.truncate(read);
        self.at = 0;
        first
    }

    pub(super) fn go_to(&mut self, at: u64) {
        self.at = at;
    }

    pub(super) fn at(&self) -> u64 {
        self.at
    }

    /// The next `count` bytes; `None` when there are not so many, or when they are more than
    /// `most`.
    pub(super) fn next(&mut self, count: u64, most: u64) -> Option<Vec<u8>> {
        if count > most || count > self.length.saturating_sub(self.at) {
            return None;
        }
        let mut bytes = vec![0; usize::try_from(count).ok()?];
        self.read_exact(&mut bytes).ok()?;
        Some(bytes)
    }

    /// Reads into `to` from the file itself.
    fn fetch(&mut self, to: &mut [u8]) -> io::Result<usize> {
        if self.cancel.is_cancelled() || self.since.elapsed() > self.limit.latest {
            return Err(io::Error::other("it took too long"));
        }
        if self.at >= self.limit.reach {
            return Err(io::Error::other("it is too far on"));
        }
        let most = to.len().min(LARGEST_PIECE);
        let to = &mut to[..most];
        self.from.seek(SeekFrom::Start(self.at))?;
        let read = loop {
            match self.from.read(to) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                read => break read?,
            }
        };
        self.limit.most = self
            .limit
            .most
            .checked_sub(u64::try_from(read).unwrap_or(u64::MAX))
            .ok_or_else(|| io::Error::other("it is too much"))?;
        Ok(read)
    }

    /// Those of the bytes at hand that come next.
    fn at_hand(&self) -> &[u8] {
        self.at
            .checked_sub(self.begins)
            .and_then(|from| self.piece.get(usize::try_from(from).ok()?..))
            .unwrap_or_default()
    }
}

impl<R: Read + Seek> Read for Bounded<'_, R> {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        if to.is_empty() || self.at >= self.length {
            return Ok(0);
        }
        let mut read = self.at_hand().len().min(to.len());
        if read > 0 {
            to[..read].copy_from_slice(&self.at_hand()[..read]);
        } else if to.len() >= PIECE {
            read = self.fetch(to)?;
        } else {
            let mut piece = std::mem::take(&mut self.piece);
            piece.resize(PIECE, 0);
            let more = self.fetch(&mut piece)?;
            piece.truncate(more);
            self.begins = self.at;
            self.piece = piece;
            read = more.min(to.len());
            to[..read].copy_from_slice(&self.piece[..read]);
        }
        self.at += u64::try_from(read).unwrap_or(0);
        Ok(read)
    }
}

impl<R: Read + Seek> Seek for Bounded<'_, R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(by) => self.length.checked_add_signed(by),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
        };
        self.at = at.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}

/// The number in the four bytes of `from` that begin at `at`, the smallest first.
pub(super) fn little(from: &[u8], at: usize) -> Option<u32> {
    let bytes = from.get(at..)?.first_chunk()?;
    Some(u32::from_le_bytes(*bytes))
}

pub(super) fn little_long(from: &[u8], at: usize) -> Option<u64> {
    let bytes = from.get(at..)?.first_chunk()?;
    Some(u64::from_le_bytes(*bytes))
}

pub(super) fn little_short(from: &[u8], at: usize) -> Option<u16> {
    let bytes = from.get(at..)?.first_chunk()?;
    Some(u16::from_le_bytes(*bytes))
}

/// The same, the largest first.
pub(super) fn big(from: &[u8], at: usize) -> Option<u32> {
    let bytes = from.get(at..)?.first_chunk()?;
    Some(u32::from_be_bytes(*bytes))
}

pub(super) fn big_long(from: &[u8], at: usize) -> Option<u64> {
    let bytes = from.get(at..)?.first_chunk()?;
    Some(u64::from_be_bytes(*bytes))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    const LIMIT: Limit = Limit {
        most: 1 << 20,
        latest: Duration::from_secs(60),
        reach: u64::MAX,
    };

    #[test]
    fn it_reads_what_is_there_from_anywhere() {
        let bytes: Vec<u8> = (0..100_000_u32).map(|at| at.to_le_bytes()[0]).collect();
        let cancel = CancelToken::new();
        let mut file = Cursor::new(&bytes);
        let mut from = Bounded::new(&mut file, 100_000, LIMIT, &cancel);
        assert_eq!(from.first(4), [0, 1, 2, 3]);
        for (at, count) in [
            (7_usize, 3_usize),
            (16_383, 2),
            (5, 40_000),
            (99_998, 2),
            (0, 1),
        ] {
            let long = |count: usize| u64::try_from(count).expect("a size");
            from.go_to(long(at));
            assert_eq!(
                from.next(long(count), 1 << 20).expect("bytes"),
                &bytes[at..at + count]
            );
            assert_eq!(from.at(), long(at + count));
        }
        from.go_to(99_999);
        assert_eq!(from.next(2, 10), None);
        assert_eq!(from.next(1, 0), None);
        assert_eq!(from.seek(SeekFrom::End(-1)).expect("a place"), 99_999);
        assert!(from.seek(SeekFrom::Current(-100_000)).is_err());
        from.go_to(u64::MAX);
        assert_eq!(from.next(1, 10), None);
    }

    /// A file without an end.
    struct Endless;

    impl Read for Endless {
        fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
            to.fill(1);
            Ok(to.len())
        }
    }

    impl Seek for Endless {
        fn seek(&mut self, _to: SeekFrom) -> io::Result<u64> {
            Ok(0)
        }
    }

    #[test]
    fn no_more_is_read_than_may_be() {
        let cancel = CancelToken::new();
        let mut endless = Endless;
        let near = Limit {
            reach: 100_000,
            ..LIMIT
        };
        for (limit, most) in [(LIMIT, LIMIT.most), (near, 200_000)] {
            let mut from = Bounded::new(&mut endless, u64::MAX, limit, &cancel);
            let read = io::copy(&mut from, &mut io::sink());
            assert!(read.is_err());
            assert!(from.at() <= most, "{}", from.at());
            // Many bytes at once come in parts, each of which could be the last.
            let mut from = Bounded::new(&mut endless, u64::MAX, limit, &cancel);
            let read = from.read(&mut vec![0; 1 << 21]).expect("a part");
            assert_eq!(read, LARGEST_PIECE);
        }
        let short = Limit {
            latest: Duration::ZERO,
            ..LIMIT
        };
        let mut from = Bounded::new(&mut endless, u64::MAX, short, &cancel);
        assert_eq!(from.first(4), []);

        let mut from = Bounded::new(&mut endless, u64::MAX, LIMIT, &cancel);
        cancel.cancel();
        assert_eq!(from.first(4), []);
    }
}
