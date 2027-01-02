//! The list of a collection ([`crate::collections`]): each of its items is looked at where it is, on
//! whatever drive. An item that is not there any more has a row too, which says so
//! ([`Entry::missing`]).
//!
//! The drives are asked apart, each by threads of its own, so that one that does not answer (a server
//! that is gone, a disk that spins up) holds up its own items alone. What is not known after
//! [`PATIENCE`] shows by its name, and is filled in when the answer comes. Nothing watches the items.
//! What is to go into a collection is looked at in the same way ([`to_keep`]), and so is all that wears a label
//! or a tag ([`super::wearing`]).
//!
//! A question to such a drive cannot be taken back, so its threads stay until it answers, also when the
//! tab has left. However often a list asks again, no more threads wait for one drive than
//! [`ASK_ONE_DRIVE`] ([`Asking`]). What the labels and tags have to know of the drives is asked by the same
//! threads ([`super::disks`]).

use std::collections::{HashMap, VecDeque};
use std::ffi::OsStr;
use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use rf_core::{Entry, EntryKind, ErrorKind, Missing, VPath};
use rf_vfs::{CancelToken, Change, Vfs};

use super::{LoadEvent, LoadRequest, Worker, emit, is_folder, why_missing};
use crate::collections::{Items, Kept, row_name};
use crate::counting::desk::Desk;
use crate::pane::put_in_order;

/// How long the list waits for its items before it shows those it knows.
pub(super) const PATIENCE: Duration = Duration::from_secs(1);
/// How often what came in since is shown, and how often a tab that left is noticed.
const TICK: Duration = Duration::from_millis(100);
/// The most threads that ask one drive: a server answers several questions at once.
const ASK_ONE_DRIVE: usize = 4;
/// So many items of a drive make another thread for it worth its while.
const ITEMS_FOR_ONE: usize = 64;
/// The most drives that are asked apart; those beyond are asked together.
const DRIVES: usize = 32;

/// The row of `item` by what is kept of it alone.
pub(super) fn row_of(item: &Kept) -> Entry {
    let kind = if item.dir {
        EntryKind::Dir
    } else {
        EntryKind::File
    };
    let mut entry = Entry::new(row_name(&item.path), kind);
    entry.label = item.path.file_name().map(OsStr::to_os_string);
    entry
}

/// The row of `item` as it is now. Blocks.
pub(super) fn look(vfs: &Vfs, item: &Kept) -> Entry {
    match vfs
        .provider(&item.path)
        .and_then(|provider| provider.stat(&item.path))
    {
        Ok(mut entry) => {
            // By the name it is known by, whatever case or form of it the disk says.
            entry.label = item.path.file_name().map(OsStr::to_os_string);
            entry.name = row_name(&item.path);
            entry
        }
        Err(error) => {
            let mut entry = row_of(item);
            entry.missing = match error.kind() {
                ErrorKind::NotFound | ErrorKind::NotADirectory => {
                    Some(why_missing(vfs, &item.path))
                }
                ErrorKind::Disconnected | ErrorKind::TimedOut => Some(Missing::Offline),
                // It is there, and does not let itself be looked at.
                _ => None,
            };
            entry
        }
    }
}

