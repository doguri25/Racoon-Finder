//! The items below one folder: written, changed, moved, taken out and packed.

mod common;

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use common::*;
use proptest::prelude::*;
use proptest::test_runner::TestCaseError;
use rf_core::{Attributes, Cloud, Entry, EntryKind};
use rf_index::{Ask, Item, ItemKind, Order, Store};

/// All that is in `store`, by the paths.
fn all(store: &Store) -> Vec<String> {
    let everything = Ask {
        hidden: true,
        ..Ask::default()
    };
    found(store.packed(), &everything)
}

#[test]
fn a_folder_keeps_what_is_below_when_it_is_listed_again() {
    let mut store = store(&["docs/a.txt", "docs/old/b.txt", "gone/c.txt", "d.txt"]);
    let docs = store.find(&at("docs")).unwrap();
    let inside = store.find(&at("docs/old/b.txt")).unwrap();
    let top = store.root_id();
    store.set_folder(top, vec![folder("docs"), file("d.txt"), file("e.txt")]);
    assert_eq!(store.find(&at("docs")), Some(docs));
    assert_eq!(store.find(&at("docs/old/b.txt")), Some(inside));
    assert_eq!(
        all(&store),
        [
            "d.txt",
            "docs",
            "e.txt",
            "docs/a.txt",
            "docs/old",
            "docs/old/b.txt"
        ]
    );
    // What was a folder and is a file now has nothing below it.
    store.set_folder(top, vec![file("docs")]);
    assert_eq!(all(&store), ["docs"]);
    assert_eq!(store.item(inside), None);
}

#[test]
fn set_folder_tells_only_the_new_subfolders() {
    let mut store = store(&["old/a.txt"]);
    let link = Item {
        kind: ItemKind::Link,
        ..file("link")
    };
    let top = store.root_id();
    let new = store.set_folder(top, vec![folder("old"), folder("new"), file("a"), link]);
    let paths: Vec<_> = new.iter().map(|id| shown(&store.path_of(*id))).collect();
    assert_eq!(paths, ["new"]);
    assert_eq!(
        store.set_folder(top, vec![folder("old"), folder("new")]),
        Vec::new()
    );
}

#[test]
fn a_listing_writes_the_values_anew() {
    let mut store = store(&["a.txt"]);
    let id = store.find(&at("a.txt")).unwrap();
    let now = Item {
        size: 7,
        modified: Some(day(1)),
        created: Some(day(0)),
        away: true,
        ..hidden(file("a.txt"))
    };
    store.set_folder(store.root_id(), vec![now.clone()]);
    assert_eq!(store.item(id), Some(now));
    store.set_folder(store.root_id(), vec![file("a.txt")]);
    assert_eq!(store.item(id), Some(file("a.txt")));
    assert_eq!(store.len(), 1);
}

#[test]
fn a_removed_folder_takes_its_items_out_of_the_answers() {
    let mut store = store(&["docs/old/b.txt", "docs/a.txt", "b.txt"]);
    let docs = store.find(&at("docs")).unwrap();
    let inside = store.find(&at("docs/old/b.txt")).unwrap();
    let old = store.find(&at("docs/old")).unwrap();
    assert_eq!(store.len(), 5);
    store.remove(docs);
    assert_eq!(store.len(), 1);
    assert_eq!(store.item(docs), None);
    assert_eq!(store.item(inside), None);
    assert_eq!(store.find(&at("docs/old/b.txt")), None);
    // Who still holds the folder puts nothing in it.
    assert_eq!(store.put(old, file("late.txt")), None);
    assert_eq!(store.set_folder(old, vec![folder("late")]), Vec::new());
    assert_eq!(store.rename(inside, store.root_id(), OsStr::new("x")), None);
    store.remove(inside);
    assert_eq!(store.len(), 1);
    assert_eq!(found(store, &words(&["b"])), ["b.txt"]);
}

