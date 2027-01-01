//! What is in the files of a list, for the columns that show it (NAV-07): how large a picture is,
//! when it was taken, how long a song plays and who plays it, how many pages a document has.
//!
//! It is read by a [`FactsPool`], away from the UI thread, and only while a list shows such a column
//! or is sorted by one: the files of the rows on screen first, and for an order those of the whole
//! folder. A tab keeps what was read with the length and the time of the file it was read of
//! ([`Known`]), so what is listed again is read again only where it changed; until then a file that
//! changed shows and sorts by what it said before.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io::{Seek, SeekFrom};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::SystemTime;

use rf_core::{Attributes, Entry, EntryKind, Facts, VPath};
use rf_preview::{pdf, told};
use rf_vfs::{CancelToken, Vfs};

use crate::loader::followed;
use crate::pane::{Paths, Row};

/// How many threads read a list. More would only make a drive that is slow slower for everything
/// else.
const WORKERS: usize = 2;
/// How many there are at most, of all lists: one that waits for a drive that does not answer ends
/// only once it does.
const MOST_THREADS: usize = 32;
/// How many there are.
static THREADS: AtomicUsize = AtomicUsize::new(0);

/// What tells one state of a file from another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub len: u64,
    pub mtime: Option<SystemTime>,
}

impl Stamp {
    pub fn of(entry: &Entry) -> Stamp {
        Stamp {
            len: entry.size,
            mtime: entry.modified,
        }
    }
}

/// Whether two rows are of the same file in the same state.
fn same(a: &Entry, b: &Entry) -> bool {
    a.name == b.name && Stamp::of(a) == Stamp::of(b)
}

/// What a file said, which is nothing when it could not be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Told {
    pub name: OsString,
    pub stamp: Stamp,
    pub facts: Arc<Facts>,
}

impl Told {
    fn new(row: &Entry, facts: Facts) -> Told {
        Told {
            name: row.name.clone(),
            stamp: Stamp::of(row),
            facts: Arc::new(facts),
        }
    }
}

/// Whether the file of `entry` has something to tell. One that is only online would be fetched for
/// it: it is left alone. One that is not there has nothing to read.
pub fn tells(entry: &Entry) -> bool {
    entry.kind == EntryKind::File
        && entry.missing.is_none()
        && !entry.attributes.contains(Attributes::OFFLINE)
        && told::tells(&entry.name)
}

/// What is known of the files of a list, by the names of its rows. Its copies are the same one: the
/// list on screen and the worker that sorts look at what the tab learns.
#[derive(Clone, Default)]
pub struct Known(Arc<Mutex<Learned>>);

#[derive(Default)]
struct Learned {
    of: HashMap<OsString, One>,
    /// How many times something new was learned.
    times: u64,
    /// Whether [`Known::unasked`] was called: somebody reads what may change without a new stamp.
    asked: bool,
    /// The items that changed since they may have been read last: what is learned of them next may
    /// be of before, so they are read once more after it.
    again: HashSet<OsString>,
}

/// What one file said.
#[derive(Clone)]
struct One {
    stamp: Stamp,
    facts: Arc<Facts>,
    /// The count of the time it said something else than before.
    learned: u64,
    /// It may say something else now, whatever its stamp is ([`Known::touched`]).
    stale: bool,
}

/// How many items that changed while nothing was known of them are kept in mind.
const MOST_AGAIN: usize = 1000;

impl Learned {
    fn is_current(&self, entry: &Entry) -> bool {
        let one = self.of.get(&entry.name);
        one.is_some_and(|one| !one.stale && one.stamp == Stamp::of(entry))
    }
}

impl Known {
    fn learned(&self) -> MutexGuard<'_, Learned> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What the file of `entry` said when it was read last. It may have changed since, and is to be
    /// read again then ([`Known::missing`]); of one that changed and will not be, nothing is known.
    pub fn of(&self, entry: &Entry) -> Option<Arc<Facts>> {
        let learned = self.learned();
        let one = learned.of.get(&entry.name)?;
        (one.stamp == Stamp::of(entry) || tells(entry)).then(|| Arc::clone(&one.facts))
    }

