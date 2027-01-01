//! The table of what the rows of a list wear where one folder's own does not do: for the rows of many
//! folders, and for very many of one.
//!
//! The filter and its menu look up every row of a list on the thread of the window, and with a label on each
//! of 100,000 rows nearly all of that time is waiting for memory: for the name of the item, for the item, for
//! its tags, each somewhere else. Here a row is found by a hash of its name of 128 bits, which no two names
//! share, and what is worn alike is there once: one place is looked at for a row.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::hash::{BuildHasher, BuildHasherDefault, Hasher, RandomState};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rf_core::{Os, VPath};
use rf_vfs::NameFolding;
use xxhash_rust::xxh3::xxh3_128_with_seed;

use crate::collections::{Items, row_name};
use crate::pane::Row;
use crate::path_key::way_key;
use crate::selection::{AT_ONCE, read_ahead};
use crate::stickers::{Folder, Label, Sticker, Stickers, Tag, Wears};

/// What the rows of a list wear, by the whole names of the rows.
pub(super) struct Table {
    /// What each of them wears, in `looks`.
    named: HashMap<u128, u32, BuildHasherDefault<AsItIs>>,
    /// Another one in each table: no names can be made to share a hash.
    seed: u64,
    /// All that is worn, each look once.
    looks: Vec<Sticker>,
    /// The folders it was made of, by what the rows' names have before their own.
    folders: HashMap<OsString, Arc<Folder>>,
    /// Those of the collection, for the rows of one: two can have items of the same folders.
    items: Option<Arc<Items>>,
    folded: Option<Folded>,
}

/// The hash of what is one already.
#[derive(Default)]
struct AsItIs(u64);

impl Hasher for AsItIs {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, hash: &[u8]) {
        if let Some((part, _)) = hash.split_first_chunk() {
            self.0 = u64::from_ne_bytes(*part);
        }
    }
}

/// For a system that takes two spellings of a way for one: how it was spelled when something in it got its
/// label may not be how the disk does.
struct Folded {
    /// The folders by [`way_key`].
    folders: HashMap<String, Arc<Folder>>,
    /// The names of all that wears something, without their folders: most rows have none of them, and nothing
    /// else has to be looked at for those.
    names: HashSet<Arc<OsStr>>,
}

/// A look as two are told apart: also by how their tags are spelled, which the list shows.
type Look<'a> = (Option<Label>, Vec<&'a str>);

/// A table in the making.
struct Maker<'a> {
    table: Table,
    looks: HashMap<Look<'a>, u32>,
}

impl<'a> Maker<'a> {
    fn new() -> Maker<'a> {
        Maker {
            table: Table {
                named: HashMap::default(),
                seed: RandomState::new().hash_one(0),
                looks: Vec::new(),
                folders: HashMap::new(),
                items: None,
                folded: None,
            },
            looks: HashMap::new(),
        }
    }

    /// The row `name` wears `sticker`.
    fn add(&mut self, name: &OsStr, sticker: &'a Sticker) {
        let table = &mut self.table;
        let Ok(next) = u32::try_from(table.looks.len()) else {
            return;
        };
        let tags = sticker.tags.iter().map(Tag::text).collect();
        let look = self.looks.entry((sticker.label, tags));
        let look = *look.or_insert_with(|| {
            table.looks.push(sticker.clone());
            next
        });
        table.named.insert(table.hash(name), look);
    }
}

impl Table {
    /// The items of one folder, whose rows have their names alone.
    pub(super) fn of_folder(folder: &Arc<Folder>) -> Table {
        let mut maker = Maker::new();
        for (name, item) in folder.items() {
            maker.add(name, &item.sticker);
        }
        let mut table = maker.table;
        table.folders.insert(OsString::new(), Arc::clone(folder));
        table
    }

    /// What is below `top`, for rows that are named by their way from there.
    pub(super) fn below(top: &VPath, stickers: &Stickers) -> Table {
        let mut maker = Maker::new();
        let depth = top.as_local().map_or(0, |top| top.components().count());
        let folding = NameFolding::of(Os::CURRENT);
        let mut folded = (folding.ignores_case() || folding.ignores_form()).then(|| Folded {
            folders: HashMap::new(),
            names: HashSet::new(),
        });
        let mut folders = HashMap::new();
        for (place, folder) in stickers.folders_below(top) {
            let Some(place) = place.as_local() else {
                continue;
            };
            let way: PathBuf = place.components().skip(depth).collect();
            for (name, item) in folder.items() {
                maker.add(way.join(name).as_os_str(), &item.sticker);
            }
            if let Some(folded) = &mut folded {
                let names = folder.items().map(|(name, _)| Arc::from(name));
                folded.names.extend(names);
                folded.folders.insert(way_key(&way), Arc::clone(folder));
            }
            folders.insert(way.into_os_string(), Arc::clone(folder));
        }
        let mut table = maker.table;
        (table.folders, table.folded) = (folders, folded);
        table
    }

