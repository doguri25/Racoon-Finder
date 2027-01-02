//! A search for a label or for tags ([`Sought`]): what wears them is known, so no folder is walked, and the
//! items are looked at where they are ([`Places`]).
//!
//! Before that the disk is asked that the folder of an item is on, once for each folder: another one may have
//! the place of the disk that the item was labeled on, and a file of the same path there is not found. The
//! labels are those of the moment the search began, so nobody waits for them while a disk is asked; what
//! changes meanwhile the list follows ([`Tab::follow_sought`](crate::pane::Tab)).

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::ops::Bound;
use std::path::PathBuf;
use std::sync::Arc;

use rf_core::VPath;
use rf_search::{KnownPlaces, Places, Query, item_path};
use rf_vfs::Vfs;

use super::Snapshot;
use super::wearing::Disks;
use crate::pane::{DeepRequest, Recheck};
use crate::path_key::way_key;
use crate::stickers::Stickers;
use crate::stickers::disks::DiskSeen;
use crate::stickers::wearers::Wearer;

/// The items that wear what is sought, by what their places are found by ([`way_key`]): there is more than one
/// at a place that several disks have had.
pub(super) struct Wearers {
    stickers: Arc<Stickers>,
    disks: Disks,
    known: BTreeMap<String, Vec<Wearer>>,
}

/// Where the files are is not for the log.
impl fmt::Debug for Wearers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Wearers")
            .field("known", &self.known.len())
            .finish_non_exhaustive()
    }
}

impl Wearers {
    fn new(vfs: &Vfs, stickers: &Snapshot, wearers: Vec<Wearer>) -> Wearers {
        let Snapshot(stickers) = stickers;
        let paths = wearers.iter().map(|wearer| &wearer.kept.path);
        let disks = Disks::new(vfs.clone(), Arc::clone(stickers), paths);
        let mut known: BTreeMap<String, Vec<Wearer>> = BTreeMap::new();
        for wearer in wearers {
            let Some(path) = wearer.kept.path.as_local() else {
                continue;
            };
            let there = known.entry(way_key(path)).or_default();
            if !there.contains(&wearer) {
                there.push(wearer);
            }
        }
        Wearers {
            stickers: Arc::clone(stickers),
            disks,
            known,
        }
    }

    /// Whether the disk that `wearer` is on has its place now. Blocks.
    fn is_there(&self, wearer: &Wearer) -> bool {
        let disk = self.disks.of(&wearer.kept.path);
        disk.is_some_and(|disk| self.stickers.is_on(wearer, disk))
    }
}

impl Places for Wearers {
    fn has(&self, path: &VPath) -> bool {
        let known = path
            .as_local()
            .and_then(|path| self.known.get(&way_key(path)));
        known.is_some_and(|there| there.iter().any(|wearer| self.is_there(wearer)))
    }

    fn below(&self, root: &VPath) -> Vec<OsString> {
        let Some(root) = root.as_local() else {
            return Vec::new();
        };
        let depth = root.components().count();
        let mut start = way_key(root);
        if !start.is_empty() {
            start.push('/');
        }
        let from = (Bound::Included(start.as_str()), Bound::Unbounded);
        let below = self.known.range::<str, _>(from);
        let below = below.take_while(|(key, _)| key.starts_with(&start));
        // One for a place, although each of its disks may have written the name in another way.
        let way = |there: &Vec<Wearer>| {
            let path = there.first()?.kept.path.as_local()?;
            let way = path.components().skip(depth);
            Some(way.collect::<PathBuf>().into_os_string())
        };
        below.filter_map(|(_, there)| way(there)).collect()
    }
}

/// The disks that a search asked on its way, which are to be told of before the rows that are on them: these
/// wear their labels and tags then.
#[derive(Default)]
pub(super) struct AskedDisks {
    of: Option<Arc<Wearers>>,
    told: Vec<DiskSeen>,
}

impl AskedDisks {
    /// Those that were asked since the last time.
    pub(super) fn take_new(&mut self) -> Vec<DiskSeen> {
        let all = self.of.as_ref().map(|of| of.disks.all());
        let mut new = all.unwrap_or_default();
        new.retain(|disk| !self.told.contains(disk));
        self.told.extend(new.iter().cloned());
        new
    }
}

/// What the walk of `folder` for `deep` looks for: with the places of what wears what is sought by `stickers`,
/// when it is for some label or tag. And the disks that it asks then.
pub(super) fn query_below(
    vfs: &Vfs,
    folder: &VPath,
    deep: &DeepRequest,
    stickers: &Snapshot,
) -> (Query, AskedDisks) {
    let Some(sought) = deep.sought.as_deref() else {
        return (deep.query.clone(), AskedDisks::default());
    };
    let wearers = stickers.0.sought_below(folder, sought);
    let wearers = Arc::new(Wearers::new(vfs, stickers, wearers));
    let asked = AskedDisks {
        of: Some(Arc::clone(&wearers)),
        told: Vec::new(),
    };
    (with_places(&deep.query, wearers), asked)
}

/// What the look at the items of `asked` looks for, as [`query_below`] says: with the places of these and of
/// what is in them. An item that was one of the rows (`listed`) and was renamed counts as known by its new name
/// even if its label has not followed it there yet.
pub(super) fn query_again(vfs: &Vfs, asked: &Recheck, listed: impl Fn(&OsStr) -> bool) -> Query {
    let Some(sought) = asked.deep.sought.as_deref() else {
        return asked.deep.query.clone();
    };
    let Snapshot(stickers) = &asked.stickers;
    let mut wearers = Vec::new();
    for item in &asked.items {
        let Some(path) = item_path(&asked.folder, &item.name) else {
            continue;
        };
        let mut own = stickers.sought_at(&path, sought);
        if own.is_empty()
            && let Some(was) = item.was.as_deref().filter(|was| listed(was))
            && let Some(was) = item_path(&asked.folder, was)
        {
            own = stickers.sought_at(&was, sought);
            for wearer in &mut own {
                wearer.kept.path = path.clone();
            }
        }
        wearers.extend(own);
        wearers.extend(stickers.sought_below(&path, sought));
    }
    let wearers = Arc::new(Wearers::new(vfs, &asked.stickers, wearers));
    with_places(&asked.deep.query, wearers)
}

fn with_places(query: &Query, wearers: Arc<Wearers>) -> Query {
    Query {
        places: Some(KnownPlaces(wearers)),
        ..query.clone()
    }
}

#[cfg(test)]
mod tests;