#[test]
fn a_renamed_folder_changes_the_paths_below_it() {
    let mut store = store(&[
        "docs/old/b.txt",
        "docs/a.txt",
        "docs/gone.txt",
        "other/c.txt",
    ]);
    let docs = store.find(&at("docs")).unwrap();
    let inside = store.find(&at("docs/old/b.txt")).unwrap();
    store.remove(store.find(&at("docs/gone.txt")).unwrap());
    let other = store.find(&at("other")).unwrap();
    let moved = store.rename(docs, other, OsStr::new("Papers")).unwrap();
    assert_eq!(store.item(docs), None);
    assert_eq!(shown(&store.path_of(moved)), "other/Papers");
    // What is below keeps its id.
    assert_eq!(shown(&store.path_of(inside)), "other/Papers/old/b.txt");
    assert_eq!(store.find(&at("other/Papers/old/b.txt")), Some(inside));
    assert_eq!(
        all(&store),
        [
            "other",
            "other/c.txt",
            "other/Papers",
            "other/Papers/a.txt",
            "other/Papers/old",
            "other/Papers/old/b.txt"
        ]
    );
    // Not into itself, nor below itself, and the top folder stays what it is.
    let old = store.find(&at("other/Papers/old")).unwrap();
    assert_eq!(store.rename(moved, moved, OsStr::new("x")), None);
    assert_eq!(store.rename(moved, old, OsStr::new("x")), None);
    assert_eq!(store.rename(store.root_id(), other, OsStr::new("x")), None);
    // A file is no folder.
    let file = store.find(&at("other/c.txt")).unwrap();
    assert_eq!(store.rename(moved, file, OsStr::new("x")), None);
    assert_eq!(store.put(file, folder("x")), None);
    assert_eq!(store.len(), 6);
}

#[test]
fn a_rename_takes_the_place_of_what_has_the_name() {
    let mut store = store(&["a.txt", "b.txt", "A"]);
    let (a, top) = (store.find(&at("a.txt")).unwrap(), store.root_id());
    store.rename(a, top, OsStr::new("b.txt")).unwrap();
    assert_eq!(all(&store), ["A", "b.txt"]);
    // The same name in capitals is another way to write it.
    let b = store.find(&at("b.txt")).unwrap();
    store.rename(b, top, OsStr::new("B.txt")).unwrap();
    assert_eq!(all(&store), ["A", "B.txt"]);
    let b = store.find(&at("B.txt")).unwrap();
    assert_eq!(store.rename(b, top, OsStr::new("B.txt")), Some(b));
    assert_eq!(store.len(), 2);
}

#[test]
fn the_top_folder_stays() {
    let mut store = store(&["a.txt"]);
    store.remove(store.root_id());
    assert_eq!(store.len(), 1);
    assert_eq!(store.item(store.root_id()), None);
    assert_eq!(store.path_of(store.root_id()), root());
    assert_eq!(store.find(&root()), Some(store.root_id()));
}

#[test]
fn an_exact_name_comes_before_one_that_folds_alike() {
    let mut store = store(&["Docs/a.txt"]);
    let capital = store.find(&at("Docs")).unwrap();
    assert_eq!(store.find(&at("docs")), Some(capital));
    let small = put(&mut store, "docs/");
    // Two of them, as a disk of Linux may have.
    assert_ne!(small, capital);
    assert_eq!(store.find(&at("docs")), Some(small));
    assert_eq!(store.find(&at("Docs")), Some(capital));
    let top = store.root_id();
    store.put(top, folder("DOCS")).unwrap();
    assert_eq!(store.find(&at("Docs")), Some(capital));
    let (split, whole) = (decomposed("사진"), "사진");
    let photos = put(&mut store, &format!("{split}/"));
    assert_eq!(store.find(&at(whole)), Some(photos));
}

