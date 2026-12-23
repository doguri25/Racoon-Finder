//! [`ArchiveProvider`]: the archives that are open, and the provider's calls on them.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fmt;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Read};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant, SystemTime};

use rf_core::{
    ArchiveProblem, Attributes, Entry, EntryKind, Error, ErrorKind, FileId, Os, Result, Scheme,
    VPath, VolumeId,
};
use rf_vfs::{
    CancelToken, Capabilities, Changes, DeleteMode, Deleted, DiskSpace, Extras, LIST_BATCH_SIZE,
    LinkTarget, LocalProvider, MakeStream, PackError, PackHow, Packing, Password, Provider,
    ReadStream, Reading, RenameMode, WatchHandle, WatchSink, WriteMode, WriteStream,
};

use crate::changes::Fates;
use crate::format::Format;
use crate::index::{
    Items, MAX_ITEMS, MAX_LINK, NodeId, ROOT, RawName, Shape, Tree, is_double, is_mac_file,
};
use crate::names::NameEncoding;
use crate::parts::Beside;
use crate::pass::{self, Pass, Way};
use crate::source::{Part, Parts, Spool};
use crate::stream::{Backend, ItemStream, Stoppable, unlocked};
use crate::write::Anew;
use crate::{cab, disc, packed, parts, rar, sevenz, tar, write, zip};

/// How many archives stay open, whatever they weigh: the list of one is in memory until it is the
/// longest unused.
const OPEN: usize = 8;
/// How many more stay open for as long as all of them weigh little ([`Book::weight`]): a job on many
/// comes to each more than once.
const OPEN_IF_LIGHT: usize = 64;
const LIGHT: usize = 200_000;
/// How long an archive's file is taken for unchanged without a look at it. A listing always looks.
const TRUSTED: Duration = Duration::from_secs(1);
/// How often a wait for another thread's reading looks whether it is cancelled.
const LOOK_UP: Duration = Duration::from_millis(50);
/// How deep an archive can be in others.
const MAX_NESTING: usize = 16;
/// How many links are followed to reach an item.
const MAX_LINKS: usize = 40;
/// How many bytes of the targets of links that were read are kept for each archive.
const MAX_LINKS_KEPT: usize = 16 << 20;
/// How much of an item is unpacked at most to see whether a password that is given is right.
const PROVED: u64 = 16 << 20;

/// What a listing of an archive shows, for every archive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// Leaves out what macOS adds for itself (`__MACOSX`, `.DS_Store`).
    pub hide_mac_files: bool,
    /// Composes the names (NFC): macOS decomposes them, and other systems show such a name in
    /// pieces.
    pub compose_names: bool,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            hide_mac_files: true,
            compose_names: Os::CURRENT != Os::MacOs,
        }
    }
}

/// The provider of `archive://` addresses. It reads: nothing in an archive is made, renamed or
/// deleted through it.
pub struct ArchiveProvider {
    /// Where what is kept for a while goes: an archive that is in another one.
    temp: PathBuf,
    options: Mutex<Options>,
    /// What the user chose, by the archive's file. For as long as the app runs.
    encodings: Mutex<HashMap<VPath, NameEncoding>>,
    /// The passwords that were right, by the archive's file, the latest first. For as long as the
    /// app runs.
    passwords: Mutex<HashMap<VPath, Vec<Password>>>,
    /// The archives that are open, the latest used last.
    open: Mutex<Vec<Arc<Book>>>,
    /// What threads said they read ([`Provider::reading`]).
    jobs: Jobs,
}

/// Files of an archive: their places in its list, and their sizes.
type Files = Vec<(usize, u64)>;
type Jobs = Arc<Mutex<Vec<Arc<Job>>>>;

/// What a thread said it is about to read.
struct Job {
    thread: ThreadId,
    cancel: CancelToken,
    archives: Vec<Held>,
}

/// An archive a job reads. The job has it to its end as it was at the start: were it read anew, it
/// might be another one by then, and what the job has of it already would not fit the rest.
struct Held {
    file: VPath,
    /// Its root.
    place: Place,
    /// When its file was last seen to be the one that was read.
    checked: Mutex<Instant>,
    /// The passwords that were right for it, the latest first. Who else had them may have them
    /// forgotten before the job is done.
    passwords: Mutex<Vec<Password>>,
    pass: Option<Arc<Pass>>,
}

/// What a job holds while it reads.
struct Lease {
    jobs: Jobs,
    mine: Arc<Job>,
}

impl Reading for Lease {}

impl Drop for Lease {
    fn drop(&mut self) {
        lock(&self.jobs).retain(|job| !Arc::ptr_eq(job, &self.mine));
    }
}

