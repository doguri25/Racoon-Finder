//! What was found out about an FTP server, for all the connections to it: two of them must not tell two
//! times for one file.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::time::{Duration, Instant};

use crate::ftp_list::Item;
use crate::pool::Way;

/// For how long a list stands for what is in its folder, where only a list tells.
const FRESH: Duration = Duration::from_secs(5);

/// That many folders are enough for who goes up and down in them.
const MOST: usize = 4;

/// How far the clock of a server is ahead of the one in Greenwich, which the times in its lists are by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Zone {
    /// It was not asked yet.
    #[default]
    Unasked,
    /// It does not tell. Such times are none.
    Untold,
    /// In seconds.
    Ahead(i64),
}

impl Zone {
    pub(crate) fn ahead(self) -> Option<i64> {
        match self {
            Self::Unasked | Self::Untold => None,
            Self::Ahead(seconds) => Some(seconds),
        }
    }
}

/// None is always: nobody has tried yet.
#[derive(Default)]
pub(crate) struct Known {
    /// Whether it takes EPSV.
    pub(crate) extended: Option<bool>,
    /// Whether it lists with MLSD, and tells of one item with MLST.
    pub(crate) facts: Option<bool>,
    pub(crate) one_fact: Option<bool>,
    /// Whether LIST knows `-a`.
    pub(crate) options: Option<bool>,
    /// Whether it takes SIZE.
    pub(crate) sizes: Option<bool>,
    pub(crate) zone: Zone,
    folders: Vec<Folder>,
    running: Vec<Running>,
    number: u64,
}

/// What is in it are the names of files.
impl fmt::Debug for Known {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Known")
    }
}

/// What a list said a moment ago.
struct Folder {
    way: Way,
    items: HashMap<Vec<u8>, Item>,
    /// What was changed from here since.
    unsure: HashSet<Vec<u8>>,
    since: Instant,
}

/// A list that is being read.
struct Running {
    number: u64,
    way: Way,
    /// What was changed meanwhile: it may have that or not.
    unsure: HashSet<Vec<u8>>,
    is_old: bool,
}

/// What is known of an item without asking.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Kept {
    Item(Item),
    Missing,
    Unknown,
}

impl Known {
    /// A list of the folder `way` is about to be read. The number is for [`ended`](Self::ended).
    pub(crate) fn begun(&mut self, way: &[Vec<u8>]) -> u64 {
        self.number += 1;
        self.running.push(Running {
            number: self.number,
            way: way.to_vec(),
            unsure: HashSet::new(),
            is_old: false,
        });
        self.number
    }

    /// The list `number` has ended, with `items` when all of it has come.
    pub(crate) fn ended(&mut self, number: u64, items: Option<Vec<Item>>) {
        let at = self.running.iter().position(|it| it.number == number);
        let Some(list) = at.map(|at| self.running.swap_remove(at)) else {
            return;
        };
        self.forget_old();
        self.folders.retain(|folder| folder.way != list.way);
        let Some(items) = items.filter(|_| !list.is_old) else {
            return;
        };
        if self.folders.len() == MOST {
            self.folders.remove(0);
        }
        let named = items.into_iter().map(|item| (item.name.clone(), item));
        self.folders.push(Folder {
            way: list.way,
            items: named.collect(),
            unsure: list.unsure,
            since: Instant::now(),
        });
    }

    pub(crate) fn forget_old(&mut self) {
        self.folders.retain(|folder| folder.since.elapsed() < FRESH);
    }

    /// What is at `way`, as its folder said a moment ago.
    pub(crate) fn look(&mut self, way: &[Vec<u8>]) -> Kept {
        self.forget_old();
        let Some((name, above)) = way.split_last() else {
            return Kept::Unknown;
        };
        let folder = self.folders.iter().find(|folder| folder.way == above);
        match folder {
            Some(folder) if !folder.unsure.contains(name) => {
                let item = folder.items.get(name).cloned();
                item.map_or(Kept::Missing, Kept::Item)
            }
            _ => Kept::Unknown,
        }
    }

