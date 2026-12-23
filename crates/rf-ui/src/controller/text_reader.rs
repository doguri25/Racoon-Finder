//! The worker that reads the file of the text viewer (VIEW-06): it opens one file at a time, and
//! goes on with what is asked about it step by step ([`OpenText`]), so that a new question never
//! waits for more than some megabytes.
//!
//! Another file takes the place of the one before: what is being done with that one stops, and it
//! is let go, as it is when the viewer closes. Nothing a viewer waits for is lost: a read that
//! panics, or that no thread can be started for, says that the file cannot be read.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use encoding_rs::Encoding;
use rf_core::VPath;
use rf_preview::text::TextError;
use rf_vfs::{CancelToken, Vfs};

use crate::state::text_viewer::{Ask, NoText, Told};
use crate::text::{self, OpenText};

/// Takes what is told of the file with a number ([`TextReader::open`]).
type Deliver = dyn Fn(u64, Told) + Send + Sync;

/// Hands files and questions to its worker, which gives what comes of them to `deliver` on its own
/// thread (on the caller's when no thread can be started). The worker starts with the first file
/// and ends when this goes.
pub struct TextReader {
    shared: Arc<Shared>,
    vfs: Vfs,
    deliver: Arc<Deliver>,
}

struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
}

/// A file to open.
struct Wanted {
    path: VPath,
    encoding: Option<&'static Encoding>,
}

#[derive(Default)]
struct Queue {
    /// The number of the file that is wanted or open; the worker lets go of any other.
    file: u64,
    wanted: Option<Wanted>,
    asks: VecDeque<Ask>,
    /// Stops what is done with that file.
    cancel: CancelToken,
    started: bool,
    closed: bool,
}

impl Queue {
    /// Stops all that is done, and gives the number of the next file.
    fn next_file(&mut self) -> u64 {
        self.cancel.cancel();
        self.cancel = CancelToken::new();
        self.wanted = None;
        self.asks.clear();
        self.file += 1;
        self.file
    }
}

impl TextReader {
    /// A reader of files as `vfs` reads them.
    pub fn new(vfs: Vfs, deliver: impl Fn(u64, Told) + Send + Sync + 'static) -> TextReader {
        TextReader {
            shared: Arc::new(Shared {
                queue: Mutex::default(),
                wake: Condvar::new(),
            }),
            vfs,
            deliver: Arc::new(deliver),
        }
    }

    /// Opens the file `path`, in the place of the one before; what is told of it comes with the
    /// number of [`TextReader::file`] from now on.
    pub fn open(&self, path: VPath, encoding: Option<&'static Encoding>) {
        let mut queue = lock(&self.shared);
        let file = queue.next_file();
        queue.wanted = Some(Wanted { path, encoding });
        if !queue.started {
            let shared = Arc::clone(&self.shared);
            let (vfs, deliver) = (self.vfs.clone(), Arc::clone(&self.deliver));
            let spawned = std::thread::Builder::new()
                .name("rf-ui-text".to_owned())
                .spawn(move || run(&shared, &vfs, &*deliver));
            if spawned.is_err() {
                queue.wanted = None;
                drop(queue);
                (self.deliver)(file, Told::Opened(Err(NoText::Unavailable)));
                return;
            }
            queue.started = true;
        }
        drop(queue);
        self.shared.wake.notify_one();
    }

    /// The number of the file that is open or wanted: what comes with another is late.
    pub fn file(&self) -> u64 {
        lock(&self.shared).file
    }

    /// Asks this about the file.
    pub fn ask(&self, ask: Ask) {
        lock(&self.shared).asks.push_back(ask);
        self.shared.wake.notify_one();
    }

    /// Lets the file go.
    pub fn close(&self) {
        lock(&self.shared).next_file();
        self.shared.wake.notify_one();
    }
}

impl Drop for TextReader {
    fn drop(&mut self) {
        self.close();
        lock(&self.shared).closed = true;
        self.shared.wake.notify_one();
    }
}

