//! The workers that read the files of the text viewer (VIEW-06) and of the PDF viewer (VIEW-05):
//! each has one file, and goes on with what is asked about it step by step ([`OpenFile`]), so that
//! a new question never waits for more than one of them.
//!
//! Another file takes the place of the one before: what is being done with that one stops, and it
//! is let go, as it is when the viewer closes. Each has a thread of its own, because one may be
//! held for minutes by a share that is gone, which no other file has to wait for. Nothing a viewer
//! waits for is lost: a read that panics, or that no thread can be started for, says that the file
//! cannot be read.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use rf_core::VPath;
use rf_vfs::{CancelToken, Vfs};

/// Takes what is told of a file.
pub type Tell<T> = Arc<dyn Fn(T) + Send + Sync>;

/// A file that a worker has open, and what is asked about it.
pub trait OpenFile: Sized {
    /// How it is to be opened.
    type How: Send + 'static;
    /// What is asked about it.
    type Ask: Send + 'static;
    /// What comes of that.
    type Told: 'static;

    /// The name of its thread.
    const THREAD: &'static str;

    /// Opens the file `path`, and tells that it is open, or why it is not. Blocks, until `cancel`
    /// stops it.
    fn open(
        path: &VPath,
        how: Self::How,
        vfs: &Vfs,
        cancel: &CancelToken,
        tell: &Tell<Self::Told>,
    ) -> Option<Self>;

    /// What is told when reading it failed for no reason that is known, while it was `opened` or
    /// before that.
    fn failed(opened: bool) -> Self::Told;

    /// Does `ask` in one of the next steps.
    fn ask(&mut self, ask: Self::Ask);

    /// Takes the next step and gives what came of it, which may be nothing yet; `None` when there
    /// is nothing left to do.
    fn step(&mut self) -> Option<Vec<Self::Told>>;
}

/// Takes what is told of the file with a number ([`FileReader::file`]).
type Deliver<T> = dyn Fn(u64, T) + Send + Sync;

/// Hands files and questions to its workers, which give what comes of them to `deliver` on their
/// own threads (on the caller's when no thread can be started). What is told of a file that
/// another one took the place of may still come after that.
pub struct FileReader<F: OpenFile> {
    open: Mutex<Open<F::Ask>>,
    vfs: Vfs,
    deliver: Arc<Deliver<F::Told>>,
}

/// The file that is open or opening.
struct Open<A> {
    /// Its number; the next one has the next.
    file: u64,
    worker: Option<Arc<Worker<A>>>,
}

/// What the thread of a file is told.
struct Worker<A> {
    asks: Mutex<VecDeque<A>>,
    wake: Condvar,
    /// The file is to be let go: what is done with it stops.
    cancel: CancelToken,
}

impl<A> Open<A> {
    /// Lets the file go, and gives the number of the next one.
    fn next_file(&mut self) -> u64 {
        if let Some(worker) = self.worker.take() {
            worker.cancel.cancel();
            // The worker looks at the token with the questions locked, and waits after that.
            drop(lock(&worker.asks));
            worker.wake.notify_one();
        }
        self.file += 1;
        self.file
    }
}

impl<F: OpenFile> FileReader<F> {
    /// A reader of files as `vfs` reads them.
    pub fn new(vfs: Vfs, deliver: impl Fn(u64, F::Told) + Send + Sync + 'static) -> FileReader<F> {
        FileReader {
            open: Mutex::new(Open {
                file: 0,
                worker: None,
            }),
            vfs,
            deliver: Arc::new(deliver),
        }
    }

    /// Opens the file `path`, in the place of the one before; what is told of it comes with the
    /// number of [`FileReader::file`] from now on.
    pub fn open(&self, path: VPath, how: F::How) {
        let mut open = lock(&self.open);
        let file = open.next_file();
        let worker = Arc::new(Worker {
            asks: Mutex::default(),
            wake: Condvar::new(),
            cancel: CancelToken::new(),
        });
        open.worker = Some(Arc::clone(&worker));
        drop(open);
        let tell: Tell<F::Told> = {
            let (cancel, deliver) = (worker.cancel.clone(), Arc::clone(&self.deliver));
            Arc::new(move |told| {
                if !cancel.is_cancelled() {
                    let _ = catch_unwind(AssertUnwindSafe(|| deliver(file, told)));
                }
            })
        };
        let vfs = self.vfs.clone();
        let spawned = std::thread::Builder::new()
            .name(F::THREAD.to_owned())
            .spawn(move || {
                let opened = catch_unwind(AssertUnwindSafe(|| {
                    F::open(&path, how, &vfs, &worker.cancel, &tell)
                }));
                match opened {
                    Ok(Some(open)) => worker.run(open, &tell),
                    Ok(None) => {}
                    Err(_) => tell(F::failed(false)),
                }
            });
        if spawned.is_err() {
            (self.deliver)(file, F::failed(false));
        }
    }

    /// The number of the file that is open or wanted: what comes with another is late.
    pub fn file(&self) -> u64 {
        lock(&self.open).file
    }

