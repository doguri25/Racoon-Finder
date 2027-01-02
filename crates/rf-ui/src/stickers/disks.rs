//! Which disks are there, and what is known from each of them. Which disk a folder is on only the system can
//! tell, and it may take long to: a worker asks it ([`crate::loader`]), and its answer comes here
//! ([`DiskSeen`]).
//!
//! Until then nothing that the file has of a folder shows, since another stick may have the letter by now.
//! What the user gives a label or a tag in the meantime shows at once: it is on a disk of its own that has no
//! ID, or on the one that seemed to hold it, and comes to the right one with the answer.

use std::borrow::Borrow;
use std::cell::OnceCell;
use std::collections::hash_map::Entry as Slot;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, OnceLock};

use rf_core::{Entry, VPath};
use rf_vfs::Mount;

use super::{Disk, Folder, Item, Proof, Stickers, Times, Used, below_root, next_serial};
use crate::path_key::way_key;

/// A disk as it was found at its root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiskSeen {
    /// What tells it from any other; `None` for one that has nothing of the kind.
    pub id: Option<String>,
    pub root: VPath,
    /// Whether a file keeps its number on it from one day to the next.
    pub keeps_ids: bool,
    /// Roots this disk was known by that are not of it any more.
    pub left: Vec<VPath>,
    /// Roots between this one and the folder that was asked about, with nothing mounted there now: what was
    /// known from there is not here.
    pub bare: Vec<VPath>,
}

impl DiskSeen {
    /// A disk with its root at `root`, and no more to tell.
    pub fn new(id: Option<String>, root: VPath, keeps_ids: bool) -> DiskSeen {
        DiskSeen {
            id,
            root,
            keeps_ids,
            left: Vec::new(),
            bare: Vec::new(),
        }
    }

    /// The disk at the top of the path of `folder`, when nothing tells it from others: its place has to do.
    /// `None` for a folder that is on no disk.
    pub(crate) fn nameless(folder: &VPath) -> Option<DiskSeen> {
        let top = folder.as_local()?.ancestors().last()?;
        Some(DiskSeen::new(None, VPath::local(top).ok()?, false))
    }

    /// Whether the folder at `folder` is below its root.
    pub(crate) fn has(&self, folder: &VPath) -> bool {
        let keys = folder.as_local().zip(self.root.as_local());
        keys.is_some_and(|(folder, root)| below_root(&way_key(folder), &way_key(root)).is_some())
    }
}

/// Where the disks have to be asked what they are for a list of several folders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Root {
    /// The root of a disk, or the folder that is listed.
    pub(crate) at: VPath,
    /// The folders below it in which that disk has an item with a label or a tag, as far as is known: by now
    /// another disk may be mounted there.
    pub(crate) folders: Vec<VPath>,
}

/// The rows of a list, and their names as the ways of the disks have them, once someone asks for those.
#[derive(Debug)]
pub(crate) struct Rows<'a, E> {
    entries: &'a [E],
    names: OnceCell<HashSet<String>>,
}

impl<'a, E: Borrow<Entry>> Rows<'a, E> {
    pub(crate) fn new(entries: &'a [E]) -> Rows<'a, E> {
        Rows {
            entries,
            names: OnceCell::new(),
        }
    }

    /// Whether a row has the name with the key `name`.
    fn has(&self, name: &str) -> bool {
        let names = self.names.get_or_init(|| {
            let names = self.entries.iter().map(|entry| &entry.borrow().name);
            names.map(|name| way_key(Path::new(name))).collect()
        });
        names.contains(name)
    }
}

impl Stickers {
    /// The disk `seen` is at its root, from now on until it is ejected or another one is seen there. Whether
    /// anything shows otherwise than before.
    ///
    /// What is known of it from a root it has left comes with it. Another disk at the root is not there any
    /// more, and what was given to the wrong disk before the answer comes to this one.
    pub fn disk_seen(&mut self, seen: &DiskSeen) -> bool {
        let root = seen.root.as_local();
        let Some(new) = root.and_then(|root| Disk::new(seen.id.clone(), root)) else {
            return false;
        };
        let key = new.root_key.clone();
        let (at, mut moved) = self.disk_at_root(seen, new);
        let has_come = moved;
        let disk = &mut self.disks[at];
        if disk.keeps_ids != seen.keeps_ids {
            disk.keeps_ids = seen.keeps_ids;
            moved |= !disk.is_empty();
        }
        let mut shown = !std::mem::replace(&mut disk.here, true) && !disk.folders.is_empty();
        let bare = keys_of(&seen.bare);
        for (number, other) in self.disks.iter_mut().enumerate() {
            if number != at && (other.root_key == key || bare.contains(&other.root_key)) {
                // One without an ID stood for this one until the answer came.
                if other.here && other.id.is_some() {
                    self.past.went(&other.root_key, other.id.as_deref());
                }
                shown |= other.hide();
            }
        }
        moved |= self.take_given(at);

        let count = self.disks.len();
        self.disks.retain(|disk| {
            !disk.is_empty() || disk.here && (disk.id.is_some() || disk.root_key == key)
        });
        if self.disks.len() != count {
            // It tells the disks by their numbers.
            self.made = OnceLock::new();
        }
        if has_come {
            let mut came = self.came.clone();
            came.note(self.below(&seen.root).map(|(path, _)| path));
            self.came = came;
        }
        if moved {
            self.changed();
        } else if shown {
            self.serial = next_serial();
        }
        moved || shown
    }

    /// The disk with the root `root` was ejected, or does not answer: what is on it, and on what is mounted in
    /// it, does not show until it is seen again.
    pub fn disk_gone(&mut self, root: &VPath) {
        let Some(path) = root.as_local() else {
            return;
        };
        let key = way_key(path);
        let moved = self.lose_given(path, &key);
        let mut shown = false;
        let was = |disk: &&Disk| disk.here && disk.root_key == key;
        let id = self
            .disks
            .iter()
            .find(was)
            .and_then(|disk| disk.id.as_deref());
        self.past.went(&key, id);
        for disk in &mut self.disks {
            if below_root(&disk.root_key, &key).is_some() {
                if disk.here && disk.root_key != key {
                    self.past.went(&disk.root_key, disk.id.as_deref());
                }
                shown |= disk.hide();
            }
        }
        if moved {
            self.changed();
        } else if shown {
            self.serial = next_serial();
        }
    }

