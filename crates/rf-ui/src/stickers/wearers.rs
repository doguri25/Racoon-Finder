//! All that wears one label or one tag, wherever it is, for the list of it ([`crate::gathered`]); and what is
//! done to all of it at once, on the disks that are not there too: a tag gets another name, or it or a label
//! comes off everywhere.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::sync::Arc;

use rf_core::VPath;
use rf_jobs::HistoryOrder;

use super::disks::DiskSeen;
use super::past::{Apart, Said, Was};
use super::{Changed, Disk, Folder, Item, Sticker, Stickers, Tag, Wears, below_root};
use crate::collections::{Kept, row_name};
use crate::gathered::away_name;
use crate::path_key::way_key;

/// An item that wears something.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Wearer {
    pub(crate) kept: Kept,
    /// The disk it is on is taken to be there, and no other has its place.
    pub(crate) here: bool,
    /// Which disk that is, among those that are known.
    disk: usize,
    /// It got what it wears in this run, and no worker has looked at it since: it is on the disk that was
    /// there then, whichever that was.
    given: bool,
}

impl Wearer {
    /// The item `item`, called `name` in the folder at `place`, on the disk `disk` of those that are known.
    /// `here`: that one is taken to be there, and no other has its place.
    pub(super) fn new(
        place: &VPath,
        name: &OsStr,
        item: &Item,
        disk: usize,
        here: bool,
    ) -> Option<Wearer> {
        Some(Wearer {
            kept: Kept {
                path: place.join(name).ok()?,
                dir: item.dir,
            },
            here,
            disk,
            given: here && item.proof.is_none(),
        })
    }
}

/// What came about since a list of all that wears something was made.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct WornSince {
    /// The names of the rows that do not wear it any more, be their disks there or not.
    pub(crate) gone: HashSet<OsString>,
    /// Something else wears it now, or so much is another that it has to be listed again.
    pub(crate) more: bool,
}

/// Whether two stores mean the same root of the same disk with these.
pub(super) fn is_same(one: &Disk, other: &Disk) -> bool {
    one.id == other.id && one.root_key == other.root_key && one.lost == other.lost
}

/// Whether something in the folder at `way` of `disk`, or below it, wears `what`.
fn any_below(disk: &Disk, way: &str, what: &Wears) -> bool {
    let mut folders = disk.folders.below(way);
    folders.any(|(_, folder)| wearing(folder, what).next().is_some())
}

/// What wears `what` of the items of `folder`, in no order.
fn wearing<'a>(folder: &'a Folder, what: &'a Wears) -> impl Iterator<Item = (&'a OsStr, &'a Item)> {
    folder
        .items()
        .filter(move |(_, item)| item.sticker.wears(what))
}

impl Sticker {
    /// Whether the two are the same to the letter: a tag may be written otherwise and be one.
    pub(super) fn is_as(&self, other: &Sticker) -> bool {
        let mut tags = self.tags.iter().zip(&other.tags);
        self.label == other.label
            && self.tags.len() == other.tags.len()
            && tags.all(|(one, other)| one.text() == other.text())
    }
}

impl Disk {
    /// What the rows of its items are told from those of others by while it is not there.
    fn away_id(&self) -> &str {
        match &self.id {
            Some(id) => id,
            // What was given on disks that nobody can tell any more.
            None if self.lost => "-",
            None => "",
        }
    }
}

impl Stickers {
    /// How many items wear `what`, on all disks that are known.
    pub(crate) fn count(&self, what: &Wears) -> usize {
        match what {
            Wears::Label(label) => self.used.label(*label),
            Wears::Tag(tag) => self.used.tags.get(tag).copied().unwrap_or_default(),
        }
    }

    /// Whether the item at `path` wears `what`, on the disk that is there or on another one that has had its
    /// place.
    pub(crate) fn is_worn_at(&self, path: &VPath, what: &Wears) -> bool {
        self.worn_at(path, what, |_, _| true)
    }