    /// Asks this about the file.
    pub fn ask(&self, ask: F::Ask) {
        if let Some(worker) = &lock(&self.open).worker {
            lock(&worker.asks).push_back(ask);
            worker.wake.notify_one();
        }
    }

    /// Lets the file go.
    pub fn close(&self) {
        lock(&self.open).next_file();
    }
}

impl<F: OpenFile> Drop for FileReader<F> {
    fn drop(&mut self) {
        self.close();
    }
}

impl<F: OpenFile> std::fmt::Debug for FileReader<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileReader").finish_non_exhaustive()
    }
}

fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<A> Worker<A> {
    /// Goes on with the file step by step, until it is to be let go.
    fn run<F: OpenFile<Ask = A>>(&self, mut open: F, tell: &Tell<F::Told>) {
        let mut idle = false;
        while let Some(asks) = self.next(idle) {
            let told = catch_unwind(AssertUnwindSafe(|| {
                for ask in asks {
                    open.ask(ask);
                }
                open.step()
            }));
            let Ok(told) = told else {
                tell(F::failed(true));
                return;
            };
            idle = told.is_none();
            for told in told.into_iter().flatten() {
                tell(told);
            }
        }
    }

    /// What was asked since the last step; it waits for that while the file has nothing left to do
    /// (`idle`). `None` when the file is to be let go.
    fn next(&self, idle: bool) -> Option<VecDeque<A>> {
        let mut asks = lock(&self.asks);
        loop {
            if self.cancel.is_cancelled() {
                return None;
            }
            if !idle || !asks.is_empty() {
                return Some(std::mem::take(&mut asks));
            }
            asks = self.wake.wait(asks).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::mpsc::{self, Receiver};
    use std::time::{Duration, Instant};

    use rf_preview::text::Way;

    use super::*;
    use crate::state::text_viewer::{Ask, NoText, Place, ReadRows, Told};
    use crate::text::OpenText;

    type TextReader = FileReader<OpenText>;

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
        reader.open(at(&path), Way::Told);
        reader.ask(rows(1));
        let first = told.recv_timeout(LONG).expect("open");
        assert!(matches!(first, (1, Told::Opened(Ok(facts))) if !facts.counted));
        let second = told.recv_timeout(LONG).expect("the rows");
        assert!(
            matches!(&second, (1, Told::Rows { number: 1, rows, at: 2, facts })
                if rows.len() == 3 && rows[0].line.is_none() && !facts.counted),
            "{second:?}"
        );
        // How far the count is, now and then, and then all of them.
        let mut lines = 0;
        while lines < 4_000_000 {
            let (_, count) = told.recv_timeout(LONG).expect("the count");
            assert!(
                matches!(count, Told::Facts(facts) if facts.lines > lines
                    && facts.counted == (facts.lines == 4_000_000)),
                "{count:?}"
            );
            if let Told::Facts(facts) = count {
                lines = facts.lines;
            }
        }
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
            reader.open(at(&one), Way::Told);
            reader.ask(rows(1));
        }
        reader.open(at(&two), Way::Told);
        assert_eq!(reader.file(), 21);
        // What comes of it comes in its order; what comes of those before has their numbers.
        let next = |wanted: u64| loop {
            let (file, told) = told.recv_timeout(LONG).expect("an answer");
            assert!(file <= wanted);
            if file == wanted {
                return told;
            }
        };
        assert!(matches!(next(21), Told::Opened(Ok(_))));
        assert!(matches!(next(21), Told::Facts(facts) if facts.lines == 1));
        reader.open(at(&dir.path().join("3.txt")), Way::Told);
        assert_eq!(next(22), Told::Opened(Err(NoText::Unavailable)));
    }

    /// A share that is gone holds whoever reads from it for minutes.
    #[test]
    fn a_file_that_does_not_open_keeps_no_other_waiting() {
        let dir = tempfile::tempdir().expect("a folder");
        let path = dir.path().join("a.txt");
        std::fs::write(&path, "one\n").expect("written");
        let (go, waits) = mpsc::channel::<()>();
        let (tell, told) = mpsc::channel();
        let (tell, waits) = (Mutex::new(tell), Mutex::new(waits));
        // Telling is done on the thread of the file: here it is what takes long.
        let reader = TextReader::new(Vfs::with_local(), move |file, told| {
            if file == 1 {
                let _ = waits.lock().expect("no panic").recv_timeout(LONG);
            }
            let _ = tell.lock().expect("no panic").send((file, told));
        });
        reader.open(at(&path), Way::Told);
        std::thread::sleep(Duration::from_millis(50));
        let begun = Instant::now();
        reader.open(at(&path), Way::Told);
        let first = told.recv_timeout(LONG).expect("an answer");
        assert!(matches!(first, (2, Told::Opened(Ok(_)))), "{first:?}");
        assert!(begun.elapsed() < LONG / 2);
        drop(go);
    }

    #[test]
    fn a_closed_viewer_lets_its_file_go() {
        let dir = tempfile::tempdir().expect("a folder");
        let path = dir.path().join("a.log");
        std::fs::write(&path, b"a line of a log\n".repeat(4_000_000)).expect("written");
        let (reader, told) = reader();
        reader.open(at(&path), Way::Told);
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
