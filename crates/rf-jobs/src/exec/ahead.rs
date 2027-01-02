//! The content of a large file (XFER-03): it is read on a thread of its own, a few blocks before they are
//! written, so that the disk it comes from and the one it goes to work at the same time. That of a very
//! large one goes around the memory the system keeps of files, in blocks as large as the disks like.

use std::io;
use std::panic;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::thread;
use std::time::Duration;

use rf_core::VPath;
use rf_vfs::{Block, CancelToken, Medium, Provider, ReadStream, working};

use super::Ctx;
use super::file::Source;

/// How many blocks there are: one is written while another is read, and one lies between them.
const BLOCKS: usize = 3;

/// How often whoever waits for a block looks whether the job was cancelled.
const GLANCE: Duration = Duration::from_millis(100);

/// From which size on a file is copied in another way than a small one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LargeFiles {
    /// The size of the smallest file that is read ahead: what a thread of its own costs is nothing to it.
    pub ahead: u64,
    /// That of the smallest one that goes around the memory of the system. A smaller one is on the disk
    /// sooner with it, and may well be read again soon.
    pub direct: u64,
    /// How large the blocks are that go around it, whatever disks they are on. `None`: as large as the
    /// disks like, where they like that at all.
    pub block: Option<usize>,
}

impl Default for LargeFiles {
    fn default() -> LargeFiles {
        LargeFiles {
            ahead: 64 << 20,
            direct: if cfg!(any(windows, target_os = "macos")) {
                256 << 20
            } else {
                // Linux writes what is in its memory to the disk many blocks at a time, and is done
                // sooner so: 3 GB in 1.8 seconds here, and in 2.1 around it.
                u64::MAX
            },
            block: None,
        }
    }
}

/// How the content of one large file is copied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Large {
    /// Whether it is read on a thread of its own. On one disk that turns it is not: the head would go
    /// from one place to the other and back all the time.
    pub ahead: bool,
    /// How large the blocks are that go around the memory of the system, if it goes so.
    pub direct: Option<usize>,
}

impl Large {
    /// How `from` is copied to `temp` of `dst`; `None` for a file that is not large.
    pub(super) fn of(
        ctx: &Ctx<'_>,
        from: Source<'_>,
        dst: &dyn Provider,
        temp: &VPath,
    ) -> Option<Large> {
        let rule = ctx.env.large_files;
        let size = from.entry.size;
        if size < rule.ahead.min(rule.direct) {
            return None;
        }
        let (source, target) = (from.provider.medium(from.path), dst.medium(temp));
        let one_disk = || {
            let disk = from.provider.disk(from.path);
            disk.is_some() && disk == dst.disk(temp)
        };
        let liked = || Some(block_for(source)?.max(block_for(target)?));
        let direct = (size >= rule.direct)
            .then(|| rule.block.or_else(liked))
            .flatten();
        Some(Large {
            ahead: size >= rule.ahead && !([source, target] == [Medium::Spinning; 2] && one_disk()),
            direct,
        })
    }
}

/// How large the blocks are that a disk is read and written in around the memory of the system; `None`
/// where it is better not gone around. A folder of another machine and a stick get more done at a time
/// through it, and of neither is known how long a block takes: the job would seem to stand still, and
/// a cancel would not be heard.
fn block_for(medium: Medium) -> Option<usize> {
    match medium {
        Medium::Solid => Some(8 << 20),
        Medium::Spinning => Some(16 << 20),
        Medium::Network | Medium::Unknown => None,
    }
}

/// What is read ahead of whoever takes it.
#[derive(Debug)]
pub(super) struct Ahead {
    full: Receiver<io::Result<Read>>,
    back: Sender<Block>,
}

/// A block and how much of it was read, or the end of the file.
#[derive(Debug)]
pub(super) enum Read {
    Some(Block, usize),
    End,
}

