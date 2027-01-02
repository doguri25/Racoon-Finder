//! How a sticker meets its item again in the list of a folder.
//!
//! The place comes first: what is there has the sticker, also when it is another file by now, since many a
//! program saves a document as a new one and gives it the name of the old. Only for an item that is not at
//! its place any more the number of the file counts, and only together with the time it was made, since a
//! number is soon given to another file: both have to be known and the same, and nothing may be at the old
//! place.
//!
//! A worker calls this. It opens as few items as it can: one whose time says that it may be the one, and one
//! that is not what was last seen at its place. Where a list does not tell the numbers, as on Windows, the
//! time alone does not say that much: a file that comes to the name of one that just went is given the time at
//! which that one was made. So each is opened once in a run, and again once it was changed.

use std::borrow::Borrow;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use rf_core::{Entry, EntryKind, FileId, Os, VPath};
use rf_vfs::{NameFolding, fold_name};

use super::disks::{DiskSeen, On};
use super::{Disk, Folder, Item, Place, Proof, Stickers, Used};
use crate::path_key::way_key;

/// The most questions to the disk for one list, each about one item.
const MOST_ASKED: usize = 1_000;

/// What a list tells of the items with a sticker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Met {
    /// It was renamed or moved by another program, with all that is in it when it is a folder.
    Moved {
        from: VPath,
        to: VPath,
        proof: Proof,
        /// When it was last changed, as of this look.
        as_of: Option<SystemTime>,
    },
    /// The place has another file by now, as after a save, or was not looked at before: the sticker stays, the
    /// proof is new.
    Renewed {
        path: VPath,
        proof: Proof,
        /// As for one that was moved.
        as_of: Option<SystemTime>,
    },
    /// The same item, spelled otherwise by the disk.
    Respelled { from: VPath, to: VPath },
}

impl Met {
    /// Where it is now.
    pub fn path(&self) -> &VPath {
        match self {
            Met::Moved { to, .. } | Met::Respelled { to, .. } => to,
            Met::Renewed { path, .. } => path,
        }
    }
}

/// The items whose proof is whole, in the order of when they were made.
#[derive(Debug, Default)]
pub(super) struct ByMade(Vec<Spot>);

#[derive(Debug)]
struct Spot {
    made: SystemTime,
    file: FileId,
    /// Which disk of [`Stickers`].
    disk: usize,
    way: Arc<str>,
    name: Arc<OsStr>,
}

impl ByMade {
    fn of(stickers: &Stickers) -> ByMade {
        let mut all = Vec::new();
        for (disk, known) in stickers.disks.iter().enumerate() {
            for (way, folder) in known.folders.iter() {
                for (name, item) in &folder.items {
                    let Some(Proof {
                        file: Some(file),
                        made: Some(made),
                    }) = item.proof
                    else {
                        continue;
                    };
                    if item.sticker.is_empty() {
                        continue;
                    }
                    all.push(Spot {
                        made,
                        file,
                        disk,
                        way: Arc::clone(way),
                        name: Arc::clone(name),
                    });
                }
            }
        }
        all.sort_unstable_by(|a, b| {
            let (left, right) = ((a.made, a.file, a.disk), (b.made, b.file, b.disk));
            (left, &a.way, &a.name).cmp(&(right, &b.way, &b.name))
        });
        ByMade(all)
    }

    /// The items that were made at `made`.
    fn at(&self, made: SystemTime) -> &[Spot] {
        let from = self.0.partition_point(|spot| spot.made < made);
        let some = self.0[from..].partition_point(|spot| spot.made == made);
        &self.0[from..from + some]
    }

    /// Those of the items `spots`, which were all made at one time, that have the number `file`.
    fn numbered(spots: &[Spot], file: FileId) -> &[Spot] {
        let from = spots.partition_point(|spot| spot.file < file);
        let some = spots[from..].partition_point(|spot| spot.file == file);
        &spots[from..from + some]
    }

    /// Whether one of `entries` was made when an item with a sticker was.
    pub(super) fn has_one_of<E: Borrow<Entry>>(&self, entries: &[E]) -> bool {
        let mut made = entries.iter().filter_map(|entry| entry.borrow().created);
        !self.0.is_empty() && made.any(|made| !self.at(made).is_empty())
    }
}

/// What the list `entries` of the folder at `folder` tells of the stickers, which know already that the disk
/// `disk` is there, and that the folder is on it. `ask` opens an item for its number, `gone` tells whether
/// nothing is at a place, and `stopped` whether nobody waits for the answer any more: what was met by then is
/// given.
pub fn meet<E: Borrow<Entry>>(
    stickers: &Stickers,
    disk: &DiskSeen,
    folder: &VPath,
    entries: &[E],
    ask: &dyn Fn(&VPath) -> Option<FileId>,
    gone: &dyn Fn(&VPath) -> bool,
    stopped: &dyn Fn() -> bool,
) -> Vec<Met> {
    let Some(Place { disk: at, way }) = stickers.place(folder) else {
        return Vec::new();
    };
    let on = &stickers.disks[at];
    if on.id != disk.id || seen_root_differs(on.root_key.as_str(), &disk.root) {
        return Vec::new();
    }
    let rows = entries.iter().map(Borrow::borrow);
    let mut meeting = Meeting {
        stickers,
        disk: at,
        keeps_ids: disk.keeps_ids,
        folder,
        way: &way,
        rows: rows.map(|row| (row.name.as_os_str(), row)).collect(),
        taken: HashSet::new(),
        found: HashSet::new(),
        unsure: Vec::new(),
        asked: 0,
        ask,
        gone,
        stopped,
        met: Vec::new(),
    };
    meeting.look_at_known();
    if disk.keeps_ids {
        meeting.look_for_lost(entries);
        meeting.look_at_unsure();
    }
    meeting.met
}

