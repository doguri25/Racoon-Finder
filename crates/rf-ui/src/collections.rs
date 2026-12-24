//! Collections (모음, FIND-07): named lists of references to files and folders of many places. What is
//! done to a collection, putting items in, taking them out, giving it another name or removing it,
//! never changes the items themselves.
//!
//! A collection is known by its name, which is its address too: `collection://<name>`
//! ([`collection_path`]). Two names that differ only in case or in the Unicode form of their letters are
//! one name, on every system.
//!
//! They are kept in `collections.toml` in the config folder, apart from the settings, which are written
//! far more often. A newer version's file is read as well as it can be: keys and items that this version
//! does not know are kept and written back. A file that cannot be used is moved out of the way and one
//! that cannot be read is left alone, as with the settings ([`crate::config_file`]).

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rf_core::{Scheme, VPath};
use rf_vfs::{NameFolding, fold_name};
use serde::{Deserialize, Serialize};

use crate::config_file::{ConfigFile, Rename, local_now, rename_retrying};
use crate::path_key::{any_holder, path_key};
use crate::state::Moved;

mod past;

use past::Merge;
pub(crate) use past::Turned;

/// The file the collections are kept in. The most items ([`MOST_IN_ALL`]) with paths of 2,500 bytes stay
/// below its limit; one beyond it is not written ([`ConfigFile::write`]).
pub const FILE: ConfigFile = ConfigFile {
    name: "collections.toml",
    limit: 128 * 1024 * 1024,
};
/// The version of the file this build writes.
const VERSION: u32 = 1;

/// The most collections there can be.
pub const MOST_COLLECTIONS: usize = 100;
/// The most items one can have.
pub const MOST_ITEMS: usize = 10_000;
/// The most items all of them can have together.
pub const MOST_IN_ALL: usize = 50_000;
/// The most characters a name can have.
pub const LONGEST_NAME: usize = 100;

/// An item of a collection: where it is, and whether it was a folder when it was put in, which shows
/// while the item itself cannot be asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    pub path: VPath,
    pub dir: bool,
}

/// The items of a collection, in the order they were put in, each once.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Items {
    list: Vec<Kept>,
    /// Where they are, to find one among very many ([`path_key`]).
    paths: HashSet<String>,
}

impl Items {
    pub fn list(&self) -> &[Kept] {
        &self.list
    }

    /// Whether the item at `path` is one of them.
    pub fn has(&self, path: &VPath) -> bool {
        self.paths.contains(&*path_key(path))
    }

    /// Puts `item` after the others; `false`, and no change, for one that is there already.
    fn push(&mut self, item: Kept) -> bool {
        let new = self.paths.insert(path_key(&item.path).into_owned());
        if new {
            self.list.push(item);
        }
        new
    }
}

impl FromIterator<Kept> for Items {
    fn from_iter<T: IntoIterator<Item = Kept>>(items: T) -> Items {
        let mut all = Items::default();
        for item in items {
            all.push(item);
        }
        all
    }
}

/// A collection: its name and its items.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Collection {
    name: String,
    items: Arc<Items>,
    /// The items of the file that this version cannot read, as they were written.
    unread: Vec<toml::Table>,
    /// The keys of the file that this version does not know.
    extra: toml::Table,
}

impl Collection {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn items(&self) -> &Arc<Items> {
        &self.items
    }

    /// Its address.
    pub fn path(&self) -> VPath {
        collection_path(&self.name)
    }
}

/// Why a name cannot be given to a collection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadName {
    /// There is no name.
    Empty,
    /// It has more than [`LONGEST_NAME`] characters.
    TooLong,
    /// Another collection has it.
    Taken,
    /// There are [`MOST_COLLECTIONS`] already.
    TooMany,
}

/// What became of items that were to be put in a collection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Added {
    /// They are in it now.
    pub added: usize,
    /// They were in it before.
    pub already: usize,
    /// There was no room for them ([`MOST_ITEMS`], [`MOST_IN_ALL`]).
    pub over: usize,
}

/// The collections, in the order they were made.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Collections {
    list: Vec<Collection>,
    /// The version of the file, when a newer build wrote it.
    version: u32,
    extra: toml::Table,
    /// What can be taken back of what was done while the app runs. The file has nothing of it.
    past: past::Past,
}

