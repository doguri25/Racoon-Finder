//! The items below one top folder ([`Store`]): their names, kinds, sizes and days, in columns.
//!
//! An item is a number, its place in the columns. Each takes 26 bytes besides its name: where the name is,
//! the folder, the next item of that folder, the size, when it was changed and made (four bytes each) and
//! what else it is (two). In place of its size a folder has the first of its items. The columns are cut into
//! blocks of 65,536 items, so that one more item never has to move all the others, and a search looks at a
//! part at a time.
//!
//! Nothing is taken out in between. An item that goes is marked, and everything below it goes with that;
//! one that gets another name is marked too and written anew at the end, and what is below follows it. When
//! there is too much of that, a new store without it is made ([`Store::packed`]).

mod packing;

use std::borrow::Cow;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{fmt, iter, vec};

use rf_core::{Attributes, Cloud, EntryKind};

use crate::above::{Above, GONE};
use crate::names::{Kept, Name, Names, grow, place, written};

/// How many items a block has.
pub(crate) const BLOCK: usize = 1 << 16;

/// No item.
pub(crate) const NONE: u32 = u32::MAX;

/// The top folder itself.
const TOP: u32 = 0;

/// What an item is, in two bytes. One that is neither of the first two is a file.
pub(crate) const FOLDER: u16 = 1;
pub(crate) const LINK: u16 = 1 << 1;
pub(crate) const HIDDEN: u16 = 1 << 2;
/// Its content is with a cloud drive's server alone.
pub(crate) const AWAY: u16 = 1 << 3;
/// It is gone, and everything below it.
pub(crate) const REMOVED: u16 = 1 << 4;
/// It is the top folder, which is no item to be found.
pub(crate) const IS_TOP: u16 = 1 << 5;
/// Its name is written otherwise than it is folded.
pub(crate) const OWN: u16 = 1 << 6;
/// Its name is not Unicode.
pub(crate) const WILD: u16 = 1 << 7;
/// Its size is in the table of the large ones.
pub(crate) const LARGE: u16 = 1 << 8;

/// What a listing tells of an item, and what is left of a mark when it is told again.
const TOLD: u16 = FOLDER | LINK | HIDDEN | AWAY;

/// What is kept of a file, a folder or a link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub name: OsString,
    pub kind: ItemKind,
    /// The bytes of a file; 0 for the others.
    pub size: u64,
    /// To the second, and only if it is between 1970 and 2106: what is before or after that, a disk says
    /// by mistake.
    pub modified: Option<SystemTime>,
    /// The same of when it was made.
    pub created: Option<SystemTime>,
    pub hidden: bool,
    /// Whether its content is with a cloud drive's server alone.
    pub away: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ItemKind {
    Folder,
    /// A file, and whatever else is no folder and no link.
    File,
    /// A link, wherever it leads: a listing does not tell that.
    Link,
}

impl From<&rf_core::Entry> for Item {
    fn from(entry: &rf_core::Entry) -> Item {
        Item {
            name: entry.name.clone(),
            kind: match entry.kind {
                EntryKind::Dir => ItemKind::Folder,
                EntryKind::Symlink => ItemKind::Link,
                EntryKind::File | EntryKind::Other => ItemKind::File,
            },
            size: entry.size,
            modified: entry.modified,
            created: entry.created,
            hidden: entry.attributes.contains(Attributes::HIDDEN),
            away: entry.attributes.contains(Attributes::OFFLINE)
                || entry.cloud == Some(Cloud::Online),
        }
    }
}

/// An item of a [`Store`]. It holds until the store is packed or read anew.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ItemId(pub(crate) u32);

/// The values of an item, as they are kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Facts {
    pub(crate) flags: u16,
    size: u64,
    modified: u32,
    created: u32,
}

/// An item as it is to be written.
#[derive(Debug)]
pub(crate) struct New {
    name: Name,
    facts: Facts,
}