impl fmt::Debug for Lease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let files = self.mine.archives.iter().map(|held| &held.file);
        f.debug_struct("Lease")
            .field("archives", &files.collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

/// An archive that something asked for.
struct Book {
    /// Its file.
    file: VPath,
    state: Mutex<State>,
    /// Told when a reading ends.
    read: Condvar,
}

impl Book {
    /// What it costs to keep it, in items of a list. One that is in another archive is unpacked in
    /// a file for as long.
    fn weight(&self) -> usize {
        let state = lock(&self.state);
        let items = state.archive.as_ref();
        let items = items.map_or(0, |archive| archive.items.as_slice().len());
        match self.file.scheme() {
            Scheme::Local => items,
            _ => items + LIGHT / OPEN,
        }
    }
}

#[derive(Default)]
struct State {
    /// Whether a thread is reading it now.
    reading: bool,
    /// When its file was last seen to be the one that was read.
    checked: Option<Instant>,
    archive: Option<Arc<Archive>>,
    tree: Option<(Shape, Arc<Tree>)>,
}

/// An archive as it was read.
struct Archive {
    /// Tells it from other archives, and from a disk.
    volume: VolumeId,
    stamp: Stamp,
    /// Its other files, when it is in volumes, as they were.
    volumes: Vec<(VPath, Stamp)>,
    items: Items,
    backend: Arc<dyn Backend>,
    /// What its names are most likely in.
    guessed: NameEncoding,
    /// Where its links lead, by their place in the list, as far as that was read from the bytes of
    /// an item: in a stream of many, that means to go through all in front of it.
    links: Mutex<Links>,
}

#[derive(Default)]
struct Links {
    texts: HashMap<usize, Arc<[u8]>>,
    len: usize,
}

/// What tells an archive's file from another one in its place.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
    /// The system's mark of a file from the internet.
    origin: Option<Box<[u8]>>,
    /// Of the archive this one is in.
    outer: Option<Box<Stamp>>,
}

/// An archive, and one node of it.
#[derive(Clone)]
struct Place {
    archive: Arc<Archive>,
    tree: Arc<Tree>,
    node: NodeId,
    encoding: NameEncoding,
}

/// Holds a book for the one thread that reads it, and lets go of it whatever happens.
struct Turn<'a>(&'a Book);

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        lock(&self.0.state).reading = false;
        self.0.read.notify_all();
    }
}

/// Nothing here is left half changed by a panic: each lock guards one value that is put in whole.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Opens the archive that the file `name` with the bytes of `file` is, or is a part of; `None` when
/// it is none this app reads.
fn open_any(
    file: &Parts,
    name: &OsStr,
    beside: &mut Beside<'_>,
    passwords: &[Password],
    cancel: &CancelToken,
) -> io::Result<Option<(Items, Arc<dyn Backend>)>> {
    let whole = parts::joined(file, name, beside)?;
    let (parts, name) = (whole.parts, whole.name);
    let text = name.to_string_lossy();
    let opened = match Format::of(&mut parts.reader(), &text)? {
        Some(Format::Zip) => zip::open(parts, cancel),
        Some(Format::Tar) => tar::open(parts, cancel),
        Some(Format::Packed(codec)) => packed::open(parts, codec, &text, cancel),
        Some(Format::SevenZ) => sevenz::open(parts, passwords, cancel),
        Some(Format::Rar) => rar::open(&parts, &name, beside, passwords, cancel),
        Some(Format::Disc) => disc::open(parts, cancel),
        Some(Format::Cab) => cab::open(parts, cancel),
        None => return Ok(None),
    };
    match opened {
        Err(error)
            if whole.may_go_on && ArchiveProblem::of(&error) == Some(ArchiveProblem::Damaged) =>
        {
            Err(ArchiveProblem::PartMissing.into())
        }
        opened => opened.map(Some),
    }
}

impl ArchiveProvider {
    /// A provider that keeps what it must keep for a while in files of the folder `temp`, which it
    /// makes when it is not there.
    pub fn new(temp: PathBuf) -> ArchiveProvider {
        ArchiveProvider {
            temp,
            options: Mutex::default(),
            encodings: Mutex::default(),
            passwords: Mutex::default(),
            open: Mutex::default(),
            jobs: Arc::default(),
        }
    }

    /// The folder for what is kept for a while, there by now. Without it, what does not fit in
    /// memory fails then with its reason.
    fn temp(&self) -> PathBuf {
        let _ = std::fs::create_dir_all(&self.temp);
        self.temp.clone()
    }

    pub fn options(&self) -> Options {
        *lock(&self.options)
    }

    pub fn set_options(&self, options: Options) {
        *lock(&self.options) = options;
    }

    /// Reads the names of the archive in `file` in this encoding from now on.
    pub fn set_encoding(&self, file: &VPath, encoding: NameEncoding) {
        lock(&self.encodings).insert(file.clone(), encoding);
    }

    /// The encoding that was chosen for the archive in `file`.
    pub fn encoding(&self, file: &VPath) -> NameEncoding {
        lock(&self.encodings).get(file).copied().unwrap_or_default()
    }

    /// The passwords for the archive in `file`, the likeliest first.
    fn passwords(&self, file: &VPath) -> Vec<Password> {
        let mut passwords = lock(&self.passwords).get(file).cloned().unwrap_or_default();
        self.with_held(file, |held| {
            for password in &*lock(&held.passwords) {
                if !passwords.contains(password) {
                    passwords.push(password.clone());
                }
            }
        });
        passwords
    }

    /// The jobs of the thread that calls, the latest last.
    fn jobs(&self) -> Vec<Arc<Job>> {
        let me = thread::current().id();
        let jobs = lock(&self.jobs);
        jobs.iter()
            .filter(|job| job.thread == me)
            .cloned()
            .collect()
    }

    /// What stops the job of the thread that calls, when it has one.
    fn cancel(&self) -> CancelToken {
        self.jobs()
            .last()
            .map_or_else(CancelToken::new, |job| job.cancel.clone())
    }