/// The address of the collection `name`.
pub fn collection_path(name: &str) -> VPath {
    // A name has no NUL (`tidy`), which is all that an address cannot hold.
    VPath::new(Scheme::Collection, name, &[]).unwrap_or_else(|_| {
        VPath::new(Scheme::Collection, "", &[]).expect("an address without a name is one")
    })
}

/// The name of the collection whose address `path` is; `None` for any other path.
pub fn collection_at(path: &VPath) -> Option<&str> {
    (path.scheme() == Scheme::Collection)
        .then(|| path.authority())
        .flatten()
}

/// The name of the row of the item at `path` in the list of a collection: the whole path, since items of
/// many places may have one name of their own. What the row shows is its label.
pub fn row_name(path: &VPath) -> OsString {
    path.as_local()
        .map(|path| path.as_os_str().to_owned())
        .unwrap_or_default()
}

/// Where the item is whose row is called `name` ([`row_name`]).
pub fn row_path(name: &OsStr) -> Option<VPath> {
    VPath::local(name).ok()
}

/// `name` as it is kept: without the blanks around it, and with a blank in the place of a control
/// character, which has no place on a line of text.
fn tidy(name: &str) -> String {
    name.replace(char::is_control, " ").trim().to_owned()
}

/// What two names share that are one name.
fn key(name: &str) -> String {
    fold_name(OsStr::new(name), NameFolding::CaseAndForm)
}

impl Items {
    /// Whether one of `paths` is an item, a folder that an item is in, or what an item holds right in
    /// it: what is done to those can show in the list.
    pub(crate) fn are_met_by(&self, paths: &HashSet<&VPath>) -> bool {
        if paths
            .iter()
            .any(|path| self.has(path) || path.parent().is_some_and(|parent| self.has(&parent)))
        {
            return true;
        }
        let paths: HashSet<_> = paths.iter().map(|path| path_key(path)).collect();
        let above = |item: &Kept| any_holder(&item.path, |key| paths.contains(key));
        self.list.iter().any(above)
    }
}

