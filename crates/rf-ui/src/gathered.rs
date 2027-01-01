//! Lists that are no folder: their rows are items of many places, each named by its whole path. One is a
//! collection ([`crate::collections`]), whose items the user put there; the other has all that wears a label
//! or a tag ([`crate::stickers`]), wherever it is.
//!
//! Each has an address, `collection://<name>` or `sticker://label:red` and `sticker://tag:<text>`, so that
//! tabs, the history and the session keep it as they keep a folder. What asks for the items of a collection
//! asks [`collection_at`]; what holds for both asks here.
//!
//! An item whose disk is not there, or has another one in its place, is never looked at: a file of the same
//! path on another disk is not the one that was labeled. Its row has a name that is no path
//! ([`away_name`]), so that nothing that is done to rows can reach what is there now.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{MAIN_SEPARATOR, Path};
use std::sync::Arc;

use rf_core::{Scheme, VPath};
use rf_vfs::Change;

use crate::collections::{Items, collection_at};
use crate::loader::Snapshot;
use crate::selection::Named;
use crate::stickers::{Label, Tag, Wears};

/// Which list of items of many places an address is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Gathered {
    /// The collection of this name.
    Collection(String),
    /// All that wears this.
    Wears(Wears),
}

/// What the items of such a list are found by, for the worker that lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// Those of a collection.
    Items(Arc<Items>),
    /// Those that wear it by these labels and tags. The worker finds them itself: there can be very many.
    Wearing(Snapshot, Wears),
}

/// The list that `path` is the address of; `None` for any other address, and for one that says nothing.
pub fn gathered_at(path: &VPath) -> Option<Gathered> {
    match collection_at(path) {
        Some(name) => Some(Gathered::Collection(name.to_owned())),
        None => wears_at(path).map(Gathered::Wears),
    }
}

/// Whether `path` is the address of such a list, be it one that is no more.
pub fn is_gathered(path: &VPath) -> bool {
    matches!(path.scheme(), Scheme::Collection | Scheme::Sticker)
}

/// The label or the tag whose list has the address `path`.
pub fn wears_at(path: &VPath) -> Option<Wears> {
    if path.scheme() != Scheme::Sticker {
        return None;
    }
    match path.authority()?.split_once(':')? {
        ("label", key) => Label::of_key(key).map(Wears::Label),
        ("tag", text) => Tag::read(text).map(Wears::Tag),
        _ => None,
    }
}

/// The address of the list of all that wears `what`.
pub fn wearing_path(what: &Wears) -> VPath {
    let authority = match what {
        Wears::Label(label) => format!("label:{}", label.key()),
        Wears::Tag(tag) => format!("tag:{}", tag.text()),
    };
    // A tag has no NUL, which is all that an address cannot hold.
    VPath::new(Scheme::Sticker, &authority, &[]).unwrap_or_else(|_| {
        VPath::new(Scheme::Sticker, "", &[]).expect("an address without a name is one")
    })
}

/// The name of the row of the item that was at `path` of a disk that is not there; `disk` tells that from
/// others. It is no path on any system, since no path has a NUL.
pub(crate) fn away_name(disk: &str, path: &Path) -> OsString {
    let mut name = OsString::with_capacity(disk.len() + path.as_os_str().len() + 2);
    name.push("\0");
    name.push(disk);
    name.push("\0");
    name.push(path);
    name
}

/// Whether `name` is that of such a row.
pub(crate) fn is_away_name(name: &OsStr) -> bool {
    name.as_encoded_bytes().first() == Some(&0)
}

/// The folder that the item of such a row was in, for the user to read; `None` for any other row.
pub(crate) fn away_folder(name: &OsStr) -> Option<String> {
    if !is_away_name(name) {
        return None;
    }
    let text = name.to_string_lossy();
    let (_, path) = text[1..].split_once('\0')?;
    let folder = Path::new(path).parent()?.to_string_lossy();
    if folder.is_empty() {
        return Some(MAIN_SEPARATOR.to_string());
    }
    Some(folder.into_owned())
}

/// The new names, by the old ones, of those of the rows `chosen` that have another name in `new` than in `old` as
/// a disk went or came back: a row has the path of its item for a name, or an [`away_name`] while the disk is not
/// there.
pub(crate) fn renamed_rows(
    chosen: &HashSet<&OsStr>,
    old: &[impl Named],
    new: &[impl Named],
) -> HashMap<OsString, OsString> {
    let any_away = |rows: &[&OsStr]| rows.iter().any(|name| is_away_name(name));
    let ways: HashSet<&[u8]> = chosen.iter().map(|name| way_of(name)).collect();
    // There may be very many rows, and few that are chosen.
    let (old, new) = (at_ways(&ways, old), at_ways(&ways, new));
    if !any_away(&old) && !any_away(&new) {
        return HashMap::new();
    }
    let (was_away, is_away) = (away_names(&old), away_names(&new));
    let came = by_way(was_away.difference(&is_away).copied());
    let left = by_way(is_away.difference(&was_away).copied());
    let is_here = |name: &&OsStr| !is_away_name(name);
    let was_here = by_way(old.iter().copied().filter(is_here));
    let is_here = by_way(new.iter().copied().filter(is_here));
    // With a row that left and one that came back of the same path, one disk took the place of the other. Else
    // a row that has the path before and after is that of one item, which is not the one that is away.
    let went = left.iter().filter_map(|(way, away)| {
        let was = was_here.get(way)?;
        let stays = is_here.contains_key(way) && !came.contains_key(way);
        (!stays).then_some((*was, *away))
    });
    let back = came.iter().filter_map(|(way, away)| {
        let is = is_here.get(way)?;
        let stays = was_here.contains_key(way) && !left.contains_key(way);
        (!stays).then_some((*away, *is))
    });
    let all = went.chain(back);
    all.map(|(old, new)| (old.to_owned(), new.to_owned()))
        .collect()
}