/// Which of `paths` can be put in a collection, or can have a label, and how many others cannot. Blocks, but
/// not for a drive that does not answer: once nothing has come for [`PATIENCE`], what is left goes in as a
/// file.
pub(super) fn to_keep(
    vfs: &Vfs,
    asking: &Asking,
    paths: &[VPath],
    most: usize,
) -> (Vec<Kept>, usize) {
    // For what is beyond the `most` there is no room, and it is not worth a look.
    let (looked_at, rest) = paths.split_at(paths.len().min(most));
    // A drive has no parent.
    let can = |path: &&VPath| path.as_local().is_some() && path.parent().is_some();
    let file = |path: &VPath| Kept {
        path: path.clone(),
        dir: false,
    };
    let mut gone = looked_at.iter().filter(|path| !can(path)).count();
    let items: Items = looked_at.iter().filter(can).map(file).collect();
    let items: Arc<[Kept]> = items.list().into();
    let mut found: Vec<Option<Kept>> = items.iter().cloned().map(Some).collect();
    let cancel = CancelToken::new();
    let (tell, told) = mpsc::channel();
    let mut questions = Questions {
        vfs,
        cancel: &cancel,
        asking,
        items: &items,
        teller: teller(vfs, &items),
        waiting: by_drive(&items),
        tell: Some(tell),
    };
    let (mut left, mut last) = (found.len(), Instant::now());
    while left > 0 && last.elapsed() < PATIENCE {
        questions.go_on();
        match told.recv_timeout(TICK) {
            Ok((at, entry)) => {
                if entry.missing == Some(Missing::Gone) {
                    found[at] = None;
                    gone += 1;
                } else if let Some(item) = &mut found[at] {
                    item.dir = entry.kind == EntryKind::Dir;
                }
                left -= 1;
                last = Instant::now();
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    cancel.cancel();
    let found = found.into_iter().flatten();
    (found.chain(rest.iter().map(file)).collect(), gone)
}

/// What tells the drive of `path` from others by the path alone, without a look at a disk that may not
/// answer: the drive or the share on Windows, and the folder that drives are usually mounted on
/// elsewhere; empty for the disk of the system there.
pub(super) fn drive_of(path: &Path) -> PathBuf {
    let parts: Vec<&OsStr> = path
        .components()
        .filter_map(|part| match part {
            Component::Prefix(prefix) => Some(prefix.as_os_str()),
            Component::Normal(name) => Some(name),
            _ => None,
        })
        .collect();
    let is = |at: usize, name: &str| parts.get(at).is_some_and(|part| *part == name);
    let taken = if cfg!(windows) || is(0, "Volumes") || is(0, "mnt") {
        if cfg!(windows) { 1 } else { 2 }
    } else if is(0, "media") {
        3
    } else if is(0, "run") && is(1, "media") {
        4
    } else {
        0
    };
    parts.iter().take(taken).collect()
}

/// The top folder of the drive of `path` ([`drive_of`]).
fn root_of(path: &Path) -> PathBuf {
    let top = path.ancestors().last().unwrap_or(path);
    if cfg!(windows) {
        top.to_path_buf()
    } else {
        top.join(drive_of(path))
    }
}

/// Something to ask a drive.
pub(super) type Question = Box<dyn FnOnce() + Send>;

/// How many threads ask each drive now, for all the lists of a [`super::Loader`], and what waits for one of
/// them.
#[derive(Clone, Default)]
pub(super) struct Asking(Arc<Mutex<HashMap<PathBuf, Drive>>>);

#[derive(Default)]
struct Drive {
    threads: usize,
    waiting: VecDeque<Question>,
}

impl fmt::Debug for Asking {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Asking")
            .field("drives", &self.drives().len())
            .finish()
    }
}

impl Asking {
    fn drives(&self) -> MutexGuard<'_, HashMap<PathBuf, Drive>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Leave for one more thread to ask `drive`, for as long as it is held; `None` while the drive has
    /// as many as it may have.
    fn one_more(&self, drive: &Path) -> Option<Turn> {
        let mut drives = self.drives();
        let asked = drives.entry(drive.to_path_buf()).or_default();
        self.turn_at(drive, asked)
    }

    fn turn_at(&self, drive: &Path, asked: &mut Drive) -> Option<Turn> {
        if asked.threads >= ASK_ONE_DRIVE {
            return None;
        }
        asked.threads += 1;
        Some(Turn {
            asking: self.clone(),
            drive: drive.to_path_buf(),
        })
    }

    /// Has a thread put `question` to `drive` as soon as the drive takes one more, and returns at once. A
    /// drive that does not answer leaves it waiting, without a thread of its own.
    pub(super) fn soon(&self, drive: &Path, question: Question) {
        let mut drives = self.drives();
        let asked = drives.entry(drive.to_path_buf()).or_default();
        asked.waiting.push_back(question);
        drop(drives);
        self.go_on(drive);
    }

    /// Starts a thread for what waits for `drive`, when there is anything and the drive takes one more.
    fn go_on(&self, drive: &Path) {
        let mut drives = self.drives();
        let Some(asked) = drives.get_mut(drive) else {
            return;
        };
        if asked.waiting.is_empty() {
            return;
        }
        let Some(turn) = self.turn_at(drive, asked) else {
            return;
        };
        let first = asked.waiting.pop_front();
        drop(drives);
        let asks = move || {
            let mut question = first;
            while let Some(ask) = question {
                ask();
                question = turn.next();
            }
        };
        // Without a thread it is not asked: who waits for it goes without the answer. It was taken from
        // those that wait, so that the turn, which goes too, does not try the same again for ever.
        let _ = std::thread::Builder::new()
            .name("rf-ui-disks".into())
            .spawn(asks);
    }
}

/// The leave of one thread to ask a drive.
struct Turn {
    asking: Asking,
    drive: PathBuf,
}

impl Turn {
    /// What waits for the drive the longest.
    fn next(&self) -> Option<Question> {
        let mut drives = self.asking.drives();
        drives.get_mut(&self.drive)?.waiting.pop_front()
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let mut drives = self.asking.drives();
        if let Some(asked) = drives.get_mut(&self.drive) {
            asked.threads -= 1;
            if asked.threads == 0 && asked.waiting.is_empty() {
                drives.remove(&self.drive);
            }
        }
        drop(drives);
        // Something may have come since this thread looked.
        self.asking.go_on(&self.drive);
    }
}

/// Items that are asked for together.
#[derive(Debug, Default)]
struct Asked {
    /// The drive they are on ([`drive_of`]), or the first of those that are asked together.
    drive: PathBuf,
    /// Their places among the items.
    places: Vec<usize>,
    /// They are all on one drive that can be unplugged or out of reach.
    removable: bool,
}

/// The items of each drive.
fn by_drive(items: &[Kept]) -> Vec<Asked> {
    let mut drives: Vec<Asked> = Vec::new();
    let mut known: HashMap<PathBuf, usize> = HashMap::new();
    for (at, item) in items.iter().enumerate() {
        let drive = item.path.as_local().map(drive_of).unwrap_or_default();
        let removable = !drive.as_os_str().is_empty();
        let next = known.len().min(DRIVES - 1);
        let number = *known.entry(drive.clone()).or_insert(next);
        if number == drives.len() {
            drives.push(Asked {
                drive,
                places: Vec::new(),
                removable,
            });
        }
        drives[number].places.push(at);
    }
    if known.len() > DRIVES {
        drives[DRIVES - 1].removable = false;
    }
    drives
}

/// What tells the row of an item by its place among them: as it is kept when its drive is known to be away
/// (`true`), else by a look at it, which blocks.
pub(super) type Teller = Arc<dyn Fn(usize, bool) -> Entry + Send + Sync>;

/// The one for the `items` of a collection.
fn teller(vfs: &Vfs, items: &Arc<[Kept]>) -> Teller {
    let (vfs, items) = (vfs.clone(), Arc::clone(items));
    Arc::new(move |at, is_away| {
        let item = &items[at];
        if is_away {
            let mut entry = row_of(item);
            entry.missing = Some(Missing::Offline);
            entry
        } else {
            look(&vfs, item)
        }
    })
}

/// The same as `teller`, which tells of `items`, once what `sizes` knows of a folder among them is of the disk
/// that is there now.
fn minding(sizes: Desk, items: &Arc<[Kept]>, teller: Teller) -> Teller {
    let items = Arc::clone(items);
    Arc::new(move |at, is_away| {
        let entry = teller(at, is_away);
        if entry.kind == EntryKind::Dir && entry.missing.is_none() {
            sizes.listed(&items[at].path);
        }
        entry
    })
}

/// The look at every item of a collection, on threads of their own.
struct Questions<'a> {
    vfs: &'a Vfs,
    /// Nobody waits for the answers any more.
    cancel: &'a CancelToken,
    asking: &'a Asking,
    items: &'a Arc<[Kept]>,
    teller: Teller,
    /// What no thread asks for yet: the drive has as many threads as it may have, of lists that wait
    /// for it still.
    waiting: Vec<Asked>,
    /// Where each item goes with its place, as soon as it is known; `None` once all are asked for.
    tell: Option<Sender<(usize, Entry)>>,
}

impl Questions<'_> {
    /// Has threads ask for what no thread asks for yet, as far as the drives take more of them.
    fn go_on(&mut self) {
        let Some(tell) = self.tell.take() else {
            return;
        };
        for asked in std::mem::take(&mut self.waiting) {
            if let Some(asked) = self.ask(asked, &tell) {
                self.waiting.push(asked);
            }
        }
        if !self.waiting.is_empty() {
            self.tell = Some(tell);
        }
    }

    /// Has the items `asked` of a drive looked at; gives them back when the drive takes no thread now.
    fn ask(&self, asked: Asked, tell: &Sender<(usize, Entry)>) -> Option<Asked> {
        let hands = asked
            .places
            .len()
            .div_ceil(ITEMS_FOR_ONE)
            .min(ASK_ONE_DRIVE);
        let turns = (0..hands).map_while(|_| self.asking.one_more(&asked.drive));
        let turns: Vec<Turn> = turns.collect();
        if turns.is_empty() {
            return Some(asked);
        }
        // The next one to ask for, and whether the drive itself is away: asked once, when the first item
        // is out of reach, since that may be a part of the drive alone (a server that another serves).
        let shared = Arc::new((asked, AtomicUsize::new(0), OnceLock::new()));
        for turn in turns {
            let (vfs, cancel) = (self.vfs.clone(), self.cancel.clone());
            let (items, shared, tell) = (Arc::clone(self.items), Arc::clone(&shared), tell.clone());
            let teller = Arc::clone(&self.teller);
            let asks = move || {
                let _turn = turn;
                let (asked, next, away) = &*shared;
                while let Some(&at) = asked.places.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if cancel.is_cancelled() {
                        return;
                    }
                    let item = &items[at];
                    let entry = teller(at, away.get() == Some(&true));
                    // Each question to a server that is gone may take long: two are enough.
                    if asked.removable && entry.missing == Some(Missing::Offline) {
                        away.get_or_init(|| {
                            let root = item.path.as_local().map(root_of).map(VPath::local);
                            !matches!(root, Some(Ok(root)) if is_folder(&vfs, &root))
                        });
                    }
                    if tell.send((at, entry)).is_err() {
                        return;
                    }
                }
            };
            // Without a thread the items show by what is kept of them.
            let _ = std::thread::Builder::new()
                .name("rf-ui-collected".into())
                .spawn(asks);
        }
        None
    }
}

