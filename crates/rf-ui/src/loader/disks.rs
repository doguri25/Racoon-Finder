//! What the labels and tags ([`crate::stickers`]) have to know of the disks, for a list once it was sent:
//! which disk its folder is on, and which of its rows are items that were renamed or moved elsewhere. A list
//! of a folder that nothing is known of costs no question, and one of many folders asks once for each root
//! that something is known of, and for each other disk that is mounted below it where that is.
//!
//! What is asked of other drives than the one that was just listed goes the way of the collections
//! ([`Asking`]): a drive that does not answer keeps so many threads and no more. No file is opened for what is
//! in it, so that one that is online only stays there.

use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::Hash;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rf_core::{Entry, Error, ErrorKind, VPath, VolumeId};
use rf_vfs::{CancelToken, Vfs};

use super::collected::{Asking, drive_of};
use super::{LoadEvent, Loader, Shared, emit};
use crate::collections::row_path;
use crate::gathered::is_gathered;
use crate::pane::Row;
use crate::stickers::disks::{DiskSeen, Root, Rows};
use crate::stickers::meet::{Met, meet};
use crate::stickers::{Proof, Stickers, Wears};

/// So many items go to the thread of the windows at once: it has other work in between.
const AT_ONCE: usize = 2_000;

/// The labels and tags as they were when a list was asked for. Two are equal when nothing was changed
/// between them.
#[derive(Clone, Debug, Default)]
pub struct Snapshot(pub Arc<Stickers>);

impl PartialEq for Snapshot {
    fn eq(&self, other: &Snapshot) -> bool {
        self.0.serial() == other.0.serial()
    }
}

impl Eq for Snapshot {}

/// A list that is there already, whose labels and tags are still to be looked up: their file was read after
/// it was asked for.
#[derive(Clone, Debug)]
pub struct ShownList {
    /// Every event of the look carries it, as those of the list did.
    pub generation: u64,
    /// The folder, or the address of items of many places.
    pub path: VPath,
    /// It is a list of what is below the folder.
    pub deep: bool,
    pub rows: Vec<Row>,
}

/// What a worker found out of items that were just given a label or a tag ([`Loader::prove`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Proved {
    /// The disks they are on: to be taken before the items.
    pub seen: Vec<DiskSeen>,
    pub met: Vec<Met>,
}

/// What a worker looks up the labels and tags of one list with.
#[derive(Clone)]
pub(super) struct Look {
    pub(super) vfs: Vfs,
    pub(super) asking: Asking,
    pub(super) cancel: CancelToken,
    pub(super) shared: Arc<Mutex<Shared>>,
    pub(super) generation: u64,
}

impl Look {
    fn tell(&self, event: LoadEvent) {
        if !self.cancel.is_cancelled() {
            emit(&self.shared, event);
        }
    }

    /// For the list `rows` of the folder at `folder`, which was sent: it has just answered, so that this waits
    /// for it. What is to be asked elsewhere is left to other threads.
    pub(super) fn at_folder<E>(&self, folder: &VPath, rows: Vec<E>, stickers: &Snapshot)
    where
        E: Borrow<Entry> + Send + Sync + 'static,
    {
        let Snapshot(stickers) = stickers;
        let names = Rows::new(&rows);
        if stickers.is_empty() || self.cancel.is_cancelled() || !stickers.has_to_ask(folder, &names)
        {
            return;
        }
        let Some(seen) = disk_of(&self.vfs, folder, stickers) else {
            return;
        };
        let old = stickers.roots_left(&seen, folder, &names);
        // Here, and not in the copy, so that the next list has no need to.
        stickers.put_in_order();
        let mut stickers = Stickers::clone(stickers);
        stickers.disk_seen(&seen);
        self.tell(LoadEvent::Disk {
            generation: self.generation,
            seen: Box::new(seen.clone()),
        });
        self.meet(&stickers, &seen, folder, &rows);
        if old.is_empty() {
            return;
        }
        let known = Arc::new((stickers, seen, folder.clone(), rows));
        for root in old {
            let Some(drive) = root.as_local().map(drive_of) else {
                continue;
            };
            let (look, known) = (self.clone(), Arc::clone(&known));
            let asks = move || {
                let (stickers, seen, folder, rows) = &*known;
                look.at_old_root(root, stickers, seen, folder, rows);
            };
            self.asking.soon(&drive, Box::new(asks));
        }
    }

    /// The disk `seen`, which the list `rows` of the folder at `folder` is on, was known by `root` too: when it
    /// is not there any more, what is known from there is here.
    fn at_old_root<E: Borrow<Entry>>(
        &self,
        root: VPath,
        stickers: &Stickers,
        seen: &DiskSeen,
        folder: &VPath,
        rows: &[E],
    ) {
        if self.cancel.is_cancelled() {
            return;
        }
        let there = disk_of(&self.vfs, &root, stickers);
        if there.is_some_and(|there| there.id == seen.id && there.root == root) {
            return;
        }
        let seen = DiskSeen {
            left: vec![root],
            ..seen.clone()
        };
        let mut stickers = stickers.clone();
        stickers.disk_seen(&seen);
        self.tell(LoadEvent::Disk {
            generation: self.generation,
            seen: Box::new(seen.clone()),
        });
        self.meet(&stickers, &seen, folder, rows);
    }

    /// Tells which items of `stickers`, which know that the disk `seen` is there, the list `rows` of the
    /// folder at `folder` has.
    fn meet<E: Borrow<Entry>>(
        &self,
        stickers: &Stickers,
        seen: &DiskSeen,
        folder: &VPath,
        rows: &[E],
    ) {
        let Ok(provider) = self.vfs.provider(folder) else {
            return;
        };
        let look = |path: &VPath| (!self.cancel.is_cancelled()).then(|| provider.stat(path));
        let ask = |path: &VPath| look(path)?.ok()?.file_id;
        let gone = |path: &VPath| look(path).is_some_and(|found| found.is_err_and(|e| is_gone(&e)));
        let stopped = || self.cancel.is_cancelled();
        let mut met = meet(stickers, seen, folder, rows, &ask, &gone, &stopped);
        while !met.is_empty() {
            let rest = met.split_off(met.len().min(AT_ONCE));
            self.tell(LoadEvent::Met {
                generation: self.generation,
                met: std::mem::replace(&mut met, rest),
            });
        }
    }

    /// For a list of what is below the folder at `folder`.
    pub(super) fn below(&self, folder: &VPath, stickers: &Snapshot) {
        self.at_roots(stickers.0.roots_below(folder), stickers);
    }

