//! How much folders hold: every file and folder under them, and the size of the files. The properties
//! window counts the items it shows with it ([`measure`](crate::properties::measure)), and [`count`] a
//! folder with the sum of each folder below it, for the column of sizes and the usage of a disk. What is
//! counted when is the matter of the [`desk`].
//!
//! Only folders (`EntryKind::Dir`) are entered: a link, a Windows junction or a mounted volume on Windows
//! (both reparse points) is counted as an item and never followed, so a link back to a parent cannot make
//! it go round. It stays on the file system each folder it starts from is on, as `du -x` does: a folder
//! that is another volume's (a drive or a network share mounted inside it, `/proc` under `/`) holds what
//! is not this folder's to take room, and can be huge or never end. A folder whose identity it has seen
//! already (a bind mount of a parent) is not entered twice. A file with several names (hard links) counts
//! once for each name, as in File Explorer and unlike `du`, which counts its blocks once.

pub mod desk;
mod kept;
mod place;
#[cfg(test)]
pub(crate) mod tests;
mod work;

use std::collections::HashSet;
use std::fmt;
use std::time::Instant;

use rf_core::{Attributes, Entry, EntryKind, ErrorKind, FileId, Result, VPath, VolumeId};
use rf_vfs::{CancelToken, Vfs};

/// What a folder holds, everything under it, not the folder itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sum {
    /// The size of the files.
    pub bytes: u64,
    /// The items that are no folder: files, links, special files.
    pub files: u64,
    pub folders: u64,
    /// The folders that could not be listed, or that were left out: what they hold is not counted.
    pub unreadable: u64,
    /// Nothing was left out: all was read, and no limit stopped it.
    pub whole: bool,
}

impl fmt::Debug for How<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("How")
            .field("until", &self.until)
            .field("online", &self.online)
            .field("link", &self.link)
            .finish_non_exhaustive()
    }
}

impl Sum {
    /// That of an empty folder.
    pub const NONE: Sum = Sum {
        bytes: 0,
        files: 0,
        folders: 0,
        unreadable: 0,
        whole: true,
    };
    /// That of a folder that was not read.
    const UNREAD: Sum = Sum {
        unreadable: 1,
        whole: false,
        ..Sum::NONE
    };

    fn add(&mut self, other: Sum) {
        self.bytes = self.bytes.saturating_add(other.bytes);
        self.files += other.files;
        self.folders += other.folders;
        self.unreadable += other.unreadable;
        self.whole &= other.whole;
    }
}

/// How [`count`] goes about it.
pub struct How<'a> {
    /// When it stops, with what it has by then.
    pub until: Option<Instant>,
    /// Folders that are online only are entered too, as the properties do: their drive gets their lists
    /// for that. The column and the usage do not.
    pub online: bool,
    /// The folder that is asked for may be a link, and what that leads to is counted. No other is followed.
    pub link: bool,
    /// Is asked of each folder that is met on the way, just before it would be read.
    pub look: &'a dyn Fn(&VPath) -> Look,
}

/// What to do with a folder that is met on the way. One that is left out leaves the sum unfinished.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Enter,
    /// It holds this, and is not read.
    Known(Sum),
    LeaveOut,
}

/// What [`count`] tells on the way.
#[derive(Clone, Copy, Debug)]
pub enum Step<'a> {
    /// An item of `folder` that is no folder.
    File { folder: &'a VPath, entry: &'a Entry },
    /// All below `folder` is counted. The folder that was asked for comes last. Not told of one that
    /// [`How::look`] had another answer for than [`Look::Enter`], nor of one on another volume.
    Done { folder: &'a VPath, sum: Sum },
    /// `folder` is not entered. The sum of the one it is in tells that something was left out, but not what;
    /// of one that is counted under another name ([`Apart::Twice`]) it tells nothing. One that is online
    /// only is told of as done after this.
    LeftOut { folder: &'a VPath, why: Apart },
}

/// Why a folder that could be read is not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Apart {
    /// It is online only: its list would have to come from its drive's server.
    Online,
    /// It is on another volume.
    Elsewhere,
    /// It was met before by another name of it (a bind mount), and is counted there.
    Twice,
}

/// What `entry`, which is no folder, adds to the size of the one it is in.
pub fn bytes_of(entry: &Entry) -> u64 {
    if entry.kind == EntryKind::File {
        entry.size
    } else {
        0
    }
}

