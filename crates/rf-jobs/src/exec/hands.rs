//! The hands of a transfer (XFER-04): threads that write small files, make them durable and read them
//! back, many at the same time.
//!
//! They know nothing of the job but the file they are at. Where a file goes, what it is called in the
//! end, what is asked and what is reported is all up to the job's own thread, which hears from them
//! ([`Said`]) and does the rest in the order the files come in.

use std::any::Any;
use std::collections::VecDeque;
use std::fmt;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};

use rf_core::{Entry, Error, VPath};
use rf_vfs::{Provider, working};

use super::check::{self, Sum, Tally, written_half};
use super::desk::Desk;
use super::file::{Dressed, Source, dress, open_failed, write_content};
use super::partial::{Begun, is_maybe_made, open_new};
use super::shortcuts::{OnServer, Shortcuts, copy_on_server};
use super::{At, Failed};
use crate::control::Control;
use crate::report::Stage;
use crate::spec::{Partial, Verify};

/// A file and the temporary file it is copied to.
#[derive(Debug)]
pub(super) struct Piece {
    pub src: Arc<dyn Provider>,
    pub dst: Arc<dyn Provider>,
    pub source: VPath,
    pub entry: Entry,
    pub temp: VPath,
    /// Whether what is at `temp` is ours: it was made for this.
    pub made: AtomicBool,
}

impl Piece {
    pub(super) fn from(&self) -> Source<'_> {
        Source {
            provider: &*self.src,
            path: &self.source,
            entry: &self.entry,
        }
    }
}

/// What came of writing a temporary file.
#[derive(Debug)]
pub(super) struct Written {
    /// What was written, when the copy is checked.
    sum: Option<Sum>,
    /// How many of its bytes are not counted yet. A file that is not checked counts half of them when
    /// it is written, and the other half when it is durable.
    rest: u64,
}

/// What came of making it durable.
#[derive(Debug)]
pub(super) struct Kept {
    /// The volume whose drive may still have some of it in its cache (`Provider::write_out`).
    pub volume: Option<u64>,
    pub dressed: Dressed,
}

/// Writes the temporary file of `piece`, which the system then has, but maybe not the disk.
pub(super) fn write(desk: &mut dyn Desk, piece: &Piece, verify: Verify) -> Result<Written, Failed> {
    desk.check().at(Stage::Write)?;
    let from = piece.from();
    if let Some(cloned) = desk.shortcuts().clone_file(from, &*piece.dst, &piece.temp) {
        piece.made.store(true, Ordering::Release);
        // There is nothing to check: what would be read is what is in the source.
        let length = cloned?;
        let half = written_half(length);
        desk.count(half, &piece.source, false);
        return Ok(Written {
            sum: None,
            rest: length - half,
        });
    }
    let mut half = Half {
        desk,
        halves: verify == Verify::No,
        seen: 0,
        again: 0,
    };
    match copy_on_server(&mut half, verify, from, &*piece.dst, &piece.temp) {
        OnServer::No { counted } => half.again = counted,
        OnServer::Tried(copied) => {
            piece.made.store(true, Ordering::Release);
            copied?;
            return Ok(Written {
                sum: None,
                rest: half.rest(),
            });
        }
    }
    // An item that is no regular file by now is refused by the open itself.
    let mut reader = piece.src.open_read(&piece.source).map_err(open_failed)?;
    let writer = open_new(&*piece.dst, &piece.temp, &mut *reader, &piece.source);
    let writer = writer.inspect_err(|failed| {
        let made = is_maybe_made(&*piece.dst, failed);
        piece.made.store(made, Ordering::Release);
    })?;
    piece.made.store(true, Ordering::Release);
    let begun = Begun {
        writer,
        at: 0,
        tally: Tally::new(verify),
        notes: None,
    };
    let filled = write_content(&mut half, from, &mut *reader, begun, &piece.temp, None)?;
    let rest = half.rest();
    filled.writer.leave().at(Stage::Write)?;
    Ok(Written {
        sum: filled.sum,
        rest,
    })
}

