//! The labels and tags of files and folders (META-01, META-02, META-03). In the code the two together are
//! a *sticker* of an item, since `mark`, `sign` and `tag` mean other things here; the texts for the user
//! say label and tag.
//!
//! A label is one of seven colors, and an item has one at most; tags are words of the user's, and an item
//! can have many. Nothing is written to the files themselves: what is known of them is held in memory as a
//! whole, and kept in one file of the app's data folder ([`file`]).
//!
//! An item is known by the disk it is on and its way from the root of that disk, so that a stick keeps
//! its labels under another letter, and another stick under the same letter does not get them. Only the
//! disks that were seen in this run (`Disk::here`) show what is on them ([`disks`]). What was renamed or
//! moved by another program is found again by what tells a file from others, its [`Proof`] ([`meet`]); what
//! the app itself does with files its stickers follow by the reports of its jobs ([`follow`]). What the user
//! did to the labels and tags can be undone ([`past`]).
//!
//! Which places got theirs with the files that came there is kept for the lists ([`came`]), and a list of all
//! that wears one of them is made of it ([`wearers`]).
//!
//! [`Stickers`] is plain data: nothing here asks a disk, which a worker does. A clone shares all that is not
//! changed after it ([`Stickers::serial`]), so that a worker can have one of its own.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::hash::{Hash, Hasher};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::SystemTime;

use rf_core::{FileId, VPath};
use rf_vfs::{NameFolding, fold_name, name_text};
use serde_json::{Map, Value};

use crate::collections::Kept;
use crate::path_key::way_key;

pub(crate) mod came;
pub mod disks;
pub mod file;
mod folders;
pub mod follow;
mod given;
pub mod meet;
pub mod past;
pub(crate) mod sought;
#[cfg(test)]
pub mod tests;
pub(crate) mod wearers;

use came::Came;
use folders::Folders;
use follow::{InTrash, Merge, Packed};
use given::Given;
use meet::ByMade;
use past::{Past, Was};

/// The most items that can have a label or a tag.
pub const MOST_ITEMS: usize = 100_000;
/// The most tags one item can have.
pub const MOST_TAGS: usize = 50;
/// The most different tags there can be.
pub const MOST_KINDS: usize = 1_000;
/// The most characters a tag can have.
pub const LONGEST_TAG: usize = 50;
/// The most characters that the user can give a label as its name.
pub const LONGEST_LABEL_NAME: usize = 30;

/// The color an item is labeled with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Label {
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Purple,
    Gray,
}

impl Label {
    pub const ALL: [Label; 7] = [
        Label::Red,
        Label::Orange,
        Label::Yellow,
        Label::Green,
        Label::Blue,
        Label::Purple,
        Label::Gray,
    ];

    /// Its number, 1 to 7, which the keys have. Finder numbers the same colors in another order: the
    /// file has [`Label::key`].
    pub fn number(self) -> u8 {
        self as u8 + 1
    }

    /// Its name in the file.
    pub fn key(self) -> &'static str {
        match self {
            Label::Red => "red",
            Label::Orange => "orange",
            Label::Yellow => "yellow",
            Label::Green => "green",
            Label::Blue => "blue",
            Label::Purple => "purple",
            Label::Gray => "gray",
        }
    }

    pub(crate) fn of_key(key: &str) -> Option<Label> {
        Label::ALL.into_iter().find(|label| label.key() == key)
    }
}

/// Why a text is no tag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadTag {
    /// Nothing is left of it ([`Tag::new`]).
    Empty,
    /// It has more than [`LONGEST_TAG`] characters.
    TooLong,
}

/// A tag, as it was first written: two that differ in case or in the form of their letters alone are one,
/// on every system.
#[derive(Clone, Debug)]
pub struct Tag(Arc<Spelled>);

#[derive(Debug)]
struct Spelled {
    text: Box<str>,
    /// What it is told from others by.
    key: Box<str>,
}

impl Tag {
    /// The tag that the user wrote as `text`: without the `#` and the blanks before it and the blanks
    /// after it, and with a blank for each control character.
    pub fn new(text: &str) -> Result<Tag, BadTag> {
        let tag = Tag::read(text).ok_or(BadTag::Empty)?;
        // Letters that are written in parts count as the letters they make.
        let whole = name_text(OsStr::new(tag.text()), NameFolding::CaseAndForm);
        if whole.chars().count() > LONGEST_TAG {
            return Err(BadTag::TooLong);
        }
        Ok(tag)
    }