    /// Which disk `seen` is, with all that is known of it from the roots it has left, and whether that is
    /// another content. It is `new` when nothing is known of it.
    fn disk_at_root(&mut self, seen: &DiskSeen, new: Disk) -> (usize, bool) {
        let left = keys_of(&seen.left);
        let (mut own, mut old) = (None, Vec::new());
        for (at, disk) in self.disks.iter().enumerate() {
            if disk.id != new.id || disk.lost {
                continue;
            }
            if disk.root_key == new.root_key {
                own = Some(at);
            } else if disk.id.is_some() && left.contains(&disk.root_key) {
                old.push(at);
            }
        }
        let at = own.unwrap_or_else(|| {
            self.disks.push(new);
            self.disks.len() - 1
        });
        let mut moved = false;
        for other in old {
            self.past.come_along(&self.disks, other, &seen.root);
            let old = &mut self.disks[other];
            if std::mem::take(&mut old.here) {
                self.past.went(&old.root_key, old.id.as_deref());
            }
            moved |= !old.is_empty();
            let folders = std::mem::take(&mut old.folders);
            let mut trashed = std::mem::take(&mut old.trashed);
            let mut unknown = std::mem::take(&mut old.unknown);
            let extra = std::mem::take(&mut old.extra);
            let disk = &mut self.disks[at];
            if disk.folders.is_empty() {
                // By far the most often: the disk was seen at its new root a moment ago.
                disk.folders = folders;
            } else {
                for (way, folder) in folders.iter() {
                    disk.bring(way, Folder::clone(folder), On::Below, &mut self.used);
                }
            }
            disk.trashed.append(&mut trashed);
            disk.unknown.append(&mut unknown);
            for (key, value) in extra {
                disk.extra.entry(key).or_insert(value);
            }
        }
        (at, moved)
    }

    /// What no worker has looked at yet, and is on the disk `at` as it turns out, comes to it: from the one
    /// that was made for what no disk was known for, and from those that seemed to hold it. Whether there was
    /// any.
    fn take_given(&mut self, at: usize) -> bool {
        let root = &self.disks[at].root_key;
        let is_on_it = |key: &str| self.place_by(key).is_some_and(|place| place.disk == at);
        let mut found: Vec<(usize, String)> = Vec::new();
        for key in &self.unasked {
            if below_root(key, root).is_none() || !is_on_it(key) {
                continue;
            }
            for (from, disk) in self.disks.iter().enumerate() {
                if from != at
                    && let Some(way) = disk.unasked_in(key)
                {
                    found.push((from, way.to_owned()));
                }
            }
        }
        for (from, way) in &found {
            let disk = &mut self.disks[*from];
            if let Some(folder) = disk.take_unasked(way) {
                let place = disk.place_of(&folder);
                self.bring_to(at, place.as_ref().and_then(VPath::as_local), folder);
            }
        }
        !found.is_empty()
    }

    /// What was given in the folder at `root`, with the key `key`, and in those below it, and was not looked
    /// at yet, was on a disk that has gone: which one it was nobody can tell any more. It is kept apart, so
    /// that no other disk gets it. Whether any is on another disk now.
    fn lose_given(&mut self, root: &Path, key: &str) -> bool {
        let (lost, unasked): (BTreeSet<Arc<str>>, _) = std::mem::take(&mut self.unasked)
            .into_iter()
            .partition(|folder| below_root(folder, key).is_some());
        self.unasked = unasked;
        let Some(mut none) = Disk::new(None, root).filter(|_| !lost.is_empty()) else {
            return false;
        };
        none.lost = true;
        let is_it = |disk: &Disk| disk.lost && disk.root_key == key;
        let apart = self.disks.iter().position(is_it).unwrap_or_else(|| {
            self.disks.push(none);
            self.disks.len() - 1
        });
        let mut moved = false;
        for folder in &lost {
            for from in 0..self.disks.len() {
                let disk = &mut self.disks[from];
                let Some(way) = disk.unasked_in(folder).map(str::to_owned) else {
                    continue;
                };
                let Some(mut given) = disk.take_unasked(&way) else {
                    continue;
                };
                let place = disk.place_of(&given);
                let is_known = disk.id.is_some() && below_root(&disk.root_key, key).is_some();
                for item in given.items.values_mut() {
                    Arc::make_mut(item).proof = Some(Proof::default());
                }
                let to = if is_known { from } else { apart };
                self.bring_to(to, place.as_ref().and_then(VPath::as_local), given);
                moved |= to != from;
            }
        }
        self.disks.retain(|disk| disk.here || !disk.is_empty());
        self.made = OnceLock::new();
        moved
    }

    /// The items of `folder`, which are in the folder at `path`, come to the disk `at`, on top of what it has
    /// there.
    fn bring_to(&mut self, at: usize, path: Option<&Path>, folder: Folder) {
        let disk = &mut self.disks[at];
        let way = path.map_or_else(|| folder.way.clone(), |path| disk.way_to(path));
        let folder = Folder { way, ..folder };
        disk.bring(&way_key(&folder.way), folder, On::Top, &mut self.used);
    }

    /// Whether the disk of the folder at `folder` has to be asked what it is, for the list `rows`: only where
    /// something is known of what is there or below it, or may be, as of a stick that is under another letter
    /// now or of a file that was moved.
    pub(crate) fn has_to_ask<E: Borrow<Entry>>(&self, folder: &VPath, rows: &Rows<'_, E>) -> bool {
        let Some(key) = folder.as_local().map(way_key) else {
            return false;
        };
        if self.disks.iter().any(|disk| disk.knows_below(&key)) {
            return true;
        }
        let on = self.place_by(&key).map(|place| place.disk);
        let others = self.disks.iter().enumerate();
        let mut others = others.filter(|(at, _)| Some(*at) != on);
        others.any(|(_, disk)| ways_to(&key).any(|way| disk.looks_like(way, rows)))
            || self.by_made().has_one_of(rows.entries)
    }