#[test]
fn the_nearest_folder_that_is_known_is_told() {
    let store = store(&["docs/old/b.txt"]);
    let nearest = |names: &str| shown(&store.path_of(store.nearest(&at(names))));
    assert_eq!(nearest("docs/old/b.txt"), "docs/old");
    assert_eq!(nearest("docs/old/b.txt/x"), "docs/old");
    assert_eq!(nearest("docs/new/more/c.txt"), "docs");
    assert_eq!(nearest("docs/OLD"), "docs/old");
    assert_eq!(nearest("x/y"), "");
    assert_eq!(nearest(""), "");
    let elsewhere = root().with_file_name("elsewhere");
    assert_eq!(store.nearest(&elsewhere.join("docs")), store.root_id());
    assert_eq!(store.find(&elsewhere.join("docs")), None);
    assert_eq!(store.find(Path::new("docs")), None);
    assert_eq!(store.find(&at("docs").join("..").join("docs")), None);
}

#[test]
fn the_items_right_below_a_drive_have_its_path() {
    let drive = PathBuf::from(if cfg!(windows) { "T:\\" } else { "/" });
    let mut store = Store::new(drive.clone());
    let id = store.put(store.root_id(), file("a.txt")).unwrap();
    assert_eq!(store.path_of(id), drive.join("a.txt"));
    assert_eq!(store.find(&drive.join("a.txt")), Some(id));
}

#[test]
fn a_file_over_four_gib_keeps_its_size() {
    let mut store = Store::new(root());
    let of = |size: u64| Item {
        size,
        ..file("a.iso")
    };
    let mut seen = None;
    for size in [
        5 << 30,
        u64::from(u32::MAX),
        (1 << 32) - 2,
        1 << 32,
        3,
        u64::MAX,
        6 << 30,
    ] {
        let id = store.put(store.root_id(), of(size)).unwrap();
        assert_eq!(*seen.get_or_insert(id), id);
        assert_eq!(store.item(id), Some(of(size)));
    }
    let ask = Ask {
        size: (Some(6 << 30), Some(6 << 30)),
        ..Ask::default()
    };
    assert_eq!(found(store.packed(), &ask), ["a.iso"]);
    let ask = Ask {
        size: (None, Some((6 << 30) - 1)),
        ..Ask::default()
    };
    assert_eq!(found(store, &ask), [""; 0]);
}

/// A name that is not Unicode, in the way of this system.
fn wild(before: &str) -> OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        OsString::from_vec([before.as_bytes(), &[0xff, b'.', b'b']].concat())
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        let units: Vec<u16> = before.encode_utf16().chain([0xd800, 0x2e, 0x62]).collect();
        OsString::from_wide(&units)
    }
}

#[test]
fn a_name_that_is_not_unicode_opens_by_its_own_name() {
    let name = wild("Brief");
    assert!(name.to_str().is_none());
    let mut store = store(&["docs/"]);
    let docs = store.find(&at("docs")).unwrap();
    let item = Item {
        name: name.clone(),
        ..folder("")
    };
    let id = store.put(docs, item.clone()).unwrap();
    store.put(id, file("a.txt")).unwrap();
    assert_eq!(store.put(docs, item.clone()), Some(id));
    assert_eq!(store.set_folder(docs, vec![item.clone()]), Vec::new());
    // It looks the same with its bad letter, and is another name.
    let alike = name.to_string_lossy().into_owned();
    let other = store.put(docs, folder(&alike)).unwrap();
    assert_ne!(other, id);

    let store = store.packed();
    let path = at("docs").join(&name);
    let id = store.find(&path).unwrap();
    assert_eq!(store.item(id), Some(item));
    assert_eq!(store.path_of(id), path);
    assert!(store.find(&path.join("a.txt")).is_some());
    let hits = index(store)
        .search(
            &words(&["brief"]),
            Order::Path,
            9,
            &rf_vfs::CancelToken::new(),
        )
        .unwrap()
        .hits;
    assert!(
        hits.iter()
            .any(|hit| hit.path == path && hit.item.name == name)
    );
}