    /// The tag of the file that is written as `text`, however long it is: what was kept once is not
    /// dropped for a rule of today. `None` when nothing is left of it.
    pub(crate) fn read(text: &str) -> Option<Tag> {
        let text = without_controls(text);
        let text = text
            .trim_start_matches(|c: char| c == '#' || c.is_whitespace())
            .trim_end();
        (!text.is_empty()).then(|| {
            Tag(Arc::new(Spelled {
                text: text.into(),
                key: fold_name(OsStr::new(text), NameFolding::CaseAndForm).into(),
            }))
        })
    }

    pub fn text(&self) -> &str {
        &self.0.text
    }

    /// Whether `part` is in it, which is without what two spellings of one tag may differ in.
    pub(crate) fn has(&self, part: &str) -> bool {
        self.0.key.contains(part)
    }
}

impl PartialEq for Tag {
    fn eq(&self, other: &Tag) -> bool {
        self.0.key == other.0.key
    }
}

impl Eq for Tag {}

impl PartialOrd for Tag {
    fn partial_cmp(&self, other: &Tag) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Tag {
    fn cmp(&self, other: &Tag) -> std::cmp::Ordering {
        self.0.key.cmp(&other.0.key)
    }
}

impl Hash for Tag {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.key.hash(state);
    }
}

/// Whether `c` stands between two tags in a text of several. A keyboard for Hangul may give the wide one.
pub(crate) fn is_comma(c: char) -> bool {
    matches!(c, ',' | '\u{ff0c}')
}

/// `text` with a blank for each control character.
fn without_controls(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// What an item wears: a label, tags, or both.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sticker {
    pub label: Option<Label>,
    /// In the order they were given, each once.
    pub tags: Vec<Tag>,
}

impl Sticker {
    pub fn is_empty(&self) -> bool {
        self.label.is_none() && self.tags.is_empty()
    }

    pub fn wears(&self, what: &Wears) -> bool {
        match what {
            Wears::Label(label) => self.label == Some(*label),
            Wears::Tag(tag) => self.tags.contains(tag),
        }
    }

    /// Its tags as one text, in the order they were given.
    pub fn tags_text(&self) -> String {
        let tags: Vec<&str> = self.tags.iter().map(Tag::text).collect();
        tags.join(", ")
    }
}

/// One thing that an item can wear.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Wears {
    Label(Label),
    Tag(Tag),
}

/// What tells a file from another that has its place now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Proof {
    /// Its number on the disk.
    pub file: Option<FileId>,
    /// When it was made.
    pub made: Option<SystemTime>,
}

/// An item that has a sticker.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub sticker: Sticker,
    pub dir: bool,
    /// `None` for what got its sticker in this run until a worker has looked at it. Which disk it is on is
    /// not sure for as long ([`Stickers::disk_seen`]).
    pub proof: Option<Proof>,
    /// When it was last changed, as of the look that gave its proof. Of this run alone: no file has it.
    as_of: Option<SystemTime>,
    times: Times,
    /// The keys of the file that this version does not know.
    extra: Map<String, Value>,
}

/// What came about for an item in this run, and when: a job that was under way then tells of it only once it has
/// ended, and what it has done to the place does not count against this. No file has any of it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Times {
    /// The user gave or took something of its sticker, and what that was.
    given: Given,
    /// A worker found that it had come to its place.
    found: Option<SystemTime>,
    /// A worker told what is at its place, which may be another one than before.
    looked: Option<SystemTime>,
}

/// The items of one folder that have a sticker, by their names as the disk lists them: a folder may tell
/// apart two names that its system usually takes for one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Folder {
    /// The way to it from the root of its disk, as it was first spelled.
    way: PathBuf,
    /// Shared one by one, since a clone of a folder can have very many.
    items: HashMap<Arc<OsStr>, Arc<Item>>,
    /// When a worker found, in this run, that all of them had come here with a folder that they are in.
    found: Option<SystemTime>,
    /// The items of the file that this version cannot read.
    unread: Vec<Value>,
    /// The keys of the file that this version does not know.
    extra: Map<String, Value>,
}