/// Whether the disk with the key `key` is another than the one at `root`.
fn seen_root_differs(key: &str, root: &VPath) -> bool {
    root.as_local().is_none_or(|root| way_key(root) != key)
}

/// A look at the list of one folder.
struct Meeting<'a> {
    stickers: &'a Stickers,
    /// The disk it is on, of [`Stickers`].
    disk: usize,
    keeps_ids: bool,
    folder: &'a VPath,
    /// The way to it from the root of the disk.
    way: &'a str,
    rows: HashMap<&'a OsStr, &'a Entry>,
    /// The rows that have a sticker.
    taken: HashSet<&'a OsStr>,
    /// The items that were not at their places and are a row, by their ways and names.
    found: HashSet<(&'a str, &'a OsStr)>,
    /// The rows that are what was last seen at their places, as far as the list tells, which is not the
    /// number. They come last: most of them are.
    unsure: Vec<&'a Entry>,
    /// How many questions were asked.
    asked: usize,
    ask: &'a dyn Fn(&VPath) -> Option<FileId>,
    gone: &'a dyn Fn(&VPath) -> bool,
    stopped: &'a dyn Fn() -> bool,
    met: Vec<Met>,
}

impl<'a> Meeting<'a> {
    /// The items of the folder that are known by their places.
    fn look_at_known(&mut self) {
        let stickers = self.stickers;
        let Some(own) = stickers.disks[self.disk].folders.get(self.way) else {
            return;
        };
        let mut items: Vec<(&OsStr, &Item)> = own.items().collect();
        items.sort_unstable_by_key(|(name, _)| *name);
        let mut lost = Vec::new();
        for (name, item) in items {
            if (self.stopped)() {
                return;
            }
            if let Some(&row) = self.rows.get(name) {
                self.taken.insert(name);
                self.renew(item, row);
            } else {
                lost.push((name, item));
            }
        }
        if !lost.is_empty() {
            self.look_for_spellings(&lost);
        }
    }

    /// Which of the items `lost`, which no row has the very name of, are a row by the rule of the system for
    /// names: the disk may have another case or form of it by now.
    fn look_for_spellings(&mut self, lost: &[(&'a OsStr, &'a Item)]) {
        let folding = NameFolding::of(Os::CURRENT);
        // None for a name that several rows have.
        let mut free: HashMap<String, Option<&'a Entry>> = HashMap::new();
        let rows = self.rows.values().copied();
        for row in rows.filter(|row| !self.taken.contains(row.name.as_os_str())) {
            free.entry(fold_name(&row.name, folding))
                .and_modify(|row| *row = None)
                .or_insert(Some(row));
        }
        for &(name, item) in lost {
            let row = free.get_mut(&fold_name(name, folding));
            let Some(row) = row.and_then(|row| row.take_if(|row| is_dir(row) == item.dir)) else {
                continue;
            };
            let (Ok(from), Ok(to)) = (self.folder.join(name), self.folder.join(&row.name)) else {
                continue;
            };
            self.taken.insert(&row.name);
            self.found.insert((self.way, name));
            self.met.push(Met::Respelled { from, to });
            self.renew(item, row);
        }
    }

    /// `item` is the row `row`: whether it is the file that was last seen there. Where the numbers do not
    /// last, it is enough that it was looked at.
    fn renew(&mut self, item: &Item, row: &'a Entry) {
        if !self.keeps_ids {
            if item.proof.is_none() {
                self.met_at_its_place(row, None);
            }
            return;
        }
        let seems_the_same = item.proof.is_some_and(|old| {
            old.made == row.created
                && old.file.is_some()
                && (row.file_id.is_none() || row.file_id == old.file)
        });
        if !seems_the_same {
            self.look_at(row);
        } else if row.file_id.is_none() && row.modified.is_some() && row.modified != item.as_of {
            self.unsure.push(row);
        }
    }

    /// The rows that only seem to be what was last seen at their places.
    fn look_at_unsure(&mut self) {
        for row in std::mem::take(&mut self.unsure) {
            if self.asked >= MOST_ASKED || (self.stopped)() {
                return;
            }
            self.look_at(row);
        }
    }

    /// Notes the number of `row`, which has a sticker at its place, when that can be known.
    fn look_at(&mut self, row: &Entry) {
        let path = self.folder.join(&row.name).ok();
        if let Some(file) = path.and_then(|path| self.number_of(row, &path)) {
            self.met_at_its_place(row, Some(file));
        }
    }

    fn met_at_its_place(&mut self, row: &Entry, file: Option<FileId>) {
        if let Ok(path) = self.folder.join(&row.name) {
            self.met.push(Met::Renewed {
                path,
                proof: Proof {
                    file,
                    made: row.created,
                },
                as_of: row.modified,
            });
        }
    }