#[test]
fn an_odd_name_does_no_harm() {
    let long = "\u{130}".repeat(50_000);
    for name in ["", "a\0b", "..", "/etc", long.as_str(), "i\u{307}"] {
        let mut store = store(&["docs/b.txt"]);
        let docs = store.find(&at("docs")).unwrap();
        let id = store.put(docs, file(name)).unwrap();
        assert_eq!(store.item(id), Some(file(name)));
        assert!(store.path_of(id).starts_with(at("docs")));
        assert_eq!(store.put(docs, file(name)), Some(id));
        let store = store.packed();
        assert_eq!(store.len(), 3);
        assert_eq!(found(store, &words(&["b.txt"])), ["docs/b.txt"]);
    }
}

#[test]
fn a_time_that_no_file_has_is_not_known() {
    let long_ago = std::time::UNIX_EPOCH - std::time::Duration::from_hours(2_500_000);
    let far = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1 << 33);
    for time in [long_ago, far] {
        let mut store = Store::new(root());
        let item = Item {
            modified: Some(time),
            ..file("a")
        };
        let id = store.put(store.root_id(), item).unwrap();
        assert_eq!(store.item(id).unwrap().modified, None);
    }
}

#[test]
fn an_entry_of_a_listing_becomes_an_item() {
    let mut entry = Entry::new("A.txt", EntryKind::File);
    entry.size = 3;
    entry.modified = Some(day(2));
    entry.created = Some(day(1));
    entry.attributes = Attributes::HIDDEN;
    let item = Item {
        size: 3,
        modified: Some(day(2)),
        created: Some(day(1)),
        ..hidden(file("A.txt"))
    };
    assert_eq!(Item::from(&entry), item);
    entry.attributes = Attributes::OFFLINE;
    assert!(Item::from(&entry).away);
    entry.attributes = Attributes::empty();
    entry.cloud = Some(Cloud::Online);
    assert!(Item::from(&entry).away);
    entry.cloud = Some(Cloud::Local);
    assert!(!Item::from(&entry).away);
    for (kind, is) in [
        (EntryKind::Dir, ItemKind::Folder),
        (EntryKind::Symlink, ItemKind::Link),
        (EntryKind::Other, ItemKind::File),
    ] {
        assert_eq!(Item::from(&Entry::new("a", kind)).kind, is);
    }
}

#[test]
fn packing_is_wanted_once_over_a_quarter_is_gone() {
    let mut store = store(&["a/1", "a/2", "b/1", "c", "d", "e", "f", "g"]);
    assert_eq!(store.len(), 10);
    assert!(!store.wants_packing());
    for gone in ["c", "d"] {
        store.remove(store.find(&at(gone)).unwrap());
        assert!(!store.wants_packing());
    }
    store.remove(store.find(&at("a")).unwrap());
    assert!(store.wants_packing());
    let before = all(&store);
    let packed = store.packed();
    assert!(!packed.wants_packing());
    assert_eq!(packed.len(), 5);
    assert_eq!(all(&packed), before);
    assert!(packed.bytes() < store.bytes());
}

/// Files that come and go for weeks in one folder: it stays as small as what is in it, packed whenever that
/// is wanted.
#[test]
fn what_comes_and_goes_for_long_takes_no_more_room() {
    let mut store = store(&["tmp/", "docs/a.txt"]);
    let mut most = 0;
    for turn in 0..3_000 {
        let tmp = store.find(&at("tmp")).unwrap();
        let id = store.put(tmp, file(&format!("Temp {turn}"))).unwrap();
        if turn >= 50 {
            let old = at("tmp").join(format!("Temp {}", turn - 50));
            store.remove(store.find(&old).unwrap());
        }
        assert!(store.item(id).is_some());
        if store.wants_packing() {
            store = store.packed();
        }
        most = most.max(store.bytes());
    }
    assert_eq!(store.len(), 53);
    assert!(most < 64 << 10, "{most} bytes");
}

// ---- Against a plain tree -------------------------------------------------------------------------------

/// The items by the names on the way to them.
type Model = BTreeMap<Vec<String>, Item>;