impl Ahead {
    /// What was read next. `None` when it takes long: whoever waits has a look around then.
    pub(super) fn next(&self) -> Option<io::Result<Read>> {
        match self.full.recv_timeout(GLANCE) {
            Ok(read) => Some(read),
            Err(RecvTimeoutError::Timeout) => None,
            // It panicked, and `read_ahead` goes on with that.
            Err(RecvTimeoutError::Disconnected) => Some(Err(io::ErrorKind::BrokenPipe.into())),
        }
    }

    /// Gives back a block that is written, to be read into again.
    pub(super) fn give_back(&self, block: Block) {
        // Nobody wants it any more once all is read.
        let _ = self.back.send(block);
    }
}

/// Says that nothing more is to be read, however whoever took it ends.
struct Stop<'a>(&'a AtomicBool);

impl Drop for Stop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Reads `reader` to its end on a thread of its own, in blocks of `size` bytes, while `take` takes them.
/// The work of this thread that a cancel ends ([`CancelToken::current`]) is that of the other one too.
/// When `take` returns, that thread ends with what it is reading, and is waited for. `None` when there is
/// no thread to be had: nothing was read then, and `take` was not called.
pub(super) fn read_ahead<T>(
    reader: &mut dyn ReadStream,
    size: usize,
    take: impl FnOnce(&Ahead) -> T,
) -> Option<T> {
    let (give, full) = mpsc::sync_channel(BLOCKS);
    let (back, empty) = mpsc::channel();
    let ahead = Ahead { full, back };
    for _ in 0..BLOCKS {
        ahead.give_back(Block::new(size));
    }
    let stopped = AtomicBool::new(false);
    thread::scope(|scope| {
        let stopping = &stopped;
        // The channels are this thread's: when it ends, whoever waits hears of it.
        let cancel = CancelToken::current();
        let reads = move || {
            let _working = cancel.as_ref().map(working);
            fill(reader, stopping, &empty, &give);
        };
        let hand = thread::Builder::new()
            .name("read-ahead".to_owned())
            .spawn_scoped(scope, reads)
            .ok()?;
        let stop = Stop(&stopped);
        let ahead = ahead;
        let taken = take(&ahead);
        drop(stop);
        drop(ahead);
        match hand.join() {
            Ok(()) => Some(taken),
            Err(panicked) => panic::resume_unwind(panicked),
        }
    })
}

