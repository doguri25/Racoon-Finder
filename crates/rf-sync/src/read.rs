//! Everything below one folder, as it is read for a comparison.

use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::ops::Range;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use rf_core::{Attributes, Cloud, Entry, EntryKind, ErrorKind, VPath, VolumeId};
use rf_vfs::{CancelToken, Provider};

use crate::tree::{Refused, Side, Stage};

/// The most items a comparison takes in on one side: it gives up there, so that comparing whole
/// drives cannot fill the memory.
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
    on_top
        && (OF_THE_DRIVE
            .iter()
            .any(|own| own.eq_ignore_ascii_case(name))
            || name
                .strip_prefix(".Trash-")
                .is_some_and(|user| !user.is_empty() && user.bytes().all(|b| b.is_ascii_digit())))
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

impl Node {
    fn new(entry: Entry) -> Node {
        Node {
            online_only: entry.attributes.contains(Attributes::OFFLINE)
                || entry.cloud == Some(Cloud::Online),
            name: entry.name,
            kind: entry.kind,
            size: entry.size,
            modified: entry.modified,
            inside: Inside::Items(0..0),
        }
    }
}

/// What the readers of the two sides share.
pub(crate) struct Reading<'a> {
    pub(crate) cancel: &'a CancelToken,
    pub(crate) tell: &'a (dyn Fn(Stage) + Sync),
    /// The most items of one side ([`MOST`]).
    pub(crate) most: usize,
    /// One of the two has given up, so the other need not go on.
    given_up: AtomicBool,
    items: AtomicU64,
    told: Mutex<Instant>,
}

impl<'a> Reading<'a> {
    pub(crate) fn new(
        cancel: &'a CancelToken,
        tell: &'a (dyn Fn(Stage) + Sync),
        most: usize,
    ) -> Reading<'a> {
        Reading {
            cancel,
            tell,
            most,
            given_up: AtomicBool::new(false),
            items: AtomicU64::new(0),
            told: Mutex::new(Instant::now()),
        }
    }

    /// Whether to go on; `Err` once the user has stopped it or the other side has given up.
    fn check(&self) -> Result<(), Refused> {
        if self.cancel.is_cancelled() || self.given_up.load(Ordering::Relaxed) {
            return Err(Refused::Cancelled);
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
            (self.tell)(Stage::Reading { items });
        }
    }

    /// Reads everything below `root`: the folder itself first, and the items of each folder one after
    /// the other. A folder that cannot be read is said to be so; when `root` itself cannot be, or is
    /// not there any more once all is read, there is nothing to compare.
    pub(crate) fn read(
        &self,
        provider: &dyn Provider,
        root: &VPath,
        side: Side,
    ) -> Result<Vec<Node>, Refused> {
        let read = self.walk(provider, root, side);
        if read.is_err() {
            self.given_up.store(true, Ordering::Relaxed);
        }
        read
    }

    fn walk(
        &self,
        provider: &dyn Provider,
        root: &VPath,
        side: Side,
    ) -> Result<Vec<Node>, Refused> {
        let gone = |error| Refused::Io(side, error);
        let top = provider.stat_target(root).map_err(gone)?;
        let mount = provider.mount(root);
        let mut waiting = VecDeque::from([(0, root.clone(), top.volume_id)]);
        let mut nodes = vec![Node::new(top)];
        let mut unread = false;
        while let Some((at, path, volume)) = waiting.pop_front() {
            self.check()?;
            let first = nodes.len();
            let mut folders: Vec<(usize, Option<VolumeId>)> = Vec::new();
            let mut full = false;
            let listed = provider.list(&path, self.cancel, &mut |batch| {
                for entry in batch {
                    if leaves_out(&entry.name, at == 0) {
                        continue;
                    }
                    if nodes.len() > self.most {
                        full = true;
                        return;
                    }
                    if entry.kind == EntryKind::Dir {
                        folders.push((nodes.len(), entry.volume_id));
                    }
                    nodes.push(Node::new(entry));
                }
            });
            if full {
                return Err(Refused::TooMany);
            }
            if let Err(error) = listed {
                self.check()?;
                if at == 0 {
                    return Err(gone(error));
                }
                // What came before the error is not all there is.
                nodes.truncate(first);
                nodes[at].inside = Inside::Unread(error.kind());
                unread = true;
                continue;
            }
            nodes[at].inside = Inside::Items(first..nodes.len());
            self.count(nodes.len() - first);
            for (folder, its_volume) in folders {
                if its_volume.is_some() && volume.is_some() && its_volume != volume {
                    nodes[folder].inside = Inside::OtherDisk;
                    continue;
                }
                match path.join(&nodes[folder].name) {
                    Ok(path) => waiting.push_back((folder, path, its_volume)),
                    Err(error) => {
                        nodes[folder].inside = Inside::Unread(rf_core::Error::from(error).kind());
                    }
                }
            }
        }
        // A drive that was pulled out leaves folder after folder unread, each for itself.
        if unread {
            provider.stat_target(root).map_err(gone)?;
            if mount.is_some_and(|mount| !provider.is_mounted(&mount)) {
                let away = std::io::ErrorKind::NotFound.into();
                return Err(gone(rf_core::Error::io("list", root.clone(), away)));
            }
        }
        Ok(nodes)
    }
}