#[derive(Clone, Debug)]
enum Step {
    Put(Vec<u8>, u8, Kind, u8),
    Remove(Vec<u8>),
    Rename(Vec<u8>, Vec<u8>, u8),
    List(Vec<u8>, Vec<(u8, Kind, u8)>),
    Pack,
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Folder,
    File,
    Link,
}

/// Few names, so that they meet: two that fold alike, and two forms of one.
fn name(at: u8) -> String {
    const NAMES: [&str; 6] = ["a", "A", "b.txt", "사진", "Ünï", "c d"];
    match at % 7 {
        6 => decomposed("사진"),
        at => NAMES[usize::from(at)].to_owned(),
    }
}

fn item(at: u8, kind: Kind, value: u8) -> Item {
    let sizes = [0, 1, u64::from(u32::MAX), 5 << 30];
    let value = usize::from(value);
    let plain = file(&name(at));
    let (kind, size) = match kind {
        Kind::Folder => (ItemKind::Folder, 0),
        Kind::File => (ItemKind::File, sizes[value % 4]),
        Kind::Link => (ItemKind::Link, 0),
    };
    Item {
        kind,
        size,
        modified: (!value.is_multiple_of(3)).then(|| day(value as u64)),
        hidden: value.is_multiple_of(5),
        away: value.is_multiple_of(7),
        ..plain
    }
}

/// One of the folders, or the top folder: `way` leads down from it, each number to one of the subfolders.
fn a_folder(model: &Model, way: &[u8]) -> Vec<String> {
    let mut at = Vec::new();
    for step in way {
        let below = children(model, &at);
        let folders: Vec<_> = below
            .into_iter()
            .filter(|path| model[path].kind == ItemKind::Folder)
            .collect();
        let Some(next) = folders.get(usize::from(*step) % folders.len().max(1)) else {
            break;
        };
        at.clone_from(next);
    }
    at
}

fn an_item(model: &Model, way: &[u8]) -> Option<Vec<String>> {
    let (last, above) = way.split_last()?;
    let below = children(model, &a_folder(model, above));
    below.get(usize::from(*last) % below.len().max(1)).cloned()
}

fn children(model: &Model, folder: &[String]) -> Vec<Vec<String>> {
    model
        .keys()
        .filter(|path| path.len() == folder.len() + 1 && path.starts_with(folder))
        .cloned()
        .collect()
}

fn take_out(model: &mut Model, path: &[String]) -> Vec<(Vec<String>, Item)> {
    let all: Vec<_> = model
        .keys()
        .filter(|there| there.starts_with(path))
        .cloned()
        .collect();
    all.into_iter()
        .filter_map(|path| model.remove_entry(&path))
        .collect()
}

fn put_in(model: &mut Model, folder: &[String], item: Item) {
    let path = [folder, &[item.name.to_str().unwrap().to_owned()]].concat();
    if model
        .get(&path)
        .is_some_and(|there| there.kind != item.kind)
    {
        take_out(model, &path);
    }
    model.insert(path, item);
}

fn path(names: &[String]) -> PathBuf {
    names.iter().fold(root(), |path, name| path.join(name))
}

fn steps() -> impl Strategy<Value = Vec<Step>> {
    let way = || prop::collection::vec(any::<u8>(), 0..5);
    let kind =
        || prop_oneof![3 => Just(Kind::Folder), 3 => Just(Kind::File), 1 => Just(Kind::Link)];
    let step = prop_oneof![
        8 => (way(), any::<u8>(), kind(), any::<u8>()).prop_map(|(a, b, c, d)| Step::Put(a, b, c, d)),
        2 => way().prop_map(Step::Remove),
        3 => (way(), way(), any::<u8>()).prop_map(|(a, b, c)| Step::Rename(a, b, c)),
        2 => (way(), prop::collection::vec((any::<u8>(), kind(), any::<u8>()), 0..6))
            .prop_map(|(a, b)| Step::List(a, b)),
        1 => Just(Step::Pack),
    ];
    prop::collection::vec(step, 1_000)
}

