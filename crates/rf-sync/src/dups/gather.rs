//! The files that are there, before any of them is held against another.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::time::SystemTime;

use rf_core::{Entry, EntryKind, ErrorKind, FileId, VPath, VolumeId};
use rf_vfs::sort::sort_by_name;
use rf_vfs::{CancelToken, Medium, Provider};

use super::hash::Alike;
use super::known::{Known, real};
use super::{Ask, By, Dups, File, Group, Missed, Refused, Stage};
use crate::read::{Reading, Stop, Taker, is_a_trash, is_online_only};

/// How many of what was missed are told by name.
const SOME: usize = 10;

/// The folders that programs keep for themselves, and change as they like.
const OF_A_PROGRAM: [&str; 3] = [".git", ".hg", ".svn"];

/// What macOS shows as one item: the apps and their parts, and the libraries of pictures, music and
/// films. They are the same on a disk that another system reads.
const BUNDLES: [&str; 14] = [
    "app",
    "appex",
    "aplibrary",
    "bundle",
    "fcpbundle",
    "framework",
    "imovielibrary",
    "kext",
    "musiclibrary",
    "photolibrary",
    "photoslibrary",
    "plugin",
    "tvlibrary",
    "xpc",
];

fn is_of_a_program(name: &OsStr) -> bool {
    let is_one_of = |names: &[&str], it: &OsStr| names.iter().any(|n| it.eq_ignore_ascii_case(n));
    let extension = Path::new(name).extension();
    is_one_of(&OF_A_PROGRAM, name) || extension.is_some_and(|it| is_one_of(&BUNDLES, it))
}

/// A folder that was read.
#[derive(Debug)]
struct Folder {
    name: OsString,
    /// The one it is in; `None` for the one a walk began with.
    above: Option<usize>,
    /// Which of the folders that were asked for the walk began with.
    root: usize,
    /// Which of them it is itself.
    asked: Option<usize>,
    /// The first of them that it is, or that a folder above it is.
    order: usize,
}

/// A file that is held against the others.
#[derive(Debug)]
pub(super) struct Item {
    name: Box<OsStr>,
    folder: usize,
    pub(super) size: u64,
    pub(super) modified: Option<SystemTime>,
    pub(super) identity: Option<(VolumeId, FileId)>,
    online: bool,
}

/// What a file is by now that the list had no number for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Now {
    pub(super) modified: Option<SystemTime>,
    identity: Option<(VolumeId, FileId)>,
}

/// Why a file is in no group though it was there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Miss {
    Unread(ErrorKind),
    Changing,
    Online,
}

/// All that was found.
#[derive(Debug)]
pub(super) struct Gathered<'a> {
    pub(super) ask: &'a Ask,
    pub(super) disk: &'a dyn Provider,
    /// What each of the folders that were asked for is on.
    pub(super) media: Vec<Medium>,
    /// What the numbers of the files in each of them are worth.
    numbers: Vec<Numbers>,
    /// Which of them each is: itself, or one before it that is the same folder.
    same: Vec<usize>,
    folders: Vec<Folder>,
    pub(super) files: Vec<Item>,
    missed: Missed,
}

/// What is known of the numbers a disk has for its files.
#[derive(Clone, Copy, Debug)]
struct Numbers {
    /// A file that nobody touches keeps its own.
    last: bool,
    /// An empty file has one of its own. On a FAT disk macOS takes it from where the content is.
    of_the_empty: bool,
}

impl Numbers {
    fn on(disk: &dyn Provider, folder: &VPath) -> Numbers {
        let mount = disk.mount(folder);
        // As macOS names them.
        let is_fat = |name: String| ["msdos", "exfat"].contains(&&*name);
        Numbers {
            last: mount.is_none_or(|mount| mount.numbers_last()),
            of_the_empty: !disk.fs_name(folder).is_some_and(is_fat),
        }
    }

    /// The number of the file `entry`, when it tells the file from others.
    fn of(self, entry: &Entry) -> Option<(VolumeId, FileId)> {
        let tells = entry.size > 0 || self.of_the_empty;
        entry.identity().filter(|_| tells)
    }
}