/// Makes the `written` temporary file of `piece` durable, but for what the drive has in its cache,
/// reads it back when the job checks its copies, and gives it what its source has besides its content.
pub(super) fn keep(
    desk: &mut dyn Desk,
    piece: &Piece,
    written: &Written,
    verify: Verify,
) -> Result<Kept, Failed> {
    desk.check().at(Stage::Write)?;
    let volume = piece.dst.write_out(&piece.temp).at(Stage::Write)?;
    if let Some(sum) = &written.sum {
        check::compare(desk, &*piece.dst, &piece.temp, &piece.source, sum, verify)?;
    }
    if written.rest > 0 {
        desk.count(written.rest, &piece.source, false);
    }
    Ok(Kept {
        volume,
        dressed: dress(piece.from(), &*piece.dst, &piece.temp),
    })
}

/// Counts half of what goes by, unless that is half of it already: a file that is checked.
struct Half<'a> {
    desk: &'a mut dyn Desk,
    halves: bool,
    seen: u64,
    /// How many of the next bytes are seen again: the server had copied them before it gave up.
    again: u64,
}

impl Half<'_> {
    /// What was not counted.
    fn rest(&self) -> u64 {
        if self.halves {
            self.seen - written_half(self.seen)
        } else {
            0
        }
    }
}

impl Desk for Half<'_> {
    fn check(&self) -> rf_core::Result<()> {
        self.desk.check()
    }

    fn count(&mut self, n: u64, source: &VPath, first_of_large: bool) {
        let again = n.min(self.again);
        self.again -= again;
        let n = n - again;
        let before = written_half(self.seen);
        self.seen += n;
        let n = if self.halves {
            written_half(self.seen) - before
        } else {
            n
        };
        self.desk.count(n, source, first_of_large);
    }

    fn note_partial(&mut self, partial: &Partial) {
        self.desk.note_partial(partial);
    }

    fn is_cut_off(&self) -> bool {
        self.desk.is_cut_off()
    }

    fn shortcuts(&self) -> &Shortcuts {
        self.desk.shortcuts()
    }
}

/// Something for a hand to do with the file that has the number `at`.
pub(super) struct Task {
    pub at: usize,
    pub piece: Arc<Piece>,
    /// What came of writing it, when it is to be kept; `None` when it is still to be written.
    pub written: Option<Written>,
}

/// What a hand says of the file that has the number `at`.
pub(super) enum Said {
    /// So many more bytes of it are done with.
    Counted {
        at: usize,
        bytes: u64,
        first_of_large: bool,
    },
    Written {
        at: usize,
        done: Result<Written, Failed>,
    },
    Kept {
        at: usize,
        done: Result<Kept, Failed>,
    },
    Panicked(Box<dyn Any + Send>),
}

/// What waits for a hand.
#[derive(Default)]
struct Queue {
    waiting: Mutex<Waiting>,
    more: Condvar,
    /// The hands are to stop where they are.
    stop: AtomicBool,
}

#[derive(Default)]
struct Waiting {
    tasks: VecDeque<Task>,
    /// How many hands have nothing to do.
    idle: usize,
    closed: bool,
}

impl Queue {
    fn lock(&self) -> MutexGuard<'_, Waiting> {
        // Every change is done at once, so what a panic left is whole.
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The next task, once there is one; `None` when there will be none.
    fn next(&self) -> Option<Task> {
        let mut waiting = self.lock();
        waiting.idle += 1;
        let mut waiting = self
            .more
            .wait_while(waiting, |waiting| {
                waiting.tasks.is_empty() && !waiting.closed
            })
            .unwrap_or_else(PoisonError::into_inner);
        waiting.idle -= 1;
        waiting.tasks.pop_front()
    }
}

/// The hands of one job. They end with it: dropped, it waits until each has let go of its file.
pub(super) struct Hands {
    control: Control,
    verify: Verify,
    shortcuts: Shortcuts,
    queue: Arc<Queue>,
    threads: Vec<JoinHandle<()>>,
    tell: Sender<Said>,
    hear: Receiver<Said>,
}

impl fmt::Debug for Hands {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Hands")
            .field("threads", &self.threads.len())
            .finish_non_exhaustive()
    }
}