/// What lay in the trash with its label or tags, and comes back with them.
#[derive(Clone, Debug, Default, PartialEq)]
struct Trashed {
    /// The way to the folder it was in.
    way: PathBuf,
    name: OsString,
    dir: bool,
    /// When it went, in seconds from 1970.
    at: i64,
    /// Where the trash has it; `None` where the system did not say.
    place: Option<InTrash>,
    /// Its number on the disk, which another item that is at that place by now does not have.
    file: Option<FileId>,
    /// Its place kept the sticker too, since a file that is the same to the user took it in the same job. Of
    /// this run alone.
    stayed: bool,
    /// What of it wears a sticker, by the way from it: nothing for the item itself.
    items: Vec<(PathBuf, Item)>,
    unread: Vec<Value>,
    extra: Map<String, Value>,
    /// The keys beside it in its line.
    beside: Map<String, Value>,
}

/// One root of one disk.
#[derive(Clone, Debug)]
pub struct Disk {
    /// `None` for one that was not asked yet, or that has none (a server).
    id: Option<String>,
    root: VPath,
    /// What its root is told from others by ([`way_key`]).
    root_key: String,
    /// Whether a file keeps its number on it.
    keeps_ids: bool,
    /// Whether it was seen in this run: what is on another does not show.
    here: bool,
    /// Whether it stands for disks that went before anyone could ask what they are. What was given on them
    /// is kept, and shows on no other.
    lost: bool,
    folders: Folders,
    trashed: Vec<Arc<Trashed>>,
    /// The keys of the file that this version does not know.
    extra: Map<String, Value>,
    /// The lines of the file below it that this version does not know.
    unknown: Vec<Arc<str>>,
}

/// What is done to the label of items.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LabelChange {
    #[default]
    Keep,
    /// They get it; when all of them have it already, it goes.
    Toggle(Label),
    Give(Label),
    TakeOff,
    /// It goes from those that have it. One that has another label keeps that.
    TakeOffThis(Label),
}

/// What is done to the stickers of items.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Change {
    pub label: LabelChange,
    pub add: Vec<Tag>,
    pub drop: Vec<Tag>,
}

/// Items of one folder: their names, and whether each is a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Targets {
    pub folder: VPath,
    pub names: Vec<(OsString, bool)>,
}

/// What became of a change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changed {
    /// So many items wear something else now.
    pub items: usize,
    /// So many stay as they were, since there can be no more items, tags of one item or kinds of tags.
    pub over: usize,
}

/// How many items have each label and each tag, on all disks that are known.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Used {
    items: usize,
    labels: [usize; 7],
    tags: BTreeMap<Tag, usize>,
}

impl Used {
    /// How many items have a label or a tag.
    pub fn items(&self) -> usize {
        self.items
    }

    pub fn label(&self, label: Label) -> usize {
        self.labels[label as usize]
    }

    /// The tags that are used, in the order of their names, and how many items have each.
    pub fn tags(&self) -> impl Iterator<Item = (&Tag, usize)> {
        self.tags.iter().map(|(tag, count)| (tag, *count))
    }
}

/// All labels and tags.
#[derive(Clone, Debug, Default)]
pub struct Stickers {
    serial: u64,
    /// [`Stickers::text_serial`].
    text_serial: u64,
    disks: Vec<Disk>,
    /// The names the user gave the labels.
    names: [Option<Arc<str>>; 7],
    used: Used,
    /// The folders in which something got a sticker that no worker has looked at yet, each by the key of its
    /// whole path ([`way_key`]).
    unasked: BTreeSet<Arc<str>>,
    /// The items by when they were made, once someone asked for that.
    made: OnceLock<Arc<ByMade>>,
    /// What went into archives in this run, and comes back with the undo of that.
    packed: Arc<Vec<Packed>>,
    /// The folders that a job of this run moved into another that was there already.
    merges: Arc<Vec<Merge>>,
    /// What the user did in this run, to be undone.
    past: Past,
    came: Came,
    /// [`Stickers::asked_at`].
    asked: Option<SystemTime>,
    /// What the file says of labels that this version does not know.
    other_names: Map<String, Value>,
    /// The keys of its first line that this version does not know.
    extra: Map<String, Value>,
    /// Its lines before the first disk that this version does not know.
    unknown: Vec<Arc<str>>,
}