impl Collections {
    pub fn iter(&self) -> impl ExactSizeIterator<Item = &Collection> {
        self.list.iter()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// The collection called `name`.
    pub fn get(&self, name: &str) -> Option<&Collection> {
        self.position(name).map(|at| &self.list[at])
    }

    /// The collection whose address `path` is.
    pub fn at(&self, path: &VPath) -> Option<&Collection> {
        self.get(collection_at(path)?)
    }

    fn position(&self, name: &str) -> Option<usize> {
        // The name as it is kept is asked for almost every time.
        self.list
            .iter()
            .position(|one| one.name == name)
            .or_else(|| {
                let key_of_it = key(name);
                self.list.iter().position(|one| key(&one.name) == key_of_it)
            })
    }

    /// `name` as a collection can have it, or why it cannot. `but` is the collection that is to get it,
    /// which may have it already, in another spelling.
    fn new_name(&self, name: &str, but: Option<usize>) -> Result<String, BadName> {
        let name = tidy(name);
        if name.is_empty() {
            return Err(BadName::Empty);
        }
        if name.chars().count() > LONGEST_NAME {
            return Err(BadName::TooLong);
        }
        match self.position(&name) {
            Some(at) if Some(at) != but => Err(BadName::Taken),
            _ => Ok(name),
        }
    }

    /// Whether a new collection can be called `name`.
    pub fn check_new(&self, name: &str) -> Result<(), BadName> {
        self.new_name(name, None)?;
        if self.list.len() >= MOST_COLLECTIONS {
            return Err(BadName::TooMany);
        }
        Ok(())
    }

    /// Whether the collection `from` can be called `to`.
    pub fn check_rename(&self, from: &str, to: &str) -> Result<(), BadName> {
        self.new_name(to, self.position(from)).map(drop)
    }

    /// Makes the collection `name`, empty, after the others: its name as it is kept.
    pub fn create(&mut self, name: &str) -> Result<String, BadName> {
        self.check_new(name)?;
        let name = self.new_name(name, None)?;
        self.list.push(Collection {
            name: name.clone(),
            ..Collection::default()
        });
        Ok(name)
    }

    /// Calls the collection `from` `to`: its name as it is kept. Without such a collection nothing
    /// changes.
    pub fn rename(&mut self, from: &str, to: &str) -> Result<String, BadName> {
        let at = self.position(from);
        let name = self.new_name(to, at)?;
        if let Some(at) = at {
            let was = std::mem::replace(&mut self.list[at].name, name.clone());
            self.past.renamed(&was, &name);
        }
        Ok(name)
    }

    /// Removes the collection `name`.
    pub fn remove(&mut self, name: &str) -> Option<Collection> {
        let gone = self.position(name).map(|at| self.list.remove(at));
        if let Some(gone) = &gone {
            self.past.removed(&gone.name);
        }
        gone
    }

    /// Puts `items` in the collection `name`, after those it has; each item once.
    pub fn add(&mut self, name: &str, items: Vec<Kept>) -> Added {
        let mut done = Added::default();
        let Some(at) = self.position(name) else {
            return done;
        };
        let in_all: usize = self.list.iter().map(|one| one.items.list.len()).sum();
        let kept = &mut self.list[at].items;
        let mut room = MOST_ITEMS
            .saturating_sub(kept.list.len())
            .min(MOST_IN_ALL.saturating_sub(in_all));
        for item in items {
            if kept.has(&item.path) {
                done.already += 1;
            } else if room == 0 {
                done.over += 1;
            } else {
                Arc::make_mut(kept).push(item);
                room -= 1;
                done.added += 1;
            }
        }
        done
    }

    /// Takes the items at `paths` out of the collection `name`: each with the place it had, for
    /// [`Collections::put_back`].
    pub fn take_out(&mut self, name: &str, paths: &HashSet<VPath>) -> Vec<(usize, Kept)> {
        let Some(at) = self.position(name) else {
            return Vec::new();
        };
        let kept = &mut self.list[at].items;
        let (out, rest): (Vec<_>, Vec<_>) = kept
            .list
            .iter()
            .cloned()
            .enumerate()
            .partition(|(_, item)| paths.contains(&item.path));
        if !out.is_empty() {
            *kept = Arc::new(rest.into_iter().map(|(_, item)| item).collect());
        }
        out
    }

    /// Puts what [`Collections::take_out`] took back where it was: how many items. What is in the
    /// collection again by now stays as it is.
    pub fn put_back(&mut self, name: &str, items: Vec<(usize, Kept)>) -> usize {
        let Some(at) = self.position(name) else {
            return 0;
        };
        let kept = Arc::make_mut(&mut self.list[at].items);
        let mut rest = std::mem::take(&mut kept.list).into_iter();
        let mut back = 0;
        for (place, item) in items {
            if kept.has(&item.path) {
                continue;
            }
            let before = place.saturating_sub(kept.list.len());
            kept.list.extend(rest.by_ref().take(before));
            kept.push(item);
            back += 1;
        }
        kept.list.extend(rest);
        back
    }

    /// The places of all the items, and of those that can come back.
    pub fn places(&self) -> impl Iterator<Item = &VPath> + Clone {
        let items = self.list.iter().flat_map(|one| &one.items.list);
        items.map(|item| &item.path).chain(self.past.places())
    }

    /// The items are where `moved` says: the names of the collections in which one has another place now.
    ///
    /// An item that went where a collection keeps nothing from, into an archive, stays as it was, and is
    /// not there any more. One that is where another item is already is kept once.
    pub(crate) fn follow(&mut self, moved: &Moved) -> Vec<String> {
        let mut changed = Vec::new();
        let mut merges = Vec::new();
        for one in &mut self.list {
            let there = |item: &Kept| moved.now(&item.path).filter(|now| now.as_local().is_some());
            let now: Vec<Option<&VPath>> = one.items.list.iter().map(there).collect();
            if now.iter().all(Option::is_none) {
                continue;
            }
            let mut met = HashSet::new();
            for (place, (item, now)) in one.items.list.iter().zip(&now).enumerate() {
                if let Some(now) = now
                    && moved.is_merged(&item.path)
                {
                    merges.push(Merge {
                        from: item.path.clone(),
                        to: (*now).clone(),
                        name: one.name.clone(),
                        place,
                        both: one.items.has(now) || !met.insert(path_key(now)),
                    });
                }
            }
            let items = one.items.list.iter().zip(&now).map(|(item, now)| Kept {
                path: now.unwrap_or(&item.path).clone(),
                dir: item.dir,
            });
            one.items = Arc::new(items.collect());
            changed.push(one.name.clone());
        }
        self.past.follow(moved);
        self.past.note_merges(merges);
        changed
    }

    /// `name`, or the first name with a number after it that no collection has. A file that was changed
    /// by hand may have a name that no collection can have, or one twice: the items stay, under this
    /// name.
    pub(crate) fn free_name(&self, name: &str) -> String {
        if let Ok(name) = self.new_name(name, None) {
            return name;
        }
        // Room for the number.
        let start: String = tidy(name).chars().take(LONGEST_NAME - 10).collect();
        let start = if start.is_empty() { "?" } else { &start };
        (2..=u32::MAX)
            .find_map(|number| self.new_name(&format!("{start} ({number})"), None).ok())
            .unwrap_or_default()
    }

    /// The text of the file.
    pub fn to_text(&self) -> io::Result<String> {
        let stored = Stored {
            version: self.version.max(VERSION),
            extra: self.extra.clone(),
            collection: self
                .list
                .iter()
                .map(|one| StoredCollection {
                    name: one.name.clone(),
                    extra: one.extra.clone(),
                    items: one
                        .items
                        .list
                        .iter()
                        .map(stored_item)
                        .chain(one.unread.iter().cloned())
                        .collect(),
                })
                .collect(),
        };
        toml::to_string(&stored).map_err(io::Error::other)
    }

    /// What `text` says; `None` for one that is no such file.
    fn parse(text: &str) -> Option<Collections> {
        let stored: Stored = toml::from_str(text).ok()?;
        let mut all = Collections {
            version: stored.version,
            extra: stored.extra,
            ..Collections::default()
        };
        for one in stored.collection {
            let name = all.free_name(&one.name);
            let mut items = Items::default();
            let mut unread = Vec::new();
            for item in one.items {
                match read_item(&item) {
                    Some(item) => {
                        items.push(item);
                    }
                    None => unread.push(item),
                }
            }
            all.list.push(Collection {
                name,
                items: Arc::new(items),
                unread,
                extra: one.extra,
            });
        }
        Some(all)
    }
}

/// The file.
#[derive(Serialize, Deserialize)]
struct Stored {
    #[serde(default)]
    version: u32,
    #[serde(flatten)]
    extra: toml::Table,
    #[serde(default)]
    collection: Vec<StoredCollection>,
}

#[derive(Serialize, Deserialize)]
struct StoredCollection {
    #[serde(default)]
    name: String,
    #[serde(default)]
    items: Vec<toml::Table>,
    #[serde(flatten)]
    extra: toml::Table,
}

/// The keys of an item in the file.
const AT: &str = "at";
const DIR: &str = "dir";

fn stored_item(item: &Kept) -> toml::Table {
    let mut table = toml::Table::new();
    table.insert(AT.to_owned(), item.path.to_uri().into());
    if item.dir {
        table.insert(DIR.to_owned(), true.into());
    }
    table
}

/// The item that `table` says; `None` when this version cannot keep it: it is of another scheme, has an
/// address that is no path on this system, or keys that this version does not know.
fn read_item(table: &toml::Table) -> Option<Kept> {
    if table.keys().any(|name| name != AT && name != DIR) {
        return None;
    }
    let path = VPath::parse(table.get(AT)?.as_str()?).ok()?;
    path.as_local()?;
    Some(Kept {
        path,
        dir: table
            .get(DIR)
            .is_some_and(|dir| dir.as_bool() == Some(true)),
    })
}

/// What [`load`] found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Loaded {
    pub collections: Collections,
    /// Whether the collections may be written back: not when a file is there that could neither be read
    /// nor moved out of the way.
    pub writable: bool,
    /// Where a file that could not be used was moved to.
    pub backup: Option<PathBuf>,
}

