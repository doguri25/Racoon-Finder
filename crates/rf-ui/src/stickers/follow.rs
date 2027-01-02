//! The labels and tags go with what the app itself does to files: by the report of each job that has ended,
//! which says what the job did, also when it was stopped half way, and when it was the undo of another.
//!
//! - What was renamed or moved takes its own along, with all that is in it. Its number may be another one by
//!   then, so that a worker looks at what was moved again ([`Followed::to_prove`]).
//! - What comes to a place that was free has its own or none: what is known from there is of a file that went
//!   while nobody looked. Where something was replaced, the place keeps what it has unless the one that comes
//!   has its own, since to the user it is a newer one of the same. What the user gave or took there while the
//!   job ran, or before it was followed, was done to the file that came, and is done to what that brings along
//!   ([`carried`]). What a worker found there meanwhile stays in any case: it came with the job
//!   ([`super::Times`]).
//!   A job that goes on tells of what the run before the last end of the app did as well: there that is so for
//!   all that was given or found since the app runs ([`JobReport::done_before`]).
//! - What went to the trash is kept apart ([`Trashed`]), and comes back with it, under any name. So does what
//!   went into an archive ([`Packed`]), but with an undo alone, and in this run.
//! - What was deleted for good is gone. A delete that did not end well does not tell what of it is: that
//!   somebody has to look for ([`Followed::unsure`]).
//!
//! Nothing here asks a disk, and nothing is done to what is known of a disk that was not seen: another one
//! may have been there when the job ran ([`Stickers::to_ask`]).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use rf_core::{FileId, Os, VPath};
use rf_jobs::{
    DeleteMethod, FailureReason, JobReport, JobSpec, MovedItem, Outcome, TrashedItem, UndoRecord,
};
use rf_vfs::{NameFolding, TrashItem};

use super::disks::together;
use super::given::carried;
use super::meet::folder_and_name;
use super::past::Brought;
use super::{Disk, Folder, Item, Sticker, Stickers, Trashed, below_root};
use crate::path_key::way_key;
use crate::state::{Moved, now_of};

/// The most items that are kept of what lies in the trash, and as many of what went into archives.
const MOST_HIDDEN: usize = 20_000;
/// How long they are kept, in seconds.
const HIDDEN_FOR: i64 = 90 * 24 * 60 * 60;
/// The most folders that are kept of those that went into another.
const MOST_MERGES: usize = 10_000;
/// So much later than the app noted it, in seconds, the trash may say that an item came: clocks are read in
/// turn, and some are kept in whole seconds.
const CLOCKS_DIFFER: i64 = 2;
/// The most paths of a report, the most items that go with them, and the most items that may come back with an
/// undo, for which the thread of the windows follows a job itself.
const MUCH: usize = 1_000;
const MUCH_PAST: usize = 2_000;
/// The most paths for which it counts what is in them.
const FEW: usize = 16;
/// To look for what is below one path takes as long as to look at so many folders: it goes through each of
/// the parts that [`Folders`](super::folders::Folders) has.
const AS_FOLDERS: usize = 128;

/// Where the trash has an item.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct InTrash {
    /// From the root of the disk that the item was on, or the whole path when the trash is not on it.
    way: PathBuf,
    /// What `way` is found by.
    key: String,
}

impl InTrash {
    /// The place `at`, of an item that was on `disk`.
    fn new(disk: &Disk, at: &Path) -> InTrash {
        let is_on_it = below_root(&way_key(at), &disk.root_key).is_some();
        InTrash::of(if is_on_it {
            disk.way_to(at)
        } else {
            at.to_owned()
        })
    }

    fn of(way: PathBuf) -> InTrash {
        InTrash {
            key: way_key(&way),
            way,
        }
    }

    /// The place that the file says; `None` for one that is none on this system.
    pub(super) fn read(way: PathBuf) -> Option<InTrash> {
        let mut parts = way.components();
        let is_way = parts.all(|part| matches!(part, Component::Normal(_)));
        let is_sound = way.is_absolute() || is_way && !way.as_os_str().is_empty();
        is_sound.then(|| InTrash::of(way))
    }

    /// As the file has it.
    pub(super) fn way(&self) -> &Path {
        &self.way
    }

    /// What the place is found by, for an item that was on `disk`.
    fn whole_key(&self, disk: &Disk) -> String {
        if self.way.is_absolute() {
            self.key.clone()
        } else {
            disk.whole_key(&self.key)
        }
    }
}

/// An item that went into an archive.
#[derive(Clone, Debug)]
pub(super) struct Packed {
    /// Where it is in there.
    at: VPath,
    item: Item,
}

/// A folder that went into another one, which was there already: the one is gone, and wears nothing any more,
/// and the undo of the move makes it again.
#[derive(Clone, Debug)]
pub(super) struct Merge {
    from: VPath,
    to: VPath,
    item: Arc<Item>,
    /// What the other one was before.
    before: Option<Arc<Item>>,
    /// What the other one wore from then on.
    left: Sticker,
}

/// What came of following a job.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Followed {
    /// The places that wear something else now.
    pub changed: Vec<VPath>,
    /// The items that a worker has to look at, as those that were just given a label.
    pub to_prove: Vec<VPath>,
    /// The items that may be gone: their labels go once a worker has found that they are
    /// ([`Stickers::forget`]).
    pub unsure: Vec<VPath>,
}

/// An item that has a sticker, and where it is found.
#[derive(Clone, Debug)]
struct Worn {
    /// Which disk of [`Stickers`].
    disk: usize,
    /// Its folder there, and its name.
    way: Arc<str>,
    name: Arc<OsStr>,
    path: VPath,
    /// What its path is found by.
    key: String,
}

/// How the items below paths are found.
#[derive(Clone, Copy, Debug)]
enum Search {
    /// Path after path.
    Few,
    /// With one look at every folder that is known.
    Many,
}

/// `key` and the keys of all folders that it is in, the nearest first.
fn with_folders(key: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(key), |key| key.rfind('/').map(|end| &key[..end]))
}

/// Whether `key` is one of `keys`, or below one.
fn is_in(keys: &HashSet<String>, key: &str) -> bool {
    with_folders(key).any(|key| keys.contains(key))
}

/// The folder on a disk that the item at `path` is in.
fn parent_of(path: &VPath) -> Option<&Path> {
    path.as_local()?.parent()
}

/// The key of the item `name` of the folder with the key `folder`.
fn key_in(folder: &str, name: &OsStr) -> String {
    let name = way_key(Path::new(name));
    if folder.is_empty() {
        return name;
    }
    let mut key = String::with_capacity(folder.len() + 1 + name.len());
    key.push_str(folder);
    key.push('/');
    key.push_str(&name);
    key
}