/// Another number for each content of a store in this run.
fn next_serial() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// The name of a label that is written as `text`; `None` when nothing is left of it.
fn label_text(text: &str) -> Option<Arc<str>> {
    let text = without_controls(text);
    let text = text.trim();
    (!text.is_empty()).then(|| Arc::from(text))
}

/// Whether `name` can be that of an item in a folder.
fn is_name(name: &OsStr) -> bool {
    let mut parts = Path::new(name).components();
    matches!((parts.next(), parts.next()), (Some(Component::Normal(one)), None) if one == name)
}

/// What is left of `key` below `root`, both by [`way_key`]; `None` when it is not in it.
fn below_root<'a>(key: &'a str, root: &str) -> Option<&'a str> {
    if root.is_empty() {
        return Some(key);
    }
    let rest = key.strip_prefix(root)?;
    if rest.is_empty() {
        return Some(rest);
    }
    rest.strip_prefix('/')
}

impl Used {
    /// The tag as it was first written, when one is used that is the same.
    fn spelled(&self, tag: &Tag) -> Tag {
        let known = self.tags.get_key_value(tag);
        known.map_or(tag, |(known, _)| known).clone()
    }

    /// The tag is written as `tag` from now on, when it is used.
    fn spell(&mut self, tag: &Tag) {
        if let Some(count) = self.tags.remove(tag) {
            self.tags.insert(tag.clone(), count);
        }
    }

    fn add(&mut self, sticker: &Sticker) {
        if sticker.is_empty() {
            return;
        }
        self.items += 1;
        if let Some(label) = sticker.label {
            self.labels[label as usize] += 1;
        }
        for tag in &sticker.tags {
            *self.tags.entry(tag.clone()).or_default() += 1;
        }
    }

    fn take(&mut self, sticker: &Sticker) {
        if sticker.is_empty() {
            return;
        }
        self.items = self.items.saturating_sub(1);
        if let Some(label) = sticker.label {
            let count = &mut self.labels[label as usize];
            *count = count.saturating_sub(1);
        }
        for tag in &sticker.tags {
            if let Some(count) = self.tags.get_mut(tag) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    self.tags.remove(tag);
                }
            }
        }
    }

    /// Whether an item can wear `after` in the place of `before`: what makes nothing more is never
    /// refused, however many there are.
    fn has_room(&self, before: &Sticker, after: &Sticker) -> bool {
        if before.is_empty() && !after.is_empty() && self.items >= MOST_ITEMS {
            return false;
        }
        if after.tags.len() > MOST_TAGS && after.tags.len() > before.tags.len() {
            return false;
        }
        let new = after.tags.iter().filter(|tag| !self.tags.contains_key(tag));
        let gone = before
            .tags
            .iter()
            .filter(|tag| !after.tags.contains(tag) && self.tags.get(tag) == Some(&1));
        let (new, gone) = (new.count(), gone.count());
        new <= gone || self.tags.len() - gone + new <= MOST_KINDS
    }
}

impl Item {
    /// It wears `sticker` from now on; what it wore.
    fn wear(&mut self, sticker: Sticker) -> Sticker {
        // What a later version said in the place of what is said now.
        for (key, said) in [
            ("l", sticker.label.is_some()),
            ("t", !sticker.tags.is_empty()),
        ] {
            if said {
                self.extra.remove(key);
            }
        }
        std::mem::replace(&mut self.sticker, sticker)
    }
}

impl Folder {
    /// The item `name`, when it has a label or a tag.
    pub fn get(&self, name: &OsStr) -> Option<&Item> {
        let item = self.items.get(name).map(|item| &**item);
        item.filter(|item| !item.sticker.is_empty())
    }

    /// The items that have a label or a tag, in no order.
    pub fn items(&self) -> impl Iterator<Item = (&OsStr, &Item)> {
        let items = self.items.iter().map(|(name, item)| (&**name, &**item));
        items.filter(|(_, item)| !item.sticker.is_empty())
    }

    /// Whether there is nothing to keep of it.
    fn is_empty(&self) -> bool {
        self.items.is_empty() && self.unread.is_empty() && self.extra.is_empty()
    }

