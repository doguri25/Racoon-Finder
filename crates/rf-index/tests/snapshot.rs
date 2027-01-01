//! A store in a file, and what may have become of that.

mod common;

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::*;
use proptest::prelude::*;
use rf_index::snapshot::{Header, Unusable, file_for, read, tidy, write};
use rf_index::{Ask, Item, Order, Store};

const RULES: u64 = 0x0102_0304_0506_0708;

fn header() -> Header {
    Header {
        root: root(),
        volume: "disk 1".into(),
        rules: RULES,
        left_out: u64::MAX - 5,
        checked: Some(day(3) + Duration::from_nanos(123_456_700)),
        mark: Some((u64::MAX - 1, *b"0123456789abcdef")),
        closed: vec![at("Docs"), at("Docs").join(wild())],
    }
}

/// The store that is in `file`.
fn reads(file: &Path) -> Result<Store, Unusable> {
    read(file, "disk 1", RULES).map(|(store, _)| store)
}

fn everything() -> Ask {
    Ask {
        hidden: true,
        ..Ask::default()
    }
}

/// All items of `store` with their paths, by these.
fn all(store: Store) -> Vec<(PathBuf, Item)> {
    let cancel = rf_vfs::CancelToken::new();
    let found = index(store)
        .search(&everything(), Order::Path, usize::MAX, &cancel)
        .unwrap();
    let hits = found.hits.into_iter();
    hits.map(|hit| (hit.path, hit.item)).collect()
}

/// A name that is not Unicode.
fn wild() -> OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        OsString::from_vec(vec![b'A', 0xff, b'b'])
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        OsString::from_wide(&[0x41, 0xd800, 0x62])
    }
}

/// A few items of all kinds.
fn small() -> Store {
    let mut store = store(&["Docs/a.txt", "b.txt"]);
    let docs = store.find(&at("Docs")).unwrap();
    store
        .put(
            docs,
            Item {
                name: wild(),
                size: 5 << 30,
                modified: Some(day(1)),
                ..file("")
            },
        )
        .unwrap();
    store
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn what_is_written_comes_back(
        items in prop::collection::vec(
            (any::<usize>(), "[aB가é]{1,3}|ㅎ[a-z]{0,40}", 0..6_u8, any::<u64>(), any::<u32>(), any::<u32>()),
            0..200,
        ),
        gone in prop::collection::vec(any::<usize>(), 0..10),
        checked in any::<bool>(),
    ) {
        let mut store = Store::new(root());
        let mut folders = vec![store.root_id()];
        for (above, name, kind, size, modified, created) in items {
            let since = |seconds: u32| {
                (seconds > 0).then(|| std::time::UNIX_EPOCH + Duration::from_secs(seconds.into()))
            };
            let item = Item {
                modified: since(modified),
                created: since(created),
                hidden: size % 3 == 0,
                away: size % 5 == 0,
                ..if kind < 2 { folder(&name) } else { Item { size, ..file(&name) } }
            };
            if let Some(id) = store.put(folders[above % folders.len()], item)
                && kind < 2
            {
                folders.push(id);
            }
        }
        for gone in gone {
            store.remove(folders[gone % folders.len()]);
        }
        let shelf = tempfile::tempdir().unwrap();
        let file = file_for(shelf.path(), &root());
        let mut header = header();
        if !checked {
            (header.checked, header.mark) = (None, None);
        }
        let bytes = write(&store, &header, &file).unwrap();
        prop_assert_eq!(fs::metadata(&file).unwrap().len(), bytes);
        let (read, said) = read(&file, "disk 1", RULES).unwrap();
        prop_assert_eq!(said, header);
        prop_assert_eq!(read.len(), store.len());
        prop_assert_eq!(read.root(), store.root());
        let (now, before) = (all(read.packed()), all(store));
        prop_assert_eq!(&now, &before);
        // It is found by its path, and can be changed.
        let mut read = read;
        for (path, item) in &before {
            let id = read.find(path).unwrap();
            let there = read.item(id);
            prop_assert_eq!(there.as_ref(), Some(item));
        }
        let new = read.put(read.root_id(), common::file("new.txt")).unwrap();
        prop_assert_eq!(read.path_of(new), at("new.txt"));
        prop_assert_eq!(read.len(), before.len() + 1);
    }
}

#[test]
fn a_name_that_is_not_unicode_comes_back() {
    let shelf = tempfile::tempdir().unwrap();
    let path = shelf.path().join("one.names");
    let odd = Header {
        root: root().join(wild()),
        ..header()
    };
    let mut store = Store::new(odd.root.clone());
    let item = Item {
        name: wild(),
        ..file("")
    };
    store.put(store.root_id(), item.clone()).unwrap();
    write(&store, &odd, &path).unwrap();
    let (store, said) = read(&path, "disk 1", RULES).unwrap();
    assert_eq!(said, odd);
    assert_eq!(all(store), [(odd.root.join(wild()), item)]);
}