    /// The files among `rows` that have something to tell and were not read as they are now.
    pub fn missing<'a>(&self, rows: impl Iterator<Item = &'a Row>) -> Vec<Row> {
        let learned = self.learned();
        rows.filter(|row| !learned.is_current(row) && tells(row))
            .cloned()
            .collect()
    }

    /// The items among `rows` of which nothing was read as they are now, whatever they are: for
    /// what the system keeps beside an item (its tags).
    pub fn unasked<'a>(&self, rows: impl Iterator<Item = &'a Row>) -> Vec<Row> {
        let mut learned = self.learned();
        learned.asked = true;
        rows.filter(|row| row.missing.is_none() && !learned.is_current(row))
            .cloned()
            .collect()
    }

    /// What was read last beside the item of `entry`, which may have changed since.
    pub fn last(&self, entry: &Entry) -> Option<Arc<Facts>> {
        let learned = self.learned();
        learned
            .of
            .get(&entry.name)
            .map(|one| Arc::clone(&one.facts))
    }

    /// The system told of a change of the item `name`: what it keeps beside it may be another, with
    /// the same stamp. Until it is read again it is what it was.
    pub fn touched(&self, name: &OsStr) {
        let mut learned = self.learned();
        if !learned.asked {
            return;
        }
        if let Some(one) = learned.of.get_mut(name) {
            one.stale = true;
        }
        if learned.again.len() >= MOST_AGAIN {
            learned.again.clear();
        }
        learned.again.insert(name.to_owned());
    }

    /// Everything is to be read again. Until then it is what it was.
    pub fn all_stale(&self) {
        let mut learned = self.learned();
        learned.of.values_mut().for_each(|one| one.stale = true);
        learned.again.clear();
    }

    /// Keeps `told`, in place of what was known of the same files. A file that says what it said
    /// before changes no row and no order.
    pub fn learn(&self, told: impl IntoIterator<Item = Told>) {
        let mut learned = self.learned();
        let times = learned.times + 1;
        for each in told {
            let stale = learned.again.remove(&each.name);
            let before = learned.of.get(&each.name);
            let is_new = match before {
                Some(one) => one.facts != each.facts,
                None => *each.facts != Facts::default(),
            };
            let one = One {
                stamp: each.stamp,
                facts: each.facts,
                learned: if is_new {
                    times
                } else {
                    before.map_or(0, |one| one.learned)
                },
                stale,
            };
            learned.of.insert(each.name, one);
            if is_new {
                learned.times = times;
            }
        }
    }

    /// Forgets the files that said nothing: what kept them from it, such as another program that had
    /// one open, may be over.
    pub fn forget_silent(&self) {
        let nothing = Facts::default();
        self.learned().of.retain(|_, one| *one.facts != nothing);
    }

    /// The file called `from` has the name `to` now, and says what it said.
    pub fn renamed(&self, from: &OsStr, to: &OsStr) {
        let mut learned = self.learned();
        if let Some(one) = learned.of.remove(from) {
            learned.of.insert(to.to_owned(), one);
        }
    }

    /// Forgets the files that are none of `rows`, once those are most of what is known.
    pub fn forget_others(&self, rows: &[Row]) {
        const FEW: usize = 1000;
        let mut learned = self.learned();
        if learned.of.len() > FEW.max(rows.len().saturating_mul(2)) {
            let mut kept = HashMap::with_capacity(rows.len());
            for row in rows {
                if let Some((name, what)) = learned.of.remove_entry(&row.name) {
                    kept.insert(name, what);
                }
            }
            learned.of = kept;
        }
    }

    /// Whether the file of `entry` said something new after the first `times`.
    pub fn is_newer(&self, entry: &Entry, times: u64) -> bool {
        let learned = self.learned();
        let one = learned.of.get(&entry.name);
        one.is_some_and(|one| one.learned > times)
    }

    /// How many times something new was learned: another number, and rows may show more.
    pub fn times(&self) -> u64 {
        self.learned().times
    }
}

/// The same one, not one that knows as much.
impl PartialEq for Known {
    fn eq(&self, other: &Known) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Known {}

impl fmt::Debug for Known {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Known")
            .field(&self.learned().of.len())
            .finish()
    }
}

