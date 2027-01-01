//! The folders of a disk that have items with a sticker, which clones of the store share.

use std::collections::BTreeMap;
use std::ops::Bound;
use std::sync::Arc;

use super::Folder;

/// The folders, each found by its way from the root of the disk ([`way_key`](crate::path_key::way_key)).
///
/// They are in parts, so that a change after a clone copies the list of one part, and not of 100,000
/// folders: the window makes it, and has no time for that.
#[derive(Clone, Debug, Default)]
pub(super) struct Folders {
    /// [`PARTS`] of them, or none while there are no folders.
    parts: Vec<Arc<BTreeMap<Arc<str>, Arc<Folder>>>>,
}

/// How many parts there are.
const PARTS: usize = 256;

impl Folders {
    pub(super) fn get(&self, way: &str) -> Option<&Arc<Folder>> {
        self.parts.get(part_of(way))?.get(way)
    }

    /// [`Folders::get`], with its way as it is kept.
    pub(super) fn entry(&self, way: &str) -> Option<(&Arc<str>, &Arc<Folder>)> {
        self.parts.get(part_of(way))?.get_key_value(way)
    }

    /// The folder at `way` for a change; `None`, and nothing is copied, when there is none.
    pub(super) fn get_mut(&mut self, way: &str) -> Option<&mut Folder> {
        self.get(way)?;
        let folder = Arc::make_mut(&mut self.parts[part_of(way)]).get_mut(way)?;
        Some(Arc::make_mut(folder))
    }

    /// The folder for a change, made empty by `make` when there is none.
    pub(super) fn or_insert_with(
        &mut self,
        way: &str,
        make: impl FnOnce() -> Folder,
    ) -> &mut Folder {
        if self.parts.is_empty() {
            self.parts.resize_with(PARTS, Arc::default);
        }
        let part = Arc::make_mut(&mut self.parts[part_of(way)]);
        let folder = part
            .entry(Arc::from(way))
            .or_insert_with(|| Arc::new(make()));
        Arc::make_mut(folder)
    }

    pub(super) fn remove(&mut self, way: &str) -> Option<Arc<Folder>> {
        self.get(way)?;
        Arc::make_mut(&mut self.parts[part_of(way)]).remove(way)
    }

    /// All of them, in no order.
    pub(super) fn iter(&self) -> impl Iterator<Item = (&Arc<str>, &Arc<Folder>)> {
        self.parts.iter().flat_map(|part| part.iter())
    }

    /// All of them, in the order of their ways.
    pub(super) fn sorted(&self) -> Vec<(&Arc<str>, &Arc<Folder>)> {
        let mut all: Vec<_> = self.iter().collect();
        all.sort_unstable_by_key(|(way, _)| *way);
        all
    }

    /// The folder at `way` and all below it, in no order.
    pub(super) fn below(
        &self,
        way: &str,
    ) -> impl Iterator<Item = (&Arc<str>, &Arc<Folder>)> + use<'_> {
        // `0` comes right after `/`. All are below the root, which has no name.
        let (from, to) = match way {
            "" => (String::new(), None),
            way => (format!("{way}/"), Some(format!("{way}0"))),
        };
        let own = self.parts.get(part_of(way)).and_then(|part| {
            let own = part.get_key_value(way);
            own.filter(|_| !way.is_empty())
        });
        let inside = self.parts.iter().flat_map(move |part| {
            let to = to.as_deref().map_or(Bound::Unbounded, Bound::Excluded);
            part.range::<str, _>((Bound::Included(from.as_str()), to))
        });
        own.into_iter().chain(inside)
    }

    /// The folders that are not as in `older`, each with what it was there: `None` for one that is not in
    /// either. Parts and folders that the two share are not looked at.
    pub(super) fn others_than<'a>(
        &'a self,
        older: &'a Folders,
    ) -> impl Iterator<Item = (Option<&'a Folder>, Option<&'a Folder>)> {
        (0..PARTS).flat_map(|at| {
            let (now, was) = (self.parts.get(at), older.parts.get(at));
            let same = now.zip(was).is_some_and(|(now, was)| Arc::ptr_eq(now, was));
            let (now, was) = (now.filter(|_| !same), was.filter(|_| !same));
            let changed = now.into_iter().flat_map(move |now| {
                now.iter().filter_map(move |(way, folder)| {
                    let was = was.and_then(|was| was.get(way));
                    let same = was.is_some_and(|was| Arc::ptr_eq(was, folder));
                    (!same).then(|| (Some(&**folder), was.map(|was| &**was)))
                })
            });
            let gone = was.into_iter().flat_map(move |was| {
                let gone = was
                    .iter()
                    .filter(move |(way, _)| now.is_none_or(|now| !now.contains_key(*way)));
                gone.map(|(_, folder)| (None, Some(&**folder)))
            });
            changed.chain(gone)
        })
    }

    /// How many there are.
    pub(super) fn len(&self) -> usize {
        self.parts.iter().map(|part| part.len()).sum()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.parts.iter().all(|part| part.is_empty())
    }
}

/// The part that the folder at `way` is in: FNV-1a, which spreads short texts well.
fn part_of(way: &str) -> usize {
    let hash = way.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    (hash ^ (hash >> 16)) as usize % PARTS
}