    /// The rows without a sticker that are an item which is not at its place any more.
    fn look_for_lost<E: Borrow<Entry>>(&mut self, entries: &'a [E]) {
        let by_made = self.stickers.by_made();
        // How many items may be lost of those made at a time, folders apart from files. They are looked at
        // once, however many rows were made then, as after a copy that keeps the times.
        let mut lost: HashMap<(SystemTime, bool), usize> = HashMap::new();
        for row in entries.iter().map(Borrow::borrow) {
            if (self.stopped)() {
                return;
            }
            let Some(made) = row.created else {
                continue;
            };
            let spots = by_made.at(made);
            if spots.is_empty() || self.taken.contains(row.name.as_os_str()) {
                continue;
            }
            let dir = is_dir(row);
            let left = lost.entry((made, dir)).or_insert_with(|| {
                let lost = spots.iter().filter(|spot| self.may_be_lost(spot, dir));
                lost.count()
            });
            if *left == 0 {
                continue;
            }
            let Ok(to) = self.folder.join(&row.name) else {
                continue;
            };
            let Some(file) = self.number_of(row, &to) else {
                continue;
            };
            for spot in ByMade::numbered(spots, file) {
                if !self.may_be_lost(spot, dir) {
                    continue;
                }
                let Some(from) = self.place_of(spot) else {
                    continue;
                };
                // The list tells what is in its own folder.
                if *spot.way != *self.way && !self.is_gone(&from) {
                    continue;
                }
                *left -= 1;
                self.found.insert((&spot.way, &spot.name));
                self.taken.insert(&row.name);
                let proof = Proof {
                    file: Some(file),
                    made: Some(made),
                };
                self.met.push(Met::Moved {
                    from,
                    to,
                    proof,
                    as_of: row.modified,
                });
                break;
            }
        }
    }

    /// Whether the item at `spot`, which is to be a folder or a file as `dir` says, may be at another place
    /// of this disk by now, as far as is known without a question.
    fn may_be_lost(&self, spot: &'a Spot, dir: bool) -> bool {
        let (way, name) = (&*spot.way, &*spot.name);
        let is_here = || way == self.way && self.rows.contains_key(name);
        if spot.disk != self.disk || self.found.contains(&(way, name)) || is_here() {
            return false;
        }
        let folder = self.stickers.disks[self.disk].folders.get(way);
        let item = folder.and_then(|folder| folder.get(name));
        item.is_some_and(|item| item.dir == dir)
    }

    /// Where the item at `spot` was.
    fn place_of(&self, spot: &Spot) -> Option<VPath> {
        let disk = &self.stickers.disks[spot.disk];
        let folder = disk.place_of(disk.folders.get(&spot.way)?)?;
        folder.join(&*spot.name).ok()
    }

    /// The number of `row`, which is at `path`; `None` too once enough was asked.
    fn number_of(&mut self, row: &Entry, path: &VPath) -> Option<FileId> {
        row.file_id
            .or_else(|| self.may_ask().then(|| (self.ask)(path)).flatten())
    }

    fn is_gone(&mut self, path: &VPath) -> bool {
        self.may_ask() && (self.gone)(path)
    }

    fn may_ask(&mut self) -> bool {
        self.asked += 1;
        self.asked <= MOST_ASKED
    }
}

fn is_dir(row: &Entry) -> bool {
    row.kind == EntryKind::Dir
}

impl Stickers {
    /// The items whose proof is whole by when they were made: put in order once for each content, by the
    /// first who asks for it. That takes a while with very many, so it is not for the thread of the windows.
    pub(super) fn by_made(&self) -> &ByMade {
        self.made.get_or_init(|| Arc::new(ByMade::of(self)))
    }

    /// Puts them in the order of when they were made, for every copy that is made from now on.
    pub(crate) fn put_in_order(&self) {
        self.by_made();
    }

    #[cfg(test)]
    pub(crate) fn is_in_order(&self) -> bool {
        self.made.get().is_some()
    }

    /// The stickers go with what a worker has met. What was changed since it looked stays as it is. The
    /// places where another sticker is now than before.
    pub fn meet_them(&mut self, met: Vec<Met>) -> Vec<VPath> {
        let mut changed = Vec::new();
        let mut moved = Vec::new();
        let mut is_other = false;
        let now = self.now();
        // The folders that may have nothing more to look at.
        let mut looked: Vec<String> = Vec::new();
        // Most are of one folder.
        let mut last: Option<(PathBuf, Option<Place>)> = None;
        for met in met {
            match met {
                Met::Renewed { path, proof, as_of } => {
                    let Some((folder, name)) = folder_and_name(&path) else {
                        continue;
                    };
                    if last.as_ref().is_none_or(|(known, _)| known != folder) {
                        let key = way_key(folder);
                        last = Some((folder.to_path_buf(), self.place_by(&key)));
                        looked.push(key);
                    }
                    if let Some((_, Some(place))) = &last {
                        let disk = &mut self.disks[place.disk];
                        is_other |= disk.renew(&place.way, name, proof, as_of, now);
                    }
                }
                Met::Moved {
                    from,
                    to,
                    proof,
                    as_of,
                } => {
                    if self.move_item(&from, &to, Some((proof, as_of))) {
                        moved.push((from.clone(), to.clone()));
                        changed.extend([from, to]);
                    }
                }
                Met::Respelled { from, to } => {
                    if self.move_item(&from, &to, None) {
                        moved.push((from.clone(), to.clone()));
                        changed.extend([from, to]);
                    }
                }
            }
        }
        if is_other || !changed.is_empty() {
            let folders = changed.iter().filter_map(folder_and_name);
            looked.extend(folders.map(|(folder, _)| way_key(folder)));
            // Not all there are: with very many of them that would keep the window each time.
            for key in looked {
                if !self
                    .disks
                    .iter()
                    .any(|disk| disk.unasked_in(&key).is_some())
                {
                    self.unasked.remove(key.as_str());
                }
            }
            self.came.note_moved(moved);
            self.note_met(&changed);
            self.changed();
        }
        changed
    }