    /// The other roots that the disk `seen` is known by, of those whose items look like what `rows` has of the
    /// folder at `folder`: it may have left them. A number that several disks go by, as that of all file
    /// systems in memory, does not bring them together for its own sake.
    pub(crate) fn roots_left<E: Borrow<Entry>>(
        &self,
        seen: &DiskSeen,
        folder: &VPath,
        rows: &Rows<'_, E>,
    ) -> Vec<VPath> {
        let keys = folder.as_local().zip(seen.root.as_local());
        let Some((key, root)) = keys.map(|(folder, root)| (way_key(folder), way_key(root))) else {
            return Vec::new();
        };
        let Some(way) = below_root(&key, &root) else {
            return Vec::new();
        };
        let disks = self.disks.iter().filter(|disk| {
            disk.id.is_some()
                && disk.id == seen.id
                && disk.root_key != root
                && disk.looks_like(way, rows)
        });
        disks.map(|disk| disk.root.clone()).collect()
    }

    /// The disk `mount`, which the folder at `folder` is on by the word of the system. `None` when its root is
    /// not above the folder, so that no way leads from there.
    pub(crate) fn seen_at(&self, mount: &Mount, folder: &VPath) -> Option<DiskSeen> {
        let root = VPath::local(mount.root()).ok()?;
        below_root(&way_key(folder.as_local()?), &way_key(root.as_local()?))?;
        let id = match mount.stands_for() {
            // The ID is that of a volume which others stand for a part of too.
            Some(what) => format!("{} {what}", mount.id()),
            None => mount.id().to_owned(),
        };
        Some(DiskSeen {
            bare: self.roots_between(&root, folder),
            ..DiskSeen::new(Some(id), root, mount.keeps_ids())
        })
    }

    /// Whether the disk that the folder at `folder` seems to be on is one that was told from others.
    pub(crate) fn knows_disk_of(&self, folder: &VPath) -> bool {
        let place = self.place(folder);
        place.is_some_and(|place| self.disks[place.disk].id.is_some())
    }

    /// Whether what is known of the items in the folder at `folder` is of the disk `seen`, which is there.
    pub(crate) fn is_known_on(&self, folder: &VPath, seen: &DiskSeen) -> bool {
        let root = seen.root.as_local().map(way_key);
        let place = self.place(folder);
        place.is_some_and(|place| {
            let disk = &self.disks[place.disk];
            disk.id == seen.id && Some(&disk.root_key) == root.as_ref()
        })
    }

    /// The roots of the disks that are taken to be there, between `root` and the folder at `folder`.
    fn roots_between(&self, root: &VPath, folder: &VPath) -> Vec<VPath> {
        let keys = folder.as_local().zip(root.as_local());
        let Some((key, root)) = keys.map(|(folder, root)| (way_key(folder), way_key(root))) else {
            return Vec::new();
        };
        let disks = self.disks.iter().filter(|disk| {
            disk.here
                && disk.root_key.len() > root.len()
                && below_root(&key, &disk.root_key).is_some()
        });
        disks.map(|disk| disk.root.clone()).collect()
    }

    /// Where the disks have to be asked for a list of all that is below the folder at `folder`: there, when
    /// something is known of it, and at the root of each disk below it that something is known of.
    pub(crate) fn roots_below(&self, folder: &VPath) -> Vec<Root> {
        let Some(key) = folder.as_local().map(way_key) else {
            return Vec::new();
        };
        let known = self.disks.iter().filter_map(|disk| {
            let (at, way) = if let Some(way) = below_root(&key, &disk.root_key) {
                ((key.as_str(), folder), way)
            } else {
                below_root(&disk.root_key, &key)?;
                ((disk.root_key.as_str(), &disk.root), "")
            };
            let folders = disk.folders.below(way);
            let folders = folders.filter_map(|(_, folder)| disk.place_of(folder));
            Some((at, folders.collect()))
        });
        each_once(known)
    }

    /// The roots of the disks that something is known of in the folders of `items`, the items of a list of
    /// several folders.
    pub(crate) fn roots_of<'a>(&self, items: impl IntoIterator<Item = &'a VPath>) -> Vec<Root> {
        let folders = items
            .into_iter()
            .filter_map(|item| item.as_local()?.parent());
        let folders: BTreeSet<&Path> = folders.collect();
        let folders: Vec<(String, &Path)> = folders
            .into_iter()
            .map(|folder| (way_key(folder), folder))
            .collect();
        let known = self.disks.iter().map(|disk| {
            let folders = folders.iter().filter(|(key, _)| disk.knows_in(key));
            let folders = folders.filter_map(|(_, folder)| VPath::local(*folder).ok());
            ((disk.root_key.as_str(), &disk.root), folders.collect())
        });
        each_once(known)
    }
}

/// What the roots `roots` are found by.
fn keys_of(roots: &[VPath]) -> HashSet<String> {
    let roots = roots.iter().filter_map(VPath::as_local);
    roots.map(way_key).collect()
}

/// The roots of `all` that have any folders, each once by its key, with those of every disk that was there.
fn each_once<'a>(all: impl Iterator<Item = ((&'a str, &'a VPath), Vec<VPath>)>) -> Vec<Root> {
    let mut known = HashMap::new();
    let mut roots: Vec<Root> = Vec::new();
    for ((key, at), folders) in all.filter(|(_, folders)| !folders.is_empty()) {
        let number = *known.entry(key).or_insert_with(|| {
            roots.push(Root {
                at: at.clone(),
                folders: Vec::new(),
            });
            roots.len() - 1
        });
        roots[number].folders.extend(folders);
    }
    roots
}