/// Reads all the folders of `ask`, each of them once.
pub(super) fn gather<'a>(
    ask: &'a Ask,
    disk: &'a dyn Provider,
    cancel: &CancelToken,
    tell: &(dyn Fn(Stage) + Sync),
    most: usize,
) -> Result<Gathered<'a>, Refused> {
    let never = Known::of(&ask.never, disk);
    let mut asked = Known::default();
    let mut to_walk = Vec::new();
    let mut same = Vec::with_capacity(ask.folders.len());
    for (at, folder) in ask.folders.iter().enumerate() {
        let entry = disk.stat_target(folder);
        let number = entry
            .map_err(|error| Refused::Io(folder.clone(), Box::new(error)))?
            .identity();
        let path = real(disk, folder);
        if is_in_the_trash(disk, &never, &path) {
            return Err(Refused::Trash(folder.clone()));
        }
        let known = asked.find(disk, &path, number, VPath::clone);
        same.push(known.unwrap_or(at));
        if known.is_none() {
            to_walk.push((at, path.clone()));
            asked.add(at, path, number);
        }
    }
    // One that is in another is come upon there.
    to_walk.sort_by_key(|(_, path)| depth(path));
    let system = if ask.everything {
        Known::default()
    } else {
        Known::outermost(&ask.system, disk)
    };
    let mut walked = Walked {
        found: Gathered {
            ask,
            disk,
            media: ask.folders.iter().map(|it| disk.medium(it)).collect(),
            numbers: ask.folders.iter().map(|it| Numbers::on(disk, it)).collect(),
            same,
            folders: Vec::new(),
            files: Vec::new(),
            missed: Missed::default(),
        },
        never,
        system,
        asked,
        done: vec![false; ask.folders.len()],
        root: 0,
        real_root: ask.folders[0].clone(),
        odd: Vec::new(),
        first: Ends::default(),
    };
    let tell_items = |items| tell(Stage::Reading { items });
    let reading = Reading::new(cancel, &tell_items);
    let mut left = most;
    for (at, path) in to_walk {
        if walked.done[at] {
            continue;
        }
        (walked.root, walked.real_root) = (at, path);
        let folder = &ask.folders[at];
        left -= reading
            .walk(disk, folder, left, &mut walked)
            .map_err(|stop| match stop {
                Stop::TooMany => Refused::TooMany,
                Stop::Io(error) => Refused::Io(folder.clone(), Box::new(error)),
                Stop::Cancelled => Refused::Cancelled,
            })?;
    }
    walked.settle(cancel)
}

fn depth(path: &VPath) -> usize {
    path.as_local().map_or(0, |path| path.components().count())
}

/// Whether the folder `path`, which has no link in it, is a trash or in one.
fn is_in_the_trash(disk: &dyn Provider, never: &Known, path: &VPath) -> bool {
    let mut above = Some(path.clone());
    while let Some(folder) = above {
        let number = disk.stat_target(&folder).ok().and_then(|it| it.identity());
        if folder.file_name().is_some_and(is_a_trash)
            || never.find(disk, &folder, number, VPath::clone).is_some()
        {
            return true;
        }
        above = folder.parent();
    }
    false
}

/// A file that needs more than the list to go with the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Odd {
    /// The list has nothing but its name.
    Bare,
    Online,
}

/// How much there was before the folder that is just read.
#[derive(Clone, Copy, Debug, Default)]
struct Ends {
    folders: usize,
    files: usize,
    odd: usize,
}

struct Walked<'a> {
    found: Gathered<'a>,
    never: Known,
    system: Known,
    asked: Known,
    /// Which of the folders that were asked for are gone into, and need no walk of their own.
    done: Vec<bool>,
    /// Which of them the walk began with, and where that is without a link in its path.
    root: usize,
    real_root: VPath,
    odd: Vec<(Item, Odd)>,
    first: Ends,
}

impl Walked<'_> {
    fn ends(&self) -> Ends {
        Ends {
            folders: self.found.folders.len(),
            files: self.found.files.len(),
            odd: self.odd.len(),
        }
    }

    /// `path`, which the walk came to, without a link in it: it went through none.
    fn real(&self, path: &VPath) -> VPath {
        let real = || {
            let root = self.found.ask.folders[self.root].as_local()?;
            let below = path.as_local()?.strip_prefix(root).ok()?;
            VPath::local(self.real_root.as_local()?.join(below)).ok()
        };
        real().unwrap_or_else(|| path.clone())
    }

    fn add(&mut self, folder: Folder) -> usize {
        if let Some(at) = folder.asked {
            self.done[at] = true;
        }
        self.found.folders.push(folder);
        self.found.folders.len() - 1
    }

    /// Leaves out what came of a folder before it could not be read any more.
    fn take_back(&mut self) {
        for folder in self.found.folders.drain(self.first.folders..) {
            if let Some(at) = folder.asked {
                self.done[at] = false;
            }
        }
        self.found.files.truncate(self.first.files);
        self.odd.truncate(self.first.odd);
    }

    fn missed_folder(&mut self, folder: usize, why: ErrorKind) {
        self.take_back();
        // One that was asked for gets a walk of its own, which says why it cannot be read.
        if let Some(at) = self.found.folders[folder].asked {
            self.done[at] = false;
            return;
        }
        self.found.missed.folders += 1;
        let path = self.found.folder_path(folder);
        self.found.note(path, why);
    }
}