impl New {
    pub(crate) fn of(item: Item) -> New {
        let (kind, size) = match item.kind {
            ItemKind::Folder => (FOLDER, 0),
            ItemKind::File => (0, item.size),
            ItemKind::Link => (LINK, 0),
        };
        let mark = |is: bool, mark: u16| if is { mark } else { 0 };
        New {
            name: Name::new(item.name),
            facts: Facts {
                flags: kind | mark(item.hidden, HIDDEN) | mark(item.away, AWAY),
                size,
                modified: seconds(item.modified),
                created: seconds(item.created),
            },
        }
    }
}

/// A time as the seconds since 1970; 0 for one that is not known, or not between 1970 and 2106.
fn seconds(time: Option<SystemTime>) -> u32 {
    time.and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .and_then(|since| u32::try_from(since.as_secs()).ok())
        .unwrap_or(0)
}

fn time_of(seconds: u32) -> Option<SystemTime> {
    (seconds != 0).then(|| UNIX_EPOCH + Duration::from_secs(seconds.into()))
}

/// The columns of 65,536 items.
#[derive(Debug, Default)]
pub(crate) struct Block {
    pub(crate) names: Names,
    pub(crate) parent: Vec<u32>,
    /// The next item of the same folder.
    next: Vec<u32>,
    /// The bytes of a file below 4 GiB, the first item of a folder.
    pub(crate) size: Vec<u32>,
    pub(crate) modified: Vec<u32>,
    pub(crate) created: Vec<u32>,
    pub(crate) flags: Vec<u16>,
    /// The sizes that do not fit there, in the order of the items.
    pub(crate) large: Vec<(u16, u64)>,
}

impl Block {
    /// Adds an item below `parent`. `next` is the one that comes after it in its folder.
    fn push(&mut self, (folded, own): Kept<'_>, facts: Facts, parent: u32, next: u32) {
        let at = self.names.len();
        self.names.push(folded, own.map(|(own, _)| own));
        for (column, value) in [
            (&mut self.parent, parent),
            (&mut self.next, next),
            (&mut self.size, NONE),
            (&mut self.modified, 0),
            (&mut self.created, 0),
        ] {
            grow(column, 1);
            column.push(value);
        }
        let spelled = own.map_or(0, |(_, wild)| if wild { OWN | WILD } else { OWN });
        grow(&mut self.flags, 1);
        self.flags.push(spelled | facts.flags);
        self.set(at, facts);
        if self.names.len() == BLOCK {
            self.shrink();
        }
    }

    /// Writes the values of the item `at`. What kind of item it is does not change.
    fn set(&mut self, at: usize, facts: Facts) {
        let kept = self.flags[at] & !(TOLD | LARGE);
        self.flags[at] = kept | facts.flags;
        self.modified[at] = facts.modified;
        self.created[at] = facts.created;
        if facts.flags & FOLDER != 0 {
            return;
        }
        let entry = self.large.binary_search_by_key(&place(at), |(of, _)| *of);
        match (u32::try_from(facts.size), entry) {
            (Ok(size), _) => self.size[at] = size,
            (Err(_), Ok(found)) => self.large[found].1 = facts.size,
            (Err(_), Err(before)) => self.large.insert(before, (place(at), facts.size)),
        }
        if facts.size > u32::MAX.into() {
            self.flags[at] |= LARGE;
        }
    }

    /// The bytes of the item `at`, 0 for a folder.
    pub(crate) fn size_of(&self, at: usize) -> u64 {
        let flags = self.flags[at];
        if flags & FOLDER != 0 {
            0
        } else if flags & LARGE != 0 {
            self.large
                .binary_search_by_key(&place(at), |(of, _)| *of)
                .map_or(0, |found| self.large[found].1)
        } else {
            self.size[at].into()
        }
    }

    fn facts(&self, at: usize) -> Facts {
        Facts {
            flags: self.flags[at] & TOLD,
            size: self.size_of(at),
            modified: self.modified[at],
            created: self.created[at],
        }
    }