    /// For a list of the items at `places`, which are in many folders.
    pub(super) fn at_items<'a>(
        &self,
        places: impl IntoIterator<Item = &'a VPath>,
        stickers: &Snapshot,
    ) {
        if !stickers.0.is_empty() {
            self.at_roots(stickers.0.roots_of(places), stickers);
        }
    }

    /// Has the disks at `roots` tell what they are, those of one drive one after another.
    fn at_roots(&self, roots: Vec<Root>, stickers: &Snapshot) {
        let mut all: Vec<(PathBuf, Root)> = Vec::new();
        for Root { at, folders } in roots {
            let Some(own) = at.as_local().map(drive_of) else {
                continue;
            };
            let mut near = Vec::new();
            for (drive, folders) in by_drive(folders) {
                if drive == own {
                    near = folders;
                } else if let Some(at) = folders.first().cloned() {
                    // It may not answer, which this drive is not to wait for.
                    all.push((drive, Root { at, folders }));
                }
            }
            all.push((own, Root { at, folders: near }));
        }
        for (drive, roots) in by_key(all.into_iter()) {
            let (look, stickers) = (self.clone(), stickers.clone());
            let asks = move || {
                for root in &roots {
                    look.at_root(root, &stickers.0);
                }
            };
            self.asking.soon(&drive, Box::new(asks));
        }
    }

    /// Tells what the disk at `root` is. The labels of its folders are not of what another disk has there, so
    /// that one which is mounted in them is told of before.
    fn at_root(&self, root: &Root, stickers: &Stickers) {
        if self.cancel.is_cancelled() {
            return;
        }
        let Some(around) = disk_of(&self.vfs, &root.at, stickers) else {
            return;
        };
        for seen in self.with_mounted(around, root, stickers) {
            self.tell(LoadEvent::Disk {
                generation: self.generation,
                seen: Box::new(seen),
            });
        }
    }

    /// The disk `around`, which has `root`, after the others that the folders of `root` are on. They are told
    /// by the numbers of their volumes, so that each is asked once however many folders are on it.
    fn with_mounted(&self, around: DiskSeen, root: &Root, stickers: &Stickers) -> Vec<DiskSeen> {
        // A volume that is mounted on a folder has another number than that folder.
        let volume = |folder: &VPath| {
            let provider = self.vfs.provider(folder)?;
            provider.stat_target(folder).map(|entry| entry.volume_id)
        };
        let own = volume(&root.at).ok().flatten();
        let mut found: Vec<(Option<VolumeId>, DiskSeen)> = vec![(own, around)];
        for folder in root.folders.iter().filter(|folder| **folder != root.at) {
            if self.cancel.is_cancelled() {
                break;
            }
            let Ok(number) = volume(folder) else {
                continue;
            };
            // One volume may be mounted on two folders.
            let mut known = found.iter();
            if known.any(|(known, disk)| *known == number && disk.has(folder)) {
                continue;
            }
            found.extend(disk_of(&self.vfs, folder, stickers).map(|disk| (number, disk)));
        }
        let mut all: Vec<DiskSeen> = found.into_iter().map(|(_, disk)| disk).collect();
        let around = all.remove(0);
        // A part of a disk may have a number of its own.
        all.retain(|disk| disk.root != around.root);
        all.push(around);
        all
    }
}

/// The disk that the folder at `folder` is on, as `stickers` have to know it. Blocks.
pub(super) fn disk_of(vfs: &Vfs, folder: &VPath, stickers: &Stickers) -> Option<DiskSeen> {
    let provider = vfs.provider(folder).ok()?;
    if let Some(mount) = provider.mount(folder) {
        return stickers.seen_at(&mount, folder);
    }
    let seen = DiskSeen::nameless(folder)?;
    // One that does not answer may have an ID all the same, and so has the disk that this one is mounted in.
    if provider.mount(&seen.root).is_some() {
        return None;
    }
    provider.stat(folder).ok()?;
    Some(seen)
}

/// Whether `error` says that nothing is there, and not only that it cannot be looked at.
fn is_gone(error: &Error) -> bool {
    matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
}

/// The places `all` of each drive, by the paths alone.
fn by_drive(all: Vec<VPath>) -> Vec<(PathBuf, Vec<VPath>)> {
    let drive = |path: &VPath| path.as_local().map(drive_of);
    by_key(
        all.into_iter()
            .filter_map(|path| Some((drive(&path)?, path))),
    )
}

/// What `all` has of each key, in the order they came first.
fn by_key<K: Clone + Eq + Hash, V>(all: impl Iterator<Item = (K, V)>) -> Vec<(K, Vec<V>)> {
    let mut places = HashMap::new();
    let mut groups: Vec<(K, Vec<V>)> = Vec::new();
    for (key, value) in all {
        let at = *places.entry(key.clone()).or_insert_with(|| {
            groups.push((key, Vec::new()));
            groups.len() - 1
        });
        groups[at].1.push(value);
    }
    groups
}

/// Looks at the items at `paths`, all on one drive, and tells `done` which disks they are on and what they
/// are. Blocks.
fn prove(vfs: &Vfs, paths: Vec<VPath>, stickers: &Stickers, done: &dyn Fn(Proved)) {
    let mut told: Vec<DiskSeen> = Vec::new();
    let mut proved = Proved::default();
    let in_folders = paths
        .into_iter()
        .filter_map(|path| Some((path.parent()?, path)));
    for (folder, paths) in by_key(in_folders) {
        let Ok(provider) = vfs.provider(&folder) else {
            continue;
        };
        // Asked once one of them is there: a stick may have gone, and its folder be one of another disk.
        let mut disk: Option<Option<DiskSeen>> = None;
        let mut gone = Vec::new();
        for path in paths {
            let entry = match provider.stat(&path) {
                Ok(entry) => entry,
                Err(error) => {
                    if is_gone(&error) {
                        gone.push(path);
                    }
                    continue;
                }
            };
            let disk = disk.get_or_insert_with(|| disk_of(vfs, &folder, stickers));
            let keeps_ids = disk.as_ref().is_some_and(|disk| disk.keeps_ids);
            if let Some(disk) = disk
                && !told.contains(disk)
            {
                told.push(disk.clone());
                proved.seen.push(disk.clone());
            }
            proved.met.push(Met::Renewed {
                path,
                proof: Proof {
                    file: entry.file_id.filter(|_| keeps_ids),
                    made: entry.created,
                },
                as_of: entry.modified,
            });
            if proved.met.len() >= AT_ONCE {
                done(std::mem::take(&mut proved));
            }
        }
        // There is nothing to know these by. What is on no disk that is known waits for its own all the same.
        if disk.flatten().is_some() || stickers.knows_disk_of(&folder) {
            proved.met.extend(gone.into_iter().map(|path| Met::Renewed {
                path,
                proof: Proof::default(),
                as_of: None,
            }));
        }
    }
    if proved != Proved::default() {
        done(proved);
    }
}

/// The nearest folder that the item at `path` was in and that is there. Blocks.
pub(super) fn folder_there(vfs: &Vfs, path: &VPath) -> Option<VPath> {
    let provider = vfs.provider(path).ok()?;
    let mut folder = path.parent()?;
    loop {
        match provider.stat(&folder) {
            Ok(_) => return Some(folder),
            Err(error) if is_gone(&error) => folder = folder.parent()?,
            Err(_) => return None,
        }
    }
}

/// Which of the items at `paths`, all on one drive, are not there any more. Where another disk than that of
/// `stickers` has the place by now, or none, nobody can tell. Blocks.
fn gone_of(vfs: &Vfs, paths: Vec<VPath>, stickers: &Stickers) -> Vec<VPath> {
    let mut gone = Vec::new();
    let in_folders = paths
        .into_iter()
        .filter_map(|path| Some((path.parent()?, path)));
    for (folder, paths) in by_key(in_folders) {
        let Ok(provider) = vfs.provider(&folder) else {
            continue;
        };
        let mut is_known = None;
        for path in paths {
            if !provider.stat(&path).is_err_and(|error| is_gone(&error)) {
                continue;
            }
            let is_known = is_known.get_or_insert_with(|| {
                let there = folder_there(vfs, &path);
                let seen = there.and_then(|there| disk_of(vfs, &there, stickers));
                seen.is_some_and(|seen| stickers.is_known_on(&folder, &seen))
            });
            if *is_known {
                gone.push(path);
            }
        }
    }
    gone
}