impl<'a> Walked<'a> {
    /// Asks for what the lists did not tell.
    fn settle(self, cancel: &CancelToken) -> Result<Gathered<'a>, Refused> {
        let mut found = self.found;
        for (mut item, odd) in self.odd {
            if cancel.is_cancelled() {
                return Err(Refused::Cancelled);
            }
            let path = found.path_in(item.folder, &item.name);
            let told = match (odd, &path) {
                (Odd::Online, _) => Err(Miss::Online),
                (Odd::Bare, None) => Err(Miss::Unread(ErrorKind::InvalidPath)),
                (Odd::Bare, Some(path)) => found.look(path),
            };
            match told {
                Err(miss) => found.miss(path, miss),
                Ok(entry) if entry.size >= found.ask.least => {
                    item.size = entry.size;
                    item.modified = entry.modified;
                    item.identity = found.numbers_in(item.folder).of(&entry);
                    found.files.push(item);
                }
                Ok(_) => {}
            }
        }
        Ok(found)
    }
}

impl Taker for Walked<'_> {
    fn top(&mut self, _: Entry) -> usize {
        let top = self.add(Folder {
            name: OsString::new(),
            above: None,
            root: self.root,
            asked: Some(self.root),
            order: self.root,
        });
        self.first = self.ends();
        top
    }

    fn item(&mut self, within: usize, entry: Entry) {
        if entry.kind != EntryKind::File {
            return;
        }
        let ask = self.found.ask;
        let is_bare = entry.size == 0 && entry.modified.is_none() && entry.identity().is_none();
        let odd = if is_bare {
            Some(Odd::Bare)
        } else if entry.size < ask.least {
            return;
        } else {
            (ask.by == By::Content && is_online_only(&entry)).then_some(Odd::Online)
        };
        let item = Item {
            size: entry.size,
            modified: entry.modified,
            identity: self.found.numbers[self.root].of(&entry),
            online: is_online_only(&entry),
            name: entry.name.into_boxed_os_str(),
            folder: within,
        };
        match odd {
            Some(odd) => self.odd.push((item, odd)),
            None => self.found.files.push(item),
        }
    }

    fn folder(&mut self, within: usize, path: Option<&VPath>, entry: Entry) -> Option<usize> {
        let (disk, number) = (self.found.disk, entry.identity());
        let one_of = |known: &Known| {
            path.and_then(|path| known.find(disk, path, number, |path| self.real(path)))
        };
        if is_a_trash(&entry.name) || one_of(&self.never).is_some() {
            return None;
        }
        let asked = one_of(&self.asked);
        let goes_in = match asked {
            Some(at) => !self.done[at],
            None => {
                self.found.ask.everything
                    || !(is_of_a_program(&entry.name) || one_of(&self.system).is_some())
            }
        };
        let order = self.found.folders[within].order;
        goes_in.then(|| {
            self.add(Folder {
                name: entry.name,
                above: Some(within),
                root: self.root,
                asked,
                order: asked.map_or(order, |at| at.min(order)),
            })
        })
    }

    fn all_of(&mut self, _: usize) {
        self.first = self.ends();
    }

    fn unread(&mut self, folder: usize, why: ErrorKind) {
        self.missed_folder(folder, why);
    }

    fn other_disk(&mut self, folder: usize) {
        self.missed_folder(folder, ErrorKind::CrossesDevices);
    }
}

impl Item {
    pub(super) fn take(&mut self, now: Now) {
        self.modified = now.modified;
        self.identity = now.identity;
    }
}