    /// Gives `with` the archive in `file` as the job of the thread that calls has it.
    fn with_held<T>(&self, file: &VPath, with: impl FnOnce(&Held) -> T) -> Option<T> {
        let jobs = self.jobs();
        let mut held = jobs.iter().rev().flat_map(|job| &job.archives);
        held.find(|held| held.file == *file).map(with)
    }

    /// The archive a job has, which must still be the one in its file.
    fn still(&self, held: &Held, fresh: bool, cancel: &CancelToken, deep: usize) -> Result<Place> {
        let Held { file, place, .. } = held;
        let trusted = lock(&held.checked).elapsed() < TRUSTED && !fresh;
        if !trusted {
            let now = self.stamp(file, fresh, cancel, deep)?;
            if !self.is_as_it_was(&place.archive, &now, fresh, cancel, deep) {
                return Err(Error::io(
                    "open",
                    file.clone(),
                    ArchiveProblem::Changed.into(),
                ));
            }
            *lock(&held.checked) = Instant::now();
        }
        Ok(place.clone())
    }

    /// Whether `archive` is still the one in its files, the first of which is `now`.
    fn is_as_it_was(
        &self,
        archive: &Archive,
        now: &Stamp,
        fresh: bool,
        cancel: &CancelToken,
        deep: usize,
    ) -> bool {
        let mut volumes = archive.volumes.iter();
        archive.stamp == *now
            && volumes.all(|(file, stamp)| {
                let now = self.stamp(file, fresh, cancel, deep);
                now.is_ok_and(|now| now == *stamp)
            })
    }

    /// The book of the archive in `file`, now the latest used.
    fn book(&self, file: &VPath) -> Arc<Book> {
        let mut open = lock(&self.open);
        let book = match open.iter().position(|book| book.file == *file) {
            Some(at) => open.remove(at),
            None => Arc::new(Book {
                file: file.clone(),
                state: Mutex::default(),
                read: Condvar::new(),
            }),
        };
        open.push(Arc::clone(&book));
        let mut weight: usize = open.iter().map(|book| book.weight()).sum();
        while open.len() > OPEN && (open.len() > OPEN_IF_LIGHT || weight > LIGHT) {
            weight = weight.saturating_sub(open.remove(0).weight());
        }
        book
    }

    /// The archive `path` is in and its node there. `fresh` looks at the archive's file even when
    /// it was just looked at.
    fn place(&self, path: &VPath, fresh: bool, cancel: &CancelToken, deep: usize) -> Result<Place> {
        let file = path
            .holder()
            .ok_or_else(|| Error::Unsupported(format!("{path} is in no archive")))?;
        if deep > MAX_NESTING {
            return Err(Error::Unsupported(format!(
                "{file} is in too many archives"
            )));
        }
        let mut place = self.archive(&file, fresh, cancel, deep)?;
        let names = path.segments().unwrap_or_default();
        place.node = place
            .tree
            .find(names.iter().map(String::as_str))
            .ok_or_else(|| missing("find", path))?;
        Ok(place)
    }