    fn kept(&self, at: usize) -> Kept<'_> {
        let own = if self.flags[at] & OWN != 0 {
            self.names.own(at)
        } else {
            None
        };
        let wild = self.flags[at] & WILD != 0;
        (self.names.folded(at), own.map(|own| (own, wild)))
    }

    /// The name of the item `at` as it is written.
    pub(crate) fn name(&self, at: usize) -> Cow<'_, OsStr> {
        match self.kept(at) {
            (_, Some((own, wild))) => written(own, wild),
            (folded, None) => written(folded, false),
        }
    }

    /// Adds what is not read from a disk to what is, the columns of `count` items, and tells whether they
    /// are as they should be. Which item comes next in a folder it does not know ([`Store::of_blocks`]).
    pub(crate) fn make_whole(&mut self, count: usize) -> bool {
        self.next = vec![NONE; count];
        for (size, flags) in self.size.iter_mut().zip(&self.flags) {
            if flags & FOLDER != 0 {
                *size = NONE;
            }
        }
        let known = TOLD | OWN | WILD | LARGE | IS_TOP;
        self.flags.iter().all(|flags| flags & !known == 0)
            && self.large.is_sorted_by(|(one, _), (next, _)| one < next)
            && self.names.make_whole(count)
    }

    pub(crate) fn len(&self) -> usize {
        self.names.len()
    }

    fn bytes(&self) -> usize {
        let columns = [
            &self.parent,
            &self.next,
            &self.size,
            &self.modified,
            &self.created,
        ];
        self.names.bytes()
            + 4 * columns.map(Vec::capacity).iter().sum::<usize>()
            + 2 * self.flags.capacity()
            + size_of::<(u16, u64)>() * self.large.capacity()
    }

    fn shrink(&mut self) {
        self.names.shrink();
        for column in [
            &mut self.parent,
            &mut self.next,
            &mut self.size,
            &mut self.modified,
            &mut self.created,
        ] {
            column.shrink_to_fit();
        }
        self.flags.shrink_to_fit();
        self.large.shrink_to_fit();
    }
}

/// The items below one top folder, known by their [`ItemId`]s.
///
/// An id of an item that is gone, or of a folder that is none, does no harm: what is asked of it is not
/// there, and nothing is put in it.
pub struct Store {
    root: PathBuf,
    blocks: Vec<Block>,
    /// How many were ever written, the top folder and the removed among them.
    written: u32,
    /// How many were marked as removed.
    removed: u32,
}

impl fmt::Debug for Store {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Store")
            .field("written", &self.written)
            .field("removed", &self.removed)
            .finish_non_exhaustive()
    }
}

/// What a folder has of a name ([`Store::named`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Named {
    /// An item whose name is written just so.
    Just(ItemId),
    /// Only one whose name folds alike.
    Alike,
    Nothing,
}

/// How the items of a folder differ from what it is to hold ([`Store::compare`]).
pub(crate) struct Changes {
    gone: vec::IntoIter<u32>,
    other: vec::IntoIter<(u32, Facts)>,
    new: vec::IntoIter<New>,
}

impl Store {
    /// The items below `root`: none yet.
    pub fn new(root: PathBuf) -> Store {
        let mut store = Store {
            root,
            blocks: Vec::new(),
            written: 0,
            removed: 0,
        };
        let top = Facts {
            flags: FOLDER | IS_TOP,
            size: 0,
            modified: 0,
            created: 0,
        };
        store.write((&[], None), top, TOP, NONE);
        store
    }