impl Gathered<'_> {
    fn folder_path(&self, folder: usize) -> Option<VPath> {
        let mut on_the_way = Vec::new();
        let mut at = &self.folders[folder];
        while let Some(above) = at.above {
            on_the_way.push(&at.name);
            at = &self.folders[above];
        }
        let root = self.ask.folders[at.root].clone();
        let mut names = on_the_way.into_iter().rev();
        names.try_fold(root, |path, name| path.join(name).ok())
    }

    fn path_in(&self, folder: usize, name: &OsStr) -> Option<VPath> {
        self.folder_path(folder)?.join(name).ok()
    }

    /// Where the file `at` is; `None` for a name that no path can hold.
    pub(super) fn path(&self, at: usize) -> Option<VPath> {
        let file = &self.files[at];
        self.path_in(file.folder, &file.name)
    }

    pub(super) fn name(&self, at: usize) -> &OsStr {
        &self.files[at].name
    }

    fn numbers_in(&self, folder: usize) -> Numbers {
        self.numbers[self.folders[folder].root]
    }

    /// Whether the file `at` was reached by way of a server.
    pub(super) fn is_on_a_server(&self, at: usize) -> bool {
        let folder = &self.folders[self.files[at].folder];
        self.media[folder.root] == Medium::Network
    }

    /// What the file `at`, which is at `path`, is by now. The list of a folder may be behind with the time
    /// of a file that has other names (NTFS); but one of another size is not what was listed.
    pub(super) fn now(&self, at: usize, path: &VPath) -> Result<Now, Miss> {
        let entry = self.look(path)?;
        if entry.size != self.files[at].size {
            return Err(Miss::Changing);
        }
        Ok(Now {
            modified: entry.modified,
            identity: self.numbers_in(self.files[at].folder).of(&entry),
        })
    }

    /// What the disk says of the file at `path`, with the number that a list may not have.
    fn look(&self, path: &VPath) -> Result<Entry, Miss> {
        let entry = self.disk.stat(path);
        let entry = entry.map_err(|error| Miss::Unread(error.kind()))?;
        if entry.kind != EntryKind::File {
            return Err(Miss::Changing);
        }
        if self.ask.by == By::Content && is_online_only(&entry) {
            return Err(Miss::Online);
        }
        Ok(entry)
    }

    /// Which of `files` comes first among them all.
    pub(super) fn first(&self, files: &[usize]) -> Option<usize> {
        if let [only] = files {
            return Some(*only);
        }
        let places = self.places(files.iter().copied());
        files.iter().copied().min_by_key(|file| places[file])
    }

    pub(super) fn miss(&mut self, path: Option<VPath>, miss: Miss) {
        match miss {
            Miss::Unread(why) => {
                self.missed.files += 1;
                self.note(path, why);
            }
            Miss::Changing => self.missed.changing += 1,
            Miss::Online => self.missed.online += 1,
        }
    }

    fn note(&mut self, path: Option<VPath>, why: ErrorKind) {
        if self.missed.some.len() < SOME {
            self.missed.some.extend(path.map(|path| (path, why)));
        }
    }

    /// Where each of `files` comes among them all, by the order of the folders that were asked for and
    /// then by its path in natural order. The names of each folder are sorted once.
    fn places(&self, files: impl Iterator<Item = usize>) -> HashMap<usize, (usize, usize)> {
        enum Child {
            Folder(usize),
            File(usize),
        }
        let mut below: HashMap<usize, Vec<(&OsStr, Child)>> = HashMap::new();
        let mut open = Vec::new();
        for file in files {
            let mut folder = self.files[file].folder;
            let mut child = (self.name(file), Child::File(file));
            // Up to the first folder that is on the way to another file as well.
            loop {
                let children = below.entry(folder).or_default();
                children.push(child);
                if children.len() > 1 {
                    break;
                }
                child = (&self.folders[folder].name, Child::Folder(folder));
                let Some(above) = self.folders[folder].above else {
                    open.push(child);
                    break;
                };
                folder = above;
            }
        }
        let mut places = HashMap::new();
        while let Some((_, child)) = open.pop() {
            match child {
                Child::File(file) => {
                    let order = self.folders[self.files[file].folder].order;
                    places.insert(file, (order, places.len()));
                }
                Child::Folder(folder) => {
                    let mut children = below.remove(&folder).unwrap_or_default();
                    sort_by_name(&mut children, |(name, _)| name);
                    open.extend(children.into_iter().rev());
                }
            }
        }
        places
    }

    /// Where each of the folders that were asked for is in the paths of the files.
    fn come_upon(&self) -> Vec<VPath> {
        let mut paths = self.ask.folders.clone();
        for (at, folder) in self.folders.iter().enumerate() {
            if let (Some(asked), Some(path)) = (folder.asked, self.folder_path(at)) {
                paths[asked] = path;
            }
        }
        self.same.iter().map(|&at| paths[at].clone()).collect()
    }

    pub(super) fn into_dups(self, alike: &Alike) -> Dups {
        let places = self.places(alike.groups.iter().flatten().copied());
        let file = |one: &usize| {
            let item = &self.files[*one];
            let file = File {
                path: self.path(*one)?,
                size: item.size,
                modified: item.modified,
                // One that is another by the time somebody acts on it says nothing.
                identity: item.identity.filter(|_| self.numbers_in(item.folder).last),
                other_names: alike.other_names.get(one).copied().unwrap_or_default(),
                online: item.online,
            };
            Some((places[one], file))
        };
        let mut groups: Vec<_> = alike
            .groups
            .iter()
            .filter_map(|group| {
                let mut files: Vec<_> = group.iter().filter_map(file).collect();
                files.sort_unstable_by_key(|(place, _)| *place);
                let first = files.first()?.0;
                let files: Vec<File> = files.into_iter().map(|(_, file)| file).collect();
                (files.len() > 1).then_some((first, Group { files }))
            })
            .collect();
        groups.sort_by_cached_key(|(first, group)| (std::cmp::Reverse(group.spare()), *first));
        Dups {
            folders: self.come_upon(),
            groups: groups.into_iter().map(|(_, group)| group).collect(),
            files: u64::try_from(self.files.len()).unwrap_or(u64::MAX),
            missed: self.missed,
        }
    }
}