/// The ways that lead to the folder with the key `key` from each folder it is in, as if that were the root of
/// a disk.
fn ways_to(key: &str) -> impl Iterator<Item = &str> {
    let below = key.match_indices('/').map(|(at, _)| &key[at + 1..]);
    std::iter::once(key).chain(below).chain(std::iter::once(""))
}

/// Which of two stickers of one item counts where only one can.
#[derive(Clone, Copy)]
pub(super) enum On {
    /// The one that comes.
    Top,
    /// The one that is there.
    Below,
}

impl Disk {
    /// It is not there any more. Whether something of it did show.
    fn hide(&mut self) -> bool {
        std::mem::take(&mut self.here) && !self.folders.is_empty()
    }

    /// Whether something is known of the folder with the key `key`, or of what is below it.
    fn knows_below(&self, key: &str) -> bool {
        let way = below_root(key, &self.root_key);
        way.is_some_and(|way| self.folders.below(way).next().is_some())
    }

    /// Whether an item that is known, or a folder that leads to one, has the name of a row of `rows`, as if
    /// that were the list of the folder at `way`.
    fn looks_like<E: Borrow<Entry>>(&self, way: &str, rows: &Rows<'_, E>) -> bool {
        self.folders.below(way).any(|(key, folder)| {
            let rest = below_root(key, way).unwrap_or_default();
            match rest.split('/').next() {
                Some(next) if !next.is_empty() => rows.has(next),
                _ => {
                    let mut names = folder.items.keys();
                    names.any(|name| rows.has(&way_key(Path::new(name))))
                }
            }
        })
    }

    /// The way to the folder whose whole path has the key `key`, when it has an item that no worker has looked
    /// at.
    pub(super) fn unasked_in<'a>(&self, key: &'a str) -> Option<&'a str> {
        let way = below_root(key, &self.root_key)?;
        self.unasked_at(way).then_some(way)
    }

    /// Whether the folder at `way` has such an item.
    pub(super) fn unasked_at(&self, way: &str) -> bool {
        let folder = self.folders.get(way);
        folder.is_some_and(|folder| folder.items.values().any(|item| item.proof.is_none()))
    }

    /// Takes the items out of the folder at `way` that no worker has looked at.
    fn take_unasked(&mut self, way: &str) -> Option<Folder> {
        let of = self.folders.get(way)?.way.clone();
        let folder = self.folders.or_insert_with(way, Folder::default);
        let mut taken = Folder {
            way: of,
            ..Folder::default()
        };
        folder.items.retain(|name, item| {
            let is_new = item.proof.is_none();
            if is_new {
                taken.items.insert(Arc::clone(name), Arc::clone(item));
            }
            !is_new
        });
        if folder.is_empty() {
            self.folders.remove(way);
        }
        Some(taken)
    }

    /// The items of `folder` come to the one at `way`. Where both have one, its label is that of the one on
    /// top, and it has the tags of both.
    pub(super) fn bring(&mut self, way: &str, folder: Folder, on: On, used: &mut Used) {
        let own = self.folders.or_insert_with(way, || Folder {
            way: folder.way,
            ..Folder::default()
        });
        for (name, item) in folder.items {
            match own.items.entry(name) {
                Slot::Vacant(place) => {
                    place.insert(item);
                }
                Slot::Occupied(mut place) => {
                    let both = match on {
                        On::Top => together(place.get(), &item),
                        On::Below => together(&item, place.get()),
                    };
                    used.take(&place.get().sticker);
                    used.take(&item.sticker);
                    used.add(&both.sticker);
                    place.insert(Arc::new(both));
                }
            }
        }
        own.found = own.found.max(folder.found);
        own.unread.extend(folder.unread);
        for (key, value) in folder.extra {
            own.extra.entry(key).or_insert(value);
        }
    }
}