impl Worker {
    /// The work of a `request` for the collection of `items`: one [`LoadEvent::Listed`], and
    /// [`LoadEvent::Changes`] for what is known only later.
    pub(super) fn send_collected(&self, request: &LoadRequest, items: &Arc<Items>) {
        let generation = request.generation;
        let items: Arc<[Kept]> = items.list().into();
        let list = |known: Vec<Option<Entry>>| {
            let known = known.into_iter().zip(items.iter());
            let mut entries: Vec<Entry> = known
                .map(|(known, item)| known.unwrap_or_else(|| row_of(item)))
                .collect();
            let sort = request.sort;
            put_in_order(&mut entries, sort, &request.aside_for(sort));
            emit(
                &self.shared,
                LoadEvent::Listed {
                    generation,
                    entries,
                },
            );
            let places = items.iter().map(|item| &item.path);
            self.look(generation).at_items(places, &request.stickers);
        };
        let later = |known: Vec<(usize, Entry)>| {
            let changes = known.into_iter().map(|(_, entry)| Change::Upsert(entry));
            let changes = changes.collect();
            emit(
                &self.shared,
                LoadEvent::Changes {
                    generation,
                    changes,
                },
            );
        };
        // It has few items: what is not known by then waits for a drive.
        let is_enough = |start: Instant, _| start.elapsed() >= PATIENCE;
        let teller = teller(&self.vfs, &items);
        self.ask_for(&items, teller, &is_enough, &mut { list }, &later);
    }