    /// Notes that the items at `places` came there or went, folders with all that is in them.
    fn note_met(&mut self, places: &[VPath]) {
        let is_folder = |path: &&VPath| {
            let folder = path.parent().and_then(|folder| self.folder(&folder));
            let item = folder.zip(path.file_name());
            item.is_some_and(|(folder, name)| folder.get(name).is_some_and(|item| item.dir))
        };
        let folders = places.iter().filter(is_folder);
        let inside = folders.flat_map(|folder| self.below(folder).map(|(path, _)| path));
        let mut came = self.came.clone();
        came.note(places.iter().cloned().chain(inside));
        self.came = came;
    }

    /// The item at `from` is at `to` now, on the same disk, with all that is in it. `false`, and nothing
    /// changes, when there is none at `from`, or when there is one at `to`. With `known`, a proof and when the
    /// item that has it was last changed, also when the one at `from` has another.
    fn move_item(
        &mut self,
        from: &VPath,
        to: &VPath,
        known: Option<(Proof, Option<SystemTime>)>,
    ) -> bool {
        let Some((from, to)) = from.as_local().zip(to.as_local()) else {
            return false;
        };
        let place = |path: &Path| path.parent().and_then(|path| self.place_by(&way_key(path)));
        let (Some(old), Some(new)) = (place(from), place(to)) else {
            return false;
        };
        let (Some(old_name), Some(new_name)) = (from.file_name(), to.file_name()) else {
            return false;
        };
        if old.disk != new.disk || to.starts_with(from) {
            return false;
        }
        let now = self.now();
        let disk = &mut self.disks[old.disk];
        let item = disk.folders.get(&old.way);
        let item = item.and_then(|folder| folder.get(old_name));
        let Some(dir) = item
            .filter(|item| known.is_none_or(|(proof, _)| item.proof == Some(proof)))
            .map(|item| item.dir)
        else {
            return false;
        };
        let there = disk.folders.get(&new.way);
        if there.is_some_and(|folder| folder.get(new_name).is_some()) {
            return false;
        }
        let Some(mut item) = disk.take(&old.way, old_name) else {
            return false;
        };
        if let Some((_, as_of)) = known {
            let item = Arc::make_mut(&mut item);
            item.as_of = as_of;
            item.times.found = Some(now);
        }
        let way = to.parent().map(|folder| disk.way_to(folder));
        let arrived = Folder {
            way: way.unwrap_or_default(),
            items: HashMap::from([(Arc::from(new_name), item)]),
            ..Folder::default()
        };
        disk.bring(&new.way, arrived, On::Top, &mut self.used);
        if dir {
            disk.move_below(from, to, now, &mut self.used);
        }
        true
    }
}

pub(super) fn folder_and_name(path: &VPath) -> Option<(&Path, &OsStr)> {
    let path = path.as_local()?;
    path.parent().zip(path.file_name())
}

impl Disk {
    /// The item `name` of the folder at `way` was looked at, which was last changed at `as_of`, as is heard
    /// `now`. Whether it has another proof now: the times are of use in this run alone.
    fn renew(
        &mut self,
        way: &str,
        name: &OsStr,
        proof: Proof,
        as_of: Option<SystemTime>,
        now: SystemTime,
    ) -> bool {
        let known = self.folders.get(way).and_then(|folder| folder.get(name));
        let Some(old) = known.map(|item| (item.proof, item.as_of)) else {
            return false;
        };
        if old == (Some(proof), as_of) {
            return false;
        }
        let folder = self.folders.or_insert_with(way, Folder::default);
        if let Some(item) = folder.items.get_mut(name) {
            let item = Arc::make_mut(item);
            (item.proof, item.as_of) = (Some(proof), as_of);
            item.times.looked = Some(now);
        }
        old.0 != Some(proof)
    }

    /// Takes the item `name` out of the folder at `way`, which has it.
    pub(super) fn take(&mut self, way: &str, name: &OsStr) -> Option<Arc<Item>> {
        let folder = self.folders.get_mut(way)?;
        let item = folder.items.remove(name);
        if folder.is_empty() {
            self.folders.remove(way);
        }
        item
    }

