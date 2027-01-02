//! The items that a search for a label or for tags is about ([`Sought`]): those below a folder, and what is
//! another of them than it was, for a list that shows.
//!
//! No disk is asked here, and the disks that are not there are not told from those that are: only who looks at
//! the one that has the place now can tell whether an item is on it ([`Stickers::is_on`]).

use std::cell::LazyCell;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;

use rf_core::VPath;

use super::wearers::{Wearer, is_same};
use super::{Disk, Folder, Item, Stickers, below_root};
use crate::path_key::way_key;
use crate::search::Sought;

/// How much may be another for it to be told at once ([`Stickers::sought_since`]), on the thread of the window.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Most {
    /// So many items are in the folders in which something is another. One that has none counts as one.
    pub items: usize,
    /// So many of the places are others.
    pub others: usize,
}

/// What meets `sought` of the items of `folder`, in no order.
fn meeting<'a>(
    folder: &'a Folder,
    sought: &'a Sought,
) -> impl Iterator<Item = (&'a OsStr, &'a Item)> {
    let items = folder.items();
    items.filter(move |(_, item)| sought.is_met_by(&item.sticker))
}

impl Stickers {
    /// The items below `folder` that meet `sought`, in no order.
    pub(crate) fn sought_below(&self, folder: &VPath, sought: &Sought) -> Vec<Wearer> {
        let mut all = Vec::new();
        let on = self.disks_of(folder);
        for (at, disk, way) in on.filter(|(_, disk, _)| !disk.lost) {
            for (way, folder) in disk.folders.below(&way) {
                let mut items = meeting(folder, sought).peekable();
                if items.peek().is_none() {
                    continue;
                }
                let Some(place) = disk.place_of(folder) else {
                    continue;
                };
                let here = disk.here && !self.is_covered(at, way);
                all.extend(
                    items.filter_map(|(name, item)| Wearer::new(&place, name, item, at, here)),
                );
            }
        }
        all
    }

    /// The item at `path` when it meets `sought`, once for each disk that has had its place.
    pub(crate) fn sought_at(&self, path: &VPath, sought: &Sought) -> Vec<Wearer> {
        let Some((folder, name)) = path.parent().zip(path.file_name()) else {
            return Vec::new();
        };
        let on = self.disks_of(&folder).filter(|(_, disk, _)| !disk.lost);
        let items = on.filter_map(|(at, disk, way)| {
            // A disk that is mounted in the folder has none of its items.
            way_to(disk, &folder)?;
            let folder = disk.folders.get(&way)?;
            let item = folder.get(name)?;
            let here = disk.here && !self.is_covered(at, &way);
            let wearer = Wearer::new(&disk.place_of(folder)?, name, item, at, here);
            wearer.filter(|_| sought.is_met_by(&item.sticker))
        });
        items.collect()
    }

    /// The places below `folder` where an item meets `sought` that did not with `older`, or no longer does,
    /// in their order, each with the place it had when it was renamed since. `None` when that is more than
    /// `most`.
    pub(crate) fn sought_since(
        &self,
        older: &Stickers,
        folder: &VPath,
        sought: &Sought,
        most: Most,
    ) -> Option<Vec<(VPath, Option<VPath>)>> {
        let mut left = most;
        let mut since = Since::default();
        for (_, disk, way) in self.disks_of(folder).filter(|(_, disk, _)| !disk.lost) {
            if let Some(old) = older.disks.iter().find(|old| is_same(old, disk)) {
                for both in disk.folders.others_than(&old.folders, &way) {
                    since.compare(disk, sought, both, &mut left)?;
                }
            } else {
                for (_, now) in disk.folders.below(&way) {
                    since.compare(disk, sought, (Some(now), None), &mut left)?;
                }
            }
        }
        for (_, old, way) in older.disks_of(folder).filter(|(_, disk, _)| !disk.lost) {
            if !self.disks.iter().any(|disk| is_same(old, disk)) {
                for (_, was) in old.folders.below(&way) {
                    since.compare(old, sought, (None, Some(was)), &mut left)?;
                }
            }
        }
        if since.now.is_empty() && since.was.is_empty() {
            return Some(Vec::new());
        }
        let renamed = self.came().renamed_since(older.came().last());
        let renamed: HashMap<&VPath, &VPath> = renamed.map(|(from, to)| (to, from)).collect();
        // What another disk has at the same place is none of the changes.
        let others = since.now.symmetric_difference(&since.was);
        let others = others.map(|path| (path.clone(), renamed.get(path).copied().cloned()));
        let mut others: Vec<_> = others.collect();
        others.sort_unstable_by(|(one, _), (other, _)| one.as_local().cmp(&other.as_local()));
        Some(others)
    }
}