    /// Whether the item at `path` wears `what` on the disk `seen`, which has its place now: another one may
    /// have had it when that was given.
    pub(crate) fn is_worn_on(&self, path: &VPath, what: &Wears, seen: &DiskSeen) -> bool {
        let root = seen.root.as_local().map(way_key);
        self.worn_at(path, what, |disk, item| {
            // No worker has told yet which disk it was given on: the one that was there.
            let given = disk.here && item.proof.is_none();
            let same = disk.id == seen.id && root.as_deref() == Some(disk.root_key.as_str());
            !disk.lost && (given || same)
        })
    }

    /// Whether an item at `path` wears `what`, of those on the known disks for which `is_it` holds.
    fn worn_at(&self, path: &VPath, what: &Wears, is_it: impl Fn(&Disk, &Item) -> bool) -> bool {
        let path = path.as_local();
        let Some((folder, name)) = path.and_then(|path| path.parent().zip(path.file_name())) else {
            return false;
        };
        let key = way_key(folder);
        self.disks.iter().any(|disk| {
            let way = below_root(&key, &disk.root_key);
            let folder = way.and_then(|way| disk.folders.get(way));
            let item = folder.and_then(|folder| folder.get(name));
            item.is_some_and(|item| item.sticker.wears(what) && is_it(disk, item))
        })
    }

    /// `tag` as it is written on the items that have it.
    pub(crate) fn spelled(&self, tag: &Tag) -> Tag {
        self.used.spelled(tag)
    }

    /// The folders in which something wears `what`, by what tells them from others: where they are, or were
    /// when their disks are not there.
    pub(crate) fn folders_wearing(&self, what: &Wears) -> HashMap<OsString, Arc<Folder>> {
        let disks = self.disks.iter().enumerate();
        let folders = disks.flat_map(|(at, disk)| {
            let folders = disk.folders.iter();
            let worn = folders.filter(|(_, folder)| wearing(folder, what).next().is_some());
            worn.filter_map(move |(way, folder)| {
                let place = disk.place_of(folder)?;
                let place = place.as_local()?;
                let here = disk.here && !self.is_covered(at, way);
                let name = if here {
                    place.as_os_str().to_owned()
                } else {
                    away_name(disk.away_id(), place)
                };
                Some((name, Arc::clone(folder)))
            })
        });
        folders.collect()
    }

    /// All items that wear `what`, on every disk that is known, those of each in the order of their places.
    pub(crate) fn wearers(&self, what: &Wears) -> Vec<Wearer> {
        let all = self.wearers_with(what).into_iter();
        all.map(|(wearer, _)| wearer).collect()
    }