impl std::fmt::Debug for TextReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextReader").finish_non_exhaustive()
    }
}

fn lock(shared: &Shared) -> MutexGuard<'_, Queue> {
    shared.queue.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Marks the worker as no longer running when its thread ends, however it ends, so that the next
/// file starts another one.
struct Ended<'a>(&'a Shared);

impl Drop for Ended<'_> {
    fn drop(&mut self) {
        lock(self.0).started = false;
    }
}

/// What the worker does next.
enum Next {
    Open(u64, Wanted, CancelToken),
    /// These questions, and then a step of the open file.
    Step(VecDeque<Ask>),
    /// Another file is wanted, or none.
    LetGo,
    End,
}

/// The worker: the file that is open, step by step, until the [`TextReader`] goes.
fn run(shared: &Shared, vfs: &Vfs, deliver: &Deliver) {
    let _ended = Ended(shared);
    let tell = |file: u64, told: Told| {
        let _ = catch_unwind(AssertUnwindSafe(|| deliver(file, told)));
    };
    let mut open: Option<(u64, OpenText)> = None;
    let mut idle = true;
    loop {
        match next(shared, open.as_ref().map(|(file, _)| *file), idle) {
            Next::End => return,
            Next::LetGo => open = None,
            Next::Open(file, Wanted { path, encoding }, cancel) => {
                let opened = catch_unwind(AssertUnwindSafe(|| {
                    text::open(&path, encoding, vfs, &cancel)
                }));
                let opened = opened.unwrap_or(Err(NoText::Unavailable));
                let facts = opened.as_ref().map(OpenText::facts).map_err(|why| *why);
                open = opened.ok().map(|opened| (file, opened));
                idle = open.is_none();
                tell(file, Told::Opened(facts));
            }
            Next::Step(asks) => {
                let Some((file, text)) = &mut open else {
                    continue;
                };
                let told = catch_unwind(AssertUnwindSafe(|| {
                    for ask in asks {
                        text.ask(ask);
                    }
                    text.step()
                }));
                let file = *file;
                if told.is_err() {
                    open = None;
                }
                let told = told.unwrap_or(Some(vec![Told::Failed(TextError::Gone)]));
                idle = told.is_none();
                for told in told.into_iter().flatten() {
                    tell(file, told);
                }
            }
        }
    }
}