    /// The top folder.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// How many items there are, without those that are gone. Once any is, they are counted for it: that
    /// takes a few milliseconds for a million.
    pub fn len(&self) -> usize {
        if self.removed == 0 {
            return self.written();
        }
        let above = Above::new(self, &[]);
        self.ids().filter(|id| self.is_there(&above, *id)).count() - 1
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The memory it takes, in bytes.
    pub fn bytes(&self) -> usize {
        self.blocks.iter().map(Block::bytes).sum::<usize>()
            + size_of::<Block>() * self.blocks.capacity()
    }

    /// The top folder as the folder of the items right below it.
    pub fn root_id(&self) -> ItemId {
        ItemId(TOP)
    }

    /// The item at `path`. An item whose name is written just so comes before one that only folds alike.
    pub fn find(&self, path: &Path) -> Option<ItemId> {
        let mut at = TOP;
        for name in self.below_root(path)? {
            at = self.child(at, &Name::new(name?.to_owned()))?;
        }
        Some(ItemId(at))
    }

    /// The lowest folder on the way to `path`, or `path` itself, that is known. The top folder at least.
    pub fn nearest(&self, path: &Path) -> ItemId {
        let mut at = TOP;
        for name in self.below_root(path).into_iter().flatten() {
            let child = name.and_then(|name| self.child(at, &Name::new(name.to_owned())));
            match child.filter(|child| self.flags(*child) & FOLDER != 0) {
                Some(folder) => at = folder,
                None => break,
            }
        }
        ItemId(at)
    }

    /// What `folder` has of `name`.
    pub(crate) fn named(&self, folder: ItemId, name: &OsStr) -> Named {
        let name = Name::new(name.to_owned());
        let child = self
            .living_folder(folder)
            .and_then(|folder| self.child(folder, &name));
        match child {
            Some(child) if self.kept(child) == name.kept() => Named::Just(ItemId(child)),
            Some(_) => Named::Alike,
            None => Named::Nothing,
        }
    }

    /// The folders right in `folder`, in the order in which they were written, and of each whether its
    /// content is with a cloud alone.
    pub(crate) fn folders_in(&self, folder: ItemId) -> Vec<(ItemId, bool)> {
        let folders = self.living_folder(folder).into_iter();
        let mut folders: Vec<(ItemId, bool)> = folders
            .flat_map(|folder| self.children(folder))
            .map(|child| (ItemId(child), self.flags(child)))
            .filter(|(_, flags)| flags & FOLDER != 0)
            .map(|(child, flags)| (child, flags & AWAY != 0))
            .collect();
        folders.sort_unstable_by_key(|(id, _)| id.0);
        folders
    }

    /// Whether the item is there; the top folder is.
    pub(crate) fn has(&self, id: ItemId) -> bool {
        self.lives(id.0)
    }

    /// The folders in which something was changed since `time`, by what the items say of themselves. It
    /// looks at all of them.
    pub(crate) fn folders_changed_since(&self, time: SystemTime) -> Vec<ItemId> {
        let since = seconds(Some(time));
        let mut is_one = vec![false; self.written as usize];
        for id in self.ids() {
            let (block, at) = self.place(id);
            if block.modified[at] < since || block.flags[at] & REMOVED != 0 {
                continue;
            }
            // The day of a folder is that of the last item that came or went there.
            let is_folder = block.flags[at] & FOLDER != 0;
            let one = if is_folder { id } else { block.parent[at] };
            is_one[one as usize] = true;
        }
        self.ids()
            .filter(|id| is_one[*id as usize] && self.lives(*id))
            .map(ItemId)
            .collect()
    }

    /// The folder that the item is in.
    pub(crate) fn folder_of(&self, id: ItemId) -> ItemId {
        ItemId(if id.0 < self.written {
            self.parent(id.0)
        } else {
            TOP
        })
    }

    /// How many items were written and how many removed: as long as both stay, so do the items.
    pub(crate) fn stamp(&self) -> (u32, u32) {
        (self.written, self.removed)
    }

    /// The names that lead from the top folder to `path`; `None` in place of one that is none. `None` if
    /// `path` is not below the top folder.
    fn below_root<'a>(
        &self,
        path: &'a Path,
    ) -> Option<impl Iterator<Item = Option<&'a OsStr>> + use<'a>> {
        let mut parts = path.components();
        for root in self.root.components() {
            let (root, part) = (root.as_os_str(), parts.next()?.as_os_str());
            // A drive may be written in a small letter, and a path by another program.
            let folds = |part: &OsStr| Name::new(part.to_owned()).folded;
            if root != part && folds(root) != folds(part) {
                return None;
            }
        }
        Some(parts.map(|part| match part {
            Component::Normal(name) => Some(name),
            _ => None,
        }))
    }

    /// Where the item is. A path is told for one that is gone too: the one it had.
    pub fn path_of(&self, id: ItemId) -> PathBuf {
        let mut names = Vec::new();
        let mut at = id.0;
        while at != TOP && at < self.written {
            names.push(self.name(at));
            at = self.parent(at);
        }
        let length: usize = names.iter().map(|name| name.len() + 1).sum();
        let root = self.root.as_os_str();
        let mut path = OsString::with_capacity(root.len() + 1 + length);
        path.push(root);
        // Put together by hand: a name that looks like the beginning of a path would take the place of it.
        let mut ends = root.to_string_lossy().ends_with(std::path::is_separator);
        for name in names.iter().rev() {
            if !ends {
                path.push(std::path::MAIN_SEPARATOR_STR);
            }
            ends = false;
            path.push(name);
        }
        path.into()
    }