    /// Has `teller` tell the rows of `items`, on threads for each drive. `list` gets those that are known once
    /// all are, or once it `is_enough` by when that began and when the last one came; `later` gets the others
    /// with their places, as they come. Nobody gets any once the tab has left.
    pub(super) fn ask_for(
        &self,
        items: &Arc<[Kept]>,
        teller: Teller,
        is_enough: &dyn Fn(Instant, Instant) -> bool,
        list: &mut dyn FnMut(Vec<Option<Entry>>),
        later: &dyn Fn(Vec<(usize, Entry)>),
    ) {
        let teller = match &self.sizes {
            Some(sizes) => minding(sizes.clone(), items, teller),
            None => teller,
        };
        let (tell, told) = mpsc::channel();
        let mut questions = Questions {
            vfs: &self.vfs,
            cancel: &self.cancel,
            asking: &self.asking,
            items,
            teller,
            waiting: by_drive(items),
            tell: Some(tell),
        };
        let mut left = items.len();
        let mut known: Vec<Option<Entry>> = vec![None; left];
        let start = Instant::now();
        let mut last = start;
        while left > 0 && !is_enough(start, last) {
            questions.go_on();
            match told.recv_timeout(TICK) {
                Ok((at, entry)) => {
                    known[at] = Some(entry);
                    left -= 1;
                    last = Instant::now();
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if self.cancel.is_cancelled() {
                return;
            }
        }
        list(known);
        while left > 0 && !self.cancel.is_cancelled() {
            questions.go_on();
            let first = match told.recv_timeout(TICK) {
                Ok(first) => first,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            // What comes within a moment goes in one piece.
            std::thread::sleep(TICK);
            let known: Vec<(usize, Entry)> =
                std::iter::once(first).chain(told.try_iter()).collect();
            left -= known.len();
            if !self.cancel.is_cancelled() {
                later(known);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;

    use rf_core::{Error, Result, Scheme, VPath};
    use rf_vfs::{
        CancelToken, Capabilities, DeleteMode, Deleted, DiskSpace, LocalProvider, Provider,
        ReadStream, RenameMode, SortSpec, WatchHandle, WatchSink, WriteMode, WriteStream,
    };

    use super::*;
    use crate::collections::{MOST_ITEMS, collection_path};
    use crate::gathered::Source;
    use crate::loader::{LoadTicket, Loader, Snapshot};
    use crate::pane::Aside;

    /// How long a test waits for what should come.
    const WAIT: Duration = Duration::from_secs(20);
    /// How long a test waits for what should not come.
    const QUIET: Duration = Duration::from_millis(300);

    /// The disks of a test: what is asked of them, and the local one's answer, but that the names
    /// with `held` in them wait for the test, and that nothing below `away` is there.
    #[derive(Debug)]
    struct Disks {
        local: LocalProvider,
        asked: Mutex<Vec<VPath>>,
        gate: Mutex<Receiver<()>>,
        away: Option<PathBuf>,
        /// A folder that is there, with all in it that is not `away`, without being on a disk.
        there: Option<PathBuf>,
    }

    impl Disks {
        fn new(away: Option<PathBuf>) -> (Arc<Disks>, Sender<()>) {
            let (open, gate) = mpsc::channel();
            let disks = Disks {
                local: LocalProvider::new(),
                asked: Mutex::default(),
                gate: Mutex::new(gate),
                away,
                there: None,
            };
            (Arc::new(disks), open)
        }

        fn asked(&self) -> usize {
            self.asked.lock().expect("no test panicked").len()
        }
    }

    impl Provider for Disks {
        fn scheme(&self) -> Scheme {
            Scheme::Local
        }

        fn capabilities(&self, path: &VPath) -> Capabilities {
            self.local.capabilities(path)
        }

        fn stat(&self, path: &VPath) -> Result<Entry> {
            self.asked.lock().expect("alone").push(path.clone());
            let name = path.shown_name().unwrap_or_default();
            if name.to_string_lossy().contains("held") {
                // Bounded, so that a failing test cannot leave a thread waiting for ever.
                let _ = self.gate.lock().expect("alone").recv_timeout(WAIT);
            }
            let on_it = |away: &PathBuf| path.as_local().is_some_and(|at| at.starts_with(away));
            let is_there = self.there.as_ref().is_some_and(on_it);
            if self.away.as_ref().is_some_and(on_it) {
                let gone = std::io::ErrorKind::NetworkUnreachable;
                return Err(Error::io("stat", path.clone(), gone.into()));
            }
            if is_there {
                return Ok(Entry::new(name, EntryKind::Dir));
            }
            self.local.stat(path)
        }

        fn list(
            &self,
            dir: &VPath,
            cancel: &CancelToken,
            sink: &mut dyn FnMut(Vec<Entry>),
        ) -> Result<()> {
            self.local.list(dir, cancel, sink)
        }

        fn create_dir(&self, path: &VPath) -> Result<()> {
            self.local.create_dir(path)
        }

        fn create_file(&self, path: &VPath) -> Result<()> {
            self.local.create_file(path)
        }

        fn rename(&self, from: &VPath, to: &VPath, mode: RenameMode) -> Result<()> {
            self.local.rename(from, to, mode)
        }

        fn delete(&self, path: &VPath, mode: DeleteMode) -> Result<Deleted> {
            self.local.delete(path, mode)
        }

        fn open_read(&self, path: &VPath) -> Result<Box<dyn ReadStream>> {
            self.local.open_read(path)
        }

        fn open_write(&self, path: &VPath, mode: WriteMode) -> Result<Box<dyn WriteStream>> {
            self.local.open_write(path, mode)
        }

        fn space(&self, path: &VPath) -> Result<Option<DiskSpace>> {
            self.local.space(path)
        }

        fn watch(&self, dir: &VPath, sink: WatchSink) -> Result<WatchHandle> {
            self.local.watch(dir, sink)
        }
    }

    fn at(path: &Path) -> VPath {
        VPath::local(path).expect("a local path")
    }

    fn file(path: &Path) -> Kept {
        Kept {
            path: at(path),
            dir: false,
        }
    }

    fn loader(disks: Arc<Disks>) -> Loader {
        let mut vfs = Vfs::new();
        vfs.register(disks);
        Loader::new(vfs)
    }

    /// Lists the collection of `items` on `disks`.
    fn list(disks: Arc<Disks>, items: Vec<Kept>) -> (LoadTicket, Receiver<LoadEvent>) {
        list_on(&loader(disks), items)
    }

    fn list_on(loader: &Loader, items: Vec<Kept>) -> (LoadTicket, Receiver<LoadEvent>) {
        let (tell, told) = mpsc::channel();
        let request = LoadRequest {
            generation: 1,
            path: collection_path("모음"),
            sort: SortSpec::default(),
            deep: None,
            aside: Aside::default(),
            kept: Some(Source::Items(Arc::new(items.into_iter().collect()))),
            stickers: Snapshot::default(),
        };
        let ticket = loader.request(request, move |event| {
            // The test may have stopped listening.
            let _ = tell.send(event);
        });
        (ticket, told)
    }

    /// The label of each row, its size, and why it is not there.
    type Seen = Vec<(String, u64, Option<Missing>)>;

    fn seen<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> Seen {
        let seen = entries.into_iter().map(|entry| {
            let name = entry.shown_name().to_string_lossy().into_owned();
            (name, entry.size, entry.missing)
        });
        seen.collect()
    }

    fn listed(told: &Receiver<LoadEvent>) -> Vec<Entry> {
        match told.recv_timeout(WAIT).expect("a list") {
            LoadEvent::Listed { entries, .. } => entries,
            other => panic!("not a list: {other:?}"),
        }
    }

    #[test]
    fn a_collection_lists_items_of_many_folders() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("one/sub")).expect("made");
        std::fs::create_dir(root.join("two")).expect("made");
        std::fs::write(root.join("one/b.txt"), "12345").expect("written");
        std::fs::write(root.join("two/a.txt"), "1").expect("written");
        std::fs::write(root.join("two/b.txt"), "123").expect("written");
        let sub = Kept {
            path: at(&root.join("one/sub")),
            dir: true,
        };
        let files = ["one/b.txt", "two/a.txt", "two/b.txt"].map(|name| file(&root.join(name)));
        let items = [vec![sub.clone()], files.to_vec()].concat();
        let (disks, _open) = Disks::new(None);
        let (_ticket, told) = list(disks, items);
        let entries = listed(&told);
        let names: Vec<_> = entries.iter().map(|entry| entry.name.clone()).collect();
        // By name, the folder first, and two of one name are two rows, each at its own address.
        assert_eq!(names[..2], [row_name(&sub.path), row_name(&files[1].path)]);
        assert_eq!(names.len(), 4);
        assert!(names.contains(&row_name(&files[0].path)));
        assert!(names.contains(&row_name(&files[2].path)));
        let labels: Vec<_> = seen(&entries).into_iter().map(|row| row.0).collect();
        assert_eq!(labels, ["sub", "a.txt", "b.txt", "b.txt"]);
        // Nothing else comes: nothing watches the items.
        assert!(told.recv_timeout(QUIET).is_err());
    }

    #[test]
    fn what_is_gone_is_told() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let root = dir.path();
        std::fs::write(root.join("here"), "123").expect("written");
        let away = root.join("server");
        let items = [root.join("gone"), root.join("here"), away.join("on it")];
        let (disks, _open) = Disks::new(Some(away));
        let (_ticket, told) = list(disks, items.iter().map(|path| file(path)).collect());
        assert_eq!(
            seen(&listed(&told)),
            [
                ("gone".to_owned(), 0, Some(Missing::Gone)),
                ("here".to_owned(), 3, None),
                ("on it".to_owned(), 0, Some(Missing::Offline)),
            ]
        );
    }

    #[test]
    fn a_drive_that_does_not_answer_holds_nothing_up() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let root = dir.path();
        for name in ["a", "held"] {
            std::fs::write(root.join(name), "123").expect("written");
        }
        let (disks, open) = Disks::new(None);
        let items = ["a", "held"].map(|name| file(&root.join(name)));
        let start = Instant::now();
        let (_ticket, told) = list(disks, items.to_vec());
        let first = seen(&listed(&told));
        assert!(start.elapsed() >= PATIENCE, "it waits a moment for all");
        // It shows by its name until the drive answers.
        assert_eq!(
            first,
            [("a".to_owned(), 3, None), ("held".to_owned(), 0, None)]
        );
        open.send(()).expect("the drive waits");
        match told.recv_timeout(WAIT).expect("the rest") {
            LoadEvent::Changes { changes, .. } => {
                let [Change::Upsert(entry)] = changes.as_slice() else {
                    panic!("not the one item: {changes:?}");
                };
                assert_eq!(entry.name, row_name(&items[1].path));
                assert_eq!(seen([entry]), [("held".to_owned(), 3, None)]);
            }
            other => panic!("not the rest: {other:?}"),
        }
        // That was all.
        assert!(told.recv_timeout(QUIET).is_err());
    }

    #[test]
    fn the_work_stops_for_a_tab_that_left() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let (disks, open) = Disks::new(None);
        // One thread asks for them, and waits at the first.
        let items = (0..ITEMS_FOR_ONE).map(|n| file(&dir.path().join(format!("held {n}"))));
        let (ticket, told) = list(Arc::clone(&disks), items.collect());
        let deadline = Instant::now() + WAIT;
        while disks.asked() == 0 {
            assert!(Instant::now() < deadline, "nothing was asked");
            std::thread::sleep(Duration::from_millis(1));
        }
        drop(ticket);
        // The drive answers, and nothing more is asked of it.
        open.send(()).expect("the drive waits");
        drop(open);
        assert!(told.recv_timeout(QUIET).is_err(), "nothing is told");
        while Arc::strong_count(&disks) > 1 {
            assert!(Instant::now() < deadline, "the threads end");
            std::thread::sleep(Duration::from_millis(1));
        }
        // The first one was asked for, and the folder above it to tell why it is not there.
        assert!(disks.asked() <= 2, "{} questions", disks.asked());
    }

    /// What is asked of it meanwhile waits, without a thread of its own, and is not lost.
    #[test]
    fn a_drive_that_does_not_answer_gets_no_more_threads() {
        let asking = Asking::default();
        let (drive, other) = (Path::new("one"), Path::new("other"));
        let (begin, begun) = mpsc::channel();
        let (answer, answers) = mpsc::channel::<()>();
        let answers = Arc::new(Mutex::new(answers));
        let count = ASK_ONE_DRIVE + 3;
        for number in 0..count {
            let (begin, answers) = (begin.clone(), Arc::clone(&answers));
            asking.soon(
                drive,
                Box::new(move || {
                    let _ = begin.send(number);
                    let _ = answers.lock().expect("alone").recv_timeout(WAIT);
                }),
            );
        }
        let next = || begun.recv_timeout(WAIT).expect("it is asked");
        let mut asked: Vec<usize> = (0..ASK_ONE_DRIVE).map(|_| next()).collect();
        assert!(begun.recv_timeout(QUIET).is_err(), "no more wait for it");
        assert!(asking.one_more(drive).is_none());
        // Another drive is asked all the same.
        let begin = begin.clone();
        asking.soon(
            other,
            Box::new(move || {
                let _ = begin.send(count);
            }),
        );
        assert_eq!(next(), count);

        for _ in 0..count {
            answer.send(()).expect("the drive waits");
        }
        asked.extend((ASK_ONE_DRIVE..count).map(|_| next()));
        asked.sort_unstable();
        assert_eq!(asked, (0..count).collect::<Vec<_>>());
        let asked = Instant::now();
        while !asking.drives().is_empty() {
            assert!(asked.elapsed() < WAIT, "the threads end");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn a_server_that_is_gone_is_not_asked_for_each_item() {
        let server = if cfg!(windows) {
            r"\\server\share"
        } else {
            "/mnt/server"
        };
        let (disks, _open) = Disks::new(Some(PathBuf::from(server)));
        let items: Vec<Kept> = (0..20)
            .map(|n| file(&Path::new(server).join(n.to_string())))
            .collect();
        let (_ticket, told) = list(Arc::clone(&disks), items);
        let entries = listed(&told);
        assert_eq!(entries.len(), 20);
        let away = |entry: &Entry| entry.missing == Some(Missing::Offline);
        assert!(entries.iter().all(away));
        // For the first one, and for the share.
        assert_eq!(disks.asked(), 2);
    }

    /// A part of a server that is out of reach (another machine's folder, shown there) says nothing of the
    /// rest of it.
    #[test]
    fn one_dead_spot_does_not_take_the_drive_away() {
        let share = root_of(Path::new(if cfg!(windows) {
            r"\\server\share\a"
        } else {
            "/mnt/server/a"
        }));
        let (mut disks, _open) = Disks::new(Some(share.join("dead")));
        Arc::get_mut(&mut disks).expect("alone").there = Some(share.clone());
        let items = ["dead/a", "dead/b", "c", "d"].map(|name| file(&share.join(name)));
        let (_ticket, told) = list(disks, items.to_vec());
        let entries = listed(&told);
        let away = entries
            .iter()
            .filter(|entry| entry.missing == Some(Missing::Offline));
        let away: Vec<_> = away
            .map(|entry| entry.shown_name().to_os_string())
            .collect();
        assert_eq!(away, ["a", "b"]);
    }

    #[test]
    fn what_does_not_answer_goes_in_as_it_is() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let root = dir.path();
        std::fs::create_dir(root.join("folder")).expect("made");
        for name in ["file", "held"] {
            std::fs::write(root.join(name), "1").expect("written");
        }
        let (disks, _open) = Disks::new(None);
        let names = ["held", "folder", "gone", "file"];
        let mut paths = names.map(|name| at(&root.join(name))).to_vec();
        let top = root.ancestors().last().expect("a root");
        paths.push(at(top));
        let start = Instant::now();
        let (items, gone) = loader(disks).items_to_keep(&paths, MOST_ITEMS);
        assert!(start.elapsed() < WAIT, "it does not wait for the drive");
        let kept: Vec<_> = items.iter().map(|item| (&item.path, item.dir)).collect();
        // Those it has not asked for behind the one that is held go in too.
        assert!(kept.contains(&(&paths[0], false)));
        assert!(!kept.iter().any(|(path, _)| **path == paths[4]), "no drive");
        assert!(gone >= 1);
    }

    #[test]
    fn what_goes_into_a_collection_is_looked_at() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let root = dir.path();
        std::fs::create_dir(root.join("folder")).expect("made");
        std::fs::write(root.join("file"), "1").expect("written");
        let (disks, _open) = Disks::new(None);
        let paths = ["file", "gone", "folder"].map(|name| at(&root.join(name)));
        let (items, gone) = loader(disks).items_to_keep(&paths, MOST_ITEMS);
        let kept: Vec<_> = items.iter().map(|item| (&item.path, item.dir)).collect();
        assert_eq!(kept, [(&paths[0], false), (&paths[2], true)]);
        assert_eq!(gone, 1);
    }

    /// Every look at a list whose drive does not answer leaves a thread that waits for it: there are
    /// no more of them than a drive may have, and the list that is left is filled in once it answers.
    #[test]
    fn a_drive_that_does_not_answer_is_not_asked_ever_more() {
        let dir = tempfile::tempdir().expect("a temp dir");
        std::fs::write(dir.path().join("held"), "123").expect("written");
        let (disks, open) = Disks::new(None);
        let loader = loader(Arc::clone(&disks));
        let list = || list_on(&loader, vec![file(&dir.path().join("held"))]);
        let looks = ASK_ONE_DRIVE + 3;
        for look in 1..looks {
            let (ticket, _told) = list();
            let deadline = Instant::now() + WAIT;
            while disks.asked() < look.min(ASK_ONE_DRIVE) {
                assert!(Instant::now() < deadline, "look {look} was not asked");
                std::thread::sleep(Duration::from_millis(1));
            }
            drop(ticket);
        }
        let (_ticket, told) = list();
        let by_name = [("held".to_owned(), 0, None)];
        assert_eq!(seen(&listed(&told)), by_name);
        assert_eq!(disks.asked(), ASK_ONE_DRIVE);
        for _ in 0..=ASK_ONE_DRIVE {
            open.send(()).expect("the drive waits");
        }
        match told.recv_timeout(WAIT).expect("the rest") {
            LoadEvent::Changes { changes, .. } => {
                let [Change::Upsert(entry)] = changes.as_slice() else {
                    panic!("not the one item: {changes:?}");
                };
                assert_eq!(seen([entry]), [("held".to_owned(), 3, None)]);
            }
            other => panic!("not the rest: {other:?}"),
        }
    }

    #[test]
    fn the_drives_are_asked_apart() {
        let root = if cfg!(windows) { r"\\nas\" } else { "/mnt/" };
        let of = |drives: usize| -> Vec<Kept> {
            let paths = (0..drives * 2).map(|n| format!("{root}{}/{n}", n % drives));
            paths.map(|path| file(Path::new(&path))).collect()
        };
        let asked = by_drive(&of(3));
        assert_eq!(asked.len(), 3);
        assert_eq!(asked[1].places, [1, 4]);
        assert!(asked.iter().all(|one| one.removable));
        // The last ones share their threads, and one of them says nothing of the others.
        let asked = by_drive(&of(DRIVES + 2));
        assert_eq!(asked.len(), DRIVES);
        assert_eq!(asked[DRIVES - 1].places.len(), 6);
        assert!(!asked[DRIVES - 1].removable);
        assert!(asked[0].removable);
    }

    #[cfg(unix)]
    #[test]
    fn drives_are_told_apart_by_their_paths() {
        let drive = |path: &str| drive_of(Path::new(path));
        assert_eq!(drive("/home/a/b"), drive("/etc/c"));
        assert_ne!(drive("/mnt/nas/a"), drive("/mnt/usb/a"));
        assert_eq!(drive("/mnt/nas/a"), drive("/mnt/nas/b/c"));
        assert_ne!(drive("/Volumes/USB/a"), drive("/Users/a"));
        assert_ne!(drive("/media/me/A/x"), drive("/media/me/B/x"));
        assert_ne!(drive("/run/media/me/A/x"), drive("/run/media/me/B/x"));
    }

    #[cfg(windows)]
    #[test]
    fn drives_are_told_apart_by_their_paths() {
        let drive = |path: &str| drive_of(Path::new(path));
        assert_eq!(drive(r"C:\a\b"), drive(r"C:\c"));
        assert_ne!(drive(r"C:\a"), drive(r"D:\a"));
        assert_ne!(drive(r"\\server\one\a"), drive(r"\\server\two\a"));
        assert_eq!(drive(r"\\server\one\a"), drive(r"\\server\one\b\c"));
    }
}