/// What to do next with the file numbered `open`; it waits while that has nothing left to do
/// (`idle`) and nothing new is asked.
fn next(shared: &Shared, open: Option<u64>, idle: bool) -> Next {
    let mut queue = lock(shared);
    loop {
        if queue.closed {
            return Next::End;
        }
        if open.is_some_and(|open| open != queue.file) {
            return Next::LetGo;
        }
        if let Some(wanted) = queue.wanted.take() {
            return Next::Open(queue.file, wanted, queue.cancel.clone());
        }
        if open.is_none() {
            // Nobody is there to answer.
            queue.asks.clear();
        } else if !idle || !queue.asks.is_empty() {
            return Next::Step(std::mem::take(&mut queue.asks));
        }
        queue = shared
            .wake
            .wait(queue)
            .unwrap_or_else(PoisonError::into_inner);
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::mpsc::{self, Receiver};
    use std::time::{Duration, Instant};

    use super::*;
    use crate::state::text_viewer::{Place, ReadRows};

    const LONG: Duration = Duration::from_secs(20);

    fn reader() -> (TextReader, Receiver<(u64, Told)>) {
        let (tell, told) = mpsc::channel();
        let tell = Mutex::new(tell);
        let reader = TextReader::new(Vfs::with_local(), move |file, told| {
            let _ = tell.lock().expect("no panic").send((file, told));
        });
        (reader, told)
    }

    fn at(path: &Path) -> VPath {
        VPath::local(path).expect("a local path")
    }

    fn rows(number: u64) -> Ask {
        Ask::Rows(ReadRows {
            number,
            place: Place::End,
            around: 3,
        })
    }

    #[test]
    fn the_rows_asked_for_come_before_the_counting() {
        let dir = tempfile::tempdir().expect("a folder");
        let path = dir.path().join("a.log");
        std::fs::write(&path, b"a line of a log\n".repeat(4_000_000)).expect("written");
        let (reader, told) = reader();
        reader.open(at(&path), None);
        reader.ask(rows(1));
        let first = told.recv_timeout(LONG).expect("open");
        assert!(matches!(first, (1, Told::Opened(Ok(facts))) if !facts.counted));
        let second = told.recv_timeout(LONG).expect("the rows");
        assert!(
            matches!(&second, (1, Told::Rows { number: 1, rows, at: 2, facts })
                if rows.len() == 3 && rows[0].line.is_none() && !facts.counted),
            "{second:?}"
        );
        let third = told.recv_timeout(LONG).expect("the count");
        assert!(matches!(third, (1, Told::Facts(facts)) if facts.lines == 4_000_000));
        // It waits, and goes on when it is asked again.
        assert!(told.recv_timeout(Duration::from_millis(50)).is_err());
        reader.ask(rows(2));
        let fourth = told.recv_timeout(LONG).expect("the rows");
        assert!(matches!(&fourth, (1, Told::Rows { number: 2, rows, .. })
            if rows[2].line == Some(4_000_000)));
    }

    #[test]
    fn another_file_takes_the_place_of_the_one_before() {
        let dir = tempfile::tempdir().expect("a folder");
        let (one, two) = (dir.path().join("1.txt"), dir.path().join("2.txt"));
        std::fs::write(&one, "one\n".repeat(3_000_000)).expect("written");
        std::fs::write(&two, "two\n").expect("written");
        let (reader, told) = reader();
        for _ in 0..20 {
            reader.open(at(&one), None);
            reader.ask(rows(1));
        }
        reader.open(at(&two), None);
        assert_eq!(reader.file(), 21);
        // What comes of the last file comes last, and in its order.
        let mut last = Vec::new();
        while last.len() < 2 {
            let (file, told) = told.recv_timeout(LONG).expect("an answer");
            assert!(file <= 21 && (file == 21 || last.is_empty()));
            if file == 21 {
                last.push(told);
            }
        }
        assert!(matches!(last[..], [Told::Opened(Ok(_)), Told::Facts(facts)] if facts.lines == 1));
        reader.open(at(&dir.path().join("3.txt")), None);
        let none = told.recv_timeout(LONG).expect("an answer");
        assert_eq!(none, (22, Told::Opened(Err(NoText::Unavailable))));
    }

    #[test]
    fn a_closed_viewer_lets_its_file_go() {
        let dir = tempfile::tempdir().expect("a folder");
        let path = dir.path().join("a.log");
        std::fs::write(&path, b"a line of a log\n".repeat(4_000_000)).expect("written");
        let (reader, told) = reader();
        reader.open(at(&path), None);
        told.recv_timeout(LONG).expect("open");
        reader.close();
        // The worker holds the last copy of what the file system gave it.
        let until = Instant::now() + LONG;
        while is_held(&path) {
            assert!(Instant::now() < until, "the file is still held");
            std::thread::sleep(Duration::from_millis(5));
        }
        std::fs::remove_file(&path).expect("removed");
    }

    /// Whether this program has the file `path` open.
    #[cfg(target_os = "linux")]
    fn is_held(path: &Path) -> bool {
        let open = std::fs::read_dir("/proc/self/fd").expect("what is open");
        open.flatten()
            .any(|file| std::fs::read_link(file.path()).is_ok_and(|open| open == path))
    }

    /// Elsewhere only Windows holds on to an open file, and it opens files so that they can be
    /// removed: what tells is that a file that was removed is gone.
    #[cfg(not(target_os = "linux"))]
    fn is_held(_: &Path) -> bool {
        false
    }
}
