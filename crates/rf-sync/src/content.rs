//! Whether two files hold the same bytes, and whether two links lead to the same place.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, sync_channel};
use std::time::{Duration, Instant};

use rf_core::{EntryKind, Error, ErrorKind, VPath};
use rf_vfs::{CancelToken, Medium, Provider, ReadStream};

use crate::tree::{Compared, Refused, Row, Side, Stage, State, Trouble, newer};

/// How much of a file is read at a time.
pub(crate) const BLOCK: usize = 1 << 20;

/// From this size on the two files of a pair are read at the same time, when that is quicker.
const BOTH_AT_ONCE_FROM: u64 = 4 * BLOCK as u64;

/// How many files, or pairs of them, are read at the same time where nothing moves in the disks.
const TOGETHER: usize = 4;

/// How many files are read at the same time from the disks of the kinds `media`.
pub(crate) fn at_once(media: &[Medium]) -> usize {
    let quick = |medium: &Medium| matches!(medium, Medium::Solid | Medium::Network);
    if media.iter().all(quick) { TOGETHER } else { 1 }
}

/// How often the reading tells how far it is.
const TOLD_EVERY: Duration = Duration::from_millis(100);

/// What reading a pair told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Read2 {
    Alike,
    NotAlike,
    Trouble(Trouble),
}

struct Look<'a> {
    compared: &'a Compared,
    to_read: &'a [usize],
    disks: (&'a dyn Provider, &'a dyn Provider),
    /// The two sides are on disks of their own, so that reading one does not hold up the other.
    apart: bool,
    cancel: &'a CancelToken,
    tell: &'a (dyn Fn(Stage) + Sync),
    next: AtomicUsize,
    files: AtomicU64,
    bytes: AtomicU64,
    told: Mutex<Instant>,
}

/// Reads both sides of the rows `to_read` and puts into them what that tells.
pub(crate) fn look(
    compared: &mut Compared,
    to_read: &[usize],
    disks: (&dyn Provider, &dyn Provider),
    cancel: &CancelToken,
    tell: &(dyn Fn(Stage) + Sync),
) -> Result<(), Refused> {
    let media = [
        disks.0.medium(&compared.left),
        disks.1.medium(&compared.right),
    ];
    let ids = (disks.0.disk(&compared.left), disks.1.disk(&compared.right));
    let look = Look {
        compared,
        to_read,
        disks,
        apart: ids.0.is_some() && ids.1.is_some() && ids.0 != ids.1,
        cancel,
        tell,
        next: AtomicUsize::new(0),
        files: AtomicU64::new(0),
        bytes: AtomicU64::new(0),
        told: Mutex::new(Instant::now()),
    };
    let threads = at_once(&media).min(to_read.len());
    let told: Vec<(usize, Read2)> = std::thread::scope(|scope| {
        let readers: Vec<_> = (0..threads).map(|_| scope.spawn(|| look.run())).collect();
        let ends = readers.into_iter().map(|reader| {
            reader
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        });
        ends.flatten().collect()
    });
    if cancel.is_cancelled() {
        return Err(Refused::Cancelled);
    }
    for (row, read) in told {
        let row = &mut compared.rows[row];
        match read {
            Read2::Alike => row.state = State::Same,
            Read2::NotAlike => row.state = not_alike(row),
            Read2::Trouble(trouble) => row.trouble = Some(trouble),
        }
    }
    Ok(())
}

/// The state of two items that are not alike: the newer one, where their times tell it.
fn not_alike(row: &Row) -> State {
    let time = |side| row.side(side).and_then(|found| found.modified);
    match newer(time(Side::Left), time(Side::Right)) {
        State::Same => State::Differs,
        newer => newer,
    }
}

