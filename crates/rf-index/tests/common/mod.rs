//! What the tests of this crate share: stores made from a few words, and what is found as paths.
#![allow(dead_code, reason = "each test program uses a part of it")]

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rf_index::{AnyOf, Ask, Index, Item, ItemId, ItemKind, Order, Part, Store, folded};
use rf_vfs::CancelToken;

/// A top folder in the way of this system. Nothing is read there.
pub fn root() -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(r"T:\top")
    } else {
        PathBuf::from("/top")
    }
}

/// The path of `names` below [`root`], with a `/` between them.
pub fn at(names: &str) -> PathBuf {
    names
        .split('/')
        .filter(|name| !name.is_empty())
        .fold(root(), |path, name| path.join(name))
}

pub fn day(day: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(20_000 * 86_400 + day * 86_400)
}

pub fn file(name: &str) -> Item {
    Item {
        name: OsString::from(name),
        kind: ItemKind::File,
        size: 0,
        modified: None,
        created: None,
        hidden: false,
        away: false,
    }
}

pub fn folder(name: &str) -> Item {
    Item {
        kind: ItemKind::Folder,
        ..file(name)
    }
}

pub fn hidden(item: Item) -> Item {
    Item {
        hidden: true,
        ..item
    }
}

/// Puts the item at the path `names` into `store`, with the folders above it. One whose path ends with a
/// `/` is a folder.
pub fn put(store: &mut Store, names: &str) -> ItemId {
    put_item(store, names, |item| item)
}

pub fn put_item(store: &mut Store, names: &str, make: impl FnOnce(Item) -> Item) -> ItemId {
    let (above, name) = match names.trim_end_matches('/').rsplit_once('/') {
        Some((above, name)) => (Some(above), name),
        None => (None, names.trim_end_matches('/')),
    };
    let parent = match above {
        None => store.root_id(),
        Some(above) => store
            .find(&at(above))
            .unwrap_or_else(|| put(store, &format!("{above}/"))),
    };
    let item = if names.ends_with('/') {
        folder(name)
    } else {
        file(name)
    };
    store
        .put(parent, make(item))
        .expect("a folder to put it in")
}

/// A store with the items at `names` ([`put`]).
pub fn store(names: &[&str]) -> Store {
    let mut store = Store::new(root());
    for name in names {
        put(&mut store, name);
    }
    store
}

/// The names of a path below [`root`], with a `/` between them.
pub fn shown(path: &Path) -> String {
    let below = path.strip_prefix(root()).expect("below the top folder");
    let names: Vec<_> = below
        .components()
        .map(|name| name.as_os_str().to_string_lossy())
        .collect();
    names.join("/")
}

/// An index with one store.
pub fn index(store: Store) -> Index {
    let index = Index::new();
    index.add(store);
    index
}

/// What `ask` finds, in `order`.
pub fn found_in(index: &Index, ask: &Ask, order: Order) -> Vec<String> {
    let found = index
        .search(ask, order, usize::MAX, &CancelToken::new())
        .expect("it was not cancelled");
    assert_eq!(found.total, found.hits.len());
    found.hits.iter().map(|hit| shown(&hit.path)).collect()
}

/// What `ask` finds in `store`, by the paths.
pub fn found(store: Store, ask: &Ask) -> Vec<String> {
    found_in(&index(store), ask, Order::Path)
}

pub fn has(word: &str) -> AnyOf {
    either(vec![Part::Has(folded(word))])
}

pub fn either(parts: Vec<Part>) -> AnyOf {
    AnyOf { parts, not: false }
}

pub fn not(any: AnyOf) -> AnyOf {
    AnyOf { not: true, ..any }
}

pub fn in_path(word: &str) -> AnyOf {
    either(vec![Part::InPath(folded(word))])
}

/// A question for names that have all of `words`.
pub fn words(words: &[&str]) -> Ask {
    Ask {
        all: words.iter().map(|word| has(word)).collect(),
        ..Ask::default()
    }
}

/// `text` as macOS may write it in a name: the letters of each syllable apart.
pub fn decomposed(text: &str) -> String {
    text.chars()
        .flat_map(|letter| {
            let syllable = u32::from(letter).wrapping_sub(0xac00);
            if syllable >= 11_172 {
                return vec![letter];
            }
            let jamo = |base: u32, at: u32| char::from_u32(base + at).unwrap();
            let mut parts = vec![
                jamo(0x1100, syllable / 588),
                jamo(0x1161, syllable % 588 / 28),
            ];
            if syllable % 28 > 0 {
                parts.push(jamo(0x11a7, syllable % 28));
            }
            parts
        })
        .collect()
}