/// The key of the folder that the item with the key `key` is in.
fn folder_of(key: &str) -> &str {
    key.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// Whether two names that differ in case or form may be one on this system.
fn folds() -> bool {
    let folding = NameFolding::of(Os::CURRENT);
    folding.ignores_case() || folding.ignores_form()
}

/// `time` in seconds from 1970.
fn seconds(time: SystemTime) -> i64 {
    let after = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    i64::try_from(after.as_secs()).unwrap_or(i64::MAX)
}

/// The paths that the job of `report` may have moved something from.
fn sources(report: &JobReport) -> Vec<&VPath> {
    let mut paths: Vec<&VPath> = Vec::new();
    match &report.undo {
        Some(UndoRecord::Renamed { from, .. }) => paths.push(from),
        Some(UndoRecord::RenamedMany { items }) => paths.extend(items.iter().map(|one| &one.from)),
        Some(UndoRecord::Moved {
            moves,
            removed_dirs,
            copied_dirs,
            ..
        }) => {
            paths.extend(moves.iter().chain(copied_dirs).map(|one| &one.from));
            paths.extend(removed_dirs);
        }
        _ => {}
    }
    paths.extend(report.moved_before.iter().map(|one| &one.from));
    paths
}

/// The paths at which the job of `report` has put something, whether that had them free or not.
fn targets(report: &JobReport) -> Vec<&VPath> {
    let mut paths: Vec<&VPath> = report.moved_before.iter().map(|one| &one.to).collect();
    let mut records: Vec<&UndoRecord> = report.undo.iter().collect();
    while let Some(record) = records.pop() {
        match record {
            UndoRecord::Synced { steps, .. } => records.extend(steps),
            UndoRecord::Renamed { to, .. } => paths.push(to),
            UndoRecord::RenamedMany { items } => paths.extend(items.iter().map(|one| &one.to)),
            UndoRecord::Moved {
                moves,
                created_dirs,
                ..
            } => {
                paths.extend(moves.iter().map(|one| &one.to));
                paths.extend(created_dirs);
            }
            UndoRecord::Copied { created, .. } => {
                paths.extend(created.iter().map(|one| &one.path));
            }
            UndoRecord::Created { path, .. } | UndoRecord::Removed { path, .. } => paths.push(path),
            UndoRecord::LinksMade { at: links } | UndoRecord::LinksRemoved { links } => {
                paths.extend(links.iter().map(|(at, ..)| at));
            }
            UndoRecord::FoldersMade { at } | UndoRecord::FoldersRemoved { at } => paths.extend(at),
            UndoRecord::Trashed { items } | UndoRecord::Restored { items } => {
                paths.extend(items.iter().map(|one| &one.original));
            }
            _ => {}
        }
    }
    paths
}

/// What the job of `report` was to delete for good.
fn to_delete(report: &JobReport) -> Vec<&VPath> {
    match &report.spec {
        JobSpec::Delete(spec) if spec.method == DeleteMethod::Permanent => {
            spec.paths.iter().collect()
        }
        JobSpec::DeleteCopies(spec) => spec.copies.iter().map(|copy| &copy.made.path).collect(),
        JobSpec::Sync(spec) => {
            let deleted = spec.work.deletes.iter().map(|one| &one.path);
            deleted.filter(|path| !spec.trashes(path)).collect()
        }
        _ => Vec::new(),
    }
}

/// Whether the job of `report` put something into the trash, or took it from there.
fn is_about_trash(report: &JobReport) -> bool {
    let is = |record: &UndoRecord| {
        matches!(
            record,
            UndoRecord::Trashed { .. } | UndoRecord::Restored { .. }
        )
    };
    report.undo.as_ref().is_some_and(|record| match record {
        UndoRecord::Synced { steps, .. } => steps.iter().any(is),
        record => is(record),
    })
}

/// The places in the trash that the job of `report` was about, which the user picked there.
fn in_trash(report: &JobReport) -> Vec<&TrashItem> {
    match &report.spec {
        JobSpec::RestoreFromTrash { items } => items.iter().map(|(item, _)| item).collect(),
        JobSpec::DeleteFromTrash { items } => items.iter().collect(),
        _ => Vec::new(),
    }
}

impl Stickers {
    /// The labels and tags go with what the job of `report` did. Only those at and below what it has touched
    /// are looked at.
    pub fn follow(&mut self, report: &JobReport) -> Followed {
        self.follow_heard(report, None)
    }

    /// [`Stickers::follow`] for a job whose end was `heard` of some time ago: what the user gave since is not
    /// of the files that it moved away.
    pub(crate) fn follow_heard(
        &mut self,
        report: &JobReport,
        heard: Option<SystemTime>,
    ) -> Followed {
        if !self.follows() {
            return Followed::default();
        }
        let mut following = Following {
            all: self,
            report,
            heard,
            now: seconds(SystemTime::now().max(report.started + report.elapsed)),
            fills: HashMap::new(),
            step: 0,
            stays: HashSet::new(),
            spelled: HashMap::new(),
            last: None,
            brought: HashMap::new(),
            hidden: 0,
            packed: 0,
            moved: Vec::new(),
            is_other: false,
            followed: Followed::default(),
        };
        following.moves();
        if let Some(UndoRecord::Synced { steps, .. }) = &report.undo {
            following.note_fills(steps);
            for (number, step) in steps.iter().enumerate() {
                following.step = number;
                following.record(step);
            }
        } else if let Some(record) = &report.undo {
            following.record(record);
        }
        following.deleted();
        following.end()
    }

    /// Whether there is anything that can go with a file.
    pub(crate) fn follows(&self) -> bool {
        self.has_items() || !self.packed.is_empty() || self.past.items() > 0
    }

    /// Whether following the job of `report` takes longer than a window can wait. This itself takes no time.
    pub(crate) fn is_much(&self, report: &JobReport) -> bool {
        let hidden = in_trash(report).len();
        let mut paths = sources(report);
        paths.append(&mut to_delete(report));
        paths.append(&mut targets(report));
        if paths.len() + hidden > MUCH || self.past.items() + self.packed.len() > MUCH_PAST {
            return true;
        }
        if hidden > 0 || is_about_trash(report) {
            let trashed = self.disks.iter().flat_map(|disk| &disk.trashed);
            if trashed.map(|one| one.items.len()).sum::<usize>() > MUCH {
                return true;
            }
        }
        // A folder takes along what is in it.
        self.used.items() > MUCH && (paths.len() > FEW || self.has_much_at(&paths))
    }

    /// Whether more than [`MUCH`] items are in the folders at `paths`.
    fn has_much_at(&self, paths: &[&VPath]) -> bool {
        let keys = paths.iter().filter_map(|path| path.as_local()).map(way_key);
        let here = || self.disks.iter().filter(|disk| disk.here);
        let mut held = 0;
        for key in keys {
            for (_, folder) in here().flat_map(|disk| folders_at(disk, &key)) {
                held += folder.items.len();
                if held > MUCH {
                    return true;
                }
            }
        }
        false
    }

    /// The places that the job of `report` has touched on disks that something is known of and that nobody has
    /// seen yet, one for each: a job that goes on with one of the last run may be done before any folder was
    /// listed. They are to be asked what they are before it is followed.
    pub(crate) fn to_ask(&self, report: &JobReport) -> Vec<VPath> {
        let unseen: Vec<usize> = (0..self.disks.len())
            .filter(|at| {
                let disk = &self.disks[*at];
                let has_any = !disk.folders.is_empty() || !disk.trashed.is_empty();
                has_any && !disk.here && !disk.lost
            })
            .collect();
        if unseen.is_empty() {
            return Vec::new();
        }
        let mut asked: BTreeMap<usize, VPath> = BTreeMap::new();
        let mut look = |path: &VPath| {
            let Some(key) = path.as_local().map(way_key) else {
                return;
            };
            let root = |at: usize| &self.disks[at].root_key;
            let seen = self.place_by(&key).map(|place| root(place.disk).len());
            for at in &unseen {
                let nearer = seen.is_none_or(|seen| root(*at).len() > seen);
                if nearer && below_root(&key, root(*at)).is_some() {
                    asked.entry(*at).or_insert_with(|| path.clone());
                }
            }
        };
        let paths = sources(report).into_iter().chain(targets(report));
        paths.chain(to_delete(report)).for_each(&mut look);
        for item in in_trash(report) {
            let places = [Some(&item.location), item.original.as_ref()];
            for place in places.into_iter().flatten() {
                if let Ok(place) = VPath::local(place) {
                    look(&place);
                }
            }
        }
        asked.into_values().collect()
    }

    /// The items at `gone`, which were [`Followed::unsure`] when the end of their job was `heard` of, are not
    /// there any more. What the user has given since is of another file. The places that wear nothing now.
    pub(crate) fn forget(&mut self, gone: &[VPath], heard: SystemTime) -> Vec<VPath> {
        let paths: Vec<&VPath> = gone.iter().collect();
        let asked: HashSet<String> = gone
            .iter()
            .filter_map(VPath::as_local)
            .map(way_key)
            .collect();
        let mut changed = Vec::new();
        for worn in self.worn(&paths, self.search(paths.len())) {
            if !asked.contains(&worn.key) || self.is_here_since(&worn, heard) {
                continue;
            }
            if let Some(item) = self.lift(&worn) {
                self.used.take(&item.sticker);
                changed.push(worn.path);
            }
        }
        if !changed.is_empty() {
            self.changed();
        }
        changed
    }

    /// How the items at and below so many `paths` are found sooner.
    fn search(&self, paths: usize) -> Search {
        let here = self.disks.iter().filter(|disk| disk.here);
        let folders: usize = here.map(|disk| disk.folders.len()).sum();
        if paths.saturating_mul(AS_FOLDERS) < folders {
            Search::Few
        } else {
            Search::Many
        }
    }

    /// The items at `paths` and in them, each once, on the disks that were seen.
    fn worn(&self, paths: &[&VPath], how: Search) -> Vec<Worn> {
        let mut keys = HashSet::with_capacity(paths.len());
        // The names that are asked for, by the folders that they are in.
        let mut names: HashMap<String, Vec<&OsStr>> = HashMap::new();
        for of_one in paths.chunk_by(|a, b| parent_of(a) == parent_of(b)) {
            let Some(parent) = parent_of(of_one[0]) else {
                continue;
            };
            let folder = way_key(parent);
            let mut new = Vec::new();
            for name in of_one.iter().filter_map(|path| path.file_name()) {
                if keys.insert(key_in(&folder, name)) {
                    new.push(name);
                }
            }
            names.entry(folder).or_default().append(&mut new);
        }
        let mut found = Vec::new();
        if keys.is_empty() {
            return found;
        }
        for (folder, names) in &names {
            // All that is in it is found below.
            if !is_in(&keys, folder) {
                self.worn_by_names(folder, names, &mut found);
            }
        }
        for (at, disk) in self.disks.iter().enumerate().filter(|(_, disk)| disk.here) {
            match how {
                Search::Few => {
                    let tops = keys.iter().filter(|key| !is_in(&keys, folder_of(key)));
                    for (way, folder) in tops.flat_map(|key| folders_at(disk, key)) {
                        self.worn_in(at, way, folder, &mut found);
                    }
                }
                Search::Many => {
                    for (way, folder) in disk.folders.iter() {
                        if is_in(&keys, &disk.whole_key(way)) {
                            self.worn_in(at, way, folder, &mut found);
                        }
                    }
                }
            }
        }
        found
    }

    /// The items `names` of the folder with the key `key`.
    fn worn_by_names(&self, key: &str, names: &[&OsStr], found: &mut Vec<Worn>) {
        let Some(place) = self.place_by(key) else {
            return;
        };
        let disk = &self.disks[place.disk];
        let Some((way, folder)) = disk.folders.entry(&place.way) else {
            return;
        };
        let mut others = HashSet::new();
        let mut own: Vec<&Arc<OsStr>> = Vec::new();
        for name in names {
            match folder.items.get_key_value(*name) {
                Some((name, _)) => own.push(name),
                None => {
                    others.insert(way_key(Path::new(name)));
                }
            }
        }
        // The disk may have spelled it otherwise than the one who asked for it.
        if folds() && !others.is_empty() {
            let spelled = |name: &&Arc<OsStr>| others.contains(&way_key(Path::new(&***name)));
            own.extend(folder.items.keys().filter(spelled));
        }
        let Some(at) = disk.place_of(folder) else {
            return;
        };
        for name in own {
            if let Ok(path) = at.join(name) {
                found.push(worn(place.disk, way, key, name, path));
            }
        }
    }

    /// All items of `folder`, which is at `way` on the disk `at`, unless another disk has its place.
    fn worn_in(&self, at: usize, way: &Arc<str>, folder: &Folder, found: &mut Vec<Worn>) {
        let disk = &self.disks[at];
        if self.is_covered(at, way) {
            return;
        }
        let Some(place) = disk.place_of(folder) else {
            return;
        };
        let key = disk.whole_key(way);
        let items = folder.items.keys();
        found.extend(items.filter_map(|name| {
            let path = place.join(name).ok()?;
            Some(worn(at, way, &key, name, path))
        }));
    }

    /// Whether `worn` has what it wears, or its place, since `then`.
    fn is_here_since(&self, worn: &Worn, then: SystemTime) -> bool {
        let item = self.item(worn);
        let given = item.and_then(|item| item.times.given.since(then));
        given.is_some() || self.is_found_since(worn, then)
    }

    /// Whether a worker found since `then` that `worn` had come to its place.
    fn is_found_since(&self, worn: &Worn, then: SystemTime) -> bool {
        let folder = self.disks[worn.disk].folders.get(&worn.way);
        folder.is_some_and(|folder| {
            let item = folder.items.get(&worn.name);
            folder.found.max(item.and_then(|item| item.times.found)) >= Some(then)
        })
    }

    fn item(&self, worn: &Worn) -> Option<&Arc<Item>> {
        let folder = self.disks[worn.disk].folders.get(&worn.way)?;
        folder.items.get(&worn.name)
    }

    /// Takes the item out of its folder. It counts as one that is there until it is taken from the count.
    fn lift(&mut self, worn: &Worn) -> Option<Arc<Item>> {
        self.disks[worn.disk].take(&worn.way, &worn.name)
    }

    /// The disk and the way there of the folder at `folder`, with the key `key`: on one of its own that has no
    /// ID when none is known, until it has been asked what it is.
    fn place_to_put(&mut self, folder: &VPath, key: &str) -> Option<(usize, String)> {
        if let Some(place) = self.place_by(key) {
            return Some((place.disk, place.way));
        }
        self.disks.push(Disk::below(folder)?);
        let place = self.place_by(key)?;
        Some((place.disk, place.way))
    }

    /// Takes what lies in the trash at the numbers `at` of each disk.
    fn take_hidden(
        &mut self,
        at: &HashSet<(usize, usize)>,
    ) -> HashMap<(usize, usize), Arc<Trashed>> {
        let mut taken = HashMap::new();
        if at.is_empty() {
            return taken;
        }
        for (number, disk) in self.disks.iter_mut().enumerate() {
            if !at.iter().any(|(disk, _)| *disk == number) {
                continue;
            }
            for (index, one) in std::mem::take(&mut disk.trashed).into_iter().enumerate() {
                if at.contains(&(number, index)) {
                    taken.insert((number, index), one);
                } else {
                    disk.trashed.push(one);
                }
            }
        }
        taken
    }

    /// What lies in the trash by the keys that `key` gives: on the disks that were seen, and on those of which
    /// nobody knows yet what they are.
    fn hidden_by(
        &self,
        key: impl Fn(&Disk, &Trashed) -> Option<String>,
    ) -> HashMap<String, Vec<(usize, usize)>> {
        let mut places: HashMap<String, Vec<(usize, usize)>> = HashMap::new();
        for (number, disk) in self.disks.iter().enumerate() {
            if !disk.here && disk.id.is_some() {
                continue;
            }
            for (index, trashed) in disk.trashed.iter().enumerate() {
                if let Some(key) = key(disk, trashed) {
                    places.entry(key).or_default().push((number, index));
                }
            }
        }
        places
    }

    /// The oldest of what lies in the trash goes, as of `now`, when it is old or when there is too much of it:
    /// not the last `new` items, which the user may want back in a moment.
    fn drop_old_hidden(&mut self, now: i64, new: usize) {
        let mut all: Vec<(i64, usize, usize, usize)> = Vec::new();
        for (number, disk) in self.disks.iter().enumerate() {
            let trashed = disk.trashed.iter().enumerate();
            all.extend(trashed.map(|(index, one)| (one.at, number, index, one.items.len())));
        }
        // The new ones are the last of each disk.
        all.sort_by_key(|(at, _, index, _)| std::cmp::Reverse((*at, *index)));
        let mut held = 0;
        let mut is_over = false;
        let mut old = HashSet::new();
        for (at, number, index, items) in all {
            held += items;
            is_over |= held > MOST_HIDDEN.max(new);
            if is_over || now.saturating_sub(at) > HIDDEN_FOR {
                old.insert((number, index));
            }
        }
        self.take_hidden(&old);
    }
}

/// The folders of `disk` at and below the one with the key `key`, each with its way.
fn folders_at<'a>(
    disk: &'a Disk,
    key: &str,
) -> impl Iterator<Item = (&'a Arc<str>, &'a Arc<Folder>)> + use<'a> {
    // The folder is on the disk, or the root of the disk is in the folder.
    let way =
        below_root(key, &disk.root_key).or_else(|| below_root(&disk.root_key, key).map(|_| ""));
    let way = way.map(str::to_owned);
    way.into_iter().flat_map(|way| disk.folders.below(&way))
}