impl Loader {
    /// The disks that the items at `paths` are on, or were, as `stickers` have to know them: those that
    /// answer `within` that time. One that is mounted in another comes before that. Blocks.
    pub(crate) fn disks_at(
        &self,
        paths: Vec<VPath>,
        stickers: &Snapshot,
        within: Duration,
    ) -> Vec<DiskSeen> {
        let (tell, told) = std::sync::mpsc::channel();
        for (drive, paths) in by_drive(paths) {
            let (vfs, stickers, tell) = (self.vfs.clone(), stickers.clone(), tell.clone());
            let asks = move || {
                for path in paths {
                    let there = folder_there(&vfs, &path);
                    let seen = there.and_then(|there| disk_of(&vfs, &there, &stickers.0));
                    if let Some(seen) = seen {
                        let _ = tell.send(seen);
                    }
                }
            };
            self.asking.soon(&drive, Box::new(asks));
        }
        drop(tell);
        let until = Instant::now() + within;
        let mut all: Vec<DiskSeen> = Vec::new();
        while let Ok(seen) = told.recv_timeout(until.saturating_duration_since(Instant::now())) {
            if !all.contains(&seen) {
                all.push(seen);
            }
        }
        let depth = |seen: &DiskSeen| {
            let root = seen.root.as_local();
            root.map_or(0, |root| root.components().count())
        };
        all.sort_by_key(|seen| std::cmp::Reverse(depth(seen)));
        all
    }

    /// Of the items at `paths`, which wear `what` by `stickers`, those that are on the disks they have it on.
    /// Another disk may have the place of one by now, and a file of the same path that is not the one meant.
    /// Blocks.
    pub(crate) fn on_their_disks(
        &self,
        paths: Vec<VPath>,
        what: &Wears,
        stickers: &Snapshot,
    ) -> Vec<VPath> {
        let Snapshot(stickers) = stickers;
        let mut disks: HashMap<VPath, Option<DiskSeen>> = HashMap::new();
        let mut is_there = |path: &VPath| {
            let folder = path.parent()?;
            let disk = disks
                .entry(folder)
                .or_insert_with_key(|folder| disk_of(&self.vfs, folder, stickers));
            Some(stickers.is_worn_on(path, what, disk.as_ref()?))
        };
        let there = paths.into_iter();
        there.filter(|path| is_there(path) == Some(true)).collect()
    }

    /// Looks which of the items at `paths` are not there any more, which a job was to delete, and tells
    /// `done` of them on worker threads; returns at once. `stickers` are as they are since.
    pub(crate) fn find_gone(
        &self,
        paths: Vec<VPath>,
        stickers: Snapshot,
        done: impl Fn(Vec<VPath>) + Send + Sync + 'static,
    ) {
        let (vfs, asking, done) = (self.vfs.clone(), self.asking.clone(), Arc::new(done));
        in_background(move || {
            for (drive, paths) in by_drive(paths) {
                let (vfs, stickers, done) = (vfs.clone(), stickers.clone(), Arc::clone(&done));
                let asks = move || {
                    let gone = gone_of(&vfs, paths, &stickers.0);
                    if !gone.is_empty() {
                        done(gone);
                    }
                };
                asking.soon(&drive, Box::new(asks));
            }
        });
    }

    /// Has the disks and the proofs of the items at `paths` looked up, which were just given a label or a
    /// tag, and tells `done` of them on worker threads, in parts when there are many; returns at once.
    /// `stickers` are as they are since. An item whose disk does not answer is told of when it does.
    pub fn prove(
        &self,
        paths: Vec<VPath>,
        stickers: Snapshot,
        done: impl Fn(Proved) + Send + Sync + 'static,
    ) {
        let (vfs, asking, done) = (self.vfs.clone(), self.asking.clone(), Arc::new(done));
        // Which drive each is on takes a while to tell of very many.
        in_background(move || {
            for (drive, paths) in by_drive(paths) {
                let (vfs, stickers, done) = (vfs.clone(), stickers.clone(), Arc::clone(&done));
                let asks = move || prove(&vfs, paths, &stickers.0, &*done);
                asking.soon(&drive, Box::new(asks));
            }
        });
    }

    /// Looks up the labels and tags of `list`, which is there already, as [`Loader::request`] does for a new
    /// one; returns at once. `sink` gets each [`LoadEvent::Disk`] and [`LoadEvent::Met`] on a worker thread.
    pub fn meet_again(
        &self,
        list: ShownList,
        stickers: Snapshot,
        sink: impl FnMut(LoadEvent) + Send + 'static,
    ) {
        let look = Look {
            vfs: self.vfs.clone(),
            asking: self.asking.clone(),
            cancel: CancelToken::new(),
            shared: Arc::new(Mutex::new(Shared {
                sink: Some(Box::new(sink)),
                watch: None,
                order: None,
            })),
            generation: list.generation,
        };
        in_background(move || {
            let ShownList {
                path, deep, rows, ..
            } = list;
            if is_gathered(&path) {
                let places: Vec<VPath> =
                    rows.iter().filter_map(|row| row_path(&row.name)).collect();
                look.at_items(&places, &stickers);
            } else if deep {
                look.below(&path, &stickers);
            } else if let Some(drive) = path.as_local().map(drive_of) {
                let asking = look.asking.clone();
                let asks = move || look.at_folder(&path, rows, &stickers);
                asking.soon(&drive, Box::new(asks));
            }
        });
    }
}

/// Runs `work` on a thread of its own. Without one it is not done: the labels are looked up with the next
/// list.
fn in_background(work: impl FnOnce() + Send + 'static) {
    let worker = std::thread::Builder::new().name("rf-ui-disks".into());
    let _ = worker.spawn(work);
}

#[cfg(test)]
pub(super) mod tests {
    use std::collections::HashSet;
    use std::path::Path;
    use std::sync::MutexGuard;
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::time::{SystemTime, UNIX_EPOCH};

    use rf_core::{EntryKind, FileId, Result, Scheme, VolumeId};
    use rf_search::{Query, Scope};
    use rf_vfs::{
        Capabilities, DeleteMode, Deleted, DiskSpace, Mount, Provider, ReadStream, RenameMode,
        SortSpec, WatchHandle, WatchSink, WriteMode, WriteStream,
    };

    use super::*;
    use crate::collections::{Kept, collection_path, row_name};
    use crate::gathered::Source;
    use crate::loader::{LoadRequest, LoadTicket};
    use crate::pane::{Aside, DeepRequest};
    use crate::stickers::file::to_text;
    use crate::stickers::tests::{at, give, items, label_at, whole};
    use crate::stickers::{Label, Targets};

    /// How long a test waits for what should come.
    pub(in crate::loader) const WAIT: Duration = Duration::from_secs(20);
    /// How long a test waits for what should not come.
    pub(in crate::loader) const QUIET: Duration = Duration::from_millis(200);

    /// What the drives of a test have, and what they were asked.
    #[derive(Debug, Default)]
    pub(in crate::loader) struct Asked {
        pub(in crate::loader) folders: HashMap<VPath, Vec<Entry>>,
        /// The top folder of each disk, and the disk.
        mounts: Vec<(VPath, Mount)>,
        /// The disks that do not answer before the test lets them.
        pub(in crate::loader) silent: HashSet<VPath>,
        /// The top folders of what has nothing that tells it from others.
        nameless: HashSet<VPath>,
        /// The folders and the items asked about: which disk they are on, and what they are.
        pub(in crate::loader) mount: Vec<VPath>,
        pub(in crate::loader) stat: Vec<VPath>,
        /// The folders that were listed.
        pub(in crate::loader) list: Vec<VPath>,
        /// How many questions wait for a silent disk, and how many did in all.
        waiting: usize,
    }

    /// Drives that are made up: no disk is asked anything.
    #[derive(Clone, Debug)]
    pub(in crate::loader) struct Drives {
        known: Arc<Mutex<Asked>>,
        answer: Arc<Mutex<Receiver<()>>>,
    }