    /// The item, unless it is gone. The top folder is none.
    pub fn item(&self, id: ItemId) -> Option<Item> {
        if id.0 == TOP || !self.lives(id.0) {
            return None;
        }
        let (block, at) = self.place(id.0);
        let flags = block.flags[at];
        Some(Item {
            name: block.name(at).into_owned(),
            kind: if flags & FOLDER != 0 {
                ItemKind::Folder
            } else if flags & LINK != 0 {
                ItemKind::Link
            } else {
                ItemKind::File
            },
            size: block.size_of(at),
            modified: time_of(block.modified[at]),
            created: time_of(block.created[at]),
            hidden: flags & HIDDEN != 0,
            away: flags & AWAY != 0,
        })
    }

    /// Makes `folder` hold just `items`, and tells which folders among them are new to it. A subfolder that
    /// stays keeps what is below it.
    pub fn set_folder(&mut self, folder: ItemId, items: Vec<Item>) -> Vec<ItemId> {
        let items = items.into_iter().map(New::of).collect();
        let mut folders = Vec::new();
        if let Some(mut changes) = self.compare(folder, items) {
            self.apply(folder, &mut changes, usize::MAX, &mut folders);
        }
        folders
    }

    /// What is to be changed for `folder` to hold just `items`. `None` if it is no folder, or gone.
    pub(crate) fn compare(&self, folder: ItemId, items: Vec<New>) -> Option<Changes> {
        let folder = self.living_folder(folder)?;
        // Of two items of one name, which no folder has, the last is taken.
        let mut places: HashMap<Kept<'_>, usize> = HashMap::with_capacity(items.len());
        for (at, item) in items.iter().enumerate() {
            places.insert(item.name.kept(), at);
        }
        let mut is_new = vec![false; items.len()];
        for at in places.values() {
            is_new[*at] = true;
        }
        let (mut gone, mut other) = (Vec::new(), Vec::new());
        for child in self.children(folder) {
            let facts = self.facts(child);
            let stays = places
                .get(&self.kept(child))
                .filter(|at| same_kind(items[**at].facts, facts));
            let Some(at) = stays else {
                gone.push(child);
                continue;
            };
            is_new[*at] = false;
            if items[*at].facts != facts {
                other.push((child, items[*at].facts));
            }
        }
        let mut is_new = is_new.into_iter();
        let new: Vec<New> = items
            .into_iter()
            .filter(|_| is_new.next().unwrap_or(false))
            .collect();
        Some(Changes {
            gone: gone.into_iter(),
            other: other.into_iter(),
            new: new.into_iter(),
        })
    }

    /// Makes up to `most` of `changes`, and adds the new subfolders to `folders`. Whether there are more.
    pub(crate) fn apply(
        &mut self,
        folder: ItemId,
        changes: &mut Changes,
        most: usize,
        folders: &mut Vec<ItemId>,
    ) -> bool {
        let Some(folder) = self.living_folder(folder) else {
            return false;
        };
        let mut left = most;
        for gone in changes.gone.by_ref().take(left) {
            self.mark_removed(gone);
            left -= 1;
        }
        for (child, facts) in changes.other.by_ref().take(left) {
            let (block, at) = self.place_mut(child);
            block.set(at, facts);
            left -= 1;
        }
        for new in changes.new.by_ref().take(left) {
            let is_folder = new.facts.flags & FOLDER != 0;
            if let Some(id) = self.append(folder, &new)
                && is_folder
            {
                folders.push(ItemId(id));
            }
        }
        changes.gone.len() + changes.other.len() + changes.new.len() > 0
    }

