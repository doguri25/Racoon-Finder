//! Everything below one folder, as it is read for a comparison ([`Reading::read`]), and the walk through
//! it that the search for files alike goes too ([`Reading::walk`]).

use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::ops::Range;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use rf_core::{Attributes, Cloud, Entry, EntryKind, Error, ErrorKind, PathError, VPath, VolumeId};
use rf_vfs::{CancelToken, Provider};

use crate::tree::{Refused, Side};

/// The most items a comparison takes in on one side, and a search for files alike in all its folders:
/// it gives up there, so that whole drives cannot fill the memory.
pub const MOST: usize = 1_000_000;

/// How often the reading tells how far it is.
const TOLD_EVERY: Duration = Duration::from_millis(100);

/// What the system keeps for itself in the top folder of a drive. It is another on every drive, so
/// two of them are never alike, and no program can write it.
const OF_THE_DRIVE: [&str; 14] = [
    "$RECYCLE.BIN",
    "System Volume Information",
    "pagefile.sys",
    "hiberfil.sys",
    "swapfile.sys",
    "DumpStack.log.tmp",
    ".Trashes",
    ".Spotlight-V100",
    ".fseventsd",
    ".TemporaryItems",
    ".DocumentRevisions-V100",
    ".HFS+ Private Directory Data\r",
    "lost+found",
    ".Trash",
];

/// The folders of a trash among those, under whatever folder they are.
const TRASHES: [&str; 3] = ["$RECYCLE.BIN", ".Trashes", ".Trash"];

/// Whether a comparison leaves `name` out: what the system keeps for itself, right in the compared
/// folder (`on_top`), and the file a copy of this app is writing just now, anywhere.
pub fn leaves_out(name: &OsStr, on_top: bool) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    // Written out here, for this crate does not know the jobs: a test of theirs holds the two together.
    if name.starts_with(".rf-") && name.ends_with(".rfpart") {
        return true;
    }
    on_top && (is_one_of(&OF_THE_DRIVE, name) || is_a_users_trash(name))
}

/// Whether a folder called `name` is a trash: one that a drive has in its top folder. A drive may be
/// mounted anywhere, and Windows keeps one in a folder of the user's that is on a server too.
pub(crate) fn is_a_trash(name: &OsStr) -> bool {
    name.to_str()
        .is_some_and(|name| is_one_of(&TRASHES, name) || is_a_users_trash(name))
}

fn is_one_of(names: &[&str], name: &str) -> bool {
    names.iter().any(|own| own.eq_ignore_ascii_case(name))
}

/// `.Trash-1000`: what Linux calls the trash of one user of a drive.
fn is_a_users_trash(name: &str) -> bool {
    name.strip_prefix(".Trash-")
        .is_some_and(|user| !user.is_empty() && user.bytes().all(|b| b.is_ascii_digit()))
}

/// An item as it was read.
#[derive(Debug)]
pub(crate) struct Node {
    pub(crate) name: OsString,
    pub(crate) kind: EntryKind,
    pub(crate) size: u64,
    pub(crate) modified: Option<SystemTime>,
    pub(crate) online_only: bool,
    pub(crate) inside: Inside,
}

/// What is known of the inside of an item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Inside {
    /// The items that are in it, by their places among all that were read.
    Items(Range<usize>),
    /// It could not be read, or not to its end.
    Unread(ErrorKind),
    /// It is the top folder of another drive.
    OtherDisk,
}

/// Whether the content of `entry` is with a cloud drive's server alone: reading it would fetch it.
pub(crate) fn is_online_only(entry: &Entry) -> bool {
    entry.attributes.contains(Attributes::OFFLINE) || entry.cloud == Some(Cloud::Online)
}

impl Node {
    fn new(entry: Entry) -> Node {
        Node {
            online_only: is_online_only(&entry),
            name: entry.name,
            kind: entry.kind,
            size: entry.size,
            modified: entry.modified,
            inside: Inside::Items(0..0),
        }
    }
}

/// Who takes in what a walk comes upon. It gives the folders numbers, and hears of them by those.
///
/// The items of a folder come one after the other, and then either [`all_of`](Self::all_of) or
/// [`unread`](Self::unread) for that folder, before those of the next one.
pub(crate) trait Taker {
    /// The folder the walk begins with.
    fn top(&mut self, entry: Entry) -> usize;

    /// An item in the folder `within` that is no folder.
    fn item(&mut self, within: usize, entry: Entry);

    /// A folder in the folder `within`: its number, or `None` when it is not to be gone into. Without
    /// a `path` it has a name that no path can hold.
    fn folder(&mut self, within: usize, path: Option<&VPath>, entry: Entry) -> Option<usize>;

    /// All that is in `folder` was given.
    fn all_of(&mut self, folder: usize);

    /// `folder` could not be read to its end: what came of it is not all there is.
    fn unread(&mut self, folder: usize, why: ErrorKind);

    /// `folder` is the top folder of another drive, which is not gone into.
    fn other_disk(&mut self, folder: usize);
}

/// Why a walk ended before its end.
#[derive(Debug)]
pub(crate) enum Stop {
    TooMany,
    /// The folder it began with cannot be read, or was gone before the end.
    Io(Error),
    Cancelled,
}

/// What the readers of the two sides share.
pub(crate) struct Reading<'a> {
    cancel: &'a CancelToken,
    /// Hears how many items there are so far.
    tell: &'a (dyn Fn(u64) + Sync),
    /// One of the two has given up, so the other need not go on.
    given_up: AtomicBool,
    items: AtomicU64,
    told: Mutex<Instant>,
}