/// The way from the root of `disk` to `folder`, which is on it; `None` when it is not.
fn way_to(disk: &Disk, folder: &VPath) -> Option<String> {
    let key = way_key(folder.as_local()?);
    below_root(&key, &disk.root_key).map(str::to_owned)
}

/// The places where an item meets what is sought that did not before, and the other way round.
#[derive(Default)]
struct Since {
    now: HashSet<VPath>,
    was: HashSet<VPath>,
}

impl Since {
    /// Takes what is another in a folder of `disk`, which is `both.0` now and was `both.1`. `None` when that
    /// is more than is `left`.
    fn compare(
        &mut self,
        disk: &Disk,
        sought: &Sought,
        both: (Option<&Folder>, Option<&Folder>),
        left: &mut Most,
    ) -> Option<()> {
        let (now, was) = both;
        let has = |folder: Option<&Folder>| folder.map_or(0, |folder| folder.items.len());
        left.items = left.items.checked_sub(has(now).max(has(was)).max(1))?;
        // What is another there may be nothing that is sought: no place is made then.
        let place = LazyCell::new(|| now.or(was).and_then(|folder| disk.place_of(folder)));
        for (of, than, into) in [(now, was, &mut self.now), (was, now, &mut self.was)] {
            let meets = |name: &OsStr| {
                let item = than.and_then(|folder| folder.get(name));
                item.is_some_and(|item| sought.is_met_by(&item.sticker))
            };
            let items = of.into_iter().flat_map(|folder| meeting(folder, sought));
            for (name, _) in items.filter(|(name, _)| !meets(name)) {
                left.others = left.others.checked_sub(1)?;
                into.extend(place.as_ref().and_then(|place| place.join(name).ok()));
            }
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::disks::DiskSeen;
    use super::super::file::to_text;
    use super::super::tests::{add, at, give, items, moved_by_a_job, seen, tag, whole};
    use super::super::{Change, Label, LabelChange};
    use super::*;
    use crate::search::SearchLabel;

    const FEW: Most = Most {
        items: 100,
        others: 100,
    };

    fn red() -> Sought {
        Sought {
            label: SearchLabel::Is(Label::Red),
            tags: Vec::new(),
        }
    }

    fn paths(wearers: &[Wearer]) -> Vec<VPath> {
        let paths: HashSet<&VPath> = wearers.iter().map(|wearer| &wearer.kept.path).collect();
        assert_eq!(paths.len(), wearers.len(), "each once");
        let mut paths: Vec<VPath> = paths.into_iter().cloned().collect();
        paths.sort_by(|one, other| one.as_local().cmp(&other.as_local()));
        paths
    }

    fn places(names: &[&str]) -> Vec<VPath> {
        names.iter().map(|name| at(name)).collect()
    }

    fn disk(id: &str, root: &str) -> DiskSeen {
        DiskSeen::new(Some(id.to_owned()), at(root), true)
    }

    fn store() -> Stickers {
        let mut all = Stickers::default();
        for (folder, names) in [
            ("a", &["1", "sub/"] as &[&str]),
            ("a/sub", &["2", "3"]),
            ("a/sub/deep", &["4"]),
            ("ab", &["5"]),
            ("b", &["6"]),
        ] {
            all.change(&items(folder, names), &give(Label::Red));
        }
        all.change(&items("a/sub", &["blue"]), &give(Label::Blue));
        all.change(&items("a/sub", &["3", "tagged"]), &add(&["trip", "work"]));
        seen(all)
    }

    #[test]
    fn what_is_below_a_folder_is_found_by_what_it_wears() {
        let all = store();
        let red_below = |folder| paths(&all.sought_below(&at(folder), &red()));
        assert_eq!(
            red_below("a"),
            places(&["a/1", "a/sub", "a/sub/2", "a/sub/3", "a/sub/deep/4"])
        );
        assert_eq!(red_below("a/sub/deep"), places(&["a/sub/deep/4"]));
        assert_eq!(red_below("c"), []);
        let sought = |label, tags: &[&str]| {
            let sought = Sought {
                label,
                tags: tags.iter().map(|text| tag(text)).collect(),
            };
            paths(&all.sought_below(&at("a"), &sought))
        };
        assert_eq!(
            sought(SearchLabel::Any, &["Work", "trip"]),
            places(&["a/sub/3", "a/sub/tagged"])
        );
        assert_eq!(sought(SearchLabel::Some, &["trip"]), places(&["a/sub/3"]));
        assert_eq!(sought(SearchLabel::Some, &[]).len(), 6);
        assert_eq!(sought(SearchLabel::Is(Label::Blue), &["trip"]), []);

        let red_at = |path| paths(&all.sought_at(&at(path), &red()));
        assert_eq!(red_at("a/sub/2"), places(&["a/sub/2"]));
        assert_eq!(red_at("a/sub"), places(&["a/sub"]));
        for other in ["a/sub/blue", "a/sub/none", "a", "c/1"] {
            assert_eq!(red_at(other), [], "{other}");
        }
    }

    /// Two sticks have had the same place, and a third is mounted below it. Which of them are there is not
    /// told here.
    #[test]
    fn the_items_of_all_disks_are_among_them() {
        let mut all = Stickers::default();
        for (id, root, folder) in [
            ("one", "e", "e/doc"),
            ("two", "e", "e/doc"),
            ("three", "e/in", "e/in/doc"),
        ] {
            all.disk_seen(&disk(id, root));
            all.change(&items(folder, &[id, "both"]), &give(Label::Red));
            // In another run each: what was given just before a disk tells its name is taken for its own.
            all = whole(&to_text(&all));
        }
        let below = all.sought_below(&at("e"), &red());
        assert_eq!(below.len(), 6);
        let on = |seen: &DiskSeen| {
            let there = below.iter().filter(|one| all.is_on(one, seen));
            paths(&there.cloned().collect::<Vec<_>>())
        };
        assert_eq!(on(&disk("one", "e")), places(&["e/doc/both", "e/doc/one"]));
        assert_eq!(on(&disk("two", "e")), places(&["e/doc/both", "e/doc/two"]));
        assert_eq!(
            on(&disk("three", "e/in")),
            places(&["e/in/doc/both", "e/in/doc/three"])
        );
        assert_eq!(on(&disk("four", "e")), []);
        assert_eq!(all.sought_at(&at("e/doc/both"), &red()).len(), 2);
        assert_eq!(all.sought_at(&at("e/in/doc/both"), &red()).len(), 1);
    }

    #[test]
    fn what_is_another_since_is_told_by_its_place() {
        let before = store();
        let most = |items, others| Most { items, others };
        let since = |now: &Stickers, most| now.sought_since(&before, &at("a"), &red(), most);
        assert_eq!(since(&before, most(0, 0)), Some(Vec::new()));
        let mut now = before.clone();
        let off = Change {
            label: LabelChange::TakeOff,
            ..Change::default()
        };
        now.change(&items("a/sub", &["2"]), &off);
        now.change(&items("a/new", &["7"]), &give(Label::Red));
        // None of these is another for the search.
        now.change(&items("a/sub", &["3"]), &add(&["home"]));
        now.change(&items("a/sub", &["blue"]), &give(Label::Green));
        now.change(&items("b", &["8"]), &give(Label::Red));
        let none = |path: &str| (at(path), None);
        assert_eq!(
            since(&now, FEW),
            Some(vec![none("a/new/7"), none("a/sub/2")])
        );
        // The folders that are another have five items.
        assert!(since(&now, most(5, 2)).is_some());
        assert_eq!(since(&now, most(4, 2)), None);
        assert_eq!(since(&now, most(5, 1)), None);
        // All of them, for a list that was made before the file was read.
        let all = before.sought_since(&Stickers::default(), &at("a"), &red(), FEW);
        assert_eq!(all.expect("few").len(), 5);
        let gone = Stickers::default().sought_since(&before, &at("a"), &red(), FEW);
        assert_eq!(gone.expect("few").len(), 5);
    }

    #[test]
    fn what_was_renamed_is_told_with_the_place_it_had() {
        let before = store();
        let mut now = before.clone();
        moved_by_a_job(&mut now, &[("a/1", "a/one"), ("a/sub/2", "a/2")]);
        let since = now.sought_since(&before, &at("a"), &red(), FEW);
        assert_eq!(
            since,
            Some(vec![
                (at("a/1"), None),
                (at("a/2"), None),
                (at("a/one"), Some(at("a/1"))),
                (at("a/sub/2"), None),
            ])
        );
    }

    /// A disk that is mounted in the folder is looked through as a whole, and the one that the folder is on no
    /// further than that.
    #[test]
    fn what_is_another_on_a_disk_in_the_folder_is_told_too() {
        let mut before = store();
        before.disk_seen(&disk("stick", "a/stick"));
        before.change(&items("a/stick/doc", &["1", "2"]), &give(Label::Red));
        let mut now = before.clone();
        let off = Change {
            label: LabelChange::TakeOff,
            ..Change::default()
        };
        now.change(&items("a/stick/doc", &["2"]), &off);
        now.change(&items("a/stick", &["3"]), &give(Label::Red));
        now.change(&items("a/sub", &["2"]), &off);
        now.change(&items("ab", &["5"]), &off);
        let since = |folder| {
            let since = now.sought_since(&before, &at(folder), &red(), FEW);
            let since = since.expect("few").into_iter();
            since.map(|(path, _)| path).collect::<Vec<_>>()
        };
        assert_eq!(
            since("a"),
            places(&["a/stick/3", "a/stick/doc/2", "a/sub/2"])
        );
        assert_eq!(since("a/stick/doc"), places(&["a/stick/doc/2"]));
        assert_eq!(since("a/sub"), places(&["a/sub/2"]));
        assert_eq!(since("b"), []);
    }

    /// It takes its time as well, and there is no end of them.
    #[test]
    fn a_folder_in_which_nothing_can_be_read_counts_as_one() {
        let before = store();
        let mut now = before.clone();
        let disk = &mut now.disks[0];
        let way = disk.way_to(at("a/odd").as_local().expect("local"));
        disk.folders.or_insert_with(&way_key(&way), || Folder {
            way,
            unread: vec![serde_json::Value::Null],
            ..Folder::default()
        });
        let since = |items| {
            let most = Most { items, others: 0 };
            now.sought_since(&before, &at("a"), &red(), most)
        };
        assert_eq!(since(1), Some(Vec::new()));
        assert_eq!(since(0), None);
    }

    /// What was given before it was known which disk is there comes to that one. Nothing is another then.
    #[test]
    fn a_disk_that_tells_its_name_changes_nothing() {
        let mut before = Stickers::default();
        before.change(&items("a/sub", &["1", "2"]), &give(Label::Red));
        let mut now = before.clone();
        let root = at("a");
        let root = root.as_local().and_then(|path| path.ancestors().last());
        let root = VPath::local(root.expect("a root")).expect("a path");
        now.disk_seen(&DiskSeen::new(Some("one".to_owned()), root, true));
        assert_ne!(before.serial(), now.serial());
        let since = now.sought_since(&before, &at("a"), &red(), FEW);
        assert_eq!(since, Some(Vec::new()));
    }
}