    /// Puts `item` in `folder`, or writes its values anew if it is there: a folder keeps what is below it
    /// then. `None` if `folder` is no folder, or gone.
    pub fn put(&mut self, folder: ItemId, item: Item) -> Option<ItemId> {
        let folder = self.living_folder(folder)?;
        let new = New::of(item);
        if let Some(there) = self.exact_child(folder, &new.name) {
            if same_kind(self.facts(there), new.facts) {
                let (block, at) = self.place_mut(there);
                block.set(at, new.facts);
                return Some(ItemId(there));
            }
            self.mark_removed(there);
        }
        self.append(folder, &new).map(ItemId)
    }

    /// Takes the item out, with all below it. The top folder stays.
    pub fn remove(&mut self, id: ItemId) {
        if id.0 != TOP && self.lives(id.0) {
            self.mark_removed(id.0);
        }
    }

    /// Gives the item another name, in `folder`, and takes what is below it along. An item that has that
    /// name there already goes. What is below keeps its ids, the item itself gets a new one. `None` if one
    /// of the two is gone, or if `folder` is the item itself or below it.
    pub fn rename(&mut self, id: ItemId, folder: ItemId, name: &OsStr) -> Option<ItemId> {
        let (old, folder) = (id.0, self.living_folder(folder)?);
        if old == TOP || !self.lives(old) || self.way_up(folder).any(|above| above == old) {
            return None;
        }
        let name = Name::new(name.to_owned());
        if let Some(there) = self.exact_child(folder, &name) {
            if there == old {
                return Some(id);
            }
            self.mark_removed(there);
        }
        let facts = self.facts(old);
        let new = self.append(folder, &New { name, facts })?;
        if facts.flags & FOLDER != 0 {
            let (block, at) = self.place_mut(old);
            let first = std::mem::replace(&mut block.size[at], NONE);
            let (block, at) = self.place_mut(new);
            block.size[at] = first;
            let mut child = first;
            while child != NONE {
                let (block, at) = self.place_mut(child);
                block.parent[at] = new;
                child = block.next[at];
            }
        }
        self.mark_removed(old);
        Some(ItemId(new))
    }

    /// Whether over a quarter of what was written is gone. It counts them, as [`Store::len`] does.
    pub fn wants_packing(&self) -> bool {
        if self.removed == 0 {
            return false;
        }
        (self.written() - self.len()) * 4 > self.written()
    }

    /// The same without what is gone, with new ids.
    #[must_use]
    pub fn packed(&self) -> Store {
        self.packed_anew().0
    }

    /// How many items were written, those that are gone among them.
    pub(crate) fn written(&self) -> usize {
        self.written as usize - 1
    }

    pub(crate) fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    /// The numbers of all that were written, the top folder first.
    fn ids(&self) -> impl Iterator<Item = u32> + use<> {
        0..self.written
    }

    fn place(&self, id: u32) -> (&Block, usize) {
        let at = id as usize;
        (&self.blocks[at / BLOCK], at % BLOCK)
    }

    fn place_mut(&mut self, id: u32) -> (&mut Block, usize) {
        let at = id as usize;
        (&mut self.blocks[at / BLOCK], at % BLOCK)
    }

    pub(crate) fn flags(&self, id: u32) -> u16 {
        let (block, at) = self.place(id);
        block.flags[at]
    }

    /// The folder of an item; the top folder is its own.
    pub(crate) fn parent(&self, id: u32) -> u32 {
        let (block, at) = self.place(id);
        block.parent[at]
    }

    pub(crate) fn folded(&self, id: u32) -> &[u8] {
        let (block, at) = self.place(id);
        block.names.folded(at)
    }

    /// The names on the way down to a folder, folded, each with a 0 behind it: what is in a folder comes
    /// behind it when they are compared, and before the next one.
    pub(crate) fn folded_path(&self, folder: u32) -> Vec<u8> {
        let way: Vec<u32> = self.way_up(folder).collect();
        let mut path = Vec::new();
        for at in way.iter().rev() {
            path.extend_from_slice(self.folded(*at));
            path.push(0);
        }
        path
    }