/// [`renamed_rows`] of `changes` that a worker found as a disk answered: the row with the one name goes, and
/// that with the other comes.
pub(crate) fn renamed_by(
    chosen: &HashSet<&OsStr>,
    changes: &[Change],
) -> HashMap<OsString, OsString> {
    let (mut old, mut new) = (Vec::new(), Vec::new());
    for change in changes {
        match change {
            Change::Removed(name) => old.push(name.as_os_str()),
            Change::Upsert(row) => new.push(row.name.as_os_str()),
            Change::Renamed { .. } => {}
        }
    }
    renamed_rows(chosen, &old, &new)
}

/// The path of the item whose row is called `name`, in the bytes of the name, be its disk there or not.
fn way_of(name: &OsStr) -> &[u8] {
    let bytes = name.as_encoded_bytes();
    let Some(rest) = bytes.strip_prefix(b"\0") else {
        return bytes;
    };
    // The path comes after the disk, which is between two NULs.
    let disk = rest.iter().position(|byte| *byte == 0);
    disk.map_or(bytes, |end| &rest[end + 1..])
}

/// The names of those of `rows` whose items are at one of `ways`.
fn at_ways<'r>(ways: &HashSet<&[u8]>, rows: &'r [impl Named]) -> Vec<&'r OsStr> {
    let names = rows.iter().map(Named::name);
    names.filter(|name| ways.contains(way_of(name))).collect()
}

fn away_names<'r>(names: &[&'r OsStr]) -> HashSet<&'r OsStr> {
    let names = names.iter().copied();
    names.filter(|name| is_away_name(name)).collect()
}

fn by_way<'r>(names: impl Iterator<Item = &'r OsStr>) -> HashMap<&'r [u8], &'r OsStr> {
    names.map(|name| (way_of(name), name)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collections::{self, collection_path, row_path};
    use crate::stickers::tests::{at, tag};

    #[test]
    fn a_list_of_a_label_has_an_address_that_reads_back() {
        let all = [
            Wears::Label(Label::Red),
            Wears::Label(Label::Gray),
            Wears::Tag(tag("여행")),
            Wears::Tag(tag("a/b: 50% #1")),
        ];
        for what in all {
            let path = wearing_path(&what);
            assert!(is_gathered(&path));
            assert_eq!(gathered_at(&path), Some(Gathered::Wears(what)));
            let read = VPath::parse(&path.to_uri()).expect("an address");
            assert_eq!(read, path, "as the session keeps it");
            assert_eq!((path.parent(), path.file_name()), (None, None));
        }
    }

    #[test]
    fn only_a_list_of_items_of_many_places_is_one() {
        let works = collection_path("works");
        assert!(is_gathered(&works));
        assert_eq!(
            gathered_at(&works),
            Some(Gathered::Collection("works".into()))
        );
        assert!(!is_gathered(&at("a")) && gathered_at(&at("a")).is_none());
        for nothing in ["label:pink", "tag:", "tag:#", "red", ""] {
            let path = VPath::new(Scheme::Sticker, nothing, &[]).expect("an address");
            assert!(is_gathered(&path), "no folder for all that");
            assert_eq!(gathered_at(&path), None);
        }
    }

    #[test]
    fn the_row_of_an_item_that_is_away_leads_to_no_file() {
        let item = at("stick/photo");
        let path = item.as_local().expect("local");
        let name = away_name("disk 1", path);
        assert!(is_away_name(&name) && !is_away_name(path.as_os_str()));
        assert_eq!(row_path(&name), None);
        assert_ne!(name, away_name("disk 2", path));
        let folder = path.parent().expect("a folder").to_string_lossy();
        assert_eq!(away_folder(&name).as_deref(), Some(&*folder));
        assert_eq!(away_folder(path.as_os_str()), None);
    }

    #[test]
    fn a_row_has_another_name_once_its_disk_went_or_came_back() {
        let [a, b] = ["stick/a", "stick/b"].map(at);
        let here = |path: &VPath| collections::row_name(path);
        let away = |disk: &str| away_name(disk, a.as_local().expect("local"));
        let renamed = |old: &[OsString], new: &[OsString]| {
            let chosen = old.iter().map(OsString::as_os_str).collect();
            let mut names: Vec<_> = renamed_rows(&chosen, old, new).into_iter().collect();
            names.sort();
            names
        };
        let (with, without) = ([here(&a), here(&b)], [away("1"), here(&b)]);
        assert_eq!(renamed(&with, &without), [(here(&a), away("1"))]);
        assert_eq!(renamed(&without, &with), [(away("1"), here(&a))]);
        assert_eq!(renamed(&with, &with), []);
        let (other, name) = (HashSet::from([here(&b)]), OsString::as_os_str);
        let other = other.iter().map(name).collect();
        assert_eq!(renamed_rows(&other, &with, &without), HashMap::new());

        // Another disk takes the place, which has an item at the same path: each row is that of its own item.
        let (one, other) = ([here(&a), away("2")], [away("1"), here(&a)]);
        assert_eq!(
            renamed(&one, &other),
            [(away("2"), here(&a)), (here(&a), away("1"))]
        );
        // The item of the other disk comes into the list, or goes from it, and the one that is there stays.
        assert_eq!(renamed(&with, &one), []);
        assert_eq!(renamed(&one, &with), []);
        assert_eq!(renamed(&without, &[here(&b)]), []);
    }
}