    /// The archive in `file`, at its root: as it was read before when it is still the same, and
    /// read now when it is not. A second thread that asks for it meanwhile waits. A job keeps the
    /// one it has.
    fn archive(
        &self,
        file: &VPath,
        fresh: bool,
        cancel: &CancelToken,
        deep: usize,
    ) -> Result<Place> {
        if let Some(held) = self.with_held(file, |held| self.still(held, fresh, cancel, deep)) {
            return held;
        }
        let book = self.book(file);
        let mut state = lock(&book.state);
        while state.reading {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            state = book
                .read
                .wait_timeout(state, LOOK_UP)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        let shape_of = |archive: &Archive| self.shape(file, archive);
        let trusted = state.checked.is_some_and(|at| at.elapsed() < TRUSTED) && !fresh;
        if let (true, Some(archive), Some((shape, tree))) = (trusted, &state.archive, &state.tree)
            && *shape == shape_of(archive)
        {
            return Ok(Place {
                archive: Arc::clone(archive),
                tree: Arc::clone(tree),
                node: ROOT,
                encoding: shape.encoding,
            });
        }
        state.reading = true;
        // Unless this comes to its end, nobody has seen that it is still the same.
        state.checked = None;
        let known = state.archive.clone();
        let known_tree = state.tree.clone();
        drop(state);
        let turn = Turn(&book);

        let stamp = self.stamp(file, fresh, cancel, deep)?;
        let same = known.filter(|archive| self.is_as_it_was(archive, &stamp, fresh, cancel, deep));
        let (archive, known_tree) = match same {
            Some(archive) => (archive, known_tree),
            None => (Arc::new(self.read(file, stamp, cancel, deep)?), None),
        };
        let shape = shape_of(&archive);
        let tree = match known_tree {
            Some((known, tree)) if known == shape => tree,
            _ => Tree::of(archive.items.as_slice(), shape, cancel)
                .map(Arc::new)
                .map_err(|error| {
                    if cancel.is_cancelled() {
                        Error::Cancelled
                    } else {
                        Error::io("list", file.clone(), error)
                    }
                })?,
        };
        let mut state = lock(&book.state);
        state.checked = Some(Instant::now());
        state.archive = Some(Arc::clone(&archive));
        state.tree = Some((shape, Arc::clone(&tree)));
        drop(state);
        drop(turn);
        Ok(Place {
            archive,
            tree,
            node: ROOT,
            encoding: shape.encoding,
        })
    }

    fn shape(&self, file: &VPath, archive: &Archive) -> Shape {
        let options = self.options();
        Shape {
            os: Os::CURRENT,
            encoding: match self.encoding(file) {
                NameEncoding::Auto => archive.guessed,
                chosen => chosen,
            },
            hide_mac_files: options.hide_mac_files,
            compose: options.compose_names,
        }
    }

    /// What the archive's file `file` is now.
    fn stamp(&self, file: &VPath, fresh: bool, cancel: &CancelToken, deep: usize) -> Result<Stamp> {
        let (entry, origin, outer) = match file.scheme() {
            Scheme::Local => {
                let origin = rf_platform::origin_mark(file).map(Vec::into_boxed_slice);
                (LocalProvider::new().stat_target(file)?, origin, None)
            }
            Scheme::Archive => {
                let place = self.place(file, fresh, cancel, deep + 1)?;
                let place = self.followed(place, file)?;
                let stamp = place.archive.stamp.clone();
                (place.entry(), None, Some(Box::new(stamp)))
            }
            scheme => {
                return Err(Error::Unsupported(format!(
                    "an archive on {scheme} is not opened"
                )));
            }
        };
        if entry.kind != EntryKind::File {
            let refused = rf_platform::fsops::not_a_regular_file();
            return Err(Error::io("open", file.clone(), refused));
        }
        Ok(Stamp {
            len: entry.size,
            modified: entry.modified,
            origin,
            outer,
        })
    }

    /// Reads the list of the archive in `file`.
    fn read(
        &self,
        file: &VPath,
        stamp: Stamp,
        cancel: &CancelToken,
        deep: usize,
    ) -> Result<Archive> {
        let failed = |error: io::Error| {
            let locked = [ErrorKind::PasswordNeeded, ErrorKind::PasswordWrong];
            let problem = ArchiveProblem::of(&error).map(ArchiveProblem::kind);
            if cancel.is_cancelled() {
                Error::Cancelled
            } else if problem.is_some_and(|problem| locked.contains(&problem)) {
                // Of what is in the file: a password is for that.
                Error::io("list", VPath::archive(file), error)
            } else {
                Error::io("open", file.clone(), error)
            }
        };
        let first = Parts::new(vec![self.part(file, &stamp, cancel, deep)?]);
        let name = file.file_name().unwrap_or_default();
        let passwords = self.passwords(file);
        let mut volumes = Vec::new();
        // Why the file of a volume was not opened.
        let mut refused = None;
        let mut beside = |name: &OsStr| {
            let path = file.parent().and_then(|dir| dir.join(name).ok());
            let Some(path) = path else {
                return Ok(None);
            };
            let opened = self
                .stamp(&path, false, cancel, deep)
                .and_then(|stamp| Ok((self.part(&path, &stamp, cancel, deep)?, stamp)));
            match opened {
                Ok((part, stamp)) => {
                    volumes.push((path, stamp));
                    Ok(Some(Parts::new(vec![part])))
                }
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    let missing = ArchiveProblem::PartMissing.into();
                    refused = Some(Error::io("open", path, missing));
                    Ok(None)
                }
                Err(error) => {
                    refused = Some(error);
                    Err(ArchiveProblem::PartMissing.into())
                }
            }
        };
        let opened = open_any(&first, name, &mut beside, &passwords, cancel);
        let opened = opened.map_err(|error| match ArchiveProblem::of(&error) {
            Some(ArchiveProblem::PartMissing) => refused.unwrap_or_else(|| failed(error)),
            _ => failed(error),
        })?;
        let Some((items, backend)) = opened else {
            return Err(Error::Unsupported(format!("{file} is no archive")));
        };
        // The same each time, so that an item is the same one when the archive is read again.
        let mut volume = DefaultHasher::new();
        (file, &stamp).hash(&mut volume);
        Ok(Archive {
            volume: VolumeId(volume.finish()),
            stamp,
            volumes,
            guessed: items.encoding(),
            items,
            backend,
            links: Mutex::default(),
        })
    }

    /// The bytes of the file `file`, which is what `stamp` says. One in another archive is unpacked
    /// first: its reader has to jump about.
    fn part(&self, file: &VPath, stamp: &Stamp, cancel: &CancelToken, deep: usize) -> Result<Part> {
        if file.scheme() == Scheme::Local {
            return Ok(Part::File {
                path: file.clone(),
                len: stamp.len,
                modified: stamp.modified,
            });
        }
        let place = self.place(file, false, cancel, deep + 1)?;
        let inner = self.open_item(place, file)?;
        match Spool::fill(&mut Stoppable(inner, cancel.clone()), &self.temp()) {
            Ok(spool) => Ok(Part::Spooled(Arc::new(spool))),
            Err(_) if cancel.is_cancelled() => Err(Error::Cancelled),
            Err(error) => Err(Error::io("open", file.clone(), error)),
        }
    }

    /// Opens the item at `place`, which is at `path`, following a link.
    fn open_item(&self, place: Place, path: &VPath) -> Result<ItemStream> {
        let place = self.followed(place, path)?;
        let failed = |error| Error::io("open", path.clone(), error);
        let at = place
            .tree
            .item(place.node)
            .filter(|_| place.entry().kind == EntryKind::File)
            .ok_or_else(|| failed(rf_platform::fsops::not_a_regular_file()))?;
        let file = path.holder().unwrap_or_else(|| path.clone());
        let pass = self.pass(&place);
        self.open_at(&place, at, self.passwords(&file), pass.clone())
            .map_err(|error| match pass {
                Some(pass) if pass.is_cancelled() => Error::Cancelled,
                _ => failed(error),
            })
    }

