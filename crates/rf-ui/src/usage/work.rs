//! What the window has its worker do: count a folder, and read one that was counted. All that reads a disk,
//! and all that goes through more than what shows, is done here.

use std::ffi::OsString;
use std::sync::Arc;
use std::time::Duration;

use rf_core::{EntryKind, VPath};
use rf_vfs::{CancelToken, Vfs};

use super::items::{Level, look};
use super::tree::{At, Growing, MOST_FOLDERS, MOST_TO_KEEP, Tree, grow_to};
use crate::counting::desk::Desk;

/// Something for the worker. What comes of it is told under its number.
#[derive(Debug)]
pub struct Errand {
    pub number: u64,
    pub(super) task: Task,
    /// Where the folder that the window is for is without links, as far as that is known.
    pub(super) real: Option<VPath>,
}

#[derive(Debug)]
pub(super) enum Task {
    /// Count what is in `folder`, which may be a link to one.
    Count {
        folder: VPath,
        /// It is a whole drive: how much of that is used is asked too.
        drive: bool,
        /// The names that led to the folder that shows. They are followed again, as far as they still lead.
        way: Vec<OsString>,
    },
    /// Read the folder `at` of `tree`.
    Look {
        tree: Arc<Tree>,
        at: At,
        folder: VPath,
        /// It is the one that was asked for, and may be a link.
        asked: bool,
    },
}

/// What the worker tells.
#[derive(Debug)]
pub enum Answer {
    /// The folder that is counted has this path too, without the links in the one it was asked for by: that
    /// is what tells its disk. Told once, before anything is read, and only where the two differ.
    At(VPath),
    /// It goes on. `used` is what is known of the drive.
    SoFar { growing: Growing, used: Option<u64> },
    /// It is done. Each of the folders is in the one before it.
    Done {
        levels: Vec<Level>,
        used: Option<u64>,
    },
}

impl Errand {
    /// The folder it reads, and what is in that.
    pub fn folder(&self) -> &VPath {
        match &self.task {
            Task::Count { folder, .. } | Task::Look { folder, .. } => folder,
        }
    }

    /// The folder it reads by the name it was asked for by, and then where the links in that lead to, as far
    /// as it is known: of a folder in the one that was counted, where that one is, which is on the same disk.
    pub fn names(&self) -> Vec<VPath> {
        std::iter::once(self.folder())
            .chain(&self.real)
            .cloned()
            .collect()
    }

    /// Does it, and gives what comes of it; `None` once `cancel` stopped it. Meanwhile it tells `tell` how
    /// far it is, no more often than every `gap`.
    ///
    /// It blocks: call it on a worker thread.
    pub fn run(
        self,
        vfs: &Vfs,
        desk: &Desk,
        cancel: &CancelToken,
        gap: Duration,
        tell: &mut dyn FnMut(u64, Answer),
    ) -> Option<(u64, Answer)> {
        self.run_to(MOST_FOLDERS, (vfs, desk), cancel, gap, tell)
    }

    /// [`Errand::run`], with no more than `most` folders in a tree.
    pub(super) fn run_to(
        self,
        most: usize,
        (vfs, desk): (&Vfs, &Desk),
        cancel: &CancelToken,
        gap: Duration,
        tell: &mut dyn FnMut(u64, Answer),
    ) -> Option<(u64, Answer)> {
        let number = self.number;
        let done = match self.task {
            Task::Look {
                tree,
                at,
                folder,
                asked,
            } => Answer::Done {
                levels: vec![look(vfs, &tree, at, folder, asked, cancel)?],
                used: None,
            },
            Task::Count { folder, drive, way } => {
                let place = vfs.provider(&folder).ok();
                let place = place.and_then(|provider| provider.resolved(&folder));
                if let Some(place) = place.filter(|place| *place != folder) {
                    tell(number, Answer::At(place));
                }
                let used = drive.then(|| used(vfs, &folder)).flatten();
                // The sums are kept for the lists, as those of the disk that is there now.
                desk.on_volume(&folder);
                // Nothing else is counted there by itself meanwhile: it would only make both slower.
                let held = desk.hold(&real(vfs, &folder));
                let mut tell = |growing| tell(number, Answer::SoFar { growing, used });
                let tree = grow_to(most, vfs, &folder, cancel, gap, &mut tell)?;
                held.keep(tree.sums(&folder, MOST_TO_KEEP));
                let levels = follow(vfs, &Arc::new(tree), folder, way, cancel)?;
                Answer::Done { levels, used }
            }
        };
        Some((number, done))
    }
}

/// How much of the drive at `folder` is used, as the sidebar has it.
fn used(vfs: &Vfs, folder: &VPath) -> Option<u64> {
    let space = vfs.provider(folder).ok()?.space(folder).ok()??;
    Some(space.total.saturating_sub(space.available))
}

/// `folder`, or what it leads to when it is a link: that is what tells its disk. A volume may have no name but
/// that of the link, and only the link itself is sure to lead to it.
fn real(vfs: &Vfs, folder: &VPath) -> VPath {
    let real = || {
        let provider = vfs.provider(folder).ok()?;
        let is_link = provider.stat(folder).ok()?.kind == EntryKind::Symlink;
        is_link.then(|| provider.resolved(folder)).flatten()
    };
    real().unwrap_or_else(|| folder.clone())
}

/// Reads the folder that was counted, and those that the names of `way` lead to from there.
fn follow(
    vfs: &Vfs,
    tree: &Arc<Tree>,
    folder: VPath,
    way: Vec<OsString>,
    cancel: &CancelToken,
) -> Option<Vec<Level>> {
    let (mut at, mut path) = (tree.root(), folder.clone());
    let mut levels = vec![look(vfs, tree, at, folder, true, cancel)?];
    for name in way {
        let next = tree.inside(at).find(|one| tree.name(*one) == name);
        let next = next.filter(|next| !tree.node(*next).closed);
        let (Some(next), Ok(below)) = (next, path.join(&name)) else {
            break;
        };
        (at, path) = (next, below);
        levels.push(look(vfs, tree, at, path.clone(), false, cancel)?);
    }
    Some(levels)
}