impl Look<'_> {
    fn run(&self) -> Vec<(usize, Read2)> {
        let mut told = Vec::new();
        while let Some(&row) = self.to_read.get(self.next.fetch_add(1, Ordering::Relaxed)) {
            if self.cancel.is_cancelled() {
                break;
            }
            told.push((row, self.pair(row)));
            self.files.fetch_add(1, Ordering::Relaxed);
            self.progress(0);
        }
        told
    }

    fn progress(&self, bytes: usize) {
        let new = u64::try_from(bytes).unwrap_or(u64::MAX);
        let bytes = self.bytes.fetch_add(new, Ordering::Relaxed) + new;
        // Another reader is just telling it: one of them is enough.
        let Ok(mut told) = self.told.try_lock() else {
            return;
        };
        if told.elapsed() >= TOLD_EVERY {
            *told = Instant::now();
            (self.tell)(Stage::Comparing {
                files: self.files.load(Ordering::Relaxed),
                of: u64::try_from(self.to_read.len()).unwrap_or(u64::MAX),
                bytes,
            });
        }
    }

    fn pair(&self, at: usize) -> Read2 {
        let row = &self.compared.rows[at];
        let paths = [Side::Left, Side::Right].map(|side| self.compared.path(at, side));
        let [Some(left), Some(right)] = paths else {
            return unread(Side::Left, ErrorKind::InvalidPath);
        };
        if row
            .left
            .as_ref()
            .is_some_and(|f| f.kind == EntryKind::Symlink)
        {
            return self.links(&left, &right);
        }
        self.files(row, &left, &right)
    }

    fn links(&self, left: &VPath, right: &VPath) -> Read2 {
        match (self.disks.0.read_link(left), self.disks.1.read_link(right)) {
            (Err(error), _) => unread(Side::Left, error.kind()),
            (_, Err(error)) => unread(Side::Right, error.kind()),
            (Ok(left), Ok(right)) if left.target == right.target => Read2::Alike,
            (Ok(_), Ok(_)) => Read2::NotAlike,
        }
    }

    fn files(&self, row: &Row, left: &VPath, right: &VPath) -> Read2 {
        let size = row.left.as_ref().map_or(0, |found| found.size);
        // One that nothing could be told of but its name has no size and no time in the list.
        let told = [&row.left, &row.right].into_iter().flatten();
        if size == 0 && told.into_iter().all(|found| found.modified.is_some()) {
            return Read2::Alike;
        }
        let files = File::open(self.disks.0, left, Side::Left)
            .and_then(|left| Ok((left, File::open(self.disks.1, right, Side::Right)?)));
        let (mut left, mut right) = match files {
            Ok(files) => files,
            Err((side, why)) => return unread(side, why),
        };
        let alike = if self.apart && size >= BOTH_AT_ONCE_FROM {
            self.read_at_once(&mut left, &mut right)
        } else {
            self.read_in_turns(&mut left, &mut right)
        };
        match alike {
            Err((side, why)) => unread(side, why),
            // What was read is of no use when it is not what the list told of.
            Ok(_) if !left.is_as_told(row) || !right.is_as_told(row) => {
                Read2::Trouble(Trouble::Changing)
            }
            Ok(true) => Read2::Alike,
            Ok(false) => Read2::NotAlike,
        }
    }

    fn read_in_turns(&self, left: &mut File<'_>, right: &mut File<'_>) -> Result<bool, Unread> {
        let mut blocks = (vec![0; BLOCK], vec![0; BLOCK]);
        loop {
            self.check()?;
            let one = left.fill(&mut blocks.0)?;
            let other = right.fill(&mut blocks.1)?;
            if blocks.0[..one] != blocks.1[..other] {
                return Ok(false);
            }
            if one == 0 {
                return Ok(true);
            }
            self.progress(one);
        }
    }

    /// The same with the right file read on a thread of its own, a few blocks ahead.
    fn read_at_once(&self, left: &mut File<'_>, right: &mut File<'_>) -> Result<bool, Unread> {
        std::thread::scope(|scope| {
            let (send, blocks) = sync_channel(2);
            scope.spawn(move || {
                loop {
                    let mut block = vec![0; BLOCK];
                    let read = right.fill(&mut block).map(|len| {
                        block.truncate(len);
                        block
                    });
                    let last = !matches!(&read, Ok(block) if !block.is_empty());
                    // Nobody waits for more once a difference is found.
                    if send.send(read).is_err() || last {
                        break;
                    }
                }
            });
            self.read_beside(left, blocks)
        })
    }

    /// Reads `left` beside the `blocks` of the other file, which ends with an empty one. The
    /// blocks are taken by value: their sender stops once nobody can take them.
    fn read_beside(
        &self,
        left: &mut File<'_>,
        blocks: Receiver<Result<Vec<u8>, Unread>>,
    ) -> Result<bool, Unread> {
        let mut block = vec![0; BLOCK];
        for other in blocks {
            self.check()?;
            let one = left.fill(&mut block)?;
            if block[..one] != other?[..] {
                return Ok(false);
            }
            if one == 0 {
                return Ok(true);
            }
            self.progress(one);
        }
        Ok(false)
    }

    fn check(&self) -> Result<(), Unread> {
        let stopped = self.cancel.is_cancelled();
        (!stopped)
            .then_some(())
            .ok_or((Side::Left, ErrorKind::Cancelled))
    }
}

/// Which of two files could not be read, and why.
type Unread = (Side, ErrorKind);

fn unread(side: Side, why: ErrorKind) -> Read2 {
    Read2::Trouble(Trouble::Unread(side, why))
}

/// One of the two files of a pair, open.
struct File<'a> {
    stream: Box<dyn ReadStream>,
    path: &'a VPath,
    side: Side,
}

impl File<'_> {
    fn open<'a>(disk: &dyn Provider, path: &'a VPath, side: Side) -> Result<File<'a>, Unread> {
        match disk.open_read(path) {
            Ok(stream) => Ok(File { stream, path, side }),
            Err(error) => Err((side, error.kind())),
        }
    }

    /// Reads until `block` is full or the file ends, and tells how much that was.
    fn fill(&mut self, block: &mut [u8]) -> Result<usize, Unread> {
        let mut full = 0;
        while full < block.len() {
            match self.stream.read(&mut block[full..]) {
                Ok(0) => break,
                Ok(read) => full += read,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => {
                    let why = Error::io("read", self.path.clone(), error).kind();
                    return Err((self.side, why));
                }
            }
        }
        Ok(full)
    }

    /// Whether the file is still what the list told of its side of `row`.
    fn is_as_told(&self, row: &Row) -> bool {
        let Ok(Some((size, modified))) = self.stream.size_and_time() else {
            return true;
        };
        row.side(self.side)
            .is_some_and(|told| told.size == size && told.modified == modified)
    }
}