    fn name(&self, id: u32) -> Cow<'_, OsStr> {
        let (block, at) = self.place(id);
        block.name(at)
    }

    fn facts(&self, id: u32) -> Facts {
        let (block, at) = self.place(id);
        block.facts(at)
    }

    /// An item and the folders above it, without the top folder.
    fn way_up(&self, id: u32) -> impl Iterator<Item = u32> {
        let mut at = id;
        iter::from_fn(move || {
            let here = (at != TOP).then_some(at)?;
            at = self.parent(here);
            Some(here)
        })
    }

    /// Whether the item is there, and every folder above it.
    pub(crate) fn lives(&self, id: u32) -> bool {
        id < self.written && self.way_up(id).all(|at| self.flags(at) & REMOVED == 0)
    }

    fn living_folder(&self, id: ItemId) -> Option<u32> {
        (self.lives(id.0) && self.flags(id.0) & FOLDER != 0).then_some(id.0)
    }

    /// [`Store::lives`] for many: `above` has what was found out of the folders.
    fn is_there(&self, above: &Above<'_>, id: u32) -> bool {
        self.flags(id) & REMOVED == 0 && above.of(self, self.parent(id)) & GONE == 0
    }

    /// The items of a folder that were not removed.
    fn children(&self, folder: u32) -> impl Iterator<Item = u32> {
        let (block, at) = self.place(folder);
        let mut next = block.size[at];
        iter::from_fn(move || {
            while next != NONE {
                let (block, at) = self.place(next);
                let here = std::mem::replace(&mut next, block.next[at]);
                if block.flags[at] & REMOVED == 0 {
                    return Some(here);
                }
            }
            None
        })
    }

    /// The item of `folder` with that name, or else the one whose name folds alike.
    fn child(&self, folder: u32, name: &Name) -> Option<u32> {
        if self.flags(folder) & FOLDER == 0 {
            return None;
        }
        let mut alike = None;
        for child in self.children(folder) {
            // Most of them are of another length, which is seen without the name.
            if self.folded(child) != name.folded.as_bytes() {
                continue;
            }
            if self.kept(child) == name.kept() {
                return Some(child);
            }
            alike = alike.or(Some(child));
        }
        alike
    }

    /// The item of `folder` with just that name. The removed ones that it passes are let out of the list of
    /// the folder: where files come and go for weeks there would be more and more of them.
    fn exact_child(&mut self, folder: u32, name: &Name) -> Option<u32> {
        let mut before = None;
        let (block, at) = self.place(folder);
        let mut next = block.size[at];
        while next != NONE {
            let here = next;
            let (block, at) = self.place(here);
            next = block.next[at];
            if block.flags[at] & REMOVED != 0 {
                let (from, is_next) = before.map_or((folder, false), |before| (before, true));
                let (block, at) = self.place_mut(from);
                let link = if is_next {
                    &mut block.next
                } else {
                    &mut block.size
                };
                link[at] = next;
                continue;
            }
            if block.names.folded(at) == name.folded.as_bytes() && self.kept(here) == name.kept() {
                return Some(here);
            }
            before = Some(here);
        }
        None
    }

    fn kept(&self, id: u32) -> Kept<'_> {
        let (block, at) = self.place(id);
        block.kept(at)
    }

    fn mark_removed(&mut self, id: u32) {
        let (block, at) = self.place_mut(id);
        block.flags[at] |= REMOVED;
        self.removed += 1;
    }

    /// Writes a new item, as the first one of `folder`. `None` once there are as many as can be counted.
    fn append(&mut self, folder: u32, new: &New) -> Option<u32> {
        if self.written == NONE {
            return None;
        }
        let (block, at) = self.place(folder);
        let first = block.size[at];
        let id = self.write(new.name.kept(), new.facts, folder, first);
        let (block, at) = self.place_mut(folder);
        block.size[at] = id;
        Some(id)
    }

    /// Writes an item behind all others.
    fn write(&mut self, name: Kept<'_>, facts: Facts, parent: u32, next: u32) -> u32 {
        let id = self.written;
        if self.blocks.len() * BLOCK == id as usize {
            self.blocks.push(Block::default());
        }
        let (block, _) = self.place_mut(id);
        block.push(name, facts, parent, next);
        self.written += 1;
        id
    }
}

fn same_kind(one: Facts, other: Facts) -> bool {
    (one.flags ^ other.flags) & (FOLDER | LINK) == 0
}