    /// The pass this thread has said it reads the archive of `place` with.
    fn pass(&self, place: &Place) -> Option<Arc<Pass>> {
        let jobs = self.jobs();
        let mut held = jobs.iter().rev().flat_map(|job| &job.archives);
        held.find(|held| Arc::ptr_eq(&held.place.archive, &place.archive))
            .and_then(|held| held.pass.clone())
    }

    fn open_at(
        &self,
        place: &Place,
        at: usize,
        passwords: Vec<Password>,
        pass: Option<Arc<Pass>>,
    ) -> io::Result<ItemStream> {
        let size = place.archive.items.as_slice()[at].size;
        let backend = Arc::clone(&place.archive.backend);
        let reopen = Arc::new(move || {
            pass.as_ref()
                .and_then(|pass| pass.open(at, &passwords))
                .unwrap_or_else(|| pass::open(&*backend, at, &passwords))
        });
        ItemStream::open(reopen, size, self.temp(), self.cancel())
    }

    /// The text of the link at `place`.
    fn link_text(&self, place: &Place, path: &VPath) -> Result<String> {
        let failed = |error| Error::io("read the link", path.clone(), error);
        let at = place
            .tree
            .item(place.node)
            .ok_or_else(|| missing("read the link", path))?;
        let item = &place.archive.items.as_slice()[at];
        match item.link.as_deref() {
            Some(RawName::Text(text)) => return Ok(text.to_string()),
            Some(RawName::Bytes(text)) => {
                return Ok(link_in(text.to_vec(), place.encoding));
            }
            None => {}
        }
        if usize::try_from(item.size).map_or(true, |size| size > MAX_LINK) {
            return Err(failed(ArchiveProblem::Damaged.into()));
        }
        let known = lock(&place.archive.links).texts.get(&at).cloned();
        if let Some(text) = known {
            return Ok(link_in(text.to_vec(), place.encoding));
        }
        let mut text = Vec::new();
        let file = path.holder().unwrap_or_else(|| path.clone());
        self.open_at(place, at, self.passwords(&file), self.pass(place))
            .and_then(|mut stream| stream.read_to_end(&mut text))
            .map_err(failed)?;
        let mut links = lock(&place.archive.links);
        if links.len + text.len() <= MAX_LINKS_KEPT && !links.texts.contains_key(&at) {
            links.len += text.len();
            links.texts.insert(at, text.as_slice().into());
        }
        drop(links);
        Ok(link_in(text, place.encoding))
    }

    /// `place`, or what the link there leads to in the end. A link that leads out of the archive
    /// leads to nothing.
    fn followed(&self, mut place: Place, path: &VPath) -> Result<Place> {
        let mut links = 0;
        // The names still to go, the next one last.
        let mut ahead: Vec<String> = Vec::new();
        loop {
            if place.entry().kind == EntryKind::Symlink {
                links += 1;
                let text = self.link_text(&place, path)?;
                if links > MAX_LINKS || text.starts_with('/') || text.is_empty() {
                    return Err(missing("follow", path));
                }
                ahead.extend(text.split('/').rev().map(str::to_owned));
                place.node = place.tree.parent(place.node);
            }
            let Some(name) = ahead.pop() else {
                return Ok(place);
            };
            place.node = match &*name {
                "" | "." => place.node,
                ".." if place.node == ROOT => return Err(missing("follow", path)),
                ".." => place.tree.parent(place.node),
                name => place
                    .tree
                    .child(place.node, name)
                    .ok_or_else(|| missing("follow", path))?,
            };
        }
    }

    /// Makes `password` the first to try on the archive in `file`.
    fn remember(&self, file: VPath, password: &Password) {
        fn first(known: &mut Vec<Password>, password: &Password) {
            known.retain(|known| known != password);
            known.insert(0, password.clone());
        }
        self.with_held(&file, |held| first(&mut lock(&held.passwords), password));
        first(lock(&self.passwords).entry(file).or_default(), password);
    }

    /// Reads the list of an archive that needs a password for that, as `locked` says of it.
    fn unlock_list(&self, locked: Error, password: &Password, cancel: &CancelToken) -> Result<()> {
        let file = match &locked {
            Error::Io { path, .. } => path.holder(),
            _ => None,
        };
        let Some(file) = file else {
            return Err(locked);
        };
        let known = self.passwords(&file).contains(password);
        self.remember(file.clone(), password);
        let read = self.archive(&file, false, cancel, 0);
        if read.is_err() && !known {
            // Others may be right, for what was in the file before or comes back to it.
            let mut passwords = lock(&self.passwords);
            if let Some(passwords) = passwords.get_mut(&file) {
                passwords.retain(|known| known != password);
            }
        }
        read.map(drop)
    }

    /// Whether the archive with the root `archive`, which is at `place`, can be made again.
    fn can_repack(archive: &VPath, place: &Place) -> bool {
        let of_a_disk = archive
            .holder()
            .is_some_and(|file| file.scheme() == Scheme::Local);
        of_a_disk && place.archive.volumes.is_empty() && place.archive.backend.repacks()
    }