    impl Drives {
        pub(in crate::loader) fn new() -> (Drives, Sender<()>) {
            let (open, answer) = mpsc::channel();
            let drives = Drives {
                known: Arc::default(),
                answer: Arc::new(Mutex::new(answer)),
            };
            (drives, open)
        }

        pub(in crate::loader) fn known(&self) -> MutexGuard<'_, Asked> {
            self.known.lock().expect("no test panicked")
        }

        /// The disk `id` is mounted at `root`, in place of what was there.
        pub(in crate::loader) fn mount_at(&self, id: &str, root: &VPath) {
            self.put_in(root, Mount::new(root.as_local().expect("local"), id));
        }

        fn put_in(&self, root: &VPath, mount: Mount) {
            self.unmount(root);
            self.known().mounts.push((root.clone(), mount));
        }

        pub(in crate::loader) fn unmount(&self, root: &VPath) {
            self.known().mounts.retain(|(at, _)| at != root);
        }

        /// The folder at `folder` has the files `files`, each with its number and when it was made.
        pub(in crate::loader) fn fill(&self, folder: &VPath, files: &[(&str, u128, u64)]) {
            let files = files.iter().map(|(name, number, made)| {
                let mut entry = Entry::new(*name, EntryKind::File);
                entry.file_id = Some(FileId(*number));
                entry.created = Some(time(*made));
                entry.modified = Some(changed(*number));
                entry
            });
            self.known().folders.insert(folder.clone(), files.collect());
        }

        pub(in crate::loader) fn loader(&self) -> Loader {
            let mut vfs = Vfs::new();
            vfs.register(Arc::new(self.clone()));
            Loader::new(vfs)
        }

        fn disk_of(&self, path: &VPath) -> Option<(VPath, Mount)> {
            let known = self.known();
            let path = path.as_local()?;
            let on = known.mounts.iter().filter(|(root, _)| {
                let root = root.as_local();
                root.is_some_and(|root| path.starts_with(root))
            });
            on.max_by_key(|(root, _)| root.as_local().map(|root| root.components().count()))
                .cloned()
        }

        /// Waits with the question when the disk of `path` does not answer.
        fn hear(&self, path: &VPath) {
            let Some((root, _)) = self.disk_of(path) else {
                return;
            };
            if !self.known().silent.contains(&root) {
                return;
            }
            self.known().waiting += 1;
            // Bounded, so that a failing test cannot leave a thread waiting for ever.
            let _ = self.answer.lock().expect("alone").recv_timeout(WAIT);
        }