/// The item `name` of the folder at `way` of `disk`, whose path is `path`; `folder` is the key of the folder.
fn worn(disk: usize, way: &Arc<str>, folder: &str, name: &Arc<OsStr>, path: VPath) -> Worn {
    Worn {
        disk,
        way: Arc::clone(way),
        name: Arc::clone(name),
        path,
        key: key_in(folder, name),
    }
}

/// What takes the place of something that went to the trash in an earlier step of the same job.
#[derive(Clone, Copy)]
enum Fill<'a> {
    /// It was made, as a folder or not.
    Made(bool),
    /// It came back from the trash.
    Back(&'a TrashedItem),
}

/// An item that is somewhere else now.
struct Arrival {
    from: VPath,
    to: VPath,
    item: Arc<Item>,
    /// It is a folder whose items went into another.
    merged: bool,
    /// What is known from its new place since then is of itself.
    since: SystemTime,
}

/// A folder that something comes to.
struct Target {
    path: PathBuf,
    key: String,
    /// Which disk of [`Stickers`], and its way there.
    disk: usize,
    way: String,
}

/// Following one job.
struct Following<'a> {
    all: &'a mut Stickers,
    report: &'a JobReport,
    /// See [`Stickers::follow_heard`].
    heard: Option<SystemTime>,
    /// In seconds from 1970.
    now: i64,
    /// What a job of several steps puts at each place, by the keys of these, and in which step.
    fills: HashMap<String, (usize, Fill<'a>)>,
    /// The step of it that is followed.
    step: usize,
    /// The places that keep their stickers, since what is there now is the same to the user.
    stays: HashSet<String>,
    /// How the items of the folders are spelled that something comes to, where that may differ: by the keys of
    /// the folders and of the names.
    spelled: HashMap<String, HashMap<String, Arc<OsStr>>>,
    /// The last folder that something came to.
    last: Option<Target>,
    /// What came to places that the user may have done something to meanwhile, by the keys of these: for what
    /// can be undone of that.
    brought: HashMap<String, Brought>,
    /// So many items went to the trash, and so many into archives.
    hidden: usize,
    packed: usize,
    /// What was moved, from where and to where.
    moved: Vec<(VPath, VPath)>,
    /// The stickers are others than before.
    is_other: bool,
    followed: Followed,
}