    /// What is known below the folder that was at `from`, both as whole paths, is below `to`, as is heard
    /// `now`.
    fn move_below(&mut self, from: &Path, to: &Path, now: SystemTime, used: &mut Used) {
        let (from, to) = (self.way_to(from), self.way_to(to));
        let key = way_key(&from);
        let ways = self.folders.below(&key);
        let ways: Vec<Arc<str>> = ways.map(|(way, _)| Arc::clone(way)).collect();
        for way in ways {
            let Some(folder) = self.folders.remove(&way).map(Arc::unwrap_or_clone) else {
                continue;
            };
            let rest: PathBuf = folder
                .way
                .components()
                .skip(from.components().count())
                .collect();
            let way = to.join(rest);
            let found = Some(now);
            let folder = Folder {
                way,
                found,
                ..folder
            };
            self.bring(&way_key(&folder.way), folder, On::Top, used);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::time::{Duration, UNIX_EPOCH};

    use super::super::file::to_text;
    use super::super::tests::{at, give, items, label_at};
    use super::super::{Label, Sticker};
    use super::*;

    /// No item that was met.
    const NOTHING: [Met; 0] = [];

    /// A disk of a test: what is at each place, with its number and when it was made, and what was asked.
    #[derive(Default)]
    struct Files {
        all: BTreeMap<String, (u128, Option<u64>, bool)>,
        asked: RefCell<Vec<String>>,
        /// The lists tell the numbers, as on Unix.
        told: bool,
        /// Nobody waits for the answer any more once so many questions were asked.
        enough: Option<usize>,
    }

    fn time(made: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(made)
    }

    /// When the file `file` was last changed.
    fn changed(file: u128) -> SystemTime {
        time(1_000_000 + u64::try_from(file).expect("a small number"))
    }

    fn disk() -> DiskSeen {
        DiskSeen::new(Some("one".to_owned()), at("e"), true)
    }

    impl Files {
        fn with(files: &[(&str, u128, u64)]) -> Files {
            let mut all = Files::default();
            for (path, file, made) in files {
                all.put(path, *file, Some(*made));
            }
            all
        }

        /// A file, or a folder when the path ends in `/`.
        fn put(&mut self, path: &str, file: u128, made: Option<u64>) {
            let dir = path.ends_with('/');
            let path = path.trim_end_matches('/').to_owned();
            self.all.insert(path, (file, made, dir));
        }

        fn rename(&mut self, from: &str, to: &str) {
            for (path, file) in std::mem::take(&mut self.all) {
                let rest = path.strip_prefix(from);
                let rest = rest.filter(|rest| rest.is_empty() || rest.starts_with('/'));
                let path = rest.map_or_else(|| path.clone(), |rest| format!("{to}{rest}"));
                self.all.insert(path, file);
            }
        }

        fn list(&self, folder: &str) -> Vec<Entry> {
            let inside = self.all.iter().filter_map(|(path, file)| {
                let (parent, name) = path.rsplit_once('/')?;
                (parent == folder).then_some((name, file))
            });
            inside
                .map(|(name, (file, made, dir))| {
                    let kind = if *dir {
                        EntryKind::Dir
                    } else {
                        EntryKind::File
                    };
                    let mut entry = Entry::new(name, kind);
                    entry.created = made.map(time);
                    // Another file was written at another time.
                    entry.modified = Some(changed(*file));
                    entry.file_id = self.told.then_some(FileId(*file));
                    entry
                })
                .collect()
        }

        /// What is at `path`, which was asked for.
        fn at(&self, path: &VPath) -> Option<u128> {
            let found = self.all.iter().find(|(name, _)| at(name) == *path);
            self.asked.borrow_mut().push(
                found
                    .map_or("nothing", |(name, _)| name.as_str())
                    .to_owned(),
            );
            found.map(|(_, (file, ..))| *file)
        }

        /// What the list of `folder` tells of `stickers`, which learn it. What changed.
        fn open_on(&self, disk: &DiskSeen, stickers: &mut Stickers, folder: &str) -> Vec<Met> {
            self.asked.borrow_mut().clear();
            stickers.disk_seen(disk);
            let met = meet(
                stickers,
                disk,
                &at(folder),
                &self.list(folder),
                &|path| self.at(path).map(FileId),
                &|path| self.at(path).is_none(),
                &|| {
                    self.enough
                        .is_some_and(|enough| self.asked.borrow().len() >= enough)
                },
            );
            stickers.meet_them(met.clone());
            met
        }

        fn open(&self, stickers: &mut Stickers, folder: &str) -> Vec<Met> {
            self.open_on(&disk(), stickers, folder)
        }

        /// Gives each of `labels` its label, and has what it is looked at.
        fn label(&self, labels: &[(&str, Label)]) -> Stickers {
            let mut stickers = Stickers::default();
            stickers.disk_seen(&disk());
            for (path, label) in labels {
                let (folder, name) = path.trim_end_matches('/').rsplit_once('/').expect("in it");
                let dir = if path.ends_with('/') { "/" } else { "" };
                let name = format!("{name}{dir}");
                stickers.change(&items(folder, &[&name]), &give(*label));
                self.open(&mut stickers, folder);
            }
            stickers
        }
    }

    fn proof(file: u128, made: u64) -> Proof {
        Proof {
            file: Some(FileId(file)),
            made: Some(time(made)),
        }
    }

    fn proof_of(stickers: &Stickers, folder: &str, name: &str) -> Option<Proof> {
        let folder = stickers.folder(&at(folder))?;
        folder.get(OsStr::new(name))?.proof
    }

    #[test]
    fn a_file_renamed_outside_is_met_by_its_number() {
        for told in [false, true] {
            let mut files = Files::with(&[("e/doc/a.txt", 7, 100), ("e/doc/b.txt", 8, 200)]);
            files.told = told;
            let mut stickers = files.label(&[("e/doc/a.txt", Label::Red)]);
            assert_eq!(proof_of(&stickers, "e/doc", "a.txt"), Some(proof(7, 100)));
            assert_eq!(files.open(&mut stickers, "e/doc"), NOTHING);
            assert!(files.asked.borrow().is_empty(), "nothing is opened again");

            files.rename("e/doc/a.txt", "e/doc/new.txt");
            let moved = Met::Moved {
                from: at("e/doc/a.txt"),
                to: at("e/doc/new.txt"),
                proof: proof(7, 100),
                as_of: Some(changed(7)),
            };
            assert_eq!(files.open(&mut stickers, "e/doc"), [moved]);
            assert_eq!(label_at(&stickers, "e/doc/new.txt"), Some(Label::Red));
            assert_eq!(label_at(&stickers, "e/doc/a.txt"), None);
            // The list tells that nothing is at the old place, and the others are not opened.
            let asked: &[&str] = if told { &[] } else { &["e/doc/new.txt"] };
            assert_eq!(*files.asked.borrow(), asked);
            assert_eq!(stickers.used().items(), 1);
            assert_eq!(files.open(&mut stickers, "e/doc"), NOTHING);
            assert!(files.asked.borrow().is_empty(), "it was opened just now");
        }
    }

    #[test]
    fn a_file_moved_to_another_folder_of_the_disk_is_met() {
        let mut files = Files::with(&[("e/a/one.txt", 7, 100), ("e/b/two.txt", 8, 200)]);
        files.put("e/sub/", 20, Some(300));
        files.put("e/sub/in/", 21, Some(400));
        files.put("e/sub/in/x", 22, Some(500));
        let mut stickers = files.label(&[
            ("e/a/one.txt", Label::Red),
            ("e/sub/", Label::Blue),
            ("e/sub/in/x", Label::Gray),
        ]);
        files.rename("e/a/one.txt", "e/b/renamed.txt");
        files.rename("e/sub", "e/b/other");
        assert_eq!(files.open(&mut stickers, "e/b").len(), 2);
        // A folder takes with it what is in it.
        for (path, label) in [
            ("e/b/renamed.txt", Some(Label::Red)),
            ("e/b/other", Some(Label::Blue)),
            ("e/b/other/in/x", Some(Label::Gray)),
            ("e/a/one.txt", None),
            ("e/sub", None),
            ("e/sub/in/x", None),
        ] {
            assert_eq!(label_at(&stickers, path), label, "{path}");
        }
        assert_eq!(stickers.used().items(), 3);
        let again = super::super::tests::whole(&to_text(&stickers));
        assert_eq!(to_text(&again), to_text(&stickers));

        // One that has no label itself is met by what is in it, once it is opened.
        files.rename("e/b/other/in", "e/in");
        assert_eq!(files.open(&mut stickers, "e"), NOTHING);
        assert_eq!(files.open(&mut stickers, "e/in").len(), 1);
        assert_eq!(label_at(&stickers, "e/in/x"), Some(Label::Gray));
    }

    #[test]
    fn the_place_comes_before_the_number() {
        let mut files = Files::with(&[("e/report.hwp", 7, 100)]);
        let mut stickers = files.label(&[("e/report.hwp", Label::Red)]);
        // The program writes a new file, keeps the old one under another name, and gives the new one its name.
        files.rename("e/report.hwp", "e/report.bak");
        files.put("e/report.hwp", 9, Some(300));
        let renewed = Met::Renewed {
            path: at("e/report.hwp"),
            proof: proof(9, 300),
            as_of: Some(changed(9)),
        };
        assert_eq!(files.open(&mut stickers, "e"), [renewed]);
        assert_eq!(label_at(&stickers, "e/report.hwp"), Some(Label::Red));
        assert_eq!(label_at(&stickers, "e/report.bak"), None);
        // From now on that one is followed.
        files.rename("e/report.hwp", "e/final.hwp");
        files.open(&mut stickers, "e");
        assert_eq!(label_at(&stickers, "e/final.hwp"), Some(Label::Red));
        assert_eq!(label_at(&stickers, "e/report.bak"), None);
    }

    /// A file that comes to the name of one that just went gets the time at which that one was made, on
    /// Windows, where a list does not tell the number either.
    #[test]
    fn a_save_that_keeps_the_time_is_noticed() {
        for told in [false, true] {
            let mut files = Files::with(&[("e/other.hwp", 8, 200), ("e/report.hwp", 7, 100)]);
            files.told = told;
            let mut stickers =
                files.label(&[("e/other.hwp", Label::Blue), ("e/report.hwp", Label::Red)]);
            files.rename("e/report.hwp", "e/report.bak");
            files.put("e/report.hwp", 9, Some(100));
            assert_eq!(files.open(&mut stickers, "e").len(), 1, "{told}");
            assert_eq!(proof_of(&stickers, "e", "report.hwp"), Some(proof(9, 100)));
            // What was not changed since its number was read is not opened.
            let asked: &[&str] = if told { &[] } else { &["e/report.hwp"] };
            assert_eq!(*files.asked.borrow(), asked);
            assert_eq!(files.open(&mut stickers, "e"), NOTHING);
            assert!(files.asked.borrow().is_empty());

            files.rename("e/report.hwp", "e/final.hwp");
            files.open(&mut stickers, "e");
            assert_eq!(label_at(&stickers, "e/final.hwp"), Some(Label::Red));
            assert_eq!(label_at(&stickers, "e/report.bak"), None);
        }
    }

    /// The file of the labels does not say when a number was read: the first list of a run asks again.
    #[test]
    fn the_first_list_of_a_run_asks_for_the_numbers_once() {
        let files = Files::with(&[("e/a.txt", 7, 100), ("e/b.txt", 8, 200)]);
        let stickers = files.label(&[("e/a.txt", Label::Red), ("e/b.txt", Label::Blue)]);
        let text = to_text(&stickers);
        let mut stickers = super::super::tests::whole(&text);
        stickers.disk_seen(&disk());
        let before = (stickers.serial(), stickers.text_serial());
        files.open(&mut stickers, "e");
        assert_eq!(*files.asked.borrow(), ["e/a.txt", "e/b.txt"]);
        // They are the same: no list is to be drawn again for it, and nothing is to be written.
        assert_eq!((stickers.serial(), stickers.text_serial()), before);
        assert_eq!(to_text(&stickers), text);
        assert_eq!(files.open(&mut stickers, "e"), NOTHING);
        assert!(files.asked.borrow().is_empty());
    }

    /// The rows of a list may be many, and a tab is left soon.
    #[test]
    fn a_list_that_nobody_waits_for_asks_no_more() {
        let many = [("e/a", 1, 100), ("e/b", 2, 100), ("e/c", 3, 100)];
        let mut files = Files::with(&many);
        files.enough = Some(1);
        let mut stickers = Stickers::default();
        stickers.disk_seen(&disk());
        stickers.change(&items("e", &["a", "b", "c"]), &give(Label::Red));
        // What is at its place, and what is not.
        files.open(&mut stickers, "e");
        assert_eq!(*files.asked.borrow(), ["e/a"]);
        files.enough = None;
        files.open(&mut stickers, "e");
        files.rename("e", "e/new");
        files.enough = Some(1);
        files.open(&mut stickers, "e/new");
        // What was begun with the first row is done: nothing is at its old place.
        assert_eq!(*files.asked.borrow(), ["e/new/a", "nothing"]);
    }

    #[test]
    fn a_number_used_again_meets_nothing() {
        // The file is deleted, and another gets its number at once, as on ext4.
        for (before, after) in [
            (Some(100), Some(101)),
            (Some(100), None),
            (None, Some(100)),
            (None, None),
        ] {
            for told in [false, true] {
                let mut files = Files {
                    told,
                    ..Files::default()
                };
                files.put("e/a.txt", 7, before);
                let mut stickers = files.label(&[("e/a.txt", Label::Red)]);
                files.all.clear();
                files.put("e/b.txt", 7, after);
                assert_eq!(files.open(&mut stickers, "e"), NOTHING);
                assert_eq!(label_at(&stickers, "e/b.txt"), None, "{before:?} {after:?}");
                assert_eq!(label_at(&stickers, "e/a.txt"), Some(Label::Red), "it waits");
            }
        }
        // Made at the same moment, and another file all the same.
        let files = Files::with(&[("e/a.txt", 7, 100)]);
        let mut stickers = files.label(&[("e/a.txt", Label::Red)]);
        let files = Files::with(&[("e/b.txt", 8, 100)]);
        assert_eq!(files.open(&mut stickers, "e"), NOTHING);
        assert_eq!(*files.asked.borrow(), ["e/b.txt"]);
        // A folder is no file.
        let mut files = Files::default();
        files.put("e/b.txt/", 7, Some(100));
        assert_eq!(files.open(&mut stickers, "e"), NOTHING);
    }

    #[test]
    fn a_disk_without_lasting_numbers_goes_by_the_path() {
        let card = DiskSeen {
            keeps_ids: false,
            ..disk()
        };
        let mut files = Files::with(&[("e/a.txt", 7, 100), ("e/b.txt", 8, 200)]);
        files.told = true;
        let mut stickers = Stickers::default();
        stickers.disk_seen(&card);
        stickers.change(&items("e", &["a.txt"]), &give(Label::Red));
        files.open_on(&card, &mut stickers, "e");
        // The number is not kept: it would say nothing.
        let proof = proof_of(&stickers, "e", "a.txt").expect("it was looked at");
        assert_eq!(proof.file, None);
        // Another number each time, and another time, as the clock of a card goes: it is the file still.
        files.put("e/a.txt", 1_000, Some(3_700));
        assert_eq!(files.open_on(&card, &mut stickers, "e"), NOTHING);
        assert_eq!(label_at(&stickers, "e/a.txt"), Some(Label::Red));
        // A new name is another file.
        files.rename("e/a.txt", "e/c.txt");
        assert_eq!(files.open_on(&card, &mut stickers, "e"), NOTHING);
        assert_eq!(label_at(&stickers, "e/c.txt"), None);
        assert!(files.asked.borrow().is_empty(), "nothing is opened");
    }

    #[test]
    fn an_item_still_there_is_not_taken_from_its_place() {
        // A second name of the file, in the folder and in another one.
        let files = Files::with(&[("e/a/one.txt", 7, 100)]);
        let mut stickers = files.label(&[("e/a/one.txt", Label::Red)]);
        let mut files = files;
        files.put("e/a/link.txt", 7, Some(100));
        files.put("e/b/link.txt", 7, Some(100));
        // And a copy that was given the time of the first.
        files.put("e/b/copy.txt", 9, Some(100));
        for folder in ["e/a", "e/b", "e/a"] {
            assert!(files.open(&mut stickers, folder).is_empty(), "{folder}");
        }
        assert_eq!(label_at(&stickers, "e/a/one.txt"), Some(Label::Red));
        assert_eq!(label_at(&stickers, "e/b/link.txt"), None);
        // Once it is gone one of the two has the label, not both.
        files.all.remove("e/a/one.txt");
        assert_eq!(files.open(&mut stickers, "e/b").len(), 1);
        assert_eq!(label_at(&stickers, "e/b/link.txt"), Some(Label::Red));
        assert_eq!(files.open(&mut stickers, "e/a"), NOTHING);
        assert_eq!(stickers.used().items(), 1);
    }

    /// The number of another disk says nothing, nor does a row that has a sticker of its own.
    #[test]
    fn what_another_has_is_not_taken() {
        let files = Files::with(&[("e/a.txt", 7, 100), ("e/b.txt", 8, 200)]);
        let mut stickers = files.label(&[("e/a.txt", Label::Red), ("e/b.txt", Label::Blue)]);
        let other = DiskSeen::new(Some("two".to_owned()), at("f"), true);
        let files = Files::with(&[("f/a2.txt", 7, 100)]);
        assert_eq!(files.open_on(&other, &mut stickers, "f"), NOTHING);

        // The first is now at the place of the second, which was deleted.
        let files = Files::with(&[("e/b.txt", 7, 100)]);
        let met = files.open(&mut stickers, "e");
        assert!(matches!(&met[..], [Met::Renewed { .. }]), "{met:?}");
        assert_eq!(label_at(&stickers, "e/b.txt"), Some(Label::Blue));
        assert_eq!(label_at(&stickers, "e/a.txt"), Some(Label::Red), "it waits");
    }

    #[test]
    fn another_spelling_is_the_same_item_where_the_system_says_so() {
        let folding = NameFolding::of(Os::CURRENT);
        let mut files = Files::with(&[("e/Report.txt", 7, 100), ("e/x", 8, 200)]);
        let mut stickers = files.label(&[("e/Report.txt", Label::Red)]);
        files.all.clear();
        // Another file as well, so that only its name can tell.
        files.put("e/REPORT.txt", 9, Some(300));
        let met = files.open(&mut stickers, "e");
        if folding.ignores_case() {
            let respelled = Met::Respelled {
                from: at("e/Report.txt"),
                to: at("e/REPORT.txt"),
            };
            assert_eq!(met[0], respelled);
            assert_eq!(label_at(&stickers, "e/REPORT.txt"), Some(Label::Red));
            assert_eq!(proof_of(&stickers, "e", "REPORT.txt"), Some(proof(9, 300)));
            assert_eq!(stickers.used().items(), 1);
        } else {
            assert!(met.is_empty(), "two files: {met:?}");
            assert_eq!(label_at(&stickers, "e/REPORT.txt"), None);
        }
    }

    /// What the user did while the worker looked counts.
    #[test]
    fn an_answer_that_is_late_changes_nothing_that_was_changed_since() {
        let files = Files::with(&[("e/a.txt", 7, 100), ("e/b.txt", 8, 200)]);
        let mut stickers = files.label(&[("e/a.txt", Label::Red), ("e/b.txt", Label::Blue)]);
        let moved = |from: &str, to: &str| Met::Moved {
            from: at(from),
            to: at(to),
            proof: proof(7, 100),
            as_of: None,
        };
        let before = stickers.serial();
        // The place has a label of its own by now, the item has none any more, or is another one.
        for late in [
            moved("e/a.txt", "e/b.txt"),
            moved("e/c.txt", "e/d.txt"),
            moved("e/b.txt", "e/d.txt"),
            moved("e/a.txt", "f/a.txt"),
            Met::Renewed {
                path: at("e/c.txt"),
                proof: proof(7, 100),
                as_of: None,
            },
            Met::Respelled {
                from: at("e/a.txt"),
                to: at("e/b.txt"),
            },
        ] {
            assert!(
                stickers.meet_them(vec![late.clone()]).is_empty(),
                "{late:?}"
            );
        }
        assert_eq!(stickers.serial(), before);
        assert_eq!(
            stickers.at(&at("e/a.txt")).map(|sticker| sticker.label),
            Some(Some(Label::Red))
        );
        let changed = stickers.meet_them(vec![moved("e/a.txt", "e/d.txt")]);
        assert_eq!(changed, [at("e/a.txt"), at("e/d.txt")]);
        assert_ne!(stickers.serial(), before);
    }

    #[test]
    fn one_list_asks_for_so_many_items_and_no_more() {
        let mut files = Files::default();
        let most = MOST_ASKED as u64;
        for number in 0..most + 5 {
            let name = format!("e/{number:05}");
            files.put(&name, u128::from(number), Some(number));
        }
        let names: Vec<String> = (0..most + 5).map(|number| format!("{number:05}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut stickers = Stickers::default();
        stickers.disk_seen(&disk());
        stickers.change(&items("e", &names), &give(Label::Red));
        assert_eq!(files.open(&mut stickers, "e").len(), MOST_ASKED);
        assert_eq!(files.asked.borrow().len(), MOST_ASKED);
        // The rest is for the next one.
        assert_eq!(files.open(&mut stickers, "e").len(), 5);
        assert_eq!(files.open(&mut stickers, "e"), NOTHING);
        let sticker = Sticker {
            label: Some(Label::Red),
            tags: Vec::new(),
        };
        assert_eq!(stickers.at(&at("e/00003")), Some(&sticker));

        // In the next run too, where one of them has another name: that one is looked for before those that
        // only may be others.
        let mut stickers = super::super::tests::whole(&to_text(&stickers));
        files.rename("e/00003", "e/zzzzz");
        let met = files.open(&mut stickers, "e");
        assert_eq!(files.asked.borrow().len(), MOST_ASKED);
        assert!(matches!(met[0], Met::Moved { .. }), "{:?}", met[0]);
        assert_eq!(stickers.at(&at("e/zzzzz")), Some(&sticker));
    }
}