        /// What was asked: the folders whose disk was, and the items.
        pub(in crate::loader) fn asked(&self) -> (Vec<VPath>, Vec<VPath>) {
            let known = self.known();
            (known.mount.clone(), known.stat.clone())
        }
    }

    fn no<T>(path: &VPath) -> Result<T> {
        let kind = std::io::ErrorKind::NotFound;
        Err(Error::io("look", path.clone(), kind.into()))
    }

    impl Provider for Drives {
        fn scheme(&self) -> Scheme {
            Scheme::Local
        }

        fn capabilities(&self, _: &VPath) -> Capabilities {
            Capabilities::empty()
        }

        fn stat(&self, path: &VPath) -> Result<Entry> {
            self.known().stat.push(path.clone());
            self.hear(path);
            let known = self.known();
            if known.folders.contains_key(path) {
                let name = path.file_name().unwrap_or_default();
                return Ok(Entry::new(name, EntryKind::Dir));
            }
            let folder = path.parent().and_then(|folder| known.folders.get(&folder));
            let mut files = folder.into_iter().flatten();
            let file = files.find(|file| Some(file.name.as_os_str()) == path.file_name());
            file.map_or_else(|| no(path), |file| Ok(file.clone()))
        }

        fn stat_target(&self, path: &VPath) -> Result<Entry> {
            let mut entry = self.stat(path)?;
            let on = self.disk_of(path);
            entry.volume_id = on.map(|(_, mount)| {
                // Another number for each disk.
                let number = mount
                    .id()
                    .bytes()
                    .fold(7, |number, byte| number * 31 + u64::from(byte));
                VolumeId(number)
            });
            Ok(entry)
        }

        fn list(
            &self,
            dir: &VPath,
            _: &CancelToken,
            sink: &mut dyn FnMut(Vec<Entry>),
        ) -> Result<()> {
            self.known().list.push(dir.clone());
            let files = self.known().folders.get(dir).cloned();
            files.map_or_else(
                || no(dir),
                |files| {
                    // As on Windows, where a list does not have the numbers.
                    let files = files.into_iter().map(|mut file| {
                        file.file_id = None;
                        file
                    });
                    sink(files.collect());
                    Ok(())
                },
            )
        }

        fn create_dir(&self, path: &VPath) -> Result<()> {
            no(path)
        }

        fn create_file(&self, path: &VPath) -> Result<()> {
            no(path)
        }

        fn rename(&self, from: &VPath, _: &VPath, _: RenameMode) -> Result<()> {
            no(from)
        }

        fn delete(&self, path: &VPath, _: DeleteMode) -> Result<Deleted> {
            no(path)
        }

        fn open_read(&self, path: &VPath) -> Result<Box<dyn ReadStream>> {
            // A file that is online only would be downloaded.
            panic!("{path} was opened");
        }

        fn open_write(&self, path: &VPath, _: WriteMode) -> Result<Box<dyn WriteStream>> {
            no(path)
        }

        fn space(&self, _: &VPath) -> Result<Option<DiskSpace>> {
            Ok(Some(DiskSpace {
                total: 9,
                free: 9,
                available: 9,
            }))
        }

        fn watch(&self, dir: &VPath, _: WatchSink) -> Result<WatchHandle> {
            no(dir)
        }

        fn mount(&self, path: &VPath) -> Option<Mount> {
            self.known().mount.push(path.clone());
            self.hear(path);
            let (root, mount) = self.disk_of(path)?;
            (!self.known().nameless.contains(&root)).then_some(mount)
        }
    }

    fn time(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }

    /// When the file `number` was last changed.
    fn changed(number: u128) -> SystemTime {
        time(1_000_000 + u64::try_from(number).expect("a small number"))
    }

    pub(in crate::loader) fn disk(id: &str, root: &str) -> DiskSeen {
        DiskSeen::new(Some(id.to_owned()), at(root), true)
    }

    /// `stickers` in the next run.
    pub(in crate::loader) fn read_again(stickers: &Stickers) -> Snapshot {
        Snapshot(Arc::new(whole(&to_text(stickers))))
    }

    /// What the file has of the files `files`, each red, of a folder with its number and when it was made, on
    /// the disk `id` at `root`.
    pub(in crate::loader) fn kept(
        id: &str,
        root: &str,
        folder: &str,
        files: &[(&str, u128, u64)],
    ) -> Snapshot {
        let mut stickers = Stickers::default();
        stickers.disk_seen(&disk(id, root));
        for (name, number, made) in files {
            stickers.change(&items(folder, &[name]), &give(Label::Red));
            let proof = Proof {
                file: Some(FileId(*number)),
                made: Some(time(*made)),
            };
            let path = at(folder).join(*name).expect("a name");
            stickers.meet_them(vec![Met::Renewed {
                path,
                proof,
                as_of: None,
            }]);
        }
        read_again(&stickers)
    }

    /// Who keeps the labels takes what `events` tell.
    pub(in crate::loader) fn taken(stickers: &Snapshot, events: &[LoadEvent]) -> Stickers {
        let mut stickers = Stickers::clone(&stickers.0);
        for event in events {
            match event {
                LoadEvent::Disk { seen, .. } => {
                    stickers.disk_seen(seen);
                }
                LoadEvent::Met { met, .. } => {
                    stickers.meet_them(met.clone());
                }
                _ => {}
            }
        }
        stickers
    }

    pub(in crate::loader) fn request(path: VPath, stickers: &Snapshot) -> LoadRequest {
        LoadRequest {
            generation: 7,
            path,
            sort: SortSpec::default(),
            deep: None,
            aside: Aside::default(),
            kept: None,
            stickers: stickers.clone(),
        }
    }

    pub(in crate::loader) fn ask(
        loader: &Loader,
        request: LoadRequest,
    ) -> (LoadTicket, Receiver<LoadEvent>) {
        let (tell, told) = mpsc::channel();
        let ticket = loader.request(request, move |event| {
            // The test may have stopped listening.
            let _ = tell.send(event);
        });
        (ticket, told)
    }

    /// What comes until `last` does, with it.
    pub(in crate::loader) fn until(
        told: &Receiver<LoadEvent>,
        what: &str,
        last: impl Fn(&LoadEvent) -> bool,
    ) -> Vec<LoadEvent> {
        let mut events = Vec::new();
        loop {
            let event = told.recv_timeout(WAIT);
            events.push(event.unwrap_or_else(|_| panic!("no {what} after {events:?}")));
            if events.last().is_some_and(&last) {
                return events;
            }
        }
    }

    /// What kind each of `events` is.
    pub(in crate::loader) fn kinds(events: &[LoadEvent]) -> Vec<&'static str> {
        let kinds = events.iter().map(|event| match event {
            LoadEvent::Listed { .. } => "list",
            LoadEvent::Found { .. } => "found",
            LoadEvent::Searching { .. } => "searching",
            LoadEvent::Disk { .. } => "disk",
            LoadEvent::Met { .. } => "met",
            LoadEvent::Space { .. } => "space",
            _ => "other",
        });
        kinds.collect()
    }

    fn is_space(event: &LoadEvent) -> bool {
        matches!(event, LoadEvent::Space { .. })
    }

    /// Everything that the list of `folder` tells.
    fn list(drives: &Drives, folder: &str, stickers: &Snapshot) -> Vec<LoadEvent> {
        let (_ticket, told) = ask(&drives.loader(), request(at(folder), stickers));
        until(&told, "space", is_space)
    }

    #[test]
    fn a_folder_without_stickers_asks_the_disk_nothing() {
        let (drives, _open) = Drives::new();
        drives.mount_at("one", &at("e"));
        drives.fill(&at("e/plain"), &[("a.txt", 1, 100), ("b.txt", 2, 200)]);
        for stickers in [
            Snapshot::default(),
            kept("one", "e", "e/doc", &[("c.txt", 3, 300)]),
        ] {
            let events = list(&drives, "e/plain", &stickers);
            assert_eq!(kinds(&events), ["list", "space"]);
            assert_eq!(drives.asked(), (Vec::new(), Vec::new()));
        }
        // One of its files was made when one with a label was: it may be that one.
        let stickers = kept("one", "e", "e/doc", &[("c.txt", 3, 200)]);
        let events = list(&drives, "e/plain", &stickers);
        assert_eq!(kinds(&events), ["list", "disk", "space"]);
        assert_eq!(
            drives.asked(),
            (vec![at("e/plain")], vec![at("e/plain/b.txt")])
        );
    }

    #[test]
    fn the_labels_come_right_after_the_list() {
        let (drives, _open) = Drives::new();
        drives.mount_at("one", &at("e"));
        // The first is as it was, the second was saved as a new file, and the third came from elsewhere.
        let files = [("a.txt", 1, 100), ("b.txt", 2, 200), ("c.txt", 3, 300)];
        drives.fill(&at("e/doc"), &files);
        let before = [("a.txt", 1, 100), ("b.txt", 9, 150), ("lost.txt", 3, 300)];
        let stickers = kept("one", "e", "e/doc", &before);

        let events = list(&drives, "e/doc", &stickers);

        assert_eq!(kinds(&events), ["list", "disk", "met", "space"]);
        let LoadEvent::Disk { generation, seen } = &events[1] else {
            panic!("not the disk: {events:?}");
        };
        assert_eq!((*generation, &**seen), (7, &disk("one", "e")));
        let (mount, stat) = drives.asked();
        assert_eq!(mount, [at("e/doc")]);
        // The first seems to be what it was, and is asked about last, the first time in a run.
        let asked = ["e/doc/b.txt", "e/doc/c.txt", "e/doc/a.txt"];
        assert_eq!(stat, asked.map(at));
        // The next list has no need to put them in order again.
        assert!(stickers.0.is_in_order());
        let stickers = taken(&stickers, &events);
        for (name, label) in [
            ("a.txt", Some(Label::Red)),
            ("b.txt", Some(Label::Red)),
            ("c.txt", Some(Label::Red)),
            ("lost.txt", None),
        ] {
            assert_eq!(
                label_at(&stickers, &format!("e/doc/{name}")),
                label,
                "{name}"
            );
        }
        // It is known from now on: the next list of it has nothing to open.
        let now = Snapshot(Arc::new(stickers));
        let events = list(&drives, "e/doc", &now);
        assert_eq!(kinds(&events), ["list", "disk", "space"]);
        assert_eq!(drives.asked().1.len(), 3);
    }

    /// The file of the labels is read while the first list is on its way, and comes after it.
    #[test]
    fn labels_read_after_the_first_list_show_in_it() {
        let (drives, _open) = Drives::new();
        drives.mount_at("one", &at("e"));
        drives.fill(&at("e/doc"), &[("a.txt", 1, 100)]);
        let events = list(&drives, "e/doc", &Snapshot::default());
        let [LoadEvent::Listed { entries, .. }, LoadEvent::Space { .. }] = events.as_slice() else {
            panic!("not a plain list: {events:?}");
        };
        let rows: Vec<Row> = entries.iter().cloned().map(Arc::new).collect();
        let stickers = kept("one", "e", "e/doc", &[("a.txt", 1, 100)]);

        let again = |path: VPath, deep: bool, rows: Vec<Row>, wanted: &[&str]| {
            let (tell, told) = mpsc::channel();
            let list = ShownList {
                generation: 7,
                path,
                deep,
                rows,
            };
            drives
                .loader()
                .meet_again(list, stickers.clone(), move |event| {
                    let _ = tell.send(event);
                });
            let events: Vec<LoadEvent> = told.iter().collect();
            assert_eq!(kinds(&events), wanted);
            assert_eq!(events[0].generation(), 7);
            let stickers = taken(&stickers, &events);
            assert_eq!(label_at(&stickers, "e/doc/a.txt"), Some(Label::Red));
        };
        again(at("e/doc"), false, rows, &["disk", "met"]);
        // The same for a list of what is below a folder, and for one of a collection.
        again(at("e"), true, Vec::new(), &["disk"]);
        let item = at("e/doc/a.txt");
        let row = Arc::new(Entry::new(row_name(&item), EntryKind::File));
        again(collection_path("모음"), false, vec![row], &["disk"]);
    }

    /// The old letter is asked last, and nothing waits for it: it may be that of a drive that does not answer.
    #[test]
    fn a_stick_under_another_letter_brings_its_labels() {
        let (drives, _open) = Drives::new();
        drives.mount_at("one", &at("f"));
        drives.fill(&at("f"), &[("a.txt", 1, 100)]);
        let stickers = kept("one", "e", "e", &[("a.txt", 1, 100)]);

        let (_ticket, told) = ask(&drives.loader(), request(at("f"), &stickers));
        let is_left = |event: &LoadEvent| match event {
            LoadEvent::Disk { seen, .. } => !seen.left.is_empty(),
            _ => false,
        };
        let events = until(&told, "old root", is_left);
        assert_eq!(kinds(&events)[..2], ["list", "disk"]);
        let before = taken(&stickers, &events[..2]);
        assert_eq!(label_at(&before, "f/a.txt"), None, "it may be at both");
        let now = taken(&stickers, &events);
        assert_eq!(label_at(&now, "f/a.txt"), Some(Label::Red));
        assert_eq!(label_at(&now, "e/a.txt"), None);

        // The disk is at both, as macOS has one at two: each keeps its own.
        drives.mount_at("one", &at("e"));
        let (_ticket, told) = ask(&drives.loader(), request(at("f"), &stickers));
        let mut events = until(&told, "space", is_space);
        while let Ok(event) = told.recv_timeout(QUIET) {
            events.push(event);
        }
        assert!(!events.iter().any(is_left), "{events:?}");
    }

    /// What was pulled out without a word is not there any more: its folder is one of the disk around it.
    #[test]
    fn a_folder_that_a_stick_has_left_is_of_the_disk_around_it() {
        let (drives, _open) = Drives::new();
        drives.mount_at("system", &at(""));
        drives.fill(&at("mnt/stick"), &[("a.txt", 5, 500)]);
        let mut stickers =
            Stickers::clone(&kept("one", "mnt/stick", "mnt/stick", &[("a.txt", 1, 100)]).0);
        stickers.disk_seen(&disk("one", "mnt/stick"));
        let stickers = Snapshot(Arc::new(stickers));
        assert!(label_at(&stickers.0, "mnt/stick/a.txt").is_some());
        let events = list(&drives, "mnt/stick", &stickers);
        let now = taken(&stickers, &events);
        assert_eq!(label_at(&now, "mnt/stick/a.txt"), None);
    }

    /// Each root with labels is asked once, however many folders of it are in the list.
    #[test]
    fn a_list_of_several_folders_asks_each_root_once() {
        let (drives, _open) = Drives::new();
        for root in ["e", "f", "g"] {
            drives.mount_at(root, &at(root));
            drives.fill(&at(root), &[]);
            for folder in ["one", "two"] {
                let folder = at(root).join(folder).expect("a name");
                drives.fill(&folder, &[("a.txt", 1, 100)]);
            }
        }
        let mut all = Stickers::default();
        for root in ["e", "f"] {
            all.disk_seen(&disk(root, root));
            for folder in ["one", "two"] {
                all.change(
                    &items(&format!("{root}/{folder}"), &["a.txt"]),
                    &give(Label::Red),
                );
            }
        }
        let stickers = read_again(&all);
        let paths = ["e/one", "e/two", "f/one", "f/two", "g/one"].map(at);
        let places = paths.map(|folder| Kept {
            path: folder.join("a.txt").expect("a name"),
            dir: false,
        });
        let collection = LoadRequest {
            kept: Some(Source::Items(Arc::new(places.into_iter().collect()))),
            ..request(collection_path("모음"), &stickers)
        };
        let (_ticket, told) = ask(&drives.loader(), collection);
        let mut events = until(&told, "list", |event| {
            matches!(event, LoadEvent::Listed { .. })
        });
        assert_eq!(kinds(&events), ["list"], "it shows first");
        for _ in 0..2 {
            events.extend(until(&told, "disk", |_| true));
        }
        assert!(told.recv_timeout(QUIET).is_err());
        let (mut mount, _) = drives.asked();
        mount.sort_by_key(|path| path.file_name().map(std::ffi::OsStr::to_os_string));
        assert_eq!(mount, [at("e"), at("f")]);
        let now = taken(&stickers, &events);
        for folder in ["e/one", "e/two", "f/one", "f/two"] {
            assert!(
                label_at(&now, &format!("{folder}/a.txt")).is_some(),
                "{folder}"
            );
        }

        // All that is below a folder of the one disk.
        let (drives, _open) = Drives::new();
        drives.mount_at("e", &at("e"));
        drives.fill(&at("e/one"), &[("a.txt", 1, 100)]);
        let deep = LoadRequest {
            deep: Some(Arc::new(DeepRequest {
                query: Query::default(),
                scope: Scope::default(),
                sought: None,
            })),
            ..request(at("e/one"), &stickers)
        };
        let (_ticket, told) = ask(&drives.loader(), deep);
        let (mut spaces, mut events) = (0, Vec::new());
        while spaces == 0 || !kinds(&events).contains(&"disk") {
            let event = told.recv_timeout(WAIT).expect("the disk and the space");
            spaces += usize::from(is_space(&event));
            events.push(event);
        }
        assert_eq!(drives.asked().0, [at("e/one")]);
        assert!(label_at(&taken(&stickers, &events), "e/one/a.txt").is_some());
    }

    /// The labels of the items at `paths`, which a user has just given, as they are proved.
    fn prove(drives: &Drives, stickers: &Snapshot, paths: Vec<VPath>) -> Vec<Proved> {
        let (tell, told) = mpsc::channel();
        let tell = Mutex::new(tell);
        drives
            .loader()
            .prove(paths, stickers.clone(), move |proved| {
                let _ = tell.lock().expect("one teller").send(proved);
            });
        told.iter().collect()
    }

    #[test]
    fn what_was_just_given_is_proved() {
        let (drives, _open) = Drives::new();
        drives.mount_at("one", &at("e"));
        drives.fill(&at("e/doc"), &[("a.txt", 1, 100), ("b.txt", 2, 200)]);
        let mut all = Stickers::default();
        all.change(
            &items("e/doc", &["a.txt", "b.txt", "gone.txt"]),
            &give(Label::Blue),
        );
        let stickers = Snapshot(Arc::new(all));
        let paths =
            ["a.txt", "b.txt", "gone.txt"].map(|name| at("e/doc").join(name).expect("a name"));

        let proved = prove(&drives, &stickers, paths.to_vec());

        let [proved] = proved.as_slice() else {
            panic!("not one answer: {proved:?}");
        };
        assert_eq!(proved.seen, [disk("one", "e")]);
        let renewed = |path: &VPath, file: Option<u128>, made: Option<u64>, number| Met::Renewed {
            path: path.clone(),
            proof: Proof {
                file: file.map(FileId),
                made: made.map(time),
            },
            as_of: Option::map(number, changed),
        };
        let wanted = [
            renewed(&paths[0], Some(1), Some(100), Some(1)),
            renewed(&paths[1], Some(2), Some(200), Some(2)),
            renewed(&paths[2], None, None, None),
        ];
        assert_eq!(proved.met, wanted);
        assert_eq!(drives.asked().0, [at("e/doc")], "once for the folder");
        // The next list has nothing to open.
        let mut all = Stickers::clone(&stickers.0);
        all.disk_seen(&proved.seen[0]);
        all.meet_them(proved.met.clone());
        let before = drives.asked().1.len();
        list(&drives, "e/doc", &Snapshot(Arc::new(all)));
        assert_eq!(drives.asked().1.len(), before);

        // On a disk whose numbers do not last, the place alone counts.
        let drives = Drives::new().0;
        let mount = Mount::new(at("e").as_local().expect("local"), "card").of_passing_numbers();
        drives.known().mounts.push((at("e"), mount));
        drives.fill(&at("e/doc"), &[("a.txt", 1, 100)]);
        let proved = prove(&drives, &stickers, paths[..1].to_vec());
        assert_eq!(proved.len(), 1);
        assert!(!proved[0].seen[0].keeps_ids);
        assert_eq!(
            proved[0].met,
            [renewed(&paths[0], None, Some(100), Some(1))]
        );
    }

    /// Nothing tells which disk the folder of an item was on that is not there any more.
    #[test]
    fn what_is_gone_tells_nothing_of_its_disk() {
        let (drives, _open) = Drives::new();
        drives.mount_at("system", &at(""));
        // The stick has gone, and its folder stays.
        drives.fill(&at("mnt/stick"), &[]);
        let mut all = Stickers::default();
        all.change(&items("mnt/stick", &["a.txt"]), &give(Label::Blue));
        let stickers = Snapshot(Arc::new(all));
        let proved = prove(&drives, &stickers, vec![at("mnt/stick/a.txt")]);
        assert!(
            proved.iter().all(|proved| proved.seen.is_empty()),
            "{proved:?}"
        );
        // It waits for the stick, which may be back in a later run.
        let mut all = Stickers::clone(&stickers.0);
        for proved in proved {
            all.meet_them(proved.met);
        }
        let mut all = Stickers::clone(&read_again(&all).0);
        all.disk_seen(&disk("system", ""));
        all.disk_seen(&disk("one", "mnt/stick"));
        assert_eq!(label_at(&all, "mnt/stick/a.txt"), Some(Label::Blue));
    }

    #[test]
    fn the_disks_of_what_a_job_touched_are_asked_by_what_is_there() {
        let (drives, _open) = Drives::new();
        drives.mount_at("system", &at("e"));
        drives.mount_at("one", &at("e/stick"));
        drives.mount_at("server", &at("server"));
        for folder in ["e", "e/stick", "e/stick/doc", "server"] {
            drives.fill(&at(folder), &[]);
        }
        let loader = drives.loader();
        let stickers = Snapshot::default();
        // The folder of it went with the job.
        let paths = vec![
            at("e/x"),
            at("e/stick/doc/gone/x"),
            at("e/stick/doc/gone/more/y"),
        ];
        let seen = loader.disks_at(paths, &stickers, WAIT);
        assert_eq!(seen, [disk("one", "e/stick"), disk("system", "e")]);

        // One that does not answer is not waited for.
        drives.known().silent.insert(at("server"));
        let paths = vec![at("server/x")];
        assert_eq!(loader.disks_at(paths, &stickers, Duration::ZERO), []);
    }

    /// What of `names` in the folder `e/doc` is found to be gone, after a job that was to delete it all.
    fn gone(drives: &Drives, stickers: &Snapshot, names: &[&str]) -> Vec<VPath> {
        let (tell, told) = mpsc::channel();
        let tell = Mutex::new(tell);
        let paths = names.iter().map(|name| at("e/doc").join(name));
        let paths = paths.collect::<std::result::Result<Vec<_>, _>>();
        drives
            .loader()
            .find_gone(paths.expect("names"), stickers.clone(), move |gone| {
                let _ = tell.lock().expect("one teller").send(gone);
            });
        told.iter().flatten().collect()
    }

    #[test]
    fn a_file_of_another_disk_is_not_the_one_with_the_label() {
        let (drives, _open) = Drives::new();
        drives.mount_at("system", &at(""));
        drives.mount_at("one", &at("e"));
        drives.fill(&at("e"), &[]);
        drives.fill(&at("e/doc"), &[("a.txt", 1, 100), ("b.txt", 2, 200)]);
        let kept = kept("one", "e", "e/doc", &[("a.txt", 1, 100)]);
        let with = |seen: DiskSeen| {
            let mut all = Stickers::clone(&kept.0);
            all.disk_seen(&seen);
            Snapshot(Arc::new(all))
        };
        let (one, two) = (with(disk("one", "e")), with(disk("two", "e")));
        let all = [at("e/doc/a.txt"), at("e/doc/b.txt")];
        let red = Wears::Label(Label::Red);
        let there = |by: &Snapshot| drives.loader().on_their_disks(all.to_vec(), &red, by);
        // What has no label is none of the list.
        assert_eq!(there(&one), all[..1]);

        // Another stick has the place, and a file of that name: the window has not heard of it, or has.
        drives.mount_at("two", &at("e"));
        assert_eq!(there(&one), []);
        assert_eq!(there(&two), []);
        // There is none, and the folder is one of the disk around it.
        drives.unmount(&at("e"));
        assert_eq!(there(&one), []);
        drives.mount_at("one", &at("e"));
        assert_eq!(there(&one), all[..1]);
    }

    #[test]
    fn what_was_to_be_deleted_is_gone_when_its_disk_says_so() {
        let (drives, _open) = Drives::new();
        drives.mount_at("system", &at(""));
        drives.mount_at("one", &at("e"));
        drives.fill(&at("e"), &[]);
        drives.fill(&at("e/doc"), &[("a.txt", 1, 100)]);
        let files = [("a.txt", 1, 100), ("b.txt", 2, 200)];
        let stickers = Snapshot(Arc::new({
            let kept = kept("one", "e", "e/doc", &files);
            let mut all = Stickers::clone(&kept.0);
            all.disk_seen(&disk("one", "e"));
            all
        }));
        let names = ["a.txt", "b.txt"];
        assert_eq!(gone(&drives, &stickers, &names), [at("e/doc/b.txt")]);
        // The folder went too.
        drives.known().folders.remove(&at("e/doc"));
        assert_eq!(gone(&drives, &stickers, &names).len(), 2);

        // The stick was pulled out, which ended the job: its files are as they were.
        drives.unmount(&at("e"));
        assert_eq!(gone(&drives, &stickers, &names), []);
        // And another one is in its place.
        drives.mount_at("two", &at("e"));
        assert_eq!(gone(&drives, &stickers, &names), []);
    }

    /// Everything that the list of `folder` tells, of what is asked elsewhere too.
    fn list_all(drives: &Drives, folder: &str, stickers: &Snapshot) -> Vec<LoadEvent> {
        let (_ticket, told) = ask(&drives.loader(), request(at(folder), stickers));
        let mut events = until(&told, "space", is_space);
        while let Ok(event) = told.recv_timeout(QUIET) {
            events.push(event);
        }
        events
    }

    /// Windows gives each share of a server the number of the volume that it is on, and a letter that stands
    /// for a folder that of the volume of the folder.
    #[test]
    fn two_shares_of_one_volume_are_two_disks() {
        for (first, second) in [(r"\\server\a", r"\\server\b"), (r"c:\first", r"c:\second")] {
            let (drives, _open) = Drives::new();
            let share = |of: &str, root: &str| {
                let mount = Mount::new(at(root).as_local().expect("local"), "NTFS 1a2b3c4d");
                drives.put_in(&at(root), mount.of_passing_numbers().standing_for(of));
            };
            for root in ["y", "z"] {
                let folder = at(root).join("doc").expect("a name");
                drives.fill(&folder, &[("a.txt", 1, 100)]);
            }
            share(first, "y");
            let mut all = Stickers::default();
            all.change(&items("y/doc", &["a.txt"]), &give(Label::Red));
            let given = Snapshot(Arc::new(all));
            let stickers = taken(&given, &list(&drives, "y/doc", &given));
            let stickers = read_again(&stickers);
            let shown = |folder: &str| {
                let events = list_all(&drives, folder, &stickers);
                label_at(&taken(&stickers, &events), &format!("{folder}/a.txt"))
            };
            assert_eq!(shown("y/doc"), Some(Label::Red));

            // The other is under the letter of the first, and then under another one while the first does not
            // answer.
            share(second, "y");
            assert_eq!(shown("y/doc"), None, "{second}");
            drives.unmount(&at("y"));
            share(second, "z");
            assert_eq!(shown("z/doc"), None, "{second}");
            // The first takes its labels with it to another letter.
            share(first, "z");
            assert_eq!(shown("z/doc"), Some(Label::Red));
        }
    }

    /// The system knows nothing that tells the disk of the folder from others.
    #[test]
    fn a_disk_that_cannot_be_told_has_its_labels_at_its_place() {
        let (drives, _open) = Drives::new();
        drives.fill(&at("e/doc"), &[("a.txt", 1, 100)]);
        let mut all = Stickers::default();
        all.change(&items("e/doc", &["a.txt"]), &give(Label::Red));
        let given = Snapshot(Arc::new(all));
        for proved in prove(&drives, &given, vec![at("e/doc/a.txt")]) {
            let mut all = Stickers::clone(&given.0);
            for seen in &proved.seen {
                all.disk_seen(seen);
            }
            all.meet_them(proved.met);
            let stickers = read_again(&all);
            let events = list(&drives, "e/doc", &stickers);
            let now = taken(&stickers, &events);
            assert_eq!(label_at(&now, "e/doc/a.txt"), Some(Label::Red));
            // A disk that says what it is comes to its place: it is another one.
            drives.mount_at("one", &at("e"));
            let events = list(&drives, "e/doc", &stickers);
            assert_eq!(label_at(&taken(&stickers, &events), "e/doc/a.txt"), None);
            drives.unmount(&at("e"));
        }
        // One that is mounted in a disk that can be told does not take the place of that one.
        let root = DiskSeen::nameless(&at("e")).expect("a top folder").root;
        drives.mount_at("system", &root);
        drives.mount_at("none", &at("e"));
        drives.known().nameless.insert(at("e"));
        let events = list(&drives, "e/doc", &read_again(&given.0));
        assert_eq!(kinds(&events), ["list", "space"]);
        // What does not answer is not taken for such a disk.
        let (drives, _open) = Drives::new();
        let kept = Arc::new(
            [at("e/doc/a.txt")]
                .into_iter()
                .map(|path| Kept { path, dir: false })
                .collect(),
        );
        let collection = LoadRequest {
            kept: Some(Source::Items(kept)),
            ..request(collection_path("모음"), &read_again(&given.0))
        };
        let (_ticket, told) = ask(&drives.loader(), collection);
        until(&told, "list", |event| {
            matches!(event, LoadEvent::Listed { .. })
        });
        let more: Vec<LoadEvent> = told.recv_timeout(QUIET).into_iter().collect();
        assert!(!kinds(&more).contains(&"disk"), "{more:?}");
    }

    /// Nothing is known of a disk that was put in a folder with labels: those are not of what is on it.
    #[test]
    fn a_list_of_several_folders_has_no_label_of_the_disk_around_another() {
        let (drives, _open) = Drives::new();
        drives.mount_at("one", &at("e"));
        drives.mount_at("two", &at("e/mnt"));
        let mut all = Stickers::default();
        all.disk_seen(&disk("one", "e"));
        let folders = ["e/doc", "e/mnt/x", "e/mnt/y"];
        drives.fill(&at("e"), &[]);
        for folder in folders {
            drives.fill(&at(folder), &[("a.txt", 1, 100)]);
            all.change(&items(folder, &["a.txt"]), &give(Label::Red));
        }
        let stickers = read_again(&all);
        let deep = LoadRequest {
            deep: Some(Arc::new(DeepRequest {
                query: Query::default(),
                scope: Scope::default(),
                sought: None,
            })),
            ..request(at("e"), &stickers)
        };
        let places = folders.map(|folder| Kept {
            path: at(folder).join("a.txt").expect("a name"),
            dir: false,
        });
        let collection = LoadRequest {
            kept: Some(Source::Items(Arc::new(places.into_iter().collect()))),
            ..request(collection_path("모음"), &stickers)
        };
        for request in [deep, collection] {
            drives.known().mount.clear();
            let (_ticket, told) = ask(&drives.loader(), request);
            let is_outer = |event: &LoadEvent| matches!(event, LoadEvent::Disk { seen, .. } if seen.root == at("e"));
            let events = until(&told, "disk around it", is_outer);
            // It comes last, so that no list shows a label that is not its own for a moment.
            let now = taken(&stickers, &events);
            assert_eq!(label_at(&now, "e/doc/a.txt"), Some(Label::Red));
            for folder in ["e/mnt/x", "e/mnt/y"] {
                assert_eq!(label_at(&now, &format!("{folder}/a.txt")), None, "{folder}");
            }
            assert_eq!(drives.asked().0.len(), 2, "each disk is asked once");
        }
    }

    /// A server that is gone keeps a few threads, and no other drive waits for it.
    #[test]
    fn a_drive_that_does_not_answer_holds_up_its_own_labels_alone() {
        let server = VPath::local(Path::new(if cfg!(windows) {
            r"\\server\share"
        } else {
            "/mnt/server"
        }))
        .expect("local");
        let (drives, open) = Drives::new();
        drives.mount_at("server", &server);
        drives.mount_at("one", &at("e"));
        drives.known().silent.insert(server.clone());
        drives.fill(&at("e"), &[("a.txt", 1, 100)]);
        drives.fill(&server, &[("a.txt", 2, 200)]);
        let held = server.join("a.txt").expect("a name");
        let mut all = Stickers::default();
        for folder in [server.clone(), at("e")] {
            let names = vec![("a.txt".into(), false)];
            all.change(&[Targets { folder, names }], &give(Label::Blue));
        }
        let stickers = Snapshot(Arc::new(all));
        let loader = drives.loader();
        let (tell, told) = mpsc::channel();
        let tell = Arc::new(Mutex::new(tell));
        let times = 9;
        for _ in 0..times {
            let tell = Arc::clone(&tell);
            let paths = vec![held.clone(), at("e/a.txt")];
            loader.prove(paths, stickers.clone(), move |proved| {
                let _ = tell.lock().expect("one teller").send(proved);
            });
        }
        for _ in 0..times {
            let proved = told.recv_timeout(WAIT).expect("the disk answers");
            assert_eq!(proved.seen, [disk("one", "e")]);
        }
        assert!(told.recv_timeout(QUIET).is_err());
        let asked = Instant::now();
        while drives.known().waiting < 4 {
            assert!(asked.elapsed() < WAIT, "the server is asked");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(drives.known().waiting, 4, "no more threads wait for it");

        // It answers, and nothing that was asked is lost.
        drives.known().silent.clear();
        for _ in 0..4 {
            open.send(()).expect("the server waits");
        }
        for _ in 0..times {
            let proved = told.recv_timeout(WAIT).expect("the server answers");
            assert_eq!(proved.seen[0].root, server);
        }
    }

    /// A tab that left gets nothing more.
    #[test]
    fn a_list_that_nobody_waits_for_tells_nothing() {
        let (drives, open) = Drives::new();
        drives.mount_at("one", &at("e"));
        drives.known().silent.insert(at("e"));
        drives.fill(&at("e/doc"), &[("a.txt", 1, 100)]);
        let stickers = kept("one", "e", "e/doc", &[("a.txt", 9, 900)]);
        let (ticket, told) = ask(&drives.loader(), request(at("e/doc"), &stickers));
        let events = until(&told, "list", |_| true);
        assert_eq!(kinds(&events), ["list"], "it does not wait for the disk");
        drop(ticket);
        open.send(()).expect("the disk waits");
        assert!(told.recv_timeout(WAIT).is_err(), "nothing is told");
        assert_eq!(drives.asked().1, [], "and nothing more is asked");
    }
}