impl Hands {
    /// No hands yet: they come as there is something for them to do.
    pub(super) fn new(control: Control, verify: Verify, shortcuts: Shortcuts) -> Hands {
        let (tell, hear) = mpsc::channel();
        Hands {
            control,
            verify,
            shortcuts,
            queue: Arc::default(),
            threads: Vec::new(),
            tell,
            hear,
        }
    }

    /// Has a hand do `task`, one of `most` at the most. `Err` with the task when there is no hand and
    /// none is to be had.
    pub(super) fn ask(&mut self, task: Task, most: usize) -> Result<(), Task> {
        let mut waiting = self.queue.lock();
        let short = waiting.idle <= waiting.tasks.len();
        waiting.tasks.push_back(task);
        drop(waiting);
        self.queue.more.notify_one();
        if short && self.threads.len() < most {
            self.hire();
        }
        if self.threads.is_empty()
            && let Some(task) = self.queue.lock().tasks.pop_back()
        {
            return Err(task);
        }
        Ok(())
    }

    /// One more hand, if the system has a thread for it.
    fn hire(&mut self) {
        let queue = Arc::clone(&self.queue);
        let (control, verify, tell) = (self.control.clone(), self.verify, self.tell.clone());
        let shortcuts = self.shortcuts.clone();
        let hired = thread::Builder::new()
            .name("rf-jobs-hand".to_owned())
            .spawn(move || work(&queue, (&control, &shortcuts), verify, &tell));
        self.threads.extend(hired);
    }

    /// What a hand has said, if one has.
    pub(super) fn heard(&self) -> Option<Said> {
        self.hear.try_recv().ok()
    }

    /// What a hand says next. Only to be asked while one is at something.
    pub(super) fn listen(&self) -> Option<Said> {
        self.hear.recv().ok()
    }
}

impl Drop for Hands {
    fn drop(&mut self) {
        self.queue.stop.store(true, Ordering::Release);
        let mut waiting = self.queue.lock();
        waiting.tasks.clear();
        waiting.closed = true;
        drop(waiting);
        self.queue.more.notify_all();
        for thread in self.threads.drain(..) {
            // A panic in it was told of.
            let _ = thread.join();
        }
    }
}

/// What a hand does until there is nothing more to do.
fn work(
    queue: &Queue,
    (control, shortcuts): (&Control, &Shortcuts),
    verify: Verify,
    tell: &Sender<Said>,
) {
    let _working = working(&control.cancel_token());
    while let Some(Task { at, piece, written }) = queue.next() {
        let mut desk = Hand {
            at,
            stop: &queue.stop,
            control,
            shortcuts,
            tell,
        };
        let done = panic::catch_unwind(AssertUnwindSafe(|| match &written {
            None => Said::Written {
                at,
                done: write(&mut desk, &piece, verify),
            },
            Some(written) => Said::Kept {
                at,
                done: keep(&mut desk, &piece, written, verify),
            },
        }));
        drop(piece);
        if tell.send(done.unwrap_or_else(Said::Panicked)).is_err() {
            return;
        }
    }
}

/// The desk of a hand: it tells the job's own thread.
struct Hand<'a> {
    at: usize,
    stop: &'a AtomicBool,
    control: &'a Control,
    shortcuts: &'a Shortcuts,
    tell: &'a Sender<Said>,
}

impl Desk for Hand<'_> {
    fn check(&self) -> rf_core::Result<()> {
        if self.stop.load(Ordering::Acquire) {
            return Err(Error::Cancelled);
        }
        self.control.checkpoint()
    }

    fn count(&mut self, bytes: u64, _source: &VPath, first_of_large: bool) {
        if bytes > 0 {
            // Nobody listens once the job is over.
            let _ = self.tell.send(Said::Counted {
                at: self.at,
                bytes,
                first_of_large,
            });
        }
    }

    /// A file that takes notes is none for the hands.
    fn note_partial(&mut self, _partial: &Partial) {}

    fn is_cut_off(&self) -> bool {
        self.control.is_cut_off()
    }

    fn shortcuts(&self) -> &Shortcuts {
        self.shortcuts
    }
}