    /// The items of a collection, for rows that are named by their whole paths.
    pub(super) fn of_items(items: &Arc<Items>, stickers: &Stickers) -> Table {
        let mut maker = Maker::new();
        // A folder is looked up once for all that is of it.
        let mut looked: HashMap<PathBuf, Option<&Arc<Folder>>> = HashMap::new();
        for item in items.list() {
            let Some(path) = item.path.as_local() else {
                continue;
            };
            let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
                continue;
            };
            let folder = if let Some(folder) = looked.get(parent) {
                *folder
            } else {
                let place = VPath::local(parent).ok();
                let folder = place.and_then(|place| stickers.folder(&place));
                looked.insert(parent.to_path_buf(), folder);
                folder
            };
            if let Some(known) = folder.and_then(|folder| folder.get(name)) {
                maker.add(&row_name(&item.path), &known.sticker);
            }
        }
        let mut table = maker.table;
        table.folders = looked
            .into_iter()
            .filter_map(|(way, folder)| Some((way.into_os_string(), Arc::clone(folder?))))
            .collect();
        table.items = Some(Arc::clone(items));
        table
    }

    /// All that wears `what`, for rows that are named by their whole paths, or as those are whose disk is not
    /// there: the worker that lists them may find that of any.
    pub(super) fn of_wearers(what: &Wears, stickers: &Stickers) -> Table {
        let mut maker = Maker::new();
        let mut wearers = stickers.wearers_with(what);
        // Of two at one path of two disks the row is that of the one that is there.
        wearers.sort_by_key(|(wearer, _)| wearer.here);
        for (wearer, sticker) in wearers {
            maker.add(&stickers.away_name(&wearer), sticker);
            maker.add(&row_name(&wearer.kept.path), sticker);
        }
        let mut table = maker.table;
        table.folders = stickers.folders_wearing(what);
        table
    }

    pub(super) fn is_empty(&self) -> bool {
        self.named.is_empty()
    }

    /// What the row `name` wears; `None` for nothing.
    pub(super) fn get(&self, name: &OsStr) -> Option<&Sticker> {
        self.at(self.hash(name), name)
    }

    /// What each of `rows` wears, in their order.
    pub(super) fn each(&self, rows: &[Row]) -> Vec<Option<&Sticker>> {
        let mut each = Vec::with_capacity(rows.len());
        let mut hashes = Vec::with_capacity(AT_ONCE);
        for rows in rows.chunks(AT_ONCE) {
            // One step for all of them after the other: the processor waits for many at once then.
            read_ahead(rows);
            hashes.clear();
            hashes.extend(rows.iter().map(|row| self.hash(&row.name)));
            let found = rows.iter().zip(&hashes);
            each.extend(found.map(|(row, hash)| self.at(*hash, &row.name)));
        }
        each
    }

    /// What the row `name` wears, whose hash is `hash`.
    fn at(&self, hash: u128, name: &OsStr) -> Option<&Sticker> {
        match self.named.get(&hash) {
            Some(look) => self.looks.get(*look as usize),
            None => self.folded.as_ref()?.get(name),
        }
    }

    fn hash(&self, name: &OsStr) -> u128 {
        xxh3_128_with_seed(name.as_encoded_bytes(), self.seed)
    }

    /// Whether the two say the same of the same rows: a folder of which something changed is another one, and
    /// so are the items of a collection.
    pub(super) fn is_as(&self, other: &Table) -> bool {
        let has = |(way, folder): (&OsString, &Arc<Folder>)| {
            let others = other.folders.get(way);
            others.is_some_and(|others| Arc::ptr_eq(others, folder))
        };
        self.items.as_ref().map(Arc::as_ptr) == other.items.as_ref().map(Arc::as_ptr)
            && self.named.len() == other.named.len()
            && self.folders.len() == other.folders.len()
            && self.folders.iter().all(has)
    }
}

impl Folded {
    /// [`Table::get`] for a row whose way may be spelled otherwise than what is known.
    fn get(&self, name: &OsStr) -> Option<&Sticker> {
        let path = Path::new(name);
        let own = path.file_name()?;
        if !self.names.contains(own) {
            return None;
        }
        let folder = self.folders.get(&way_key(path.parent()?))?;
        folder.get(own).map(|item| &item.sticker)
    }
}