/// Reads one file: what it says, or nothing.
pub type ReadFacts = Arc<dyn Fn(&VPath, &CancelToken) -> Facts + Send + Sync>;

/// What the file at `path` says, read through `vfs`. One stored online only is not opened: a cloud
/// drive may have taken its content away since it was listed.
pub fn read_facts(vfs: &Vfs, path: &VPath, cancel: &CancelToken) -> Facts {
    let read = || {
        let name = path.file_name()?;
        let provider = vfs.provider(path).ok()?;
        let entry = followed(provider.as_ref(), path).ok()?;
        if entry.attributes.contains(Attributes::OFFLINE) {
            return None;
        }
        let mut stream = provider.open_read(path).ok()?;
        // It may have grown since it was listed.
        let length = stream.seek(SeekFrom::End(0)).ok()?;
        Some(told::told(&mut stream, length, name, cancel))
    };
    read().unwrap_or_default()
}

/// What the system keeps beside the item at `path`: its tags. Nothing of the item itself is read.
pub fn read_tags(path: &VPath, _cancel: &CancelToken) -> Facts {
    let tags = path.as_local().map(rf_platform::tags::tags_of);
    Facts {
        tags: tags.unwrap_or_default().into(),
        ..Facts::default()
    }
}

/// The threads that read the files of one listing. They end when this goes: at once, or when the
/// file they read lets them.
pub struct FactsPool {
    shared: Arc<Shared>,
    workers: usize,
}

struct Shared {
    /// Where the files are.
    paths: Paths,
    cancel: CancelToken,
    work: Mutex<Work>,
    wake: Condvar,
}

#[derive(Default)]
struct Work {
    /// The files on screen, and then the others, and of these the PDF files last: each needs a
    /// program of its own to be read, and one runs at a time.
    sight: VecDeque<Row>,
    rest: VecDeque<Row>,
    pdfs: VecDeque<Row>,
    /// The files of the screen that were read while they were also among the others.
    ahead: HashMap<OsString, Stamp>,
    /// What is being read now.
    now: Vec<Row>,
    pdf_runs: bool,
    ready: Vec<Told>,
    stop: bool,
}

fn is_pdf(row: &Row) -> bool {
    pdf::is_named(&row.name)
}

impl Work {
    fn next(&mut self) -> Option<Row> {
        loop {
            let runs = self.pdf_runs;
            let near = self.sight.iter().position(|row| !(runs && is_pdf(row)));
            let row = if let Some(near) = near {
                let row = self.sight.remove(near)?;
                if self.others() > 0 {
                    self.ahead.insert(row.name.clone(), Stamp::of(&row));
                }
                row
            } else {
                let queue = if self.rest.is_empty() && !runs {
                    &mut self.pdfs
                } else {
                    &mut self.rest
                };
                let row = queue.pop_front()?;
                if self.ahead.remove(&row.name) == Some(Stamp::of(&row)) {
                    continue;
                }
                row
            };
            if !self.now.iter().any(|now| same(now, &row)) {
                return Some(row);
            }
        }
    }

    fn others(&self) -> usize {
        self.rest.len() + self.pdfs.len()
    }
}

impl Shared {
    fn work(&self) -> MutexGuard<'_, Work> {
        self.work.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn run(&self, read: &ReadFacts) {
        let mut work = self.work();
        while !work.stop {
            let Some(row) = work.next() else {
                work = self.wake.wait(work).unwrap_or_else(PoisonError::into_inner);
                continue;
            };
            let pdf = is_pdf(&row);
            work.now.push(Arc::clone(&row));
            work.pdf_runs |= pdf;
            drop(work);
            let path = self.paths.of(&row);
            let facts = path
                .and_then(|path| rf_preview::guarded(|| read(&path, &self.cancel)))
                .unwrap_or_default();
            work = self.work();
            if pdf {
                work.pdf_runs = false;
                // Another thread may have waited for that.
                self.wake.notify_one();
            }
            work.now.retain(|now| !same(now, &row));
            work.ready.push(Told::new(&row, facts));
        }
    }
}