#[test]
fn several_blocks_come_back() {
    const MANY: usize = 150_000;
    let mut store = Store::new(root());
    let items = (0..MANY).map(|at| {
        let name = format!("File {at}");
        if at % 1_000 == 0 {
            folder(&name)
        } else {
            file(&name)
        }
    });
    for folder in store.set_folder(store.root_id(), items.collect()) {
        store.put(folder, file("inside")).unwrap();
    }
    let shelf = tempfile::tempdir().unwrap();
    let path = shelf.path().join("one.names");
    write(&store, &header(), &path).unwrap();
    let read = reads(&path).unwrap();
    assert_eq!(read.len(), MANY + 150);
    for name in [
        "File 0/inside",
        "File 65535",
        "File 65536",
        "File 149000/inside",
    ] {
        let id = read.find(&at(name)).unwrap();
        assert_eq!(shown(&read.path_of(id)), name);
    }
    assert!(read.bytes() <= store.bytes());
}

#[test]
fn removed_items_and_all_below_them_are_not_written() {
    let mut store = store(&["secret/deep/a.txt", "gone.txt", "kept/b.txt", "moved/c.txt"]);
    for gone in ["secret", "gone.txt"] {
        store.remove(store.find(&at(gone)).unwrap());
    }
    let moved = store.find(&at("moved")).unwrap();
    store
        .rename(moved, store.root_id(), "New".as_ref())
        .unwrap();
    let shelf = tempfile::tempdir().unwrap();
    let path = shelf.path().join("one.names");
    write(&store, &header(), &path).unwrap();
    let bytes = fs::read(&path).unwrap();
    for gone in ["secret", "deep", "a.txt", "gone", "moved"] {
        let is_there = bytes
            .windows(gone.len())
            .any(|some| some == gone.as_bytes());
        assert!(!is_there, "{gone}");
    }
    assert_eq!(
        found(reads(&path).unwrap(), &everything()),
        ["kept", "New", "kept/b.txt", "New/c.txt"]
    );
}

#[test]
fn a_changed_byte_is_damage() {
    let shelf = tempfile::tempdir().unwrap();
    let path = shelf.path().join("one.names");
    write(&small(), &header(), &path).unwrap();
    let whole = fs::read(&path).unwrap();
    assert!(reads(&path).is_ok());
    for at in 0..whole.len() {
        for change in [1, 0x80, 0xff] {
            let mut bytes = whole.clone();
            bytes[at] ^= change;
            fs::write(&path, bytes).unwrap();
            assert!(matches!(reads(&path), Err(Unusable::Damaged)), "{at}");
            // It is of no more use to anyone.
            assert!(!path.exists());
        }
    }
}

#[test]
fn a_cut_file_is_damage() {
    let shelf = tempfile::tempdir().unwrap();
    let path = shelf.path().join("one.names");
    write(&small(), &header(), &path).unwrap();
    let whole = fs::read(&path).unwrap();
    for length in 0..whole.len() {
        fs::write(&path, &whole[..length]).unwrap();
        assert!(matches!(reads(&path), Err(Unusable::Damaged)), "{length}");
        assert!(!path.exists());
    }
    // And so is one with something behind it.
    fs::write(&path, [&whole[..], b"more of it"].concat()).unwrap();
    assert!(matches!(reads(&path), Err(Unusable::Damaged)));
    fs::write(&path, "no snapshot at all, but a text").unwrap();
    assert!(matches!(reads(&path), Err(Unusable::Damaged)));
}

#[test]
fn another_volume_or_other_rules_are_other() {
    let shelf = tempfile::tempdir().unwrap();
    let path = shelf.path().join("one.names");
    for (volume, rules) in [("disk 2", RULES), ("", RULES), ("disk 1", 0)] {
        write(&small(), &header(), &path).unwrap();
        assert!(matches!(read(&path, volume, rules), Err(Unusable::Other)));
        assert!(!path.exists());
    }
}

#[test]
fn a_file_that_is_not_there_is_missing() {
    let shelf = tempfile::tempdir().unwrap();
    let path = shelf.path().join("none").join("one.names");
    assert!(matches!(reads(&path), Err(Unusable::Missing)));
    // The folder for it is made when there is something to write.
    write(&small(), &header(), &path).unwrap();
    assert_eq!(reads(&path).unwrap().len(), 4);
    // A folder in its place is no damage, and stays.
    assert!(matches!(reads(shelf.path()), Err(Unusable::Io(_))));
    assert!(shelf.path().exists());
}

#[cfg(unix)]
#[test]
fn nobody_else_reads_the_names() {
    use std::os::unix::fs::PermissionsExt;
    let shelf = tempfile::tempdir().unwrap();
    let path = shelf.path().join("one.names");
    for _ in 0..2 {
        write(&small(), &header(), &path).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn tidy_leaves_only_the_files_of_the_places() {
    let shelf = tempfile::tempdir().unwrap();
    let (one, two) = (root().join("one"), root().join("two"));
    let files = [&one, &two].map(|root| file_for(shelf.path(), root));
    assert_ne!(files[0], files[1]);
    assert_eq!(files[0], file_for(shelf.path(), &one));
    for file in &files {
        write(&small(), &header(), file).unwrap();
    }
    fs::write(shelf.path().join("half.names.new"), "x").unwrap();
    fs::create_dir(shelf.path().join("folder")).unwrap();
    tidy(shelf.path(), &files[..1]).unwrap();
    assert!(files[0].exists());
    assert!(!files[1].exists());
    assert!(!shelf.path().join("half.names.new").exists());
    // No folder is made here, so it is somebody else's.
    assert!(shelf.path().join("folder").exists());
    tidy(shelf.path(), &[]).unwrap();
    assert!(!files[0].exists());
    tidy(&shelf.path().join("none"), &[]).unwrap();
}