    /// Reads up to `most` bytes of the locked item `at` of the archive at `place` with `password`. Only
    /// the end of an item tells for certain that it was right.
    fn try_on(
        &self,
        place: &Place,
        at: usize,
        password: &Password,
        most: u64,
        cancel: &CancelToken,
    ) -> io::Result<()> {
        let passwords = vec![password.clone()];
        let backend = &place.archive.backend;
        let from: Box<dyn Read> = match backend.way(at) {
            // What is first there tells as well, and is there at once.
            Way::In { run, .. } => {
                let mut run = backend.start(run, &passwords)?;
                run.advance()?;
                Box::new(run)
            }
            Way::Alone => Box::new(self.open_at(place, at, passwords, None)?),
        };
        let mut from = Stoppable(from, cancel.clone()).take(most);
        io::copy(&mut from, &mut io::sink()).map(drop)
    }

    /// The password of what is locked in the archive in `file`, the root of which is at `root`; `None`
    /// when nothing is. It is one that is known and has opened an item to its end: those that are
    /// known may be of an archive that was there before, and an old lock lets one in 256 wrong ones
    /// through at first. What is locked with a wrong one is lost.
    fn proven(
        &self,
        root: &Place,
        file: &VPath,
        cancel: &CancelToken,
    ) -> io::Result<Option<Password>> {
        let Some(at) = ArchiveProvider::locked_item(root) else {
            return Ok(None);
        };
        unlocked(self.passwords(file), |password| {
            self.try_on(root, at, &password, u64::MAX, cancel)?;
            Ok(Some(password))
        })
    }

    /// A locked item to try a password on: the one at `place`, or the smallest in the folder
    /// there.
    fn locked_item(place: &Place) -> Option<usize> {
        let items = place.archive.items.as_slice();
        let mut folders = vec![place.node];
        let mut found: Option<usize> = None;
        while let Some(node) = folders.pop() {
            folders.extend(place.tree.children(node));
            if let Some(at) = place.tree.item(node)
                && items[at].attributes.contains(Attributes::ENCRYPTED)
                && !place.tree.is_dir(node)
                && found.is_none_or(|found| items[at].size < items[found].size)
            {
                found = Some(at);
            }
        }
        found
    }
}

impl Stamp {
    /// The mark of the file that holds it all.
    fn origin(&self) -> Option<&[u8]> {
        match &self.outer {
            Some(outer) => outer.origin(),
            None => self.origin.as_deref(),
        }
    }

    /// How many bytes it takes where it is packed most.
    fn packed(&self) -> u64 {
        let outer = self.outer.as_ref().map(|outer| outer.packed());
        outer.map_or(self.len, |outer| outer.min(self.len))
    }
}

/// The target of a link: in UTF-8 when it is that, whatever the names are in.
fn link_in(text: Vec<u8>, encoding: NameEncoding) -> String {
    String::from_utf8(text).unwrap_or_else(|text| encoding.read(text.as_bytes()))
}

impl Place {
    /// Adds to `files` every file at the node and below it with its size, and every link with its
    /// target in its bytes, in the order a job comes to them: as the lists have them, what is in a
    /// folder before what is after it. When the job is to `follow` links, it has what they lead to
    /// in their place, which `followed` gives.
    fn add_files(
        &self,
        files: &mut Files,
        followed: Option<&dyn Fn(NodeId) -> Option<NodeId>>,
        cancel: &CancelToken,
    ) {
        enum Step {
            To(NodeId),
            /// All in the last of the folders above was come to.
            Up,
        }
        let items = self.archive.items.as_slice();
        let mut above = Vec::new();
        let mut steps = vec![Step::To(self.node)];
        while let Some(step) = steps.pop() {
            let Step::To(mut node) = step else {
                above.pop();
                continue;
            };
            // Links can lead to one folder again and again.
            if files.len() >= MAX_ITEMS || cancel.is_cancelled() {
                return;
            }
            let kind_of = |node| {
                let item = self.tree.item(node).map(|at| (at, &items[at]));
                match item {
                    _ if self.tree.is_dir(node) => (EntryKind::Dir, item),
                    Some((_, listed)) => (listed.kind, item),
                    None => (EntryKind::Other, item),
                }
            };
            let (mut kind, mut item) = kind_of(node);
            if kind == EntryKind::Symlink
                && let Some(followed) = followed
            {
                let Some(target) = followed(node) else {
                    continue;
                };
                node = target;
                (kind, item) = kind_of(node);
            }
            match (kind, item) {
                (EntryKind::Dir, _) if above.contains(&node) => {}
                (EntryKind::Dir, _) => {
                    above.push(node);
                    steps.push(Step::Up);
                    let children = self.tree.children(node).iter().rev();
                    steps.extend(children.map(|&child| Step::To(child)));
                }
                (EntryKind::File, Some((at, item))) => files.push((at, item.size)),
                (EntryKind::Symlink, Some((at, item))) if item.link.is_none() => {
                    files.push((at, item.size));
                }
                _ => {}
            }
        }
    }

    fn entry(&self) -> Entry {
        self.entry_of(self.node)
    }

    /// What a listing shows of `node`.
    fn entry_of(&self, node: NodeId) -> Entry {
        let items = self.archive.items.as_slice();
        let mut entry = self.tree.entry(node, items, Os::CURRENT);
        entry.volume_id = Some(self.archive.volume);
        entry.file_id = Some(FileId(node.into()));
        entry
    }
}

fn missing(op: &'static str, path: &VPath) -> Error {
    Error::io(op, path.clone(), io::ErrorKind::NotFound.into())
}