/// The item that `below` and `top` are together.
pub(super) fn together(below: &Item, top: &Item) -> Item {
    let mut both = top.clone();
    both.sticker.label = top.sticker.label.or(below.sticker.label);
    let tags = &top.sticker.tags;
    let more = tags.iter().filter(|tag| !below.sticker.tags.contains(tag));
    both.sticker.tags = below.sticker.tags.iter().chain(more).cloned().collect();
    if top.proof.is_none() {
        (both.proof, both.as_of) = (below.proof, below.as_of);
    }
    both.times = Times {
        given: top.times.given.of_both(&below.times.given),
        found: top.times.found.max(below.times.found),
        looked: top.times.looked.max(below.times.looked),
    };
    for (key, value) in &below.extra {
        let said = match key.as_str() {
            "l" => both.sticker.label.is_some(),
            "t" => !both.sticker.tags.is_empty(),
            _ => false,
        };
        if !said {
            both.extra
                .entry(key.clone())
                .or_insert_with(|| value.clone());
        }
    }
    both
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::time::{Duration, UNIX_EPOCH};

    use rf_core::{EntryKind, FileId};

    use super::super::file::to_text;
    use super::super::meet::Met;
    use super::super::tests::{add, at, give, items, label_at, tag};
    use super::super::{Label, Sticker};
    use super::*;

    /// No root at all.
    const NOWHERE: [VPath; 0] = [];

    /// The disk `id` is at `root`.
    fn disk(id: &str, root: &str) -> DiskSeen {
        DiskSeen::new(Some(id.to_owned()), at(root), true)
    }

    /// The labels that are kept of the disk `id` with its root at `root`, as the next run reads them: an item
    /// for each of `labels`.
    fn kept(id: &str, root: &str, labels: &[(&str, &str, Label)]) -> Stickers {
        let mut stickers = Stickers::default();
        stickers.disk_seen(&disk(id, root));
        for (folder, name, label) in labels {
            stickers.change(&items(&format!("{root}/{folder}"), &[name]), &give(*label));
        }
        read_again(&stickers)
    }

    /// `stickers` in the next run.
    fn read_again(stickers: &Stickers) -> Stickers {
        super::super::tests::whole(&to_text(stickers))
    }

    /// A worker has looked at the item at `path`, as it does right after that was given a label.
    fn looked(stickers: &mut Stickers, path: &str) {
        let proof = Proof {
            file: Some(FileId(7)),
            made: Some(UNIX_EPOCH),
        };
        stickers.meet_them(vec![Met::Renewed {
            path: at(path),
            proof,
            as_of: None,
        }]);
    }

    /// The top of the paths of [`at`].
    fn top() -> VPath {
        let base = at("");
        let root = base.as_local().and_then(|path| path.ancestors().last());
        VPath::local(root.expect("a root")).expect("local")
    }

    /// The disks that `stickers` keeps something of, with their roots.
    fn known(stickers: &Stickers) -> Vec<(Option<&str>, &VPath)> {
        let disks = stickers.disks.iter().filter(|disk| !disk.is_empty());
        disks.map(|disk| (disk.id.as_deref(), &disk.root)).collect()
    }

    #[test]
    fn another_stick_on_the_same_letter_shows_nothing_of_the_first() {
        let mut stickers = kept("one", "e", &[("doc", "a.txt", Label::Red)]);
        assert_eq!(label_at(&stickers, "e/doc/a.txt"), None, "not seen yet");

        assert!(stickers.disk_seen(&disk("one", "e")));
        assert_eq!(label_at(&stickers, "e/doc/a.txt"), Some(Label::Red));
        assert!(!stickers.disk_seen(&disk("one", "e")), "nothing new");

        // The first was pulled out without a word.
        assert!(stickers.disk_seen(&disk("two", "e")));
        assert_eq!(label_at(&stickers, "e/doc/a.txt"), None);
        assert_eq!(stickers.below(&at("e")).count(), 0);
        stickers.change(&items("e/doc", &["a.txt"]), &give(Label::Blue));
        assert_eq!(label_at(&stickers, "e/doc/a.txt"), Some(Label::Blue));
        looked(&mut stickers, "e/doc/a.txt");

        // Each has its own when it is back.
        assert!(stickers.disk_seen(&disk("one", "e")));
        assert_eq!(label_at(&stickers, "e/doc/a.txt"), Some(Label::Red));
        assert!(stickers.disk_seen(&disk("two", "e")));
        assert_eq!(label_at(&stickers, "e/doc/a.txt"), Some(Label::Blue));
        assert_eq!(stickers.used().items(), 2);
    }

    #[test]
    fn a_stick_under_another_letter_has_its_labels() {
        let labels = [("doc", "a.txt", Label::Red), ("", "b", Label::Green)];
        let mut stickers = kept("one", "e", &labels);
        let before = stickers.text_serial();
        // It is at the new place, and nobody knows yet whether it is at the old one too.
        assert!(!stickers.disk_seen(&disk("one", "f")));
        assert_eq!(label_at(&stickers, "f/doc/a.txt"), None);
        assert_eq!(stickers.text_serial(), before, "nothing to write");

        let seen = DiskSeen {
            left: vec![at("e")],
            ..disk("one", "f")
        };
        assert!(stickers.disk_seen(&seen));
        assert_eq!(label_at(&stickers, "f/doc/a.txt"), Some(Label::Red));
        assert_eq!(label_at(&stickers, "f/b"), Some(Label::Green));
        assert_eq!(label_at(&stickers, "e/doc/a.txt"), None);
        assert_ne!(stickers.text_serial(), before);
        assert_eq!(known(&stickers), [(Some("one"), &at("f"))]);

        // What was given under the new letter meanwhile stays, and the newer one counts.
        let mut stickers = kept("one", "e", &labels);
        stickers.disk_seen(&disk("one", "f"));
        stickers.change(&items("f/doc", &["a.txt"]), &give(Label::Blue));
        stickers.change(&items("f/doc", &["c.txt"]), &give(Label::Gray));
        assert!(stickers.disk_seen(&seen));
        for (path, label) in [
            ("f/doc/a.txt", Label::Blue),
            ("f/doc/c.txt", Label::Gray),
            ("f/b", Label::Green),
        ] {
            assert_eq!(label_at(&stickers, path), Some(label), "{path}");
        }
        assert_eq!(known(&stickers), [(Some("one"), &at("f"))]);
        assert_eq!(stickers.used().items(), 3);
        assert_eq!(stickers.used(), read_again(&stickers).used());
    }

    #[test]
    fn two_roots_of_one_disk_stay_two() {
        // As macOS has `/Users` and `/Applications`.
        let mut stickers = kept("data", "users", &[("me", "a.txt", Label::Red)]);
        stickers.disk_seen(&disk("data", "users"));
        stickers.disk_seen(&disk("data", "applications"));
        stickers.change(&items("applications/me", &["a.txt"]), &give(Label::Blue));
        assert_eq!(label_at(&stickers, "users/me/a.txt"), Some(Label::Red));
        assert_eq!(
            label_at(&stickers, "applications/me/a.txt"),
            Some(Label::Blue)
        );
        assert_eq!(known(&stickers).len(), 2);

        // Each is ejected and seen by its own root.
        stickers.disk_gone(&at("users"));
        assert_eq!(label_at(&stickers, "users/me/a.txt"), None);
        assert!(label_at(&stickers, "applications/me/a.txt").is_some());
        stickers.disk_seen(&disk("data", "applications"));
        assert_eq!(label_at(&stickers, "users/me/a.txt"), None);
    }

    #[test]
    fn what_was_ejected_shows_nothing_until_it_is_seen_again() {
        let mut stickers = kept("one", "e", &[("doc", "a.txt", Label::Red)]);
        stickers.disk_seen(&disk("one", "e"));
        stickers.disk_seen(&disk("card", "e/inside"));
        stickers.change(&items("e/inside", &["b"]), &give(Label::Blue));
        let before = (stickers.serial(), stickers.text_serial());
        stickers.disk_gone(&at("e"));
        assert_eq!(label_at(&stickers, "e/doc/a.txt"), None);
        assert_eq!(label_at(&stickers, "e/inside/b"), None, "what was in it");
        assert_ne!(stickers.serial(), before.0, "the lists are to show it");
        assert_eq!(stickers.text_serial(), before.1, "the file is the same");
        stickers.disk_seen(&disk("one", "e"));
        assert_eq!(label_at(&stickers, "e/doc/a.txt"), Some(Label::Red));
        assert_eq!(label_at(&stickers, "e/inside/b"), None);
    }

    /// A label shows at once, whatever disk it turns out to be on, and comes to that one.
    #[test]
    fn what_was_given_before_the_answer_comes_to_its_disk() {
        let mut stickers = kept("one", "e", &[("doc", "a.txt", Label::Red)]);
        stickers.change(&items("e/doc", &["b.txt"]), &give(Label::Blue));
        stickers.change(&items("else", &["c"]), &give(Label::Gray));
        assert_eq!(label_at(&stickers, "e/doc/b.txt"), Some(Label::Blue));
        assert!(stickers.disk_seen(&disk("one", "e")));
        for (path, label) in [
            ("e/doc/a.txt", Label::Red),
            ("e/doc/b.txt", Label::Blue),
            ("else/c", Label::Gray),
        ] {
            assert_eq!(label_at(&stickers, path), Some(label), "{path}");
        }
        let root = top();
        assert_eq!(
            known(&stickers),
            [(Some("one"), &at("e")), (None, &root)],
            "the other is on no disk that is known"
        );
        // The disk of all the rest is asked next: no disk without an ID is left.
        let system = DiskSeen::new(Some("system".to_owned()), root.clone(), true);
        stickers.disk_seen(&system);
        assert_eq!(
            known(&stickers),
            [(Some("one"), &at("e")), (Some("system"), &root)]
        );
        assert_eq!(label_at(&stickers, "else/c"), Some(Label::Gray));
        assert_eq!(stickers.used(), read_again(&stickers).used());
    }

    /// What the user did not see when it was given keeps its place beside what was: no tag is lost.
    #[test]
    fn what_was_given_before_the_answer_goes_on_top_of_what_was_there() {
        let mut stickers = Stickers::default();
        stickers.disk_seen(&disk("one", "e"));
        stickers.change(&items("e", &["a", "b"]), &give(Label::Red));
        stickers.change(&items("e", &["a", "b"]), &add(&["Trip"]));
        let mut stickers = read_again(&stickers);
        stickers.change(&items("e", &["a"]), &give(Label::Blue));
        stickers.change(&items("e", &["b"]), &add(&["Work"]));
        stickers.disk_seen(&disk("one", "e"));
        let sticker = |label, tags: &[&str]| Sticker {
            label: Some(label),
            tags: tags.iter().map(|text| tag(text)).collect(),
        };
        assert_eq!(
            stickers.at(&at("e/a")),
            Some(&sticker(Label::Blue, &["Trip"]))
        );
        assert_eq!(
            stickers.at(&at("e/b")),
            Some(&sticker(Label::Red, &["Trip", "Work"]))
        );
        assert_eq!(stickers.used(), read_again(&stickers).used());
    }

    /// The disk around a stick is known, and so is what the folder of the stick had before it was there.
    #[test]
    fn what_was_given_to_the_wrong_disk_comes_to_the_right_one() {
        let mut stickers = kept("system", "", &[("mnt/stick", "old.txt", Label::Red)]);
        stickers.disk_seen(&disk("system", ""));
        stickers.change(&items("mnt/stick", &["new.txt"]), &give(Label::Blue));
        stickers.disk_seen(&disk("one", "mnt/stick"));
        assert_eq!(label_at(&stickers, "mnt/stick/new.txt"), Some(Label::Blue));
        assert_eq!(label_at(&stickers, "mnt/stick/old.txt"), None);
        stickers.disk_gone(&at("mnt/stick"));
        assert_eq!(label_at(&stickers, "mnt/stick/new.txt"), None);
        assert_eq!(label_at(&stickers, "mnt/stick/old.txt"), Some(Label::Red));

        // The same with another stick under the letter of the first, which nobody has asked yet.
        let mut stickers = kept("one", "e", &[("", "old.txt", Label::Red)]);
        stickers.disk_seen(&disk("one", "e"));
        stickers.change(&items("e", &["new.txt"]), &give(Label::Blue));
        stickers.disk_seen(&disk("two", "e"));
        assert_eq!(label_at(&stickers, "e/new.txt"), Some(Label::Blue));
        assert_eq!(label_at(&stickers, "e/old.txt"), None);
        looked(&mut stickers, "e/new.txt");
        stickers.disk_seen(&disk("one", "e"));
        assert_eq!(label_at(&stickers, "e/new.txt"), None);
    }

    /// It was taken out before a worker could tell which it was: no other gets its label.
    #[test]
    fn what_was_given_to_a_stick_that_went_comes_to_no_other() {
        for known in [true, false] {
            let mut stickers = Stickers::default();
            if known {
                stickers.disk_seen(&disk("system", ""));
            }
            stickers.change(&items("mnt/stick", &["a.txt"]), &give(Label::Blue));
            stickers.disk_gone(&at("mnt/stick"));
            assert_eq!(label_at(&stickers, "mnt/stick/a.txt"), None, "{known}");
            stickers.disk_seen(&disk("system", ""));
            stickers.disk_seen(&disk("two", "mnt/stick"));
            assert_eq!(label_at(&stickers, "mnt/stick/a.txt"), None, "{known}");
            stickers.change(&items("mnt/stick", &["b.txt"]), &give(Label::Red));
            stickers.disk_seen(&disk("three", "mnt/stick"));
            assert_eq!(label_at(&stickers, "mnt/stick/a.txt"), None, "{known}");
            assert_eq!(stickers.used().items(), 2);

            // Nor in the next run, which knows no more of it.
            let again = read_again(&stickers);
            for seen in [
                disk("system", ""),
                disk("two", "mnt/stick"),
                DiskSeen::new(None, at("mnt/stick"), false),
            ] {
                let mut stickers = again.clone();
                stickers.disk_seen(&seen);
                assert_eq!(label_at(&stickers, "mnt/stick/a.txt"), None, "{seen:?}");
                assert_eq!(stickers.used().items(), 2);
                assert_eq!(to_text(&read_again(&stickers)), to_text(&stickers));
            }
        }
    }

    /// The app ended before a worker could tell.
    #[test]
    fn what_was_given_just_before_the_end_comes_to_its_disk_in_the_next_run() {
        let mut stickers = Stickers::default();
        stickers.change(&items("e/doc", &["a.txt"]), &give(Label::Red));
        stickers.change(&items("f", &["b"]), &give(Label::Blue));
        let mut stickers = read_again(&stickers);
        assert_eq!(label_at(&stickers, "e/doc/a.txt"), None, "not seen yet");
        assert!(stickers.disk_seen(&disk("one", "e")));
        assert_eq!(label_at(&stickers, "e/doc/a.txt"), Some(Label::Red));
        assert_eq!(label_at(&stickers, "f/b"), None);
        assert_eq!(
            known(&stickers),
            [(None, &top()), (Some("one"), &at("e"))],
            "the other waits for its own"
        );
        looked(&mut stickers, "e/doc/a.txt");

        // It is on that disk from now on.
        let mut stickers = read_again(&stickers);
        stickers.disk_seen(&disk("two", "e"));
        assert_eq!(label_at(&stickers, "e/doc/a.txt"), None);
        stickers.disk_seen(&disk("one", "e"));
        assert_eq!(label_at(&stickers, "e/doc/a.txt"), Some(Label::Red));

        // One that is ejected takes what was given on it before anyone asked, in the last run too.
        stickers.disk_gone(&at("f"));
        stickers.disk_seen(&disk("two", "f"));
        assert_eq!(label_at(&stickers, "f/b"), None);
        assert_eq!(stickers.used().items(), 2);
    }

    /// What was given on a disk that seemed to be there was most likely on it.
    #[test]
    fn what_was_given_on_a_disk_just_before_the_end_stays_on_it() {
        let mut stickers = Stickers::default();
        stickers.disk_seen(&disk("one", "e"));
        stickers.change(&items("e", &["a.txt"]), &give(Label::Red));
        let mut stickers = read_again(&stickers);
        stickers.disk_seen(&disk("two", "e"));
        assert_eq!(label_at(&stickers, "e/a.txt"), None);
        stickers.disk_seen(&disk("one", "e"));
        assert_eq!(label_at(&stickers, "e/a.txt"), Some(Label::Red));
    }

    /// The system knows nothing that tells such a disk from others: its place has to do.
    #[test]
    fn a_disk_without_an_id_has_its_labels_at_its_place() {
        let nameless = DiskSeen::new(None, top(), false);
        let mut stickers = Stickers::default();
        stickers.change(&items("e", &["a.txt"]), &give(Label::Red));
        stickers.disk_seen(&nameless);
        // Such a disk may not say either when a file was made.
        stickers.meet_them(vec![Met::Renewed {
            path: at("e/a.txt"),
            proof: Proof::default(),
            as_of: None,
        }]);
        assert_eq!(label_at(&stickers, "e/a.txt"), Some(Label::Red));
        let mut stickers = read_again(&stickers);
        assert_eq!(label_at(&stickers, "e/a.txt"), None, "not seen yet");
        assert!(stickers.disk_seen(&nameless));
        assert_eq!(label_at(&stickers, "e/a.txt"), Some(Label::Red));

        // One with an ID is another disk, now and in the next run.
        for mut stickers in [stickers.clone(), read_again(&stickers)] {
            stickers.disk_seen(&disk("one", "e"));
            assert_eq!(label_at(&stickers, "e/a.txt"), None);
            let system = DiskSeen::new(Some("system".to_owned()), top(), true);
            stickers.disk_seen(&system);
            stickers.disk_gone(&at("e"));
            assert_eq!(label_at(&stickers, "e/a.txt"), None);
            assert!(stickers.disk_seen(&nameless), "it is back");
            assert_eq!(label_at(&stickers, "e/a.txt"), Some(Label::Red));
        }
    }

    /// The loader tells of the new letter first, and of the old one once that has answered.
    #[test]
    fn a_stick_under_another_letter_is_taken_as_it_is() {
        let text = to_text(&kept("one", "e", &[("doc", "a.txt", Label::Red)]));
        let text = text.replace("\"ids\":true", "\"ids\":true,\"size\":5");
        let folder = |stickers: &Stickers, at: &VPath| {
            let disk = stickers.disks.iter().find(|disk| disk.root == *at);
            let folder = disk.and_then(|disk| disk.folders.get("doc"));
            Arc::clone(folder.expect("the folder"))
        };
        let left = DiskSeen {
            left: vec![at("e")],
            ..disk("one", "f")
        };
        let mut stickers = super::super::tests::whole(&text);
        let before = folder(&stickers, &at("e"));
        stickers.disk_seen(&disk("one", "f"));
        assert!(stickers.disk_seen(&left));
        assert!(
            Arc::ptr_eq(&before, &folder(&stickers, &at("f"))),
            "no folder is copied"
        );
        assert!(to_text(&stickers).contains("\"size\":5"));
        assert_eq!(known(&stickers), [(Some("one"), &at("f"))]);
        assert_eq!(stickers.used(), read_again(&stickers).used());

        // The same when something was given under the new letter meanwhile.
        let mut stickers = super::super::tests::whole(&text);
        stickers.disk_seen(&disk("one", "f"));
        stickers.change(&items("f", &["b"]), &give(Label::Blue));
        stickers.disk_seen(&left);
        assert!(to_text(&stickers).contains("\"size\":5"));
        assert_eq!(label_at(&stickers, "f/b"), Some(Label::Blue));
        assert_eq!(label_at(&stickers, "f/doc/a.txt"), Some(Label::Red));
    }

    /// The folder that a stick was mounted on may stay when it goes, on the disk around it.
    #[test]
    fn a_folder_that_a_stick_has_left_shows_nothing_of_it() {
        let mut stickers = kept("one", "mnt/stick", &[("", "a.txt", Label::Red)]);
        stickers.disk_seen(&disk("one", "mnt/stick"));
        let seen = DiskSeen {
            bare: vec![at("mnt/stick")],
            ..disk("system", "")
        };
        assert!(stickers.disk_seen(&seen));
        assert_eq!(label_at(&stickers, "mnt/stick/a.txt"), None);
    }

    #[test]
    fn a_disk_is_asked_only_where_something_may_be_known_of_it() {
        let mut stickers = kept("one", "e", &[("doc/sub", "a.txt", Label::Red)]);
        let asked = |stickers: &Stickers, folder: &str, names: &[&str]| {
            let rows: Vec<Entry> = names
                .iter()
                .map(|name| Entry::new(*name, EntryKind::Dir))
                .collect();
            stickers.has_to_ask(&at(folder), &Rows::new(&rows))
        };
        assert!(!asked(&Stickers::default(), "e/doc", &["sub"]));
        // At the place of the labels or above it, whatever is there.
        for folder in ["e", "e/doc", "e/doc/sub"] {
            assert!(asked(&stickers, folder, &[]), "{folder}");
        }
        assert!(!asked(&stickers, "e/other", &["sub.txt"]));
        // Under another root: what is there has to look like it.
        assert!(asked(&stickers, "f", &["doc"]));
        assert!(asked(&stickers, "f/doc", &["sub"]));
        assert!(asked(&stickers, "f/doc/sub", &["a.txt"]));
        assert!(!asked(&stickers, "f/doc/sub", &["b.txt"]));
        assert!(!asked(&stickers, "f", &["sub"]));
        stickers.disk_seen(&disk("one", "e"));
        // It may have been pulled out and put in elsewhere, but not in itself.
        assert!(asked(&stickers, "f", &["doc"]));
        assert!(!asked(&stickers, "e/other", &["doc"]));

        // A file that was made when one with a label was.
        let made = UNIX_EPOCH + Duration::from_secs(100);
        let (key, name) = (way_key(Path::new("doc/sub")), OsStr::new("a.txt"));
        let folder = stickers.disks[0]
            .folders
            .or_insert_with(&key, Folder::default);
        Arc::make_mut(folder.items.get_mut(name).expect("the item")).proof = Some(Proof {
            file: Some(FileId(7)),
            made: Some(made),
        });
        stickers.changed();
        let mut row = Entry::new("b.txt", EntryKind::File);
        for (time, ask) in [(made, true), (made + Duration::from_nanos(100), false)] {
            row.created = Some(time);
            let rows = std::slice::from_ref(&row);
            assert_eq!(stickers.has_to_ask(&at("g"), &Rows::new(rows)), ask);
        }
    }

    #[test]
    fn the_roots_that_may_have_been_left_are_those_that_look_like_it() {
        let mut stickers = kept("one", "e", &[("doc", "a.txt", Label::Red)]);
        stickers.disk_seen(&disk("one", "f"));
        let roots = |stickers: &Stickers, id: &str, folder: &str, names: &[&str]| {
            let rows: Vec<Entry> = names
                .iter()
                .map(|name| Entry::new(*name, EntryKind::File))
                .collect();
            stickers.roots_left(&disk(id, "f"), &at(folder), &Rows::new(&rows))
        };
        assert_eq!(roots(&stickers, "one", "f", &["doc"]), [at("e")]);
        assert_eq!(roots(&stickers, "one", "f/doc", &["a.txt"]), [at("e")]);
        assert_eq!(roots(&stickers, "one", "f/doc", &["b.txt"]), NOWHERE);
        assert_eq!(roots(&stickers, "two", "f", &["doc"]), NOWHERE);
    }

    #[test]
    fn a_list_of_several_folders_asks_each_root_with_labels_once() {
        let mut stickers = Stickers::default();
        for (id, root, folder) in [
            ("system", "", "home/me"),
            ("one", "mnt/one", "mnt/one/a"),
            ("two", "mnt/two", "mnt/two/a"),
            ("bare", "mnt/bare", ""),
        ] {
            stickers.disk_seen(&disk(id, root));
            if !folder.is_empty() {
                stickers.change(&items(folder, &["x", "y"]), &give(Label::Red));
            }
        }
        let stickers = read_again(&stickers);
        // With the folders that have some, where another disk may be by now.
        let root = |place: &str, folder: &str| Root {
            at: at(place),
            folders: vec![at(folder)],
        };
        let below = |folder: &str| stickers.roots_below(&at(folder));
        assert_eq!(below("home"), [root("home", "home/me")]);
        assert_eq!(below("home/me"), [root("home/me", "home/me")]);
        assert_eq!(below("home/you"), []);
        let both = [root("mnt/one", "mnt/one/a"), root("mnt/two", "mnt/two/a")];
        assert_eq!(below("mnt"), both);
        let paths = ["mnt/one/a/x", "mnt/one/a/y", "mnt/one/b", "home/me/x"].map(at);
        let both = [root("", "home/me"), root("mnt/one", "mnt/one/a")];
        assert_eq!(stickers.roots_of(&paths), both);
        let other = [at("mnt/two/b/x")];
        assert_eq!(stickers.roots_of(&other), []);

        // None of them was seen, and only those with something in the folders of the items count.
        let unseen = |stickers: &Stickers| [&paths[..], &other].map(|all| stickers.unseen_of(all));
        assert_eq!(unseen(&stickers), [2, 0]);
        let mut later = stickers.clone();
        later.disk_seen(&disk("one", "mnt/one"));
        assert_eq!(unseen(&later), [1, 0]);
    }
}