impl FactsPool {
    /// Reads the files of a listing whose rows are at `paths`.
    pub fn new(paths: Paths, read: &ReadFacts) -> FactsPool {
        let shared = Arc::new(Shared {
            paths,
            cancel: CancelToken::new(),
            work: Mutex::default(),
            wake: Condvar::new(),
        });
        let workers = (0..WORKERS)
            .filter(|_| {
                if THREADS.fetch_add(1, Ordering::AcqRel) >= MOST_THREADS {
                    THREADS.fetch_sub(1, Ordering::AcqRel);
                    return false;
                }
                let (shared, read) = (Arc::clone(&shared), Arc::clone(read));
                let thread = thread::Builder::new().name("rf-ui-facts".to_owned());
                let runs = thread.spawn(move || {
                    shared.run(&read);
                    THREADS.fetch_sub(1, Ordering::AcqRel);
                });
                if runs.is_err() {
                    THREADS.fetch_sub(1, Ordering::AcqRel);
                }
                runs.is_ok()
            })
            .count();
        FactsPool { shared, workers }
    }

    /// The files on screen, which are read before all others, in place of those of the last call.
    pub fn sight(&self, rows: Vec<Row>) {
        self.ask(|work| work.sight = rows.into());
    }

    /// The other files that are to be read, in place of those of the last call.
    pub fn rest(&self, rows: Vec<Row>) {
        self.ask(|work| {
            let (pdfs, rest): (Vec<Row>, Vec<Row>) = rows.into_iter().partition(is_pdf);
            work.rest = rest.into();
            work.pdfs = pdfs.into();
            work.ahead.clear();
        });
    }

    fn ask(&self, change: impl FnOnce(&mut Work)) {
        let mut work = self.shared.work();
        change(&mut work);
        // Nobody reads: they say nothing, and nobody waits for them.
        while self.workers == 0
            && let Some(row) = work.next()
        {
            work.ready.push(Told::new(&row, Facts::default()));
        }
        drop(work);
        self.shared.wake.notify_all();
    }

    /// What was read since the last call.
    pub fn take_ready(&self) -> Vec<Told> {
        std::mem::take(&mut self.shared.work().ready)
    }

    /// Whether as many threads as may were reading when it was made, so that it has none of its own:
    /// what it is asked for says nothing at once.
    pub fn nobody_reads(&self) -> bool {
        self.workers == 0
    }

    /// Whether nothing is to be read, is being read or waits to be taken.
    pub fn is_idle(&self) -> bool {
        let work = self.shared.work();
        work.sight.is_empty() && work.others() == 0 && work.now.is_empty() && work.ready.is_empty()
    }
}

impl Drop for FactsPool {
    fn drop(&mut self) {
        let mut work = self.shared.work();
        work.stop = true;
        drop(work);
        self.shared.cancel.cancel();
        self.shared.wake.notify_all();
    }
}