/// An archive is only read.
fn read_only(op: &'static str, path: &VPath) -> Error {
    Error::io(op, path.clone(), io::ErrorKind::ReadOnlyFilesystem.into())
}

impl fmt::Debug for ArchiveProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let open = lock(&self.open);
        f.debug_struct("ArchiveProvider")
            .field("temp", &self.temp)
            .field(
                "open",
                &open.iter().map(|book| &book.file).collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

impl Provider for ArchiveProvider {
    fn pack(
        &self,
        into: Box<dyn MakeStream>,
        how: &PackHow,
        cancel: &CancelToken,
    ) -> io::Result<Box<dyn Packing>> {
        write::start(into, how, cancel)
    }

    fn repacks(&self, archive: &VPath) -> bool {
        let place = self.place(archive, false, &self.cancel(), 0);
        place.is_ok_and(|place| Self::can_repack(archive, &place))
    }

    fn leaves_out(&self, path: &VPath, kind: EntryKind, beside: &dyn Fn(&str) -> bool) -> bool {
        let way = path.segments().unwrap_or_default();
        let is_double = || {
            let name = way.last().filter(|_| kind != EntryKind::Dir);
            name.is_some_and(|name| is_double(name, beside))
        };
        self.options().hide_mac_files && (is_mac_file(way) || is_double())
    }

    fn repacked(&self, archive: &VPath) {
        // The archives in it are others as well.
        let file = archive.outermost();
        lock(&self.open).retain(|book| book.file.outermost() != file);
    }

    fn repack(
        &self,
        archive: &VPath,
        into: Box<dyn MakeStream>,
        changes: &Changes,
        cancel: &CancelToken,
        moved: &mut dyn FnMut(u64),
    ) -> Result<Box<dyn Packing>> {
        let place = self.place(archive, true, cancel, 0)?;
        if !Self::can_repack(archive, &place) {
            return Err(read_only("change", archive));
        }
        let failed = |error| {
            if cancel.is_cancelled() {
                Error::Cancelled
            } else {
                Error::io("change", archive.clone(), error)
            }
        };
        let file = archive.holder().unwrap_or_else(|| archive.clone());
        let Archive { items, backend, .. } = &*place.archive;
        let shape = self.shape(&file, &place.archive);
        let fates = Fates::of(items.as_slice(), shape, changes, cancel).map_err(failed)?;
        let key = if changes.adds {
            self.proven(&place, &file, cancel).map_err(failed)?
        } else {
            None
        };
        let mut anew = Anew {
            items: items.as_slice(),
            fates: &fates,
            passwords: &self.passwords(&file),
            key,
            cancel,
            moved,
        };
        let mut packing = backend.repack(into, &mut anew).map_err(failed)?;
        for way in &fates.bare {
            let mut entry = Entry::new(way.last().map_or("", String::as_str), EntryKind::Dir);
            entry.modified = Some(SystemTime::now());
            packing.dir(way, &entry).map_err(|error| {
                let (PackError::Item(error) | PackError::Archive(error)) = error;
                failed(error)
            })?;
        }
        Ok(packing)
    }

    fn scheme(&self) -> Scheme {
        Scheme::Archive
    }

    /// `WRITE` where a job can change the archive. No single call does: every one of them would write
    /// the archive anew (see [`Provider::repack`]).
    fn capabilities(&self, path: &VPath) -> Capabilities {
        let root = path.holder().map(|file| VPath::archive(&file));
        if root.is_some_and(|root| self.repacks(&root)) {
            Capabilities::WRITE
        } else {
            Capabilities::empty()
        }
    }

    fn list(
        &self,
        dir: &VPath,
        cancel: &CancelToken,
        sink: &mut dyn FnMut(Vec<Entry>),
    ) -> Result<()> {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let place = self.place(dir, true, cancel, 0)?;
        if !place.tree.is_dir(place.node) {
            let refused = io::ErrorKind::NotADirectory.into();
            return Err(Error::io("list", dir.clone(), refused));
        }
        for children in place.tree.children(place.node).chunks(LIST_BATCH_SIZE) {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            sink(
                children
                    .iter()
                    .map(|&child| place.entry_of(child))
                    .collect(),
            );
        }
        Ok(())
    }

    fn stat(&self, path: &VPath) -> Result<Entry> {
        let place = self.place(path, false, &self.cancel(), 0)?;
        let mut entry = place.entry();
        if place.node == ROOT {
            entry.name = path.shown_name().unwrap_or_default();
            entry.modified = place.archive.stamp.modified;
        }
        Ok(entry)
    }

    fn stat_target(&self, path: &VPath) -> Result<Entry> {
        let entry = self.stat(path)?;
        if entry.kind != EntryKind::Symlink {
            return Ok(entry);
        }
        let place = self.place(path, false, &self.cancel(), 0)?;
        let mut target = self.followed(place, path)?.entry();
        target.name = entry.name;
        Ok(target)
    }

    fn read_link(&self, path: &VPath) -> Result<LinkTarget> {
        let place = self.place(path, false, &self.cancel(), 0)?;
        if place.entry().kind != EntryKind::Symlink {
            let refused = io::Error::from(io::ErrorKind::InvalidInput);
            return Err(Error::io("read the link", path.clone(), refused));
        }
        let mut target = self.link_text(&place, path)?;
        let is_dir = match self.followed(place, path) {
            Ok(target) => target.tree.is_dir(target.node),
            Err(error) if error.kind() == ErrorKind::NotFound => false,
            Err(error) => return Err(error),
        };
        if cfg!(windows) {
            // Windows follows no link with a `/` in it.
            target = target.replace('/', "\\");
        }
        Ok(LinkTarget {
            target: target.into(),
            is_dir,
        })
    }

    fn extras(&self, path: &VPath) -> Extras {
        let mut extras = Extras::default();
        if let Ok(place) = self.place(path, false, &self.cancel(), 0) {
            let item = place.tree.item(place.node);
            let mode = item.and_then(|at| place.archive.items.as_slice()[at].mode);
            extras.mode = mode.map(u32::from);
            extras.origin = place.archive.stamp.origin().map(<[u8]>::to_vec);
        }
        extras
    }

    fn packed_size(&self, path: &VPath) -> Option<u64> {
        let place = self.place(path, false, &self.cancel(), 0).ok()?;
        let volumes = place.archive.volumes.iter();
        Some(
            volumes.fold(place.archive.stamp.packed(), |all, (_, volume)| {
                all.saturating_add(volume.packed())
            }),
        )
    }

    fn keeps_links_inside(&self) -> bool {
        true
    }

    fn forget(&self, path: &VPath) {
        let Some(file) = path.holder() else {
            return;
        };
        lock(&self.passwords).remove(&file);
        // Its list may have been locked as well.
        lock(&self.open).retain(|book| book.file != file);
    }

    fn open_read(&self, path: &VPath) -> Result<Box<dyn ReadStream>> {
        let place = self.place(path, false, &self.cancel(), 0)?;
        Ok(Box::new(self.open_item(place, path)?))
    }

    fn reading(
        &self,
        items: &[&VPath],
        follow: bool,
        cancel: &CancelToken,
    ) -> Option<Box<dyn Reading>> {
        let mut found: Vec<(VPath, Place, Files)> = Vec::new();
        for path in items {
            // What is wrong with it is for the open to say.
            let (Some(file), Ok(place)) = (path.holder(), self.place(path, false, cancel, 0))
            else {
                continue;
            };
            let at = found.iter().position(|(known, ..)| *known == file);
            let at = at.unwrap_or_else(|| {
                let root = Place {
                    node: ROOT,
                    ..place.clone()
                };
                found.push((file, root, Vec::new()));
                found.len() - 1
            });
            let (_, root, files) = &mut found[at];
            if !Arc::ptr_eq(&root.tree, &place.tree) {
                // It changed between the two, which the open says as well.
                continue;
            }
            let followed = |node| {
                let link = Place {
                    node,
                    ..place.clone()
                };
                self.followed(link, path).ok().map(|target| target.node)
            };
            let followed: &dyn Fn(NodeId) -> Option<NodeId> = &followed;
            place.add_files(files, follow.then_some(followed), cancel);
        }
        let archives = found.into_iter().map(|(file, place, files)| {
            let backend = Arc::clone(&place.archive.backend);
            let pass = Pass::new(backend, files, cancel.clone(), self.temp());
            Held {
                checked: Mutex::new(Instant::now()),
                passwords: Mutex::new(self.passwords(&file)),
                pass: pass.map(Arc::new),
                file,
                place,
            }
        });
        let mine = Arc::new(Job {
            thread: thread::current().id(),
            cancel: cancel.clone(),
            archives: archives.collect(),
        });
        lock(&self.jobs).push(Arc::clone(&mine));
        Some(Box::new(Lease {
            jobs: Arc::clone(&self.jobs),
            mine,
        }))
    }

    fn unlock(&self, path: &VPath, password: &Password) -> Result<()> {
        let cancel = self.cancel();
        let place = match self.place(path, false, &cancel, 0) {
            // Wrong are the ones it has: what they were for may have had another list in its place.
            Err(error)
                if [ErrorKind::PasswordNeeded, ErrorKind::PasswordWrong]
                    .contains(&error.kind()) =>
            {
                return self.unlock_list(error, password, &cancel);
            }
            place => place?,
        };
        let Some(at) = ArchiveProvider::locked_item(&place) else {
            return Ok(());
        };
        self.try_on(&place, at, password, PROVED, &cancel)
            .map_err(|error| Error::io("unlock", path.clone(), error))?;
        if let Some(file) = path.holder() {
            self.remember(file, password);
        }
        Ok(())
    }

    fn create_dir(&self, path: &VPath) -> Result<()> {
        Err(read_only("create the folder", path))
    }

    fn create_file(&self, path: &VPath) -> Result<()> {
        Err(read_only("create the file", path))
    }

    fn rename(&self, from: &VPath, _: &VPath, _: RenameMode) -> Result<()> {
        Err(read_only("rename", from))
    }

    fn delete(&self, path: &VPath, mode: DeleteMode) -> Result<Deleted> {
        if mode == DeleteMode::Trash {
            return Err(Error::Unsupported(format!("no trash for {path}")));
        }
        Err(read_only("delete", path))
    }

    fn open_write(&self, path: &VPath, _: WriteMode) -> Result<Box<dyn WriteStream>> {
        Err(read_only("write", path))
    }

    fn space(&self, _: &VPath) -> Result<Option<DiskSpace>> {
        Ok(None)
    }

    fn watch(&self, dir: &VPath, _: WatchSink) -> Result<WatchHandle> {
        Err(Error::Unsupported(format!("{dir} is not watched")))
    }
}