fn take(step: Step, model: &mut Model, store: &mut Store) {
    let id = |store: &Store, names: &[String]| store.find(&path(names)).expect("it is there");
    match step {
        Step::Put(way, name, kind, value) => {
            let folder = a_folder(model, &way);
            let item = item(name, kind, value);
            store.put(id(store, &folder), item.clone()).expect("put");
            put_in(model, &folder, item);
        }
        Step::Remove(way) => {
            if let Some(gone) = an_item(model, &way) {
                store.remove(id(store, &gone));
                take_out(model, &gone);
            }
        }
        Step::Rename(from, to, new) => {
            let (Some(from), to) = (an_item(model, &from), a_folder(model, &to)) else {
                return;
            };
            let moved = store.rename(id(store, &from), id(store, &to), OsStr::new(&name(new)));
            assert_eq!(moved.is_none(), to.starts_with(&from));
            let target = [&to[..], &[name(new)]].concat();
            if moved.is_none() || target == from {
                return;
            }
            let all = take_out(model, &from);
            take_out(model, &target);
            for (path, mut item) in all {
                let path = [&target[..], &path[from.len()..]].concat();
                item.name = path.last().unwrap().into();
                model.insert(path, item);
            }
        }
        Step::List(way, items) => {
            let folder = a_folder(model, &way);
            // A folder has each name once: of two in a listing the last counts.
            let listed: Vec<Item> = items.into_iter().map(|(a, b, c)| item(a, b, c)).collect();
            let is_last = |at: usize| listed[at + 1..].iter().all(|it| it.name != listed[at].name);
            let items: Vec<Item> = (0..listed.len())
                .filter(|at| is_last(*at))
                .map(|at| listed[at].clone())
                .collect();
            let was = children(model, &folder);
            let new = store.set_folder(id(store, &folder), listed.clone());
            for gone in &was {
                let stays = items
                    .iter()
                    .find(|item| item.name.to_str() == gone.last().map(String::as_str));
                if stays.is_none_or(|item| item.kind != model[gone].kind) {
                    take_out(model, gone);
                }
            }
            let mut folders: Vec<_> = new.iter().map(|id| store.path_of(*id)).collect();
            let known = children(model, &folder);
            for item in items {
                put_in(model, &folder, item);
            }
            let mut expected: Vec<_> = children(model, &folder)
                .into_iter()
                .filter(|path| !known.contains(path) && model[path].kind == ItemKind::Folder)
                .map(|names| path(&names))
                .collect();
            folders.sort();
            expected.sort();
            assert_eq!(folders, expected);
        }
        Step::Pack => *store = store.packed(),
    }
}

/// A rename that takes the place of a folder above the item is one that no disk does.
fn is_odd(step: &Step, model: &Model) -> bool {
    let Step::Rename(from, to, new) = step else {
        return false;
    };
    let target = [&a_folder(model, to)[..], &[name(*new)]].concat();
    an_item(model, from).is_some_and(|from| from.len() > target.len() && from.starts_with(&target))
}

fn same(model: &Model, store: &Store) -> Result<(), TestCaseError> {
    prop_assert_eq!(store.len(), model.len());
    for (names, item) in model {
        let id = store.find(&path(names));
        let there = id.and_then(|id| store.item(id));
        prop_assert_eq!(there.as_ref(), Some(item));
        prop_assert_eq!(id.map(|id| store.path_of(id)), Some(path(names)));
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(6))]

    #[test]
    fn random_changes_leave_the_store_as_the_model(steps in steps()) {
        let (mut model, mut store) = (Model::new(), Store::new(root()));
        for (at, step) in steps.into_iter().enumerate() {
            if is_odd(&step, &model) {
                continue;
            }
            take(step, &mut model, &mut store);
            prop_assert_eq!(store.len(), model.len());
            if at % 50 == 0 {
                same(&model, &store)?;
            }
        }
        same(&model, &store)?;
        let mut paths: Vec<_> = model.keys().map(|names| names.join("/")).collect();
        let mut found = all(&store);
        paths.sort();
        found.sort();
        prop_assert_eq!(found, paths);
    }
}