    /// The item `name` wears `sticker` from now on, which the user gave it at `given`.
    fn put(&mut self, name: &OsStr, dir: bool, sticker: Sticker, given: SystemTime) {
        if !self.items.contains_key(name) {
            self.items.insert(name.into(), Arc::default());
        }
        let Some(item) = self.items.get_mut(name) else {
            return;
        };
        let item = Arc::make_mut(item);
        item.dir = dir;
        let was = item.wear(sticker);
        item.times.given.note(given, was);
        if item.sticker.is_empty() && item.extra.is_empty() {
            self.items.remove(name);
        }
    }
}

impl Disk {
    /// The disk with the root `root`; `None` for a place that is on no disk.
    fn new(id: Option<String>, root: &Path) -> Option<Disk> {
        Some(Disk {
            id,
            root_key: way_key(root),
            root: VPath::local(root).ok()?,
            keeps_ids: false,
            here: false,
            lost: false,
            folders: Folders::default(),
            trashed: Vec::new(),
            extra: Map::new(),
            unknown: Vec::new(),
        })
    }

    /// The one that `folder` is on, as far as its path tells, seen just now; `None` for a folder that is on
    /// no disk.
    fn below(folder: &VPath) -> Option<Disk> {
        let root = folder.as_local()?.ancestors().last()?;
        let mut disk = Disk::new(None, root)?;
        disk.here = true;
        Some(disk)
    }

    /// The items `fresh` of the folder at `path`, which is on it, wear what is said there: their names, and
    /// whether each is a folder. The user gave it to them at `given`.
    fn put(&mut self, path: &Path, fresh: Vec<(&OsStr, bool, Sticker)>, given: SystemTime) {
        let way = self.way_to(path);
        let key = way_key(&way);
        let folder = self.folders.or_insert_with(&key, || Folder {
            way,
            ..Folder::default()
        });
        for (name, dir, sticker) in fresh {
            folder.put(name, dir, sticker, given);
        }
        if folder.is_empty() {
            self.folders.remove(&key);
        }
    }

    /// The way to the folder at `path`, which is on this disk, from its root.
    fn way_to(&self, path: &Path) -> PathBuf {
        let root = self
            .root
            .as_local()
            .map_or(0, |root| root.components().count());
        path.components().skip(root).collect()
    }

    /// Where a folder of it is.
    fn place_of(&self, folder: &Folder) -> Option<VPath> {
        VPath::local(self.root.as_local()?.join(&folder.way)).ok()
    }

    /// What its folder at `way` is told from those of all disks by.
    fn whole_key(&self, way: &str) -> String {
        match (self.root_key.as_str(), way) {
            ("", way) => way.to_owned(),
            (root, "") => root.to_owned(),
            (root, way) => format!("{root}/{way}"),
        }
    }

    /// Whether something is known of it that shows once it is seen in this run. What was given on a lost disk
    /// shows nowhere any more.
    fn waits(&self) -> bool {
        !self.here && !self.lost && !self.folders.is_empty()
    }

    /// Whether something is known of the items in the folder whose whole path has the key `key`.
    fn knows_in(&self, key: &str) -> bool {
        below_root(key, &self.root_key).is_some_and(|way| self.folders.get(way).is_some())
    }

    /// Whether nothing is known of it.
    fn is_empty(&self) -> bool {
        self.folders.is_empty() && self.trashed.is_empty() && self.unknown.is_empty()
    }
}

/// A folder on a disk that was seen.
struct Place {
    /// Which disk of [`Stickers`].
    disk: usize,
    /// Its way from there, by [`way_key`].
    way: String,
}

impl Stickers {
    /// Another number, another content. Clones share all they can.
    pub fn serial(&self) -> u64 {
        self.serial
    }

    /// Another number, another text of the file: which disks are there is no part of it.
    pub(crate) fn text_serial(&self) -> u64 {
        self.text_serial
    }

    /// Whether no item has a label or a tag, but for what is in the trash.
    pub fn is_empty(&self) -> bool {
        self.disks.iter().all(|disk| disk.folders.is_empty())
    }

    /// What the item at `path` wears; `None` for nothing.
    pub fn at(&self, path: &VPath) -> Option<&Sticker> {
        let folder = self.folder(&path.parent()?)?;
        folder.get(path.file_name()?).map(|item| &item.sticker)
    }