impl<'a> Reading<'a> {
    pub(crate) fn new(cancel: &'a CancelToken, tell: &'a (dyn Fn(u64) + Sync)) -> Reading<'a> {
        Reading {
            cancel,
            tell,
            given_up: AtomicBool::new(false),
            items: AtomicU64::new(0),
            told: Mutex::new(Instant::now()),
        }
    }

    /// Whether to go on; `Err` once the user has stopped it or the other side has given up.
    fn check(&self) -> Result<(), Stop> {
        if self.cancel.is_cancelled() || self.given_up.load(Ordering::Relaxed) {
            return Err(Stop::Cancelled);
        }
        Ok(())
    }

    fn count(&self, items: usize) {
        let new = u64::try_from(items).unwrap_or(u64::MAX);
        let items = self.items.fetch_add(new, Ordering::Relaxed) + new;
        // The other side is just telling it: one of the two is enough.
        let Ok(mut told) = self.told.try_lock() else {
            return;
        };
        if told.elapsed() >= TOLD_EVERY {
            *told = Instant::now();
            (self.tell)(items);
        }
    }

    /// Reads everything below `root`, up to `most` items: the folder itself first, and the items of each
    /// folder one after the other. A folder that cannot be read is said to be so; when `root` itself
    /// cannot be, or is not there any more once all is read, there is nothing to compare.
    pub(crate) fn read(
        &self,
        provider: &dyn Provider,
        root: &VPath,
        side: Side,
        most: usize,
    ) -> Result<Vec<Node>, Refused> {
        let mut nodes = Nodes::default();
        match self.walk(provider, root, most, &mut nodes) {
            Ok(_) => Ok(nodes.all),
            Err(stop) => {
                self.given_up.store(true, Ordering::Relaxed);
                Err(match stop {
                    Stop::TooMany => Refused::TooMany,
                    Stop::Io(error) => Refused::Io(side, error),
                    Stop::Cancelled => Refused::Cancelled,
                })
            }
        }
    }

    /// Goes through everything below `root` but other drives and what [`leaves_out`] says, never through
    /// a link, and gives it to `taker`. Tells how many items that was: more than `most` end it.
    pub(crate) fn walk(
        &self,
        provider: &dyn Provider,
        root: &VPath,
        most: usize,
        taker: &mut dyn Taker,
    ) -> Result<usize, Stop> {
        let top = provider.stat_target(root).map_err(Stop::Io)?;
        let mount = provider.mount(root);
        let volume = top.volume_id;
        let first = taker.top(top);
        let mut waiting = VecDeque::from([(first, root.clone(), volume)]);
        let mut items = 0;
        while let Some((at, path, volume)) = waiting.pop_front() {
            self.check()?;
            let mut folders: Vec<(usize, Result<VPath, PathError>, Option<VolumeId>)> = Vec::new();
            let mut new = 0;
            let mut full = false;
            let listed = provider.list(&path, self.cancel, &mut |batch| {
                for entry in batch {
                    if leaves_out(&entry.name, at == first) {
                        continue;
                    }
                    if items + new >= most {
                        full = true;
                        return;
                    }
                    new += 1;
                    if entry.kind != EntryKind::Dir {
                        taker.item(at, entry);
                        continue;
                    }
                    let (below, its_volume) = (path.join(&entry.name), entry.volume_id);
                    if let Some(folder) = taker.folder(at, below.as_ref().ok(), entry) {
                        folders.push((folder, below, its_volume));
                    }
                }
            });
            if full {
                return Err(Stop::TooMany);
            }
            if let Err(error) = listed {
                self.check()?;
                if at == first {
                    return Err(Stop::Io(error));
                }
                taker.unread(at, error.kind());
                continue;
            }
            taker.all_of(at);
            items += new;
            self.count(new);
            for (folder, path, its_volume) in folders {
                if its_volume.is_some() && volume.is_some() && its_volume != volume {
                    taker.other_disk(folder);
                    continue;
                }
                match path {
                    Ok(path) => waiting.push_back((folder, path, its_volume)),
                    Err(error) => taker.unread(folder, Error::from(error).kind()),
                }
            }
        }
        // A drive that was pulled out leaves folder after folder unread, each for itself, or the last one
        // short without a word: a list passes over what is gone by the time it looks at it.
        provider.stat_target(root).map_err(Stop::Io)?;
        if mount.is_some_and(|mount| !provider.is_mounted(&mount)) {
            let away = std::io::ErrorKind::NotFound.into();
            return Err(Stop::Io(Error::io("list", root.clone(), away)));
        }
        Ok(items)
    }
}

/// Everything that is read for a comparison: a folder's number is its place.
#[derive(Default)]
struct Nodes {
    all: Vec<Node>,
    /// Where the items of the folder begin that is just read.
    first: usize,
}

impl Nodes {
    fn add(&mut self, entry: Entry) -> usize {
        self.all.push(Node::new(entry));
        self.all.len() - 1
    }

    fn not_read(&mut self, folder: usize, why: Inside) {
        // What came before an error is not all there is.
        self.all.truncate(self.first);
        self.all[folder].inside = why;
    }
}

impl Taker for Nodes {
    fn top(&mut self, entry: Entry) -> usize {
        let top = self.add(entry);
        self.first = self.all.len();
        top
    }

    fn item(&mut self, _: usize, entry: Entry) {
        self.add(entry);
    }

    fn folder(&mut self, _: usize, _: Option<&VPath>, entry: Entry) -> Option<usize> {
        Some(self.add(entry))
    }

    fn all_of(&mut self, folder: usize) {
        self.all[folder].inside = Inside::Items(self.first..self.all.len());
        self.first = self.all.len();
    }

    fn unread(&mut self, folder: usize, why: ErrorKind) {
        self.not_read(folder, Inside::Unread(why));
    }

    fn other_disk(&mut self, folder: usize) {
        self.not_read(folder, Inside::OtherDisk);
    }
}