impl fmt::Debug for FactsPool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FactsPool")
            .field("workers", &self.workers)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::time::{Duration, Instant};

    use rf_core::Missing;

    use super::*;

    fn row(name: &str) -> Row {
        let mut entry = Entry::new(name, EntryKind::File);
        entry.size = 1;
        Arc::new(entry)
    }

    fn rows(names: &[&str]) -> Vec<Row> {
        names.iter().map(|name| row(name)).collect()
    }

    fn paths() -> Paths {
        let folder = if cfg!(windows) {
            r"C:\사진"
        } else {
            "/사진"
        };
        Paths::in_folder(VPath::local(folder).expect("a path"))
    }

    /// A pool that tells which file it begins to read, and reads it once it may.
    fn slow() -> (FactsPool, Receiver<String>, Sender<()>) {
        let (begins, begun) = mpsc::channel();
        let (go, may) = mpsc::channel::<()>();
        let (begins, may) = (Mutex::new(begins), Mutex::new(may));
        let read: ReadFacts = Arc::new(move |path, _| {
            let name = path.file_name().expect("a name").to_string_lossy();
            let _ = begins.lock().expect("a test").send(name.into_owned());
            let _ = may
                .lock()
                .expect("a test")
                .recv_timeout(Duration::from_secs(20));
            Facts {
                pages: Some(1),
                ..Facts::default()
            }
        });
        (FactsPool::new(paths(), &read), begun, go)
    }

    fn next(begun: &Receiver<String>) -> String {
        begun
            .recv_timeout(Duration::from_secs(20))
            .expect("it reads")
    }

    fn all_of(pool: &FactsPool, count: usize) -> Vec<String> {
        let since = Instant::now();
        let mut names = Vec::new();
        while names.len() < count && since.elapsed() < Duration::from_secs(20) {
            names.extend(
                pool.take_ready()
                    .into_iter()
                    .map(|told| told.name.to_string_lossy().into_owned()),
            );
            thread::sleep(Duration::from_millis(2));
        }
        names.sort();
        names
    }

    #[test]
    fn the_files_on_screen_are_read_before_the_others_and_none_twice() {
        let (pool, begun, go) = slow();
        let all = ["a.jpg", "b.jpg", "c.jpg", "d.jpg", "e.jpg"];
        pool.rest(rows(&all));
        // Two threads read.
        let mut first = [next(&begun), next(&begun)];
        first.sort();
        assert_eq!(first, ["a.jpg", "b.jpg"]);
        pool.sight(rows(&["d.jpg"]));
        go.send(()).expect("it waits");
        assert_eq!(next(&begun), "d.jpg");
        for _ in 0..4 {
            go.send(()).expect("it waits");
        }
        assert_eq!(all_of(&pool, 5), all);
        let mut rest = [next(&begun), next(&begun)];
        rest.sort();
        assert_eq!(rest, ["c.jpg", "e.jpg"]);
        assert!(pool.is_idle());
        assert!(begun.try_recv().is_err());
    }

    #[test]
    fn one_pdf_file_is_read_at_a_time_and_after_the_others() {
        let (pool, begun, go) = slow();
        pool.rest(rows(&["1.pdf", "2.pdf", "a.jpg"]));
        let mut first = [next(&begun), next(&begun)];
        first.sort();
        assert_eq!(first, ["1.pdf", "a.jpg"]);
        assert!(begun.recv_timeout(Duration::from_millis(100)).is_err());
        go.send(()).expect("it waits");
        go.send(()).expect("it waits");
        assert_eq!(next(&begun), "2.pdf");
        go.send(()).expect("it waits");
        assert_eq!(all_of(&pool, 3), ["1.pdf", "2.pdf", "a.jpg"]);
    }

    #[test]
    fn a_pool_that_goes_stops_what_it_reads() {
        let (told, cancelled) = mpsc::channel();
        let told = Mutex::new(told);
        let read: ReadFacts = Arc::new(move |_, cancel| {
            let since = Instant::now();
            while !cancel.is_cancelled() && since.elapsed() < Duration::from_secs(20) {
                thread::sleep(Duration::from_millis(1));
            }
            let _ = told.lock().expect("a test").send(cancel.is_cancelled());
            Facts::default()
        });
        let pool = FactsPool::new(paths(), &read);
        pool.rest(rows(&["a.jpg", "b.jpg", "c.jpg"]));
        while pool.shared.work().now.len() < WORKERS {
            thread::sleep(Duration::from_millis(1));
        }
        drop(pool);
        let next = || cancelled.recv_timeout(Duration::from_secs(20)).ok();
        assert_eq!([next(), next()], [Some(true); 2]);
        // The third is not begun, and the threads end.
        assert_eq!(next(), None);
    }

    #[test]
    fn a_pool_without_threads_says_that_nothing_is_known() {
        let pool = FactsPool {
            shared: Arc::new(Shared {
                paths: paths(),
                cancel: CancelToken::new(),
                work: Mutex::default(),
                wake: Condvar::new(),
            }),
            workers: 0,
        };
        pool.rest(rows(&["a.jpg", "b.pdf"]));
        assert_eq!(all_of(&pool, 2), ["a.jpg", "b.pdf"]);
        assert!(pool.is_idle());
    }

    #[test]
    fn what_is_known_is_of_the_file_as_it_was_read() {
        let known = Known::default();
        let first = row("a.jpg");
        let told = |row: &Row| {
            let pages = Some(3);
            Told::new(
                row,
                Facts {
                    pages,
                    ..Facts::default()
                },
            )
        };
        let missing = |row: &Row| known.missing([row].into_iter()).len();
        assert_eq!((known.of(&first), missing(&first)), (None, 1));
        known.learn([told(&first)]);
        assert_eq!(known.of(&first).expect("it was read").pages, Some(3));
        assert_eq!(missing(&first), 0);
        assert!(known.is_newer(&first, 0) && !known.is_newer(&first, 1));
        // What it says again changes no row.
        known.learn([told(&first)]);
        assert_eq!(known.times(), 1);
        // It changed: it says what it said until it is read again.
        let mut entry = Entry::clone(&first);
        entry.size = 2;
        let second = Arc::new(entry.clone());
        assert!(known.of(&second).is_some());
        assert_eq!(missing(&second), 1);
        // One that is only online now is not: nothing is known of it as it is.
        entry.attributes |= Attributes::OFFLINE;
        let away = Arc::new(entry);
        assert_eq!((known.of(&away), missing(&away)), (None, 0));
        // Nor is one of a list of many places that is not there.
        let mut gone = Entry::clone(&row("gone.jpg"));
        gone.missing = Some(Missing::Offline);
        let gone = Arc::new(gone);
        assert_eq!(missing(&gone), 0);
        assert_eq!(known.unasked([&gone].into_iter()), []);
        let mut away = Entry::clone(&first);
        away.attributes |= Attributes::OFFLINE;
        assert!(known.of(&away).is_some(), "it did not change");
        // Under another name it says the same.
        known.renamed(OsStr::new("a.jpg"), OsStr::new("b.jpg"));
        assert_eq!((known.of(&first), missing(&row("b.jpg"))), (None, 0));
        // One that said nothing is asked again when the folder is listed again.
        let silent = row("c.jpg");
        known.learn([Told::new(&silent, Facts::default())]);
        assert_eq!(missing(&silent), 0);
        known.forget_silent();
        assert_eq!((missing(&silent), missing(&row("b.jpg"))), (1, 0));
        // Those of files that are gone are forgotten, once they are many.
        known.learn((0..3000).map(|n| told(&row(&format!("{n}.jpg")))));
        known.forget_others(&rows(&["b.jpg"]));
        assert_eq!(known.learned().of.len(), 1);
        assert_eq!(missing(&row("b.jpg")), 0);
        // What has nothing to tell is not missed, nor what is only online.
        assert_eq!(missing(&row("a.txt")), 0);
        let mut online = Entry::clone(&first);
        online.attributes |= Attributes::OFFLINE;
        assert_eq!(missing(&Arc::new(online)), 0);
    }

    #[test]
    fn a_file_is_read_as_the_columns_show_it() {
        let folder = tempfile::tempdir().expect("a folder");
        let path = folder.path().join("a.gif");
        std::fs::write(&path, b"GIF89a\x28\0\x18\0").expect("a file");
        let vfs = Vfs::with_local();
        let read = |path: &Path| {
            let path = VPath::local(path).expect("a path");
            read_facts(&vfs, &path, &CancelToken::new())
        };
        assert_eq!(read(&path).size, Some((40, 24)));
        assert_eq!(read(&folder.path().join("none.gif")), Facts::default());
    }

    #[test]
    fn a_file_stored_online_only_since_it_was_listed_is_not_opened() {
        let folder = tempfile::tempdir().expect("a folder");
        let path = folder.path().join("a.gif");
        std::fs::write(&path, b"GIF89a\x28\0\x18\0").expect("a file");
        let opened = Arc::new(AtomicUsize::new(0));
        let heard = Arc::clone(&opened);
        let vfs = crate::test_provider::Hooked::vfs(
            |_, entry| entry.attributes |= Attributes::OFFLINE,
            move |_| {
                heard.fetch_add(1, Ordering::SeqCst);
            },
        );
        let path = VPath::local(&path).expect("a path");
        let facts = read_facts(&vfs, &path, &CancelToken::new());
        assert_eq!(facts, Facts::default());
        assert_eq!(opened.load(Ordering::SeqCst), 0);
    }
}