/// Reads `collections.toml` in `config_dir`. Without one there are no collections. One that cannot be
/// used is moved out of the way. Blocks on the disk.
pub fn load(config_dir: &Path) -> Loaded {
    load_with(config_dir, &rename_retrying)
}

fn load_with(config_dir: &Path, rename: Rename<'_>) -> Loaded {
    let read = match FILE.read(config_dir) {
        Ok(text) => Collections::parse(&text),
        Err(error) => match error.kind() {
            io::ErrorKind::NotFound => Some(Collections::default()),
            // Not text, or far too large: no file this app wrote.
            io::ErrorKind::InvalidData => None,
            _ => return Loaded::default(),
        },
    };
    if let Some(collections) = read {
        return Loaded {
            collections,
            writable: true,
            backup: None,
        };
    }
    let backup = FILE.set_aside(config_dir, local_now(), rename);
    Loaded {
        collections: Collections::default(),
        writable: backup.is_some(),
        backup,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(name: &str) -> VPath {
        VPath::local(std::env::temp_dir().join(name)).expect("a local path")
    }

    fn file(name: &str) -> Kept {
        Kept {
            path: at(name),
            dir: false,
        }
    }

    fn folder(name: &str) -> Kept {
        Kept {
            path: at(name),
            dir: true,
        }
    }

    fn paths(names: &[&str]) -> HashSet<VPath> {
        names.iter().map(|name| at(name)).collect()
    }

    /// One collection, `name`, of the files `names`.
    fn one(name: &str, names: &[&str]) -> Collections {
        let mut all = Collections::default();
        all.create(name).expect("a new name");
        let done = all.add(name, names.iter().map(|name| file(name)).collect());
        assert_eq!(done.added, names.len());
        all
    }

    fn items(all: &Collections, name: &str) -> Vec<Kept> {
        let items = all.get(name).expect("a collection").items();
        assert!(items.list().iter().all(|item| items.has(&item.path)));
        assert_eq!(items.list().len(), items.paths.len());
        items.list().to_vec()
    }

    #[test]
    fn names_are_told_apart_as_the_disk_would_not() {
        let mut all = Collections::default();
        assert_eq!(all.create("  사진\t"), Ok("사진".to_owned()));
        // The same name, its syllables split into letters.
        let split = "\u{1109}\u{1161}\u{110C}\u{1175}\u{11AB}";
        assert_eq!(all.create(split), Err(BadName::Taken));
        assert!(all.get(split).is_some());
        assert_eq!(all.create("Work"), Ok("Work".to_owned()));
        assert_eq!(all.create("work"), Err(BadName::Taken));
        assert_eq!(all.create(" \n"), Err(BadName::Empty));
        assert_eq!(all.create(&"가".repeat(101)), Err(BadName::TooLong));
        assert_eq!(
            all.create(&"가".repeat(100)).map(|name| name.len()),
            Ok(300)
        );

        // A collection can get its own name in another spelling, and not that of another one.
        assert_eq!(all.rename("work", "WORK"), Ok("WORK".to_owned()));
        assert_eq!(all.rename("work", "사진"), Err(BadName::Taken));
        assert_eq!(all.get("work").map(Collection::name), Some("WORK"));
    }

    #[test]
    fn there_are_only_so_many() {
        let mut all = Collections::default();
        for number in 0..MOST_COLLECTIONS {
            all.create(&number.to_string()).expect("a new name");
        }
        assert_eq!(all.create("one more"), Err(BadName::TooMany));

        let files = |from: usize, to: usize| (from..to).map(|n| file(&n.to_string())).collect();
        let done = all.add("0", files(0, MOST_ITEMS + 5));
        assert_eq!((done.added, done.over), (MOST_ITEMS, 5));
        for name in ["1", "2", "3"] {
            assert_eq!(all.add(name, files(0, MOST_ITEMS)).added, MOST_ITEMS);
        }
        assert_eq!(all.add("4", files(0, MOST_ITEMS - 1)).over, 0);
        let done = all.add("5", files(0, 3));
        assert_eq!((done.added, done.over), (1, 2));
    }

    #[test]
    fn an_address_is_read_back() {
        for name in ["사진", "a/b", "50% \\ 100%", "?#:@"] {
            let path = collection_path(name);
            let back = VPath::parse(&path.to_uri()).expect("an address");
            assert_eq!(collection_at(&back), Some(name));
        }
        assert_eq!(collection_at(&at("a")), None);
    }

    #[test]
    fn a_row_is_at_its_own_address() {
        for path in [at("a"), at("한글/b c.txt")] {
            assert_eq!(row_path(&row_name(&path)), Some(path));
        }
    }

    #[test]
    fn an_item_is_kept_once() {
        let mut all = one("모음", &["a", "b"]);
        let done = all.add("모음", vec![file("b"), folder("c"), folder("c")]);
        assert_eq!((done.added, done.already, done.over), (1, 2, 0));
        assert_eq!(items(&all, "모음"), [file("a"), file("b"), folder("c")]);
        assert_eq!(all.add("없는 이름", vec![file("a")]), Added::default());
    }

    #[test]
    fn what_was_taken_out_goes_back_to_its_place() {
        let mut all = one("모음", &["a", "b", "c", "d", "e"]);
        let whole = all.clone();
        let out = all.take_out("모음", &paths(&["a", "c", "e", "not in it"]));
        assert_eq!(items(&all, "모음"), [file("b"), file("d")]);
        assert_eq!(all.put_back("모음", out.clone()), 3);
        assert_eq!(all, whole);

        // One that is in it again stays where it is now, and new ones do not get in the way.
        let out = all.take_out("모음", &paths(&["a", "c"]));
        all.add("모음", vec![file("c"), file("x")]);
        assert_eq!(all.put_back("모음", out), 1);
        let names = ["a", "b", "d", "e", "c", "x"].map(file);
        assert_eq!(items(&all, "모음"), names);
    }

    #[test]
    fn a_clone_keeps_what_it_had() {
        let mut all = one("모음", &["a"]);
        let before = Arc::clone(all.get("모음").expect("a collection").items());
        all.add("모음", vec![file("b")]);
        assert_eq!(before.list(), [file("a")]);
    }

    #[test]
    fn the_file_is_read_as_it_was_written() {
        let dir = tempfile::tempdir().expect("a temp dir");
        assert_eq!(
            load(dir.path()),
            Loaded {
                writable: true,
                ..Loaded::default()
            }
        );
        let mut all = one("사진", &["a", "한글 %41.txt"]);
        all.add("사진", vec![folder("d")]);
        all.create("빈 모음").expect("a new name");
        FILE.write(dir.path(), &all.to_text().expect("text"))
            .expect("written");
        let loaded = load(dir.path());
        assert!(loaded.writable);
        assert_eq!(items(&loaded.collections, "사진"), items(&all, "사진"));
        let names: Vec<_> = loaded.collections.iter().map(Collection::name).collect();
        assert_eq!(names, ["사진", "빈 모음"]);
    }

    #[test]
    fn what_a_newer_version_wrote_stays() {
        // In single quotes: a path of Windows has backslashes.
        let text = format!(
            "version = 7\nshown = \"tiles\"\n\n[[collection]]\nname = \"모음\"\ncolor = 3\nitems = [\n  \
             {{ at = '{}' }},\n  {{ at = \"remote://server/a\" }},\n  {{ at = '{}', note = \"x\" }},\n]\n",
            at("a").to_uri(),
            at("b").to_uri()
        );
        let mut all = Collections::parse(&text).expect("collections");
        assert_eq!(items(&all, "모음"), [file("a")]);
        all.add("모음", vec![file("c")]);
        let again = all.to_text().expect("text");
        for part in [
            "version = 7",
            "shown = \"tiles\"",
            "color = 3",
            "remote://server/a",
            "note = \"x\"",
        ] {
            assert!(again.contains(part), "{part} in {again}");
        }
        assert_eq!(Collections::parse(&again), Some(all));
    }

    #[test]
    fn a_file_changed_by_hand_loses_no_item() {
        let item = |name: &str| format!("items = [{{ at = '{}' }}]", at(name).to_uri());
        let text = format!(
            "[[collection]]\nname = \"A\"\n{}\n[[collection]]\nname = \"a\"\n{}\n",
            item("x"),
            item("y")
        );
        let all = Collections::parse(&text).expect("collections");
        assert_eq!(items(&all, "A"), [file("x")]);
        assert_eq!(items(&all, "a (2)"), [file("y")]);

        let long = "x".repeat(200);
        let text = format!(
            "[[collection]]\n{}\n[[collection]]\nname = \"{long}\"\n[[collection]]\nname = \"{long}\"\n",
            item("z")
        );
        let all = Collections::parse(&text).expect("collections");
        assert_eq!(items(&all, "? (2)"), [file("z")]);
        assert_eq!(all.iter().len(), 3);
    }

    #[test]
    fn a_broken_file_is_moved_aside() {
        let dir = tempfile::tempdir().expect("a temp dir");
        std::fs::write(FILE.path(dir.path()), "[[collection").expect("written");
        let loaded = load(dir.path());
        assert!(loaded.writable && loaded.collections.is_empty());
        let backup = loaded.backup.expect("it was moved");
        assert_eq!(
            std::fs::read_to_string(backup).expect("moved"),
            "[[collection"
        );

        // One that cannot be moved is not written over.
        std::fs::write(FILE.path(dir.path()), "[[collection").expect("written");
        let loaded = load_with(dir.path(), &|_, _| Err(io::Error::other("no")));
        assert_eq!(loaded, Loaded::default());
    }
}
