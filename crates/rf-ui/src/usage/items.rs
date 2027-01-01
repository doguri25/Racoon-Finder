//! What is right in one folder, the largest first: the folders of a [`Tree`] with what they hold, and the
//! files, which the tree does not know, as the folder lists them now.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::sync::Arc;

use rf_core::{Attributes, Entry, EntryKind, ErrorKind, VPath, VolumeId};
use rf_vfs::{CancelToken, Vfs};

use super::tree::{At, Node, Tree};
use crate::counting::{Sum, bytes_of, entry_at};
use crate::light::hue::Hue;

/// How many items of a folder are listed. Nobody looks at the ten thousandth largest, and a list of all
/// would take its time and its room.
pub const MOST_ROWS: usize = 500;

/// An item of a folder.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub name: OsString,
    pub dir: bool,
    /// What it holds, or how large it is.
    pub sum: Sum,
    /// Its kind; of a folder, that which fills most of it.
    pub hue: Hue,
    /// How much of the folder it is, from 0 to 1.
    pub share: f32,
    /// Its content is not on this machine. A folder that is not was not looked into.
    pub online: bool,
    /// Where it is in the tree, when that has what is in it too. Any other folder is counted to be entered.
    pub(super) at: Option<At>,
}

impl Row {
    pub(super) fn file(entry: &Entry) -> Row {
        Row {
            name: entry.name.clone(),
            dir: false,
            sum: Sum {
                bytes: bytes_of(entry),
                files: 1,
                ..Sum::NONE
            },
            hue: Hue::of_entry(entry),
            share: 0.0,
            online: entry.attributes.contains(Attributes::OFFLINE),
            at: None,
        }
    }

    pub(super) fn folder(name: &OsStr, node: &Node, at: Option<At>) -> Row {
        Row {
            name: name.to_owned(),
            dir: true,
            sum: node.sum,
            hue: node.hue,
            share: 0.0,
            // Otherwise it is one in it that is.
            online: node.online > 0 && node.sum.folders == 0,
            at: at.filter(|_| !node.closed),
        }
    }
}

/// Some items that are not told apart.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rest {
    pub items: u64,
    pub bytes: u64,
}

impl Rest {
    pub(super) fn add(&mut self, bytes: u64) {
        self.items += 1;
        self.bytes = self.bytes.saturating_add(bytes);
    }
}

/// The items of a folder: the [`MOST_ROWS`] largest, the largest first, and the rest.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Items {
    pub rows: Vec<Row>,
    pub rest: Rest,
}

/// Picks the largest of any number of items, and keeps few more than these.
#[derive(Clone, Debug, Default)]
pub(super) struct Largest {
    rows: Vec<Row>,
    rest: Rest,
    /// What is smaller is none of them.
    least: u64,
}

impl Largest {
    /// Adds the item `name` of `bytes`. The row is only made when it may be one of the largest.
    pub(super) fn add(&mut self, bytes: u64, row: impl FnOnce() -> Row) {
        if bytes < self.least {
            self.rest.add(bytes);
            return;
        }
        self.rows.push(row());
        if self.rows.len() >= 2 * MOST_ROWS {
            self.drop_the_small();
        }
    }

    fn drop_the_small(&mut self) {
        if self.rows.len() <= MOST_ROWS {
            return;
        }
        let (_, last, others) = self
            .rows
            .select_nth_unstable_by(MOST_ROWS - 1, larger_first);
        self.least = last.sum.bytes;
        for row in others {
            self.rest.add(row.sum.bytes);
        }
        self.rows.truncate(MOST_ROWS);
    }

    pub(super) fn finish(mut self) -> Items {
        self.drop_the_small();
        self.rows.sort_unstable_by(larger_first);
        let sizes = self.rows.iter().map(|row| u128::from(row.sum.bytes));
        let all = sizes.sum::<u128>() + u128::from(self.rest.bytes);
        for row in &mut self.rows {
            row.share = share(row.sum.bytes, all);
        }
        Items {
            rows: self.rows,
            rest: self.rest,
        }
    }
}

/// The order of the rows. Names tell apart what is as large, so that a disk that lists them in another order
/// gives the same.
fn larger_first(one: &Row, other: &Row) -> Ordering {
    let bytes = other.sum.bytes.cmp(&one.sum.bytes);
    bytes.then_with(|| one.name.cmp(&other.name))
}

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "it is shown as a percentage"
)]
pub(super) fn share(bytes: u64, all: u128) -> f32 {
    if all == 0 {
        0.0
    } else {
        (bytes as f64 / all as f64) as f32
    }
}

/// Why the files of a folder are not known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unlisted {
    /// It is online only: its drive would have to get the list from its server.
    Online,
    /// It cannot be read, or is gone.
    Failed(ErrorKind),
}

/// A folder as the window shows it.
#[derive(Clone, Debug)]
pub struct Level {
    pub folder: VPath,
    /// What it held when it was counted. That is not whole when something in it was not there then.
    pub node: Node,
    pub items: Items,
    pub unlisted: Option<Unlisted>,
    /// It holds something else now than when it was counted.
    pub differs: bool,
    /// Which of the rows was chosen, once one was.
    pub(super) chosen: Option<usize>,
    /// The tree it is in, when it was counted to the end.
    pub(super) from: Option<(Arc<Tree>, At)>,
}