/// Counts what is in `folder`, and tells `each` step. It stays on the volume and follows no link, but for
/// the folder itself when [`How::link`] says so. One that is online only is not entered, unless `how` says
/// so, nor is what is no folder (any more): the sum says that it was not read. `None` once `cancel` stopped
/// it.
///
/// With a limit ([`How::until`]) `cancel` has to be for this alone: the limit cancels it, since nothing
/// else ends the list of a folder. What was counted until then is the sum, and is told as that of `folder`.
///
/// It blocks: call it on a worker thread.
pub fn count(
    vfs: &Vfs,
    folder: &VPath,
    how: &How<'_>,
    cancel: &CancelToken,
    each: &mut dyn FnMut(Step<'_>),
) -> Option<Sum> {
    if cancel.is_cancelled() {
        return None;
    }
    let entry = entry_at(vfs, folder, how.link).ok();
    let entry = entry.filter(|entry| entry.kind == EntryKind::Dir);
    let is_apart = |entry: &Entry| !how.online && is_online_only(entry);
    let apart = entry.as_ref().is_some_and(is_apart);
    let Some(entry) = entry.filter(|_| !apart) else {
        if apart {
            let why = Apart::Online;
            each(Step::LeftOut { folder, why });
        }
        let sum = Sum::UNREAD;
        each(Step::Done { folder, sum });
        return Some(sum);
    };
    let mut walk = Walk::new(how.online);
    walk.start(0, folder.clone(), &entry);
    let mut told = Told {
        how,
        cancel,
        over: false,
        each,
    };
    if walk.go(vfs, cancel, &mut told).is_none() {
        if !told.over {
            return None;
        }
        walk.all.whole = false;
        let sum = walk.all;
        each(Step::Done { folder, sum });
    }
    Some(walk.all)
}

/// What is at `folder`. Where `link` says so that may be a link, and it is what this leads to.
pub(crate) fn entry_at(vfs: &Vfs, folder: &VPath, link: bool) -> Result<Entry> {
    let provider = vfs.provider(folder)?;
    let entry = provider.stat(folder)?;
    // Not every provider knows links: it is only asked about one.
    if link && entry.kind == EntryKind::Symlink {
        return provider.stat_target(folder);
    }
    Ok(entry)
}

/// The list of such a folder would have to come from its drive's server.
pub(crate) fn is_online_only(entry: &Entry) -> bool {
    entry.attributes.contains(Attributes::OFFLINE)
}

/// A walk of [`count`].
struct Told<'a> {
    how: &'a How<'a>,
    cancel: &'a CancelToken,
    /// The limit has stopped it.
    over: bool,
    each: &'a mut dyn FnMut(Step<'_>),
}

impl Watch for Told<'_> {
    fn look(&mut self, folder: &VPath) -> Look {
        (self.how.look)(folder)
    }

    fn file(&mut self, folder: &VPath, entry: &Entry) {
        (self.each)(Step::File { folder, entry });
    }

    fn done(&mut self, folder: &VPath, sum: Sum) {
        (self.each)(Step::Done { folder, sum });
    }

    fn left_out(&mut self, folder: &VPath, why: Apart) {
        (self.each)(Step::LeftOut { folder, why });
    }

    fn so_far(&mut self, _walk: &Walk) {
        let late = self.how.until.is_some_and(|until| Instant::now() >= until);
        if late && !self.cancel.is_cancelled() {
            self.over = true;
            self.cancel.cancel();
        }
    }
}

/// Who a [`Walk`] asks, and tells what it finds.
pub(crate) trait Watch {
    /// What to do with `folder`, which was met on the way.
    fn look(&mut self, _folder: &VPath) -> Look {
        Look::Enter
    }

    /// `entry`, an item of `folder` that is no folder, is counted.
    fn file(&mut self, _folder: &VPath, _entry: &Entry) {}

    /// All below `folder` is counted.
    fn done(&mut self, _folder: &VPath, _sum: Sum) {}

    /// `folder`, which was met on the way, is not entered.
    fn left_out(&mut self, _folder: &VPath, _why: Apart) {}

    /// The folder that was given to the walk under the number `start` cannot be listed.
    fn unlisted(&mut self, _start: usize, _kind: ErrorKind) {}

    /// `walk` has counted some more: a part of a folder (2,000 items at most), or all of it.
    fn so_far(&mut self, _walk: &Walk) {}
}

/// A count under way, of one or more folders.
pub(crate) struct Walk {
    /// What was found so far, in all.
    pub(crate) all: Sum,
    /// How many of the folders are on another file system, which is not entered.
    pub(crate) elsewhere: u64,
    online: bool,
    /// The folders still to be listed. Those of a folder are all above what was there before it, so that
    /// they are done before anything else is.
    waiting: Vec<Waiting>,
    /// The folders that were listed and have folders still to be done, each in the one before it.
    open: Vec<Open>,
    /// The folders entered, by identity (where the listing gives one): none twice.
    entered: HashSet<(VolumeId, FileId)>,
}

struct Waiting {
    path: VPath,
    /// That of the folder the count started from.
    volume: Option<VolumeId>,
    /// Its number, when it is one that the count starts from.
    start: Option<usize>,
}

struct Open {
    path: VPath,
    sum: Sum,
    /// How many of the folders in it are not done yet.
    left: usize,
}