/// Reads `reader` into the `empty` blocks and gives them on, until its end, an error, or until nobody
/// takes them.
fn fill(
    reader: &mut dyn ReadStream,
    stopped: &AtomicBool,
    empty: &Receiver<Block>,
    give: &SyncSender<io::Result<Read>>,
) {
    while let Ok(mut block) = empty.recv() {
        let mut got = 0;
        let ends = loop {
            if stopped.load(Ordering::Relaxed) {
                return;
            }
            match reader.read(&mut block[got..]) {
                Ok(0) => break true,
                Ok(some) => got += some,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => {
                    let _ = give.send(Err(error));
                    return;
                }
            }
            if got == block.len() {
                break false;
            }
        };
        if got > 0 && give.send(Ok(Read::Some(block, got))).is_err() {
            return;
        }
        if ends {
            let _ = give.send(Ok(Read::End));
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{self, Cursor, Seek, SeekFrom};
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use rf_vfs::ReadStream;

    use super::{Ahead, BLOCKS, Read, read_ahead};

    const SIZE: usize = 8192;

    /// Gives `pieces` of a thousand bytes each, and then what `last` says.
    #[derive(Debug)]
    struct Pieces {
        left: usize,
        last: fn() -> io::Result<usize>,
        /// How often it was read.
        reads: Arc<AtomicUsize>,
    }

    impl Pieces {
        fn new(count: usize, last: fn() -> io::Result<usize>) -> Pieces {
            Pieces {
                left: count,
                last,
                reads: Arc::default(),
            }
        }
    }

    impl io::Read for Pieces {
        fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
            self.reads.fetch_add(1, Ordering::Relaxed);
            if self.left == 0 {
                return (self.last)();
            }
            self.left -= 1;
            let some = into.len().min(1000);
            into[..some].fill(7);
            Ok(some)
        }
    }

    impl Seek for Pieces {
        fn seek(&mut self, _to: SeekFrom) -> io::Result<u64> {
            Err(io::ErrorKind::Unsupported.into())
        }
    }

    impl ReadStream for Pieces {}

    fn all(ahead: &Ahead) -> io::Result<Vec<u8>> {
        let mut all = Vec::new();
        loop {
            match ahead.next() {
                None => {}
                Some(Ok(Read::Some(block, got))) => {
                    all.extend_from_slice(&block[..got]);
                    ahead.give_back(block);
                }
                Some(Ok(Read::End)) => return Ok(all),
                Some(Err(error)) => return Err(error),
            }
        }
    }

    #[test]
    fn what_is_read_ahead_is_all_there_is_in_order() {
        for length in [0, 1, SIZE - 1, SIZE, SIZE + 1, 9 * SIZE + 5] {
            let content: Vec<u8> = (0..length).map(|i| (i % 251).to_le_bytes()[0]).collect();
            let mut reader = Cursor::new(content.clone());
            let read = read_ahead(&mut reader, SIZE, all).unwrap().unwrap();
            assert!(read == content, "{length}");
        }
        // One that gives less than it is asked for.
        let mut reader = Pieces::new(50, || Ok(0));
        let read = read_ahead(&mut reader, SIZE, all).unwrap().unwrap();
        assert!(read.len() > SIZE && read.iter().all(|&byte| byte == 7));
    }

    #[test]
    fn an_error_comes_in_its_place() {
        let mut reader = Pieces::new(40, || Err(io::ErrorKind::PermissionDenied.into()));
        let mut blocks = 0;
        let error = read_ahead(&mut reader, SIZE, |ahead| {
            loop {
                match ahead.next() {
                    None => {}
                    Some(Ok(Read::Some(block, _))) => {
                        blocks += 1;
                        ahead.give_back(block);
                    }
                    Some(Ok(Read::End)) => panic!("no end"),
                    Some(Err(error)) => return error,
                }
            }
        });
        assert_eq!(error.unwrap().kind(), io::ErrorKind::PermissionDenied);
        assert!(blocks >= 3, "{blocks}");
    }

    #[test]
    fn a_panic_of_the_reader_is_one_of_whoever_takes() {
        let mut reader = Pieces::new(3, || panic!("a bad reader"));
        let taken = AssertUnwindSafe(|| read_ahead(&mut reader, SIZE, all));
        let panicked = catch_unwind(taken).unwrap_err();
        assert_eq!(panicked.downcast_ref::<&str>(), Some(&"a bad reader"));
    }

    /// Nothing is read far ahead of whoever takes nothing, and nothing after they left.
    #[test]
    fn it_stops_with_whoever_takes() {
        let mut reader = Pieces::new(usize::MAX, || Ok(0));
        let reads = Arc::clone(&reader.reads);
        let began = Instant::now();
        let first = read_ahead(&mut reader, SIZE, |ahead| {
            std::thread::sleep(Duration::from_millis(200));
            ahead.next()
        });
        assert!(matches!(first, Some(Some(Ok(Read::Some(..))))), "{first:?}");
        assert!(began.elapsed() < Duration::from_secs(5));
        // Each block takes nine reads of a thousand bytes.
        let reads = reads.load(Ordering::Relaxed);
        assert!(reads <= (BLOCKS + 1) * 9, "{reads}");
    }

    #[test]
    fn whoever_takes_may_panic() {
        let mut reader = Cursor::new(vec![0; 40 * SIZE]);
        let taken = AssertUnwindSafe(|| {
            read_ahead(&mut reader, SIZE, |_| -> () { panic!("a bad writer") })
        });
        let panicked = catch_unwind(taken).unwrap_err();
        assert_eq!(panicked.downcast_ref::<&str>(), Some(&"a bad writer"));
    }
}