/// Reads the folder `at` of `tree`, which is at `folder`. Where that is the one that was `asked` for it may
/// be a link. `None` once `cancel` stopped it.
///
/// It blocks: call it on a worker thread.
pub(super) fn look(
    vfs: &Vfs,
    tree: &Arc<Tree>,
    at: At,
    folder: VPath,
    asked: bool,
    cancel: &CancelToken,
) -> Option<Level> {
    let mut node = tree.node(at);
    let mut found = Listed::new(tree, at);
    let unlisted = found.list(vfs, &folder, asked, cancel).err();
    if cancel.is_cancelled() {
        return None;
    }
    let has_new = found.has_new(&node);
    let differs = unlisted.is_none() && (has_new || found.differs(&node));
    node.sum.whole &= !has_new;
    Some(Level {
        folder,
        node,
        items: found.finish(unlisted.is_some()),
        unlisted,
        differs,
        chosen: None,
        from: Some((Arc::clone(tree), at)),
    })
}

/// A folder while it is listed.
struct Listed<'a> {
    tree: &'a Tree,
    /// The folders in it that were counted, and whether they are still there.
    counted: HashMap<&'a OsStr, (At, bool)>,
    largest: Largest,
    /// The size of its files.
    bytes: u64,
    /// How many folders in it were not counted,
    others: u64,
    /// and how many are on another volume.
    elsewhere: u64,
}

impl<'a> Listed<'a> {
    fn new(tree: &'a Tree, at: At) -> Listed<'a> {
        let inside = tree.inside(at).map(|one| (tree.name(one), (one, false)));
        Listed {
            tree,
            counted: inside.collect(),
            largest: Largest::default(),
            bytes: 0,
            others: 0,
            elsewhere: 0,
        }
    }

    fn list(
        &mut self,
        vfs: &Vfs,
        folder: &VPath,
        asked: bool,
        cancel: &CancelToken,
    ) -> Result<(), Unlisted> {
        let failed = |error: rf_core::Error| Unlisted::Failed(error.kind());
        let entry = entry_at(vfs, folder, asked).map_err(failed)?;
        if entry.kind != EntryKind::Dir {
            return Err(Unlisted::Failed(ErrorKind::NotADirectory));
        }
        if entry.attributes.contains(Attributes::OFFLINE) {
            return Err(Unlisted::Online);
        }
        let mut take = |batch: Vec<Entry>| {
            for item in &batch {
                self.take(item, folder, entry.volume_id);
            }
        };
        let provider = vfs.provider(folder).map_err(failed)?;
        provider.list(folder, cancel, &mut take).map_err(failed)
    }

    /// Takes `entry`, an item of `folder`, which is on `volume`.
    fn take(&mut self, entry: &Entry, folder: &VPath, volume: Option<VolumeId>) {
        let bytes = bytes_of(entry);
        if entry.kind != EntryKind::Dir {
            self.bytes = self.bytes.saturating_add(bytes);
            self.largest.add(bytes, || Row::file(entry));
            return;
        }
        if let Some((at, is_there)) = self.counted.get_mut(&*entry.name) {
            *is_there = true;
            let node = self.tree.node(*at);
            let row = || Row::folder(&entry.name, &node, Some(*at));
            self.largest.add(node.sum.bytes, row);
            return;
        }
        // One of another volume is counted among those, and is not this folder's.
        if matches!((volume, entry.volume_id), (Some(one), Some(other)) if one != other) {
            self.elsewhere += 1;
            return;
        }
        // It is new, or was met by another name of it. One that no path can name is counted by nobody.
        if folder.join(&entry.name).is_ok() {
            self.others += 1;
        }
        let row = || Row::folder(&entry.name, &Node::UNKNOWN, None);
        self.largest.add(0, row);
    }

    /// Whether there are more folders in the one that `node` is of than the count has met. Nobody knows what
    /// they hold.
    fn has_new(&self, node: &Node) -> bool {
        let below = self.sum_of_counted(|one| one.elsewhere);
        self.others > node.twice || self.elsewhere > node.elsewhere.saturating_sub(below)
    }

    /// Whether the folder no longer holds what was counted, which `node` tells. What some program writes all
    /// the time is not worth a word: a hundredth may come and go.
    fn differs(&self, node: &Node) -> bool {
        let folders = self.sum_of_counted(|one| one.sum.bytes);
        let files = node.sum.bytes.saturating_sub(folders);
        let is_gone = self.counted.values().any(|(_, is_there)| !is_there);
        is_gone || self.bytes.abs_diff(files) > node.sum.bytes / 100
    }

    fn sum_of_counted(&self, part: impl Fn(&Node) -> u64) -> u64 {
        let counted = self.counted.values();
        let parts = counted.map(|(at, _)| part(&self.tree.node(*at)));
        parts.fold(0, u64::saturating_add)
    }

    /// The items. Of a list that was `cut` short, or never came, the folders are known all the same.
    fn finish(mut self, cut: bool) -> Items {
        if cut {
            for (name, (at, _)) in self.counted.iter().filter(|(_, (_, seen))| !seen) {
                let node = self.tree.node(*at);
                let row = || Row::folder(name, &node, Some(*at));
                self.largest.add(node.sum.bytes, row);
            }
        }
        self.largest.finish()
    }
}