    /// [`Stickers::wearers`], each with all that it wears.
    pub(crate) fn wearers_with<'a>(&'a self, what: &'a Wears) -> Vec<(Wearer, &'a Sticker)> {
        let mut all = Vec::new();
        for (at, disk) in self.disks.iter().enumerate() {
            for (way, folder) in disk.folders.sorted() {
                let mut worn: Vec<_> = wearing(folder, what).collect();
                if worn.is_empty() {
                    continue;
                }
                let Some(place) = disk.place_of(folder) else {
                    continue;
                };
                worn.sort_unstable_by_key(|(name, _)| *name);
                let here = disk.here && !self.is_covered(at, way);
                let worn = worn.into_iter().filter_map(|(name, item)| {
                    let wearer = Wearer::new(&place, name, item, at, here)?;
                    Some((wearer, &item.sticker))
                });
                all.extend(worn);
            }
        }
        all
    }

    /// The name of the row of `wearer` while its disk is not there.
    pub(crate) fn away_name(&self, wearer: &Wearer) -> OsString {
        let path = wearer.kept.path.as_local().unwrap_or(Path::new(""));
        away_name(self.disks[wearer.disk].away_id(), path)
    }

    /// Whether `wearer` is on the disk `seen`, which has its place now.
    pub(crate) fn is_on(&self, wearer: &Wearer, seen: &DiskSeen) -> bool {
        let disk = &self.disks[wearer.disk];
        if disk.lost {
            return false;
        }
        let root = seen.root.as_local().map(way_key);
        wearer.given || disk.id == seen.id && root.as_deref() == Some(disk.root_key.as_str())
    }

    /// What is another in a list of all that wears `what` than it was with `older`. Folders with more than
    /// `most` items together are not looked through: it is listed again then.
    pub(crate) fn worn_since(&self, older: &Stickers, what: &Wears, most: usize) -> WornSince {
        let again = WornSince {
            more: true,
            ..WornSince::default()
        };
        if self.has_other_disks(older, what) {
            return again;
        }
        let mut since = WornSince::default();
        let mut left = most;
        for disk in &self.disks {
            let Some(old) = older.disks.iter().find(|old| is_same(old, disk)) else {
                continue;
            };
            for (now, was) in disk.folders.others_than(&old.folders, "") {
                let has = |folder: Option<&Folder>| folder.map_or(0, |folder| folder.items.len());
                match left.checked_sub(has(now).max(has(was))) {
                    Some(rest) => left = rest,
                    None => return again,
                }
                let wears = |folder: Option<&Folder>, name: &OsStr| {
                    let item = folder.and_then(|folder| folder.get(name));
                    item.is_some_and(|item| item.sticker.wears(what))
                };
                let new = now.map(|folder| wearing(folder, what));
                let mut new = new.into_iter().flatten();
                since.more |= new.any(|(name, _)| !wears(was, name));
                let Some((was, place)) = was.and_then(|was| Some((was, old.place_of(was)?))) else {
                    continue;
                };
                for (name, _) in wearing(was, what).filter(|(name, _)| !wears(now, name)) {
                    if let Ok(path) = place.join(name) {
                        let file = path.as_local().unwrap_or(Path::new(""));
                        // The worker may have found its disk away, which nobody else knows.
                        since.gone.insert(away_name(old.away_id(), file));
                        since.gone.insert(row_name(&path));
                    }
                }
            }
        }
        since
    }

    /// Whether what wears `what` is on other disks than it was with `older`, or others of them are there, or
    /// have the places of others.
    fn has_other_disks(&self, older: &Stickers, what: &Wears) -> bool {
        let differ = |one: &Stickers, other: &Stickers| {
            one.disks.iter().any(|disk| {
                let there = other.disks.iter().find(|there| is_same(there, disk));
                let is_as = there.is_some_and(|there| there.here == disk.here);
                let covers = || {
                    let around = one.disks.iter().filter(|around| {
                        around.here && around.root_key.len() < disk.root_key.len()
                    });
                    let mut ways = around.filter_map(|around| {
                        let way = below_root(&disk.root_key, &around.root_key)?;
                        Some((around, way))
                    });
                    disk.here && ways.any(|(around, way)| any_below(around, way, what))
                };
                !is_as && (any_below(disk, "", what) || covers())
            })
        };
        differ(self, older) || differ(older, self)
    }

    /// Calls the tag `from` `to`, on every item that has it, on the disks that are not there too. When another
    /// tag is called so, the two are one from then on. It is one step to undo, when the engine's history was
    /// as `order` says.
    pub fn rename_tag(&mut self, from: &Tag, to: Tag, order: HistoryOrder) -> Changed {
        // It is written as the one that is there.
        let to = if to == *from {
            to
        } else {
            self.used.spelled(&to)
        };
        let from = self.used.spelled(from);
        let renamed = |sticker: &Sticker| {
            let has_both = from != to && sticker.tags.contains(&to);
            let tags = sticker.tags.iter().filter_map(|tag| {
                if *tag == from {
                    (!has_both).then(|| to.clone())
                } else {
                    Some(tag.clone())
                }
            });
            Sticker {
                label: sticker.label,
                tags: tags.collect(),
            }
        };
        let items = self.wear_everywhere(&Wears::Tag(from.clone()), None, &renamed);
        let changed = items.len();
        self.used.spell(&to);
        self.note(items, Said::Tags, order, None, Some((from, to)));
        Changed {
            items: changed,
            over: 0,
        }
    }

    /// Takes `what` off all that wears it, as [`Stickers::rename_tag`] does.
    pub fn take_off_everywhere(&mut self, what: &Wears, order: HistoryOrder) -> Changed {
        let items = self.wear_everywhere(what, None, &|sticker| sticker.without(what));
        let changed = items.len();
        self.note(items, Said::of(what), order, None, None);
        Changed {
            items: changed,
            over: 0,
        }
    }

    /// Takes `what` off the items whose rows are called one of `names` while their disks are not there. It is
    /// one step with the one that has the stamp `more_of`.
    pub fn take_off_away(
        &mut self,
        names: &HashSet<OsString>,
        what: &Wears,
        order: HistoryOrder,
        more_of: Option<u64>,
    ) -> Changed {
        let items = self.wear_everywhere(what, Some(names), &|sticker| sticker.without(what));
        let changed = items.len();
        self.note(items, Said::of(what), order, more_of, None);
        Changed {
            items: changed,
            over: 0,
        }
    }

    /// All that wears `what` wears what `make` makes of it from now on, or of that alone what has its row
    /// called one of `names` while its disk is not there. What was changed by that.
    fn wear_everywhere(
        &mut self,
        what: &Wears,
        names: Option<&HashSet<OsString>>,
        make: &dyn Fn(&Sticker) -> Sticker,
    ) -> Vec<Was> {
        let now = self.now();
        let mut all = Vec::new();
        for at in 0..self.disks.len() {
            let folders = self.disks[at].folders.iter();
            let ways: Vec<Arc<str>> = folders
                .filter(|(_, folder)| wearing(folder, what).next().is_some())
                .map(|(way, _)| Arc::clone(way))
                .collect();
            for way in ways {
                let here = self.disks[at].here && !self.is_covered(at, &way);
                let disk = &mut self.disks[at];
                let Some(folder) = disk.folders.get(&way) else {
                    continue;
                };
                let Some(place) = disk.place_of(folder) else {
                    continue;
                };
                let apart = (!here).then(|| {
                    Arc::new(Apart {
                        id: disk.id.clone(),
                        root: disk.root.clone(),
                        root_key: disk.root_key.clone(),
                        keeps_ids: disk.keeps_ids,
                        lost: disk.lost,
                        way: folder.way.clone(),
                    })
                });
                let changed = wearing(folder, what).filter_map(|(name, item)| {
                    let path = place.join(name).ok()?;
                    if let Some(names) = names
                        && !names.contains(&away_name(disk.away_id(), path.as_local()?))
                    {
                        return None;
                    }
                    let after = make(&item.sticker);
                    let apart = apart.clone();
                    (!item.sticker.is_as(&after)).then(|| Was {
                        path,
                        dir: item.dir,
                        before: item.sticker.clone(),
                        after,
                        apart: apart.map(|apart| (apart, item.proof.unwrap_or_default())),
                    })
                });
                let changed: Vec<Was> = changed.collect();
                if let Some(folder) = disk.folders.get_mut(&way) {
                    for item in &changed {
                        self.used.take(&item.before);
                        self.used.add(&item.after);
                        if let Some(name) = item.path.file_name() {
                            folder.put(name, item.dir, item.after.clone(), now);
                        }
                    }
                    if folder.is_empty() {
                        disk.folders.remove(&way);
                    }
                }
                all.extend(changed);
            }
        }
        if !all.is_empty() {
            self.changed();
        }
        all
    }
}

impl Sticker {
    /// It, but for `what`.
    fn without(&self, what: &Wears) -> Sticker {
        let mut left = self.clone();
        match what {
            Wears::Label(label) => left.label = left.label.filter(|own| own != label),
            Wears::Tag(tag) => left.tags.retain(|own| own != tag),
        }
        left
    }
}

impl Said {
    /// What a step is about that is done to `what`.
    pub(crate) fn of(what: &Wears) -> Said {
        match what {
            Wears::Label(_) => Said::Label,
            Wears::Tag(_) => Said::Tags,
        }
    }
}

#[cfg(test)]
mod tests;