#[cfg(test)]
mod tests {
    use rf_core::{Entry, EntryKind};

    use super::*;
    use crate::collections::Kept;
    use crate::stickers::tests::{at, items, seen, tag};
    use crate::stickers::{Change, LabelChange};

    fn store(known: &[(&str, &str, Label, &[&str])]) -> Stickers {
        let mut stickers = Stickers::default();
        for (folder, name, label, tags) in known {
            let change = Change {
                label: LabelChange::Give(*label),
                add: tags.iter().map(|text| tag(text)).collect(),
                drop: Vec::new(),
            };
            stickers.change(&items(folder, &[name]), &change);
        }
        seen(stickers)
    }

    /// What the row `name` wears by `table`.
    fn wears(table: &Table, name: &OsStr) -> Option<(Label, String)> {
        let sticker = table.get(name)?;
        Some((sticker.label.expect("a label"), sticker.tags_text()))
    }

    #[test]
    fn each_row_wears_what_its_item_does() {
        let stickers = store(&[
            ("a", "1", Label::Red, &["trip"]),
            ("a", "2", Label::Red, &["trip", "work"]),
            ("a", "3", Label::Red, &["trip"]),
            ("a", "4", Label::Blue, &["work", "trip"]),
        ]);
        let table = Table::of_folder(stickers.folder(&at("a")).expect("the folder"));
        assert_eq!(table.looks.len(), 3, "each look once");
        // More rows than are looked up at a time, most of which wear nothing.
        let names = (0..=AT_ONCE * 2).map(|i| i.to_string());
        let rows: Vec<Row> = names
            .map(|name| Arc::new(Entry::new(name, EntryKind::File)))
            .collect();
        let each = table.each(&rows);
        assert_eq!(each.len(), rows.len());
        for (row, each) in rows.iter().zip(each) {
            assert_eq!(each, table.get(&row.name));
        }
        let trip = |label, tags: &str| Some((label, tags.to_owned()));
        assert_eq!(wears(&table, OsStr::new("0")), None);
        assert_eq!(wears(&table, OsStr::new("3")), trip(Label::Red, "trip"));
        assert_eq!(
            wears(&table, OsStr::new("2")),
            trip(Label::Red, "trip, work")
        );
        assert_eq!(
            wears(&table, OsStr::new("4")),
            trip(Label::Blue, "work, trip")
        );
    }

    #[test]
    fn a_way_may_be_spelled_otherwise_where_the_system_takes_it_for_one() {
        let stickers = store(&[("a/Trip", "1", Label::Red, &[])]);
        let table = Table::below(&at("a"), &stickers);
        let way = |folder: &str, name: &str| Path::new(folder).join(name).into_os_string();
        let red = Some((Label::Red, String::new()));
        assert_eq!(wears(&table, &way("Trip", "1")), red);
        assert_eq!(wears(&table, &way("Trip", "2")), None);
        assert_eq!(wears(&table, &way("other", "1")), None);
        let is_one = NameFolding::of(Os::CURRENT).ignores_case();
        let other = wears(&table, &way("trip", "1"));
        assert_eq!(other, red.filter(|_| is_one));
    }

    #[test]
    fn two_say_the_same_while_no_folder_changed() {
        let mut stickers = store(&[
            ("a/b", "1", Label::Red, &[]),
            ("a/c", "1", Label::Red, &[]),
            ("d", "1", Label::Red, &[]),
        ]);
        let table = Table::below(&at("a"), &stickers);
        let give = |label| Change {
            label: LabelChange::Give(label),
            ..Change::default()
        };
        stickers.change(&items("d", &["1"]), &give(Label::Blue));
        assert!(table.is_as(&Table::below(&at("a"), &stickers)));
        stickers.change(&items("a/c", &["1"]), &give(Label::Blue));
        assert!(!table.is_as(&Table::below(&at("a"), &stickers)));
    }

    #[test]
    fn two_collections_are_told_apart_by_their_items() {
        let stickers = store(&[
            ("a", "1", Label::Red, &[]),
            ("a", "2", Label::Blue, &[]),
            ("a", "3", Label::Red, &[]),
        ]);
        let of = |names: [&str; 2]| {
            let kept = names.map(|name| Kept {
                path: at(&format!("a/{name}")),
                dir: false,
            });
            Arc::new(Items::from_iter(kept))
        };
        // As many of the same folder, but not the same.
        let (one, other) = (of(["1", "3"]), of(["2", "3"]));
        let table = Table::of_items(&one, &stickers);
        assert!(!table.is_as(&Table::of_items(&other, &stickers)));
        assert!(table.is_as(&Table::of_items(&one, &stickers)));
    }
}