    /// The items of the folder at `folder` that have a sticker; `None` when none has.
    pub fn folder(&self, folder: &VPath) -> Option<&Arc<Folder>> {
        let place = self.place(folder)?;
        self.disks[place.disk].folders.get(&place.way)
    }

    /// The items with a sticker in `folder` and in all folders below it, on every disk that was seen and
    /// is there, in no order.
    pub fn below(&self, folder: &VPath) -> impl Iterator<Item = (VPath, &Item)> + use<'_> {
        self.folders_below(folder).flat_map(|(place, folder)| {
            let items = folder.items();
            items.filter_map(move |(name, item)| Some((place.join(name).ok()?, item)))
        })
    }

    /// Of `folder` and all folders below it those in which something has a sticker, with their places, as
    /// [`Stickers::below`] has what is in them.
    pub(crate) fn folders_below(
        &self,
        folder: &VPath,
    ) -> impl Iterator<Item = (VPath, &Arc<Folder>)> + use<'_> {
        let on = self.disks_of(folder).filter(|(_, disk, _)| disk.here);
        on.flat_map(move |(at, disk, way)| {
            let folders = disk.folders.below(&way).collect::<Vec<_>>();
            folders
                .into_iter()
                .filter(move |(way, _)| !self.is_covered(at, way))
                .filter_map(move |(_, folder)| Some((disk.place_of(folder)?, folder)))
        })
    }

    /// The disks that `folder` is on or that are in it, each with its number and the way from its root to
    /// the folder: those that were seen, and those that were not.
    fn disks_of(&self, folder: &VPath) -> impl Iterator<Item = (usize, &Disk, String)> + use<'_> {
        let key = folder.as_local().map(way_key);
        self.disks.iter().enumerate().filter_map(move |(at, disk)| {
            let key = key.as_deref()?;
            // The folder is on the disk, or the root of the disk is in the folder.
            let way = match below_root(key, &disk.root_key) {
                Some(way) => way.to_owned(),
                None => below_root(&disk.root_key, key).map(|_| String::new())?,
            };
            Some((at, disk, way))
        })
    }

    /// Whether more than `most` items have a sticker in `folder` and below it. It looks at no more than it
    /// has to for that.
    pub(crate) fn has_more_below(&self, folder: &VPath, most: usize) -> bool {
        let mut left = most;
        let on = self.disks_of(folder).filter(|(_, disk, _)| disk.here);
        for (_, disk, way) in on {
            for (_, folder) in disk.folders.below(&way) {
                match left.checked_sub(folder.items.len()) {
                    Some(rest) => left = rest,
                    None => return true,
                }
            }
        }
        false
    }

    /// How many disks were not seen in this run from which something is known in the folder at `folder`: when
    /// one of them is seen, more may show there.
    pub(crate) fn unseen(&self, folder: &VPath) -> usize {
        self.unseen_in(folder.as_local())
    }

    /// [`Stickers::unseen`] for the folders that `items` are in.
    pub(crate) fn unseen_of<'a>(&self, items: impl IntoIterator<Item = &'a VPath>) -> usize {
        let folders = items
            .into_iter()
            .filter_map(|item| item.as_local()?.parent());
        self.unseen_in(folders)
    }

    /// It looks at no more of `folders` than it has to: most of the time no disk waits to be seen.
    fn unseen_in<'a>(&self, folders: impl IntoIterator<Item = &'a Path>) -> usize {
        let mut waiting: Vec<&Disk> = self.disks.iter().filter(|disk| disk.waits()).collect();
        let all = waiting.len();
        let mut folders = folders.into_iter();
        // Items that were put in together are in one folder mostly.
        let mut last = None;
        while !waiting.is_empty()
            && let Some(folder) = folders.next()
        {
            if last.replace(folder.as_os_str()) != Some(folder.as_os_str()) {
                let key = way_key(folder);
                waiting.retain(|disk| !disk.knows_in(&key));
            }
        }
        all - waiting.len()
    }

    /// [`Stickers::unseen`] for the folder at `folder` and all below it.
    pub(crate) fn unseen_below(&self, folder: &VPath) -> usize {
        let on = self.disks_of(folder).filter(|(_, disk, _)| disk.waits());
        on.filter(|(_, disk, way)| disk.folders.below(way).next().is_some())
            .count()
    }

    /// The items that wear `what`: those on the disks that were seen first, then those that are known from
    /// other disks, where no other disk has their places by now.
    pub fn wearing(&self, what: &Wears) -> Vec<Kept> {
        let mut kept = Vec::new();
        // Two disks that were not seen may have had the same places.
        let mut seen = HashSet::new();
        for here in [true, false] {
            for (at, disk) in self.disks.iter().enumerate() {
                if disk.here != here {
                    continue;
                }
                for (way, folder) in disk.folders.sorted() {
                    let mut worn: Vec<_> = folder
                        .items()
                        .filter(|(_, item)| item.sticker.wears(what))
                        .collect();
                    if worn.is_empty() || self.is_covered(at, way) {
                        continue;
                    }
                    worn.sort_unstable_by_key(|(name, _)| *name);
                    let Some(place) = disk.place_of(folder) else {
                        continue;
                    };
                    let worn = worn.into_iter().filter_map(|(name, item)| {
                        let path = place.join(name).ok()?;
                        Some(Kept {
                            path,
                            dir: item.dir,
                        })
                    });
                    kept.extend(worn.filter(|kept| here || seen.insert(kept.path.clone())));
                }
            }
        }
        kept
    }

    /// How many items have each label and each tag.
    pub fn used(&self) -> Used {
        self.used.clone()
    }

    /// Does `change` to the items `targets`. An item that there is no room for stays as it is, whole.
    pub fn change(&mut self, targets: &[Targets], change: &Change) -> Changed {
        self.change_and_note(targets, change, &mut Vec::new())
    }

    /// [`Stickers::change`], with what each item wore before and wears now in `was`.
    fn change_and_note(
        &mut self,
        targets: &[Targets],
        change: &Change,
        was: &mut Vec<Was>,
    ) -> Changed {
        let label = match change.label {
            LabelChange::Toggle(label) if self.all_have(targets, label) => LabelChange::TakeOff,
            LabelChange::Toggle(label) => LabelChange::Give(label),
            other => other,
        };
        let mut all = Changed::default();
        for one in targets {
            let changed = self.change_in(one, label, change, was);
            all.items += changed.items;
            all.over += changed.over;
        }
        if all.items > 0 {
            self.changed();
        }
        all
    }

    /// What is done from now on was asked for at `asked`, when it had to wait; `None` for what is done at once.
    pub(crate) fn asked_at(&mut self, asked: Option<SystemTime>) {
        self.asked = asked;
    }

    fn now(&self) -> SystemTime {
        self.asked.unwrap_or_else(SystemTime::now)
    }

    /// Notes that the content is another one now.
    fn changed(&mut self) {
        self.serial = next_serial();
        self.text_serial = self.serial;
        self.made = OnceLock::new();
    }

    /// The places that got what they wear with the files that came there.
    pub(crate) fn came(&self) -> &Came {
        &self.came
    }

    /// The name the user gave `label`; `None` for that of its color.
    pub fn label_name(&self, label: Label) -> Option<&str> {
        self.names[label as usize].as_deref()
    }

    /// The names the user gave the labels, in the order of [`Label::ALL`].
    pub(crate) fn label_names(&self) -> &[Option<Arc<str>>; 7] {
        &self.names
    }

    /// Gives the labels, in the order of [`Label::ALL`], the names `names`: an empty one is that of the
    /// color.
    pub fn name_labels(&mut self, names: [Option<String>; 7]) {
        let names = names.map(|name| label_text(&name?));
        if names != self.names {
            self.names = names;
            self.changed();
        }
    }

    /// Gives those labels of `names` that name, and leaves the others what they are called.
    pub(crate) fn rename_labels(&mut self, names: Vec<(Label, Option<String>)>) {
        let mut all = self
            .names
            .clone()
            .map(|name| name.map(|name| name.to_string()));
        for (label, name) in names {
            all[label as usize] = name;
        }
        self.name_labels(all);
    }

    /// Whether there are items, in the trash or not.
    fn has_items(&self) -> bool {
        let mut disks = self.disks.iter();
        disks.any(|disk| !disk.folders.is_empty() || !disk.trashed.is_empty())
    }

    /// Where `folder` is among the disks that were seen: on the one whose root is nearest.
    fn place(&self, folder: &VPath) -> Option<Place> {
        self.place_by(&way_key(folder.as_local()?))
    }

    /// [`Stickers::place`] of the folder whose whole path has the key `key`.
    fn place_by(&self, key: &str) -> Option<Place> {
        let on = self.disks.iter().enumerate().filter(|(_, disk)| disk.here);
        let on = on.filter_map(|(at, disk)| Some((at, below_root(key, &disk.root_key)?)));
        let (disk, way) = on.min_by_key(|(_, way)| way.len())?;
        let way = way.to_owned();
        Some(Place { disk, way })
    }

    /// Whether another disk has the places of the folder at `way` of disk `at`, as far as this run has
    /// seen: one that is mounted in it, or another one in its place.
    fn is_covered(&self, at: usize, way: &str) -> bool {
        // By far the most have one.
        if self.disks.len() == 1 {
            return false;
        }
        let disk = &self.disks[at];
        let key = disk.whole_key(way);
        self.disks.iter().enumerate().any(|(number, other)| {
            let nearer = match other.root_key.len().cmp(&disk.root_key.len()) {
                std::cmp::Ordering::Less => false,
                std::cmp::Ordering::Equal => !disk.here || number < at,
                std::cmp::Ordering::Greater => true,
            };
            number != at && other.here && nearer && below_root(&key, &other.root_key).is_some()
        })
    }

    fn all_have(&self, targets: &[Targets], label: Label) -> bool {
        targets.iter().all(|one| {
            let folder = self.folder(&one.folder);
            one.names.iter().all(|(name, _)| {
                let item = folder.and_then(|folder| folder.get(name));
                item.is_some_and(|item| item.sticker.label == Some(label))
            })
        })
    }

    /// [`Stickers::change_and_note`] for the items of one folder, with what is done to their label.
    fn change_in(
        &mut self,
        targets: &Targets,
        label: LabelChange,
        change: &Change,
        was: &mut Vec<Was>,
    ) -> Changed {
        let place = self.place(&targets.folder);
        // A disk that was not seen is one of its own until it has been asked what it is.
        let (Some(path), Some(new)) = (targets.folder.as_local(), Disk::below(&targets.folder))
        else {
            return Changed::default();
        };
        let folder = place
            .as_ref()
            .and_then(|place| self.disks[place.disk].folders.get(&place.way));
        let nothing = Sticker::default();
        let mut done = Changed::default();
        let mut fresh = Vec::new();
        let mut seen = HashSet::new();
        for (name, dir) in &targets.names {
            if !is_name(name) || !seen.insert(name) {
                continue;
            }
            let item = folder.and_then(|folder| folder.items.get(name.as_os_str()));
            let before = item.map_or(&nothing, |item| &item.sticker);
            let after = changed(before, label, change, &self.used);
            if after == *before {
                continue;
            }
            if !self.used.has_room(before, &after) {
                done.over += 1;
                continue;
            }
            // Counted at once: the next one finds as much room as this one leaves.
            self.used.take(before);
            self.used.add(&after);
            if let Ok(path) = targets.folder.join(name) {
                was.push(Was {
                    path,
                    dir: *dir,
                    before: before.clone(),
                    after: after.clone(),
                    apart: None,
                });
            }
            fresh.push((name.as_os_str(), *dir, after));
        }
        if fresh.is_empty() {
            return done;
        }
        done.items = fresh.len();
        let at = place.map_or(self.disks.len(), |place| place.disk);
        if at == self.disks.len() {
            self.disks.push(new);
        }
        let now = self.now();
        self.disks[at].put(path, fresh, now);
        self.unasked.insert(way_key(path).into());
        done
    }
}

/// What an item that wears `before` wears after `change`, with what is done to its label in `label`; a tag
/// is spelled as it is `used`.
fn changed(before: &Sticker, label: LabelChange, change: &Change, used: &Used) -> Sticker {
    let mut tags: Vec<Tag> = before
        .tags
        .iter()
        .filter(|tag| !change.drop.contains(tag))
        .cloned()
        .collect();
    for tag in &change.add {
        if !tags.contains(tag) {
            tags.push(used.spelled(tag));
        }
    }
    let label = match label {
        LabelChange::Keep => before.label,
        LabelChange::Give(label) | LabelChange::Toggle(label) => Some(label),
        LabelChange::TakeOff => None,
        LabelChange::TakeOffThis(label) => before.label.filter(|had| *had != label),
    };
    Sticker { label, tags }
}