impl<'a> Following<'a> {
    /// The items at and below `paths`, but for those that the user has given something since the job has
    /// ended, and those that have come there since.
    fn worn(&self, paths: &[&VPath]) -> Vec<Worn> {
        let mut worn = self.all.worn(paths, self.all.search(paths.len()));
        if let Some(heard) = self.heard {
            worn.retain(|worn| !self.all.is_here_since(worn, heard));
        }
        worn
    }

    /// The places of the record that an earlier run of the job, or somebody else, has brought something to.
    fn done_before(&self) -> HashSet<&'a VPath> {
        self.report.done_before.iter().collect()
    }

    /// What one record says, but for what was moved ([`Following::moves`]).
    fn record(&mut self, record: &'a UndoRecord) {
        match record {
            UndoRecord::Copied { created, .. } => {
                self.free(created.iter().map(|one| &one.path));
            }
            UndoRecord::Created { path, .. } => self.free(std::iter::once(path)),
            UndoRecord::LinksMade { at } => self.free(at.iter().map(|(at, ..)| at)),
            UndoRecord::FoldersMade { at } => self.free(at.iter()),
            UndoRecord::Removed { path, .. } => self.gone(&[path]),
            UndoRecord::LinksRemoved { links } => {
                self.gone(&links.iter().map(|(at, ..)| at).collect::<Vec<_>>());
            }
            UndoRecord::FoldersRemoved { at } => self.gone(&at.iter().collect::<Vec<_>>()),
            UndoRecord::Trashed { items } => self.went_to_trash(items),
            UndoRecord::Restored { items } => self.restored(items),
            _ => {}
        }
    }

    /// What was renamed or moved, by all the ways that [`Moved`] knows.
    fn moves(&mut self) {
        let report = self.report;
        let from = sources(report);
        if from.is_empty() {
            return;
        }
        let worn = self.worn(&from);
        let packed = Arc::clone(&self.all.packed);
        let places = worn.iter().map(|worn| &worn.path);
        let places = places.chain(packed.iter().map(|one| &one.at));
        let moved = Moved::items(report, places.chain(self.all.past.places()));

        // All of them leave before any arrives: two may have changed places.
        let gone = match &report.undo {
            Some(UndoRecord::Moved { removed_dirs, .. }) => keys_of(removed_dirs),
            _ => HashSet::new(),
        };
        // A name alone is another one: what is there is the same as before. What a worker has found at one of
        // the places meanwhile came there with this job.
        let in_place = matches!(
            report.undo,
            Some(UndoRecord::Renamed { .. } | UndoRecord::RenamedMany { .. })
        );
        let mut arrivals = Vec::new();
        for worn in worn {
            if in_place && self.all.is_found_since(&worn, report.started) {
                continue;
            }
            // An earlier run was done before this one of the app began: what has come to the place since, or has
            // got its sticker there, is not what that moved.
            let is_earlier = moved.is_earlier(&worn.path);
            let is_new = is_earlier && self.all.is_here_since(&worn, UNIX_EPOCH);
            let (to, since) = if is_new {
                (moved.now_by_this_run(&worn.path), report.started)
            } else if is_earlier {
                (moved.now(&worn.path), UNIX_EPOCH)
            } else {
                (moved.now(&worn.path), report.started)
            };
            let to = to.cloned();
            if to.is_none() && !gone.contains(&worn.key) {
                continue;
            }
            let Some(item) = self.all.lift(&worn) else {
                continue;
            };
            self.is_other = true;
            if let Some(to) = to {
                arrivals.push(Arrival {
                    merged: moved.is_merged(&worn.path),
                    from: worn.path,
                    to,
                    item,
                    since,
                });
            } else {
                // Nothing tells where the folder went, but it is not there.
                self.all.used.take(&item.sticker);
                self.followed.changed.push(worn.path);
            }
        }
        self.free_for_moves();
        self.packed_moved(&packed, &moved);
        let mut merges = Vec::new();
        for mut one in arrivals {
            // What a worker told of the place meanwhile may be of what came there.
            if !in_place || one.item.times.looked >= Some(one.since) {
                let item = Arc::make_mut(&mut one.item);
                (item.proof, item.as_of) = (None, None);
            }
            self.followed.changed.push(one.from.clone());
            self.moved.push((one.from.clone(), one.to.clone()));
            if one.merged {
                merges.extend(self.merge(one));
            } else {
                self.arrive(&one.to, one.item, one.since);
            }
        }
        self.note_merges(merges);
        self.unmerge();
        let (past, heard) = (&mut self.all.past, self.heard);
        past.carry(std::mem::take(&mut self.brought), |path, at| {
            moved.now_by_this_run(path).is_some() && heard.is_none_or(|heard| at < heard)
        });
        past.follow(&moved, heard);
    }

    /// The places that were surely free before something was moved there. One that is only spelled otherwise
    /// now was not: it has what was there, which a worker may have found under its new name already.
    fn free_for_moves(&mut self) {
        match &self.report.undo {
            Some(UndoRecord::Renamed { from, to }) => {
                self.free(std::iter::once(to).filter(|to| !is_one_place(from, to)));
            }
            Some(UndoRecord::RenamedMany { items }) => {
                // What is at the places of an earlier run may be of what that has brought there.
                let before = self.done_before();
                let now = now_of(items);
                let new = items.iter().zip(&now).filter(|(item, to)| {
                    !before.contains(&item.from) && !is_one_place(&item.from, to)
                });
                self.free(new.map(|(_, to)| to));
            }
            Some(UndoRecord::Moved {
                moves,
                created_dirs,
                overwritten,
                ..
            }) => {
                let moves: &[MovedItem] = if *overwritten == 0 { moves } else { &[] };
                let moves = moves.iter().filter(|one| !is_one_place(&one.from, &one.to));
                self.free(moves.map(|one| &one.to).chain(created_dirs));
            }
            _ => {}
        }
    }

    /// There was nothing at `paths` before: what is known from there and below is of something else. What the
    /// user has given since is of what is there now.
    fn free<'p>(&mut self, paths: impl Iterator<Item = &'p VPath>) {
        let stays = |path: &&VPath| {
            let key = (!self.stays.is_empty()).then(|| path.as_local().map(way_key));
            key.flatten().is_some_and(|key| self.stays.contains(&key))
        };
        let paths: Vec<&VPath> = paths.filter(|path| !stays(path)).collect();
        let mut stale = self.worn(&paths);
        let started = self.report.started;
        stale.retain(|worn| !self.all.is_here_since(worn, started));
        self.drop_all(stale);
    }

    /// What was at `paths` is not there any more, nor anywhere else.
    fn gone(&mut self, paths: &[&VPath]) {
        let worn = self.worn(paths);
        self.drop_all(worn);
    }

    fn drop_all(&mut self, worn: Vec<Worn>) {
        for worn in worn {
            if let Some(item) = self.all.lift(&worn) {
                self.is_other = true;
                self.all.used.take(&item.sticker);
                self.followed.changed.push(worn.path);
            }
        }
    }

    /// `item` is at `to` now. It wins over what is there, unless it wears nothing or a worker has found since
    /// then that it came. What the user has done since then to what showed there was done to this item, which
    /// was on its way or there already: it keeps what that did not change.
    fn arrive(&mut self, to: &VPath, item: Arc<Item>, since: SystemTime) {
        let Some(path) = to.as_local() else {
            return self.pack(to, item);
        };
        let key = self.all.past.has_since(since).then(|| way_key(path));
        self.put(to, |following, there| {
            let Some(there) = there else {
                // What was done there may be undone by now.
                following.note_brought(key, since, None, &item.sticker);
                return item;
            };
            let used = &mut following.all.used;
            if item.sticker.is_empty() || there.times.found >= Some(since) {
                used.take(&item.sticker);
                return there;
            }
            let Some(was) = there.times.given.since(since).cloned() else {
                used.take(&there.sticker);
                return item;
            };
            used.take(&item.sticker);
            let both = carried(&was, &there.sticker, &item.sticker);
            if both.is_empty() {
                // Nothing of what came is left, and something has to be there.
                return there;
            }
            used.take(&there.sticker);
            used.add(&both);
            following.note_brought(key, since, Some(was), &item.sticker);
            let mut item = Arc::unwrap_or_clone(item);
            item.times.given = item.times.given.of_both(&there.times.given);
            item.wear(both);
            Arc::new(item)
        });
    }

    /// An item that wore `on` came to the place with the key `key`, if anything was done since then that can be
    /// undone: see [`Brought`].
    fn note_brought(
        &mut self,
        key: Option<String>,
        since: SystemTime,
        was: Option<Sticker>,
        on: &Sticker,
    ) {
        if let Some(key) = key {
            let on = on.clone();
            self.brought.insert(key, Brought { since, was, on });
        }
    }

    /// The folder that is `one` went into another, which was there already: that has the tags of both, and the
    /// label of the one that came when it has one. What the user has done to it since then comes on top of
    /// that. What the undo needs for it.
    fn merge(&mut self, one: Arrival) -> Option<Merge> {
        let Arrival {
            from,
            to,
            item,
            since,
            ..
        } = one;
        if to.as_local().is_none() {
            self.pack(&to, item);
            return None;
        }
        let mut merge = None;
        self.put(&to, |following, there| {
            let before = there.clone();
            let both = match there {
                None => Arc::clone(&item),
                Some(there) => {
                    let used = &mut following.all.used;
                    used.take(&item.sticker);
                    if there.times.found >= Some(since) {
                        there
                    } else {
                        used.take(&there.sticker);
                        let mut folder = Item::clone(&there);
                        if let Some(was) = there.times.given.since(since) {
                            folder.sticker = was.clone();
                        }
                        let mut both = together(&folder, &item);
                        both.wear(carried(&folder.sticker, &there.sticker, &both.sticker));
                        // It is the folder that was there.
                        (both.proof, both.as_of) = (there.proof, there.as_of);
                        used.add(&both.sticker);
                        Arc::new(both)
                    }
                }
            };
            merge = Some(Merge {
                from: from.clone(),
                to: to.clone(),
                item,
                before,
                left: both.sticker.clone(),
            });
            both
        });
        merge
    }

    /// Puts at `to`, on a disk, what `choose` makes of what is there.
    fn put(&mut self, to: &VPath, choose: impl FnOnce(&mut Self, Option<Arc<Item>>) -> Arc<Item>) {
        let Some((path, name)) = folder_and_name(to) else {
            return;
        };
        // Most come to one folder after another.
        let last = self.last.take().filter(|last| last.path == path);
        let Some(last) = last.or_else(|| self.target(to, path)) else {
            return;
        };
        let Target { disk: at, way, .. } = &last;
        let name = self.spelled(*at, way, &last.key, name);
        let known = self.all.disks[*at].folders.get(way);
        let there = known.and_then(|folder| folder.items.get(&name)).cloned();
        let item = choose(self, there);
        if item.proof.is_none() {
            if !self.all.unasked.contains(last.key.as_str()) {
                self.all.unasked.insert(last.key.as_str().into());
            }
            self.followed.to_prove.push(to.clone());
        }
        let disk = &mut self.all.disks[*at];
        let folder = match disk.folders.get(way) {
            Some(_) => PathBuf::new(),
            None => disk.way_to(path),
        };
        let folder = disk.folders.or_insert_with(way, || Folder {
            way: folder,
            ..Folder::default()
        });
        self.last = Some(last);
        // Under the name that it has now.
        folder.items.remove(&name);
        if let Some(to) = to.file_name() {
            folder.items.insert(Arc::from(to), item);
        }
        self.is_other = true;
        self.followed.changed.push(to.clone());
    }

    /// The folder at `path`, which the item at `to` is in.
    fn target(&mut self, to: &VPath, path: &Path) -> Option<Target> {
        let key = way_key(path);
        let (disk, way) = self.all.place_to_put(&to.parent()?, &key)?;
        Some(Target {
            path: path.to_owned(),
            key,
            disk,
            way,
        })
    }

    /// The name that the item `name` of the folder at `way` of the disk `at` is known by, which may differ in
    /// case or form on some systems. `key` is that of the folder.
    fn spelled(&mut self, at: usize, way: &str, key: &str, name: &OsStr) -> Arc<OsStr> {
        if !folds() {
            return Arc::from(name);
        }
        let of = |name: &OsStr| way_key(Path::new(name));
        if !self.spelled.contains_key(key) {
            let folder = self.all.disks[at].folders.get(way);
            let names = folder.into_iter().flat_map(|folder| folder.items.keys());
            let names = names.map(|name| (of(name), Arc::clone(name))).collect();
            self.spelled.insert(key.to_owned(), names);
        }
        let own: Arc<OsStr> = Arc::from(name);
        let names = self.spelled.get_mut(key);
        // From now on it is known by this one.
        let before = names.and_then(|names| names.insert(of(name), Arc::clone(&own)));
        let folder = self.all.disks[at].folders.get(way);
        if folder.is_some_and(|folder| folder.items.contains_key(&own)) {
            return own;
        }
        before.unwrap_or(own)
    }

    /// `item` is in an archive now, at `to`.
    fn pack(&mut self, to: &VPath, item: Arc<Item>) {
        self.all.used.take(&item.sticker);
        let packed = Arc::make_mut(&mut self.all.packed);
        packed.push(Packed {
            at: to.clone(),
            item: Arc::unwrap_or_clone(item),
        });
        self.packed += 1;
    }

    /// What is in archives, as it was before this job, goes where `moved` says: with an undo it comes back.
    fn packed_moved(&mut self, packed: &[Packed], moved: &Moved) {
        if !packed
            .iter()
            .any(|one| moved.now_by_this_run(&one.at).is_some())
        {
            return;
        }
        let is_undo = matches!(self.report.spec, JobSpec::Undo(_));
        let mut still = Vec::new();
        for one in packed {
            let to = moved.now_by_this_run(&one.at).unwrap_or(&one.at);
            if to.as_local().is_none() {
                still.push(Packed {
                    at: to.clone(),
                    item: one.item.clone(),
                });
            } else if is_undo {
                self.all.used.add(&one.item.sticker);
                let item = Item {
                    proof: None,
                    as_of: None,
                    ..one.item.clone()
                };
                self.arrive(to, Arc::new(item), self.report.started);
            }
        }
        self.all.packed = Arc::new(still);
    }

    fn note_merges(&mut self, merges: Vec<Merge>) {
        if merges.is_empty() {
            return;
        }
        let all = Arc::make_mut(&mut self.all.merges);
        all.extend(merges);
        let over = all.len().saturating_sub(MOST_MERGES);
        all.drain(..over);
    }

    /// The undo of a move made folders again that had gone into others: they have their own once more, and the
    /// others what they had before, unless the user has given them something else since.
    fn unmerge(&mut self) {
        let (JobSpec::Undo(_), Some(UndoRecord::Moved { created_dirs, .. })) =
            (&self.report.spec, &self.report.undo)
        else {
            return;
        };
        if created_dirs.is_empty() || self.all.merges.is_empty() {
            return;
        }
        let made = keys_of(created_dirs);
        // The last time that each of them went.
        let mut seen = HashSet::new();
        let (back, mut rest): (Vec<_>, Vec<_>) =
            self.all.merges.iter().rev().cloned().partition(|merge| {
                let key = merge.from.as_local().map(way_key);
                key.is_some_and(|key| made.contains(&key) && seen.insert(key))
            });
        if back.is_empty() {
            return;
        }
        rest.reverse();
        self.all.merges = Arc::new(rest);
        for merge in back {
            self.all.used.add(&merge.item.sticker);
            self.arrive(&merge.from, merge.item, self.report.started);
            self.before_merge(&merge.to, &merge.left, merge.before);
        }
    }

    /// The folder at `place`, which something went into and has left, is as it was `before`, when it still
    /// wears what it had from then on.
    fn before_merge(&mut self, place: &VPath, left: &Sticker, before: Option<Arc<Item>>) {
        let worn = self.all.worn(&[place], Search::Few);
        let key = place.as_local().map(way_key);
        let Some(worn) = worn
            .into_iter()
            .find(|worn| Some(&worn.key) == key.as_ref())
        else {
            return;
        };
        let Some(item) = self.all.item(&worn).filter(|item| item.sticker == *left) else {
            return;
        };
        let (proof, as_of) = (item.proof, item.as_of);
        self.drop_all(vec![worn]);
        if let Some(mut before) = before {
            let known = Arc::make_mut(&mut before);
            (known.proof, known.as_of) = (proof, as_of);
            self.all.used.add(&before.sticker);
            self.arrive(place, before, self.report.started);
        }
    }

    /// What the `steps` put at places, for those that take something away from there before.
    fn note_fills(&mut self, steps: &'a [UndoRecord]) {
        for (number, step) in steps.iter().enumerate() {
            match step {
                UndoRecord::Copied { created, .. } => {
                    for one in created {
                        if let Some(path) = one.path.as_local() {
                            let fill = (number, Fill::Made(one.is_dir));
                            self.fills.insert(way_key(path), fill);
                        }
                    }
                }
                UndoRecord::Restored { items } => {
                    for one in items {
                        if let Some(path) = one.original.as_local() {
                            self.fills.insert(way_key(path), (number, Fill::Back(one)));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// Whether what comes to the place of `worn` in a later step is the same to the user as what goes now: a
    /// file that is newer, or the one from before.
    fn is_same_again(&self, worn: &Worn, hidden: &HashMap<String, Vec<(usize, usize)>>) -> bool {
        let later = |(step, fill): &(usize, Fill<'a>)| (*step > self.step).then_some(*fill);
        match self.fills.get(&worn.key).and_then(later) {
            None => false,
            Some(Fill::Made(is_dir)) => {
                let item = self.all.item(worn);
                item.is_some_and(|item| item.dir == is_dir && !is_dir)
            }
            Some(Fill::Back(one)) => {
                let place = one.location.as_ref().and_then(VPath::as_local);
                let places = place.and_then(|place| hidden.get(&way_key(place)));
                places.and_then(|places| places.last()).is_none_or(|at| {
                    let (disk, index) = *at;
                    self.all.disks[disk].trashed[index].stayed
                })
            }
        }
    }

    /// The `items` went to the trash.
    fn went_to_trash(&mut self, items: &[TrashedItem]) {
        let places = items.iter().filter_map(|item| item.location.as_ref());
        self.forget_hidden(places.filter_map(VPath::as_local));
        let mut numbers = HashMap::new();
        for (number, item) in items.iter().enumerate() {
            if let Some(path) = item.original.as_local() {
                numbers.entry(way_key(path)).or_insert(number);
            }
        }
        let paths: Vec<&VPath> = items.iter().map(|item| &item.original).collect();
        let hidden = if self.fills.is_empty() {
            HashMap::new()
        } else {
            self.all.hidden_by(key_in_trash)
        };
        let mut all: BTreeMap<(usize, usize), Trashed> = BTreeMap::new();
        for worn in self.worn(&paths) {
            let Some(number) = with_folders(&worn.key).find_map(|key| numbers.get(key).copied())
            else {
                continue;
            };
            let original = &items[number].original;
            let way = way_from(original, &worn.path);
            let is_own = way.as_os_str().is_empty();
            let stays = is_own && self.is_same_again(&worn, &hidden);
            let item = if stays {
                self.stays.insert(worn.key.clone());
                self.all.item(&worn).cloned()
            } else {
                self.followed.changed.push(worn.path.clone());
                self.all.lift(&worn)
            };
            let Some(item) = item else {
                continue;
            };
            if !stays {
                self.all.used.take(&item.sticker);
            }
            let trashed = all
                .entry((worn.disk, number))
                .or_insert_with(|| trashed(&self.all.disks[worn.disk], &items[number], self.now));
            trashed.dir |= !is_own || item.dir;
            trashed.stayed |= stays;
            trashed.items.push((way, Arc::unwrap_or_clone(item)));
        }
        for ((disk, _), mut trashed) in all {
            trashed.items.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
            self.hidden += trashed.items.len();
            self.all.disks[disk].trashed.push(Arc::new(trashed));
            self.is_other = true;
        }
    }

    /// The trash does not have what it had at `places` any more.
    fn forget_hidden<'p>(&mut self, places: impl Iterator<Item = &'p Path>) {
        if self.all.disks.iter().all(|disk| disk.trashed.is_empty()) {
            return;
        }
        let hidden = self.all.hidden_by(key_in_trash);
        let gone = places.filter_map(|place| hidden.get(&way_key(place)));
        let gone: HashSet<(usize, usize)> = gone.flatten().copied().collect();
        self.is_other |= !self.all.take_hidden(&gone).is_empty();
    }

    /// The `items` came back from the trash.
    fn restored(&mut self, items: &[TrashedItem]) {
        let listed: HashMap<String, &TrashItem> = in_trash(self.report)
            .into_iter()
            .map(|item| (way_key(&item.location), item))
            .collect();
        let found = self.hidden_of(items, &listed);
        let taken = found.iter().filter_map(|at| *at).collect();
        let mut taken = self.all.take_hidden(&taken);
        self.is_other |= !taken.is_empty();
        let mut back: Vec<(&VPath, Option<Arc<Trashed>>)> = Vec::new();
        for (item, at) in items.iter().zip(found) {
            let hidden = at.and_then(|at| taken.remove(&at));
            back.push((&item.original, hidden));
        }
        // What is at the place of one that was back before may be of that.
        let before = self.done_before();
        let new = back.iter().map(|(to, _)| *to);
        self.free(new.filter(|to| !before.contains(to)));
        for (to, hidden) in back {
            let since = if before.contains(to) {
                UNIX_EPOCH
            } else {
                self.report.started
            };
            let (Some(hidden), Some(path)) = (hidden, to.as_local()) else {
                continue;
            };
            // Its place has kept the sticker all along, or what the user has made of it since.
            let stays = hidden.stayed && self.fills.contains_key(&way_key(path));
            for (way, item) in &hidden.items {
                let is_own = way.as_os_str().is_empty();
                if is_own && stays {
                    continue;
                }
                let to = if is_own {
                    Ok(to.clone())
                } else {
                    VPath::local(path.join(way))
                };
                if let Ok(to) = to {
                    self.all.used.add(&item.sticker);
                    let item = Item {
                        proof: None,
                        as_of: None,
                        ..item.clone()
                    };
                    self.arrive(&to, Arc::new(item), since);
                }
            }
        }
    }

    /// Which of what lies in the trash each of `items` is, which came back; `listed` has what the list of the
    /// trash said of them, by where they were in it.
    fn hidden_of(
        &self,
        items: &[TrashedItem],
        listed: &HashMap<String, &TrashItem>,
    ) -> Vec<Option<(usize, usize)>> {
        let by_place = self.all.hidden_by(key_in_trash);
        // Of those alone that the system did not say the place of.
        let by_path = self.all.hidden_by(|disk, trashed| {
            let folder = trashed.place.is_none().then(|| way_key(&trashed.way))?;
            Some(key_in(&disk.whole_key(&folder), &trashed.name))
        });
        let mut taken = HashSet::new();
        let mut find = |item: &TrashedItem| {
            let place = item.location.as_ref().and_then(VPath::as_local);
            let place = place.map(way_key);
            let listed = place.as_ref().and_then(|place| listed.get(place));
            let was = match listed {
                Some(listed) => listed.original.as_deref(),
                None => item.original.as_local(),
            };
            let here = place.as_ref().and_then(|place| by_place.get(place));
            let there = was.and_then(|was| by_path.get(&way_key(was)));
            let all = here.into_iter().flatten().rev();
            let mut all = all.chain(there.into_iter().flatten().rev());
            let at = all.find(|(disk, index)| {
                let trashed = &self.all.disks[*disk].trashed[*index];
                !taken.contains(&(*disk, *index)) && listed.is_none_or(|item| is_it(trashed, item))
            });
            at.copied().inspect(|at| {
                taken.insert(*at);
            })
        };
        items.iter().map(&mut find).collect()
    }

    /// What was deleted for good, be it that it was to be or that the trash did not take it.
    fn deleted(&mut self) {
        let report = self.report;
        let refused = report
            .warnings
            .iter()
            .filter(|one| one.reason == Some(FailureReason::DeletedNotTrashed));
        let gone: Vec<&VPath> = refused.filter_map(|one| one.source.as_ref()).collect();
        self.gone(&gone);

        let paths = to_delete(report);
        let went_well = report.outcome == Outcome::Completed
            && report.failures.is_empty()
            && report.skipped == 0
            && report.left.is_empty();
        if went_well {
            self.gone(&paths);
        } else if !paths.is_empty() {
            let unsure = self.worn(&paths);
            let unsure = unsure.into_iter().map(|worn| worn.path);
            self.followed.unsure.extend(unsure);
        }

        let to_end = matches!(
            report.outcome,
            Outcome::Completed | Outcome::CompletedWithErrors
        );
        if let JobSpec::DeleteFromTrash { items } = &report.spec
            && to_end
        {
            let failed = report.failures.iter();
            let failed = failed.filter_map(|one| one.source.as_ref()?.as_local());
            let failed: HashSet<String> = failed.map(way_key).collect();
            let gone = items.iter().map(|item| item.location.as_path());
            self.forget_hidden(gone.filter(|place| !failed.contains(&way_key(place))));
        }
    }

    fn end(self) -> Followed {
        let Following {
            all,
            now,
            hidden,
            packed,
            brought,
            moved,
            is_other,
            followed,
            ..
        } = self;
        all.past.carry(brought, |_, _| false);
        if hidden > 0 {
            all.drop_old_hidden(now, hidden);
        }
        let over = all.packed.len().saturating_sub(MOST_HIDDEN.max(packed));
        if over > 0 {
            Arc::make_mut(&mut all.packed).drain(..over);
        }
        if is_other {
            let mut unasked = std::mem::take(&mut all.unasked);
            unasked.retain(|key| all.disks.iter().any(|disk| disk.unasked_in(key).is_some()));
            all.unasked = unasked;
            all.came.note_moved(moved);
            all.came.note(followed.changed.iter().cloned());
            all.changed();
        }
        followed
    }
}

/// Whether `from` and `to` are one place, which some systems let be spelled in more than one way.
fn is_one_place(from: &VPath, to: &VPath) -> bool {
    let key = |path: &VPath| path.as_local().map(way_key);
    from == to || folds() && key(from).is_some() && key(from) == key(to)
}

/// What the paths `paths` are found by.
fn keys_of(paths: &[VPath]) -> HashSet<String> {
    let paths = paths.iter().filter_map(VPath::as_local);
    paths.map(way_key).collect()
}

/// What the place of `trashed`, which was on `disk`, is found by.
fn key_in_trash(disk: &Disk, trashed: &Trashed) -> Option<String> {
    Some(trashed.place.as_ref()?.whole_key(disk))
}

/// The way to `path` from `top`, which it is or is in.
fn way_from(top: &VPath, path: &VPath) -> PathBuf {
    let (Some(top), Some(path)) = (top.as_local(), path.as_local()) else {
        return PathBuf::new();
    };
    path.components().skip(top.components().count()).collect()
}

/// What is kept of `item`, which was on `disk` and went to the trash at `now`, with nothing of it yet.
fn trashed(disk: &Disk, item: &TrashedItem, now: i64) -> Trashed {
    let folder = item.original.as_local().and_then(Path::parent);
    let identity = item.stamp.as_ref().and_then(|stamp| stamp.identity);
    let place = item.location.as_ref().and_then(VPath::as_local);
    Trashed {
        way: folder.map(|folder| disk.way_to(folder)).unwrap_or_default(),
        name: item.original.file_name().unwrap_or_default().to_owned(),
        at: now,
        place: place.map(|place| InTrash::new(disk, place)),
        file: identity.map(|(_, file)| FileId(file)),
        ..Trashed::default()
    }
}

/// Whether `item`, which the trash had where it had `trashed`, is that: another program may have emptied the
/// trash since, and have sent another item there under the same name.
fn is_it(trashed: &Trashed, item: &TrashItem) -> bool {
    let identity = item.stamp.as_ref().and_then(|stamp| stamp.identity);
    let file = identity.map(|(_, file)| FileId(file));
    let other = trashed.file.zip(file).is_some_and(|(was, is)| was != is);
    let later = item
        .deleted
        .is_some_and(|deleted| seconds(deleted) > trashed.at.saturating_add(CLOCKS_DIFFER));
    !other && !later
}

#[cfg(test)]
mod tests;