    /// What is at `way` was changed from here, or may have been.
    pub(crate) fn changed(&mut self, way: &[Vec<u8>]) {
        self.folders.retain(|folder| !folder.way.starts_with(way));
        for list in &mut self.running {
            list.is_old |= list.way.starts_with(way);
        }
        if let Some((name, above)) = way.split_last() {
            let folders = self.folders.iter_mut().map(|it| (&it.way, &mut it.unsure));
            let running = self.running.iter_mut().map(|it| (&it.way, &mut it.unsure));
            for (_, unsure) in folders.chain(running).filter(|(way, _)| *way == above) {
                unsure.insert(name.clone());
            }
        }
    }

    /// What was at `way` is gone for sure.
    pub(crate) fn gone(&mut self, way: &[Vec<u8>]) {
        self.changed(way);
        let Some((name, above)) = way.split_last() else {
            return;
        };
        for folder in self.folders.iter_mut().filter(|it| it.way == above) {
            folder.items.remove(name);
            folder.unsure.remove(name);
        }
    }
}

#[cfg(test)]
mod tests {
    use rf_core::EntryKind;

    use super::*;

    fn way(path: &str) -> Way {
        let names = path.split('/').filter(|name| !name.is_empty());
        names.map(|name| name.as_bytes().to_vec()).collect()
    }

    fn item(name: &str) -> Item {
        Item::new(name.as_bytes(), EntryKind::File)
    }

    fn keep(known: &mut Known, dir: &str, names: &[&str]) {
        let number = known.begun(&way(dir));
        known.ended(number, Some(names.iter().map(|name| item(name)).collect()));
    }

    #[test]
    fn a_list_tells_until_something_is_changed() {
        let mut known = Known::default();
        assert_eq!(known.look(&way("a/b")), Kept::Unknown);
        keep(&mut known, "a", &["b", "c"]);
        assert_eq!(known.look(&way("a/b")), Kept::Item(item("b")));
        assert_eq!(known.look(&way("a/d")), Kept::Missing);
        assert_eq!(known.look(&way("a")), Kept::Unknown);

        known.changed(&way("a/b"));
        known.changed(&way("a/d"));
        known.gone(&way("a/c"));
        assert_eq!(known.look(&way("a/b")), Kept::Unknown);
        assert_eq!(known.look(&way("a/d")), Kept::Unknown);
        assert_eq!(known.look(&way("a/c")), Kept::Missing);

        // With a folder goes what was in it.
        keep(&mut known, "a/b", &["x"]);
        known.changed(&way("a"));
        assert_eq!(known.look(&way("a/b/x")), Kept::Unknown);
        assert_eq!(known.look(&way("a/c")), Kept::Unknown);
    }

    #[test]
    fn a_change_during_a_list_is_not_lost() {
        let mut known = Known::default();
        let number = known.begun(&way("a"));
        let below = known.begun(&way("a/b"));
        known.gone(&way("a/c"));
        known.changed(&way("a/b"));
        known.ended(number, Some(vec![item("b"), item("c"), item("d")]));
        known.ended(below, Some(vec![item("x")]));
        assert_eq!(known.look(&way("a/b")), Kept::Unknown);
        assert_eq!(known.look(&way("a/c")), Kept::Unknown);
        assert_eq!(known.look(&way("a/d")), Kept::Item(item("d")));
        assert_eq!(known.look(&way("a/b/x")), Kept::Unknown);
        // One that broke off says nothing, and what was there before is old.
        let number = known.begun(&way("a"));
        known.ended(number, None);
        assert_eq!(known.look(&way("a/d")), Kept::Unknown);
    }

    #[test]
    fn only_a_few_folders_are_kept() {
        let mut known = Known::default();
        for dir in ["a", "b", "c", "d", "e"] {
            keep(&mut known, dir, &["x"]);
        }
        assert_eq!(known.look(&way("a/x")), Kept::Unknown);
        assert_eq!(known.look(&way("b/x")), Kept::Item(item("x")));
        assert_eq!(known.look(&way("e/x")), Kept::Item(item("x")));
    }
}