impl Walk {
    pub(crate) fn new(online: bool) -> Walk {
        Walk {
            all: Sum::NONE,
            elsewhere: 0,
            online,
            waiting: Vec::new(),
            open: Vec::new(),
            entered: HashSet::new(),
        }
    }

    /// The folder `entry` at `path` is to be counted, under the number `start`.
    pub(crate) fn start(&mut self, start: usize, path: VPath, entry: &Entry) {
        if let Some(identity) = entry.identity()
            && !self.entered.insert(identity)
        {
            return;
        }
        self.waiting.push(Waiting {
            path,
            volume: entry.volume_id,
            start: Some(start),
        });
    }

    /// Counts to the end. `None` once `cancel` stopped it.
    pub(crate) fn go(
        &mut self,
        vfs: &Vfs,
        cancel: &CancelToken,
        watch: &mut impl Watch,
    ) -> Option<()> {
        while let Some(next) = self.waiting.pop() {
            if cancel.is_cancelled() {
                return None;
            }
            let look = match next.start {
                Some(_) => Look::Enter,
                None => watch.look(&next.path),
            };
            let without = match look {
                Look::Enter => None,
                Look::Known(sum) => Some(sum),
                Look::LeaveOut => Some(Sum::UNREAD),
            };
            if let Some(sum) = without {
                self.all.add(sum);
                self.hand_up(sum);
                self.close(watch);
                continue;
            }
            let (mut sum, left, listed) = self.list(vfs, &next, cancel, watch);
            if let Err(error) = listed {
                if cancel.is_cancelled() {
                    return None;
                }
                self.all.add(Sum::UNREAD);
                sum.add(Sum::UNREAD);
                if let Some(start) = next.start {
                    watch.unlisted(start, error.kind());
                }
            }
            self.open.push(Open {
                path: next.path,
                sum,
                left,
            });
            self.close(watch);
            watch.so_far(self);
        }
        Some(())
    }

    /// Lists `next`: what is in it, without what its folders hold, and how many of them are to be done.
    fn list(
        &mut self,
        vfs: &Vfs,
        next: &Waiting,
        cancel: &CancelToken,
        watch: &mut impl Watch,
    ) -> (Sum, usize, Result<()>) {
        let mut sum = Sum::NONE;
        let mut left = 0;
        let listed = vfs.provider(&next.path).and_then(|provider| {
            provider.list(&next.path, cancel, &mut |batch| {
                let (found, below) = self.take(next, batch, watch);
                self.all.add(found);
                sum.add(found);
                left += below;
                watch.so_far(self);
            })
        });
        (sum, left, listed)
    }

    /// Counts `batch`, a part of the list of `dir`: its files, and its folders, which are listed later,
    /// unless they are on another volume or entered already. Gives how many are to be listed too.
    fn take(&mut self, dir: &Waiting, batch: Vec<Entry>, watch: &mut impl Watch) -> (Sum, usize) {
        let mut sum = Sum::NONE;
        let mut below = 0;
        for entry in batch {
            if entry.kind != EntryKind::Dir {
                sum.files += 1;
                sum.bytes = sum.bytes.saturating_add(bytes_of(&entry));
                watch.file(&dir.path, &entry);
                continue;
            }
            let elsewhere = matches!(
                (dir.volume, entry.volume_id),
                (Some(from), Some(here)) if from != here
            );
            if elsewhere {
                self.elsewhere += 1;
                sum.whole = false;
                if let Ok(path) = dir.path.join(&entry.name) {
                    watch.left_out(&path, Apart::Elsewhere);
                }
                continue;
            }
            if let Some(identity) = entry.identity()
                && !self.entered.insert(identity)
            {
                // A folder seen already: a bind mount of a parent, or of another that is counted.
                if let Ok(path) = dir.path.join(&entry.name) {
                    watch.left_out(&path, Apart::Twice);
                }
                continue;
            }
            sum.folders += 1;
            let Ok(path) = dir.path.join(&entry.name) else {
                sum.whole = false;
                continue;
            };
            if !self.online && is_online_only(&entry) {
                sum.add(Sum::UNREAD);
                watch.left_out(&path, Apart::Online);
                watch.done(&path, Sum::UNREAD);
                continue;
            }
            below += 1;
            self.waiting.push(Waiting {
                path,
                volume: dir.volume,
                start: None,
            });
        }
        (sum, below)
    }

    /// A folder is done: what it holds is in the one it is in too.
    fn hand_up(&mut self, sum: Sum) {
        if let Some(above) = self.open.last_mut() {
            above.sum.add(sum);
            above.left -= 1;
        }
    }

    /// Tells of the folders that have nothing left to be done, from the lowest up.
    fn close(&mut self, watch: &mut impl Watch) {
        while let Some(done) = self.open.pop_if(|open| open.left == 0) {
            watch.done(&done.path, done.sum);
            self.hand_up(done.sum);
        }
    }
}
