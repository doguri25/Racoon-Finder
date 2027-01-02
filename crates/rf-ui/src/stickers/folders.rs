//! The folders of a disk that have items with a sticker, which clones of the store share.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::collections::btree_map::Range;
use std::iter::Peekable;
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
    parts: Vec<Arc<Part>>,
}

/// The folders of one part, in the order of their ways.
type Part = BTreeMap<Arc<str>, Arc<Folder>>;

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
        let inside = Inside::of(way);
        let own = self.parts.get(part_of(way)).and_then(|part| {
            let own = part.get_key_value(way);
            own.filter(|_| !way.is_empty())
        });
        let inside = self.parts.iter().flat_map(move |part| inside.among(part));
        own.into_iter().chain(inside)
    }

    /// Of the folder at `way` and all below it those that are not as in `older`, each with what it was there:
    /// `None` for one that is not in either. Parts that the two share are not looked at, nor is what is
    /// elsewhere, and a folder that they share costs next to nothing.
    pub(super) fn others_than<'a>(
        &'a self,
        older: &'a Folders,
        way: &str,
    ) -> impl Iterator<Item = (Option<&'a Folder>, Option<&'a Folder>)> + use<'a> {
        // The root is among those below it.
        let own = (!way.is_empty()).then(|| (self.get(way), older.get(way)));
        let inside = Inside::of(way);
        let inside = (0..PARTS).flat_map(move |at| {
            let (now, was) = (self.parts.get(at), older.parts.get(at));
            let same = now.zip(was).is_some_and(|(now, was)| Arc::ptr_eq(now, was));
            let among = |part: Option<&'a Arc<Part>>| {
                let part = part.filter(|_| !same);
                let folders = part.map(|part| inside.among(part));
                folders.unwrap_or_default().peekable()
            };
            InStep {
                now: among(now),
                was: among(was),
            }
        });
        let all = own.into_iter().chain(inside);
        all.filter(|(now, was)| match (now, was) {
            (Some(now), Some(was)) => !Arc::ptr_eq(now, was),
            (now, was) => now.is_some() || was.is_some(),
        })
        .map(|(now, was)| (now.map(|now| &**now), was.map(|was| &**was)))
    }

    /// How many there are.
    pub(super) fn len(&self) -> usize {
        self.parts.iter().map(|part| part.len()).sum()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.parts.iter().all(|part| part.is_empty())
    }
}

/// Where the folders below one are in the order of the ways.
struct Inside {
    from: String,
    /// `None` for the end.
    to: Option<String>,
}

impl Inside {
    /// Those below the folder at `way`, without that itself. All are below the root, which has no name, and
    /// it is among them.
    fn of(way: &str) -> Inside {
        let (from, to) = match way {
            "" => (String::new(), None),
            // `0` comes right after `/`.
            way => (format!("{way}/"), Some(format!("{way}0"))),
        };
        Inside { from, to }
    }

    /// Those of `part`.
    fn among<'a>(&self, part: &'a Part) -> Range<'a, Arc<str>, Arc<Folder>> {
        let to = self.to.as_deref();
        let to = to.map_or(Bound::Unbounded, Bound::Excluded);
        part.range::<str, _>((Bound::Included(self.from.as_str()), to))
    }
}

/// Two lists of folders side by side, those at one way together. To look each up in the other list would take
/// the window's thread too long where there are 100,000.
struct InStep<'a> {
    now: Peekable<Range<'a, Arc<str>, Arc<Folder>>>,
    was: Peekable<Range<'a, Arc<str>, Arc<Folder>>>,
}

impl<'a> Iterator for InStep<'a> {
    type Item = (Option<&'a Arc<Folder>>, Option<&'a Arc<Folder>>);

    fn next(&mut self) -> Option<Self::Item> {
        let next = match (self.now.peek(), self.was.peek()) {
            (None, None) => return None,
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            // Clones share the ways too.
            (Some((now, _)), Some((was, _))) if Arc::ptr_eq(now, was) => Ordering::Equal,
            (Some((now, _)), Some((was, _))) => now.cmp(was),
        };
        let now = self.now.next_if(|_| next.is_le());
        let was = self.was.next_if(|_| next.is_ge());
        Some((now.map(|(_, now)| now), was.map(|(_, was)| was)))
    }
}

/// The part that the folder at `way` is in: FNV-1a, which spreads short texts well.
fn part_of(way: &str) -> usize {
    let hash = way.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    (hash ^ (hash >> 16)) as usize % PARTS
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::time::UNIX_EPOCH;

    use super::*;

    fn folders(ways: &[&str]) -> Folders {
        let mut all = Folders::default();
        for way in ways {
            let make = || Folder {
                way: way.into(),
                ..Folder::default()
            };
            all.or_insert_with(way, make);
        }
        all
    }

    /// What is told as another below `way`, each with whether it is there now and was there before.
    fn others(now: &Folders, older: &Folders, way: &str) -> Vec<(String, bool, bool)> {
        let others = now.others_than(older, way).map(|(now, was)| {
            let way = now.or(was).expect("one of the two").way.to_str();
            (way.expect("text").to_owned(), now.is_some(), was.is_some())
        });
        let mut others: Vec<_> = others.collect();
        others.sort();
        others
    }

    /// The names beside `a` are those that come right before and after what is in it.
    #[test]
    fn what_is_another_is_told_of_a_folder_and_of_those_in_it_alone() {
        let ways = [
            "", "a", "a!", "a!/b", "a.", "a0", "a0/b", "ab", "b", "b/a", "b/a/c", "a/b", "a/b/c",
            "a/d",
        ];
        let older = folders(&ways);
        assert_eq!(others(&older, &older.clone(), ""), []);
        // All are others; some have gone, and some have come.
        let mut now = older.clone();
        for way in ways {
            now.get_mut(way).expect("a folder").found = Some(UNIX_EPOCH);
        }
        for way in ["a/d", "b/a"] {
            now.remove(way);
        }
        for way in ["a/new", "new"] {
            now.or_insert_with(way, || Folder {
                way: way.into(),
                ..Folder::default()
            });
        }
        let told = |ways: &[(&str, bool, bool)]| {
            let told = ways
                .iter()
                .map(|(way, now, was)| ((*way).to_owned(), *now, *was));
            told.collect::<Vec<_>>()
        };
        let in_a = told(&[
            ("a", true, true),
            ("a/b", true, true),
            ("a/b/c", true, true),
            ("a/d", false, true),
            ("a/new", true, false),
        ]);
        assert_eq!(others(&now, &older, "a"), in_a);
        assert_eq!(others(&now, &older, "a/b"), in_a[1..3]);
        assert_eq!(others(&now, &older, "a/b/c"), in_a[2..3]);
        assert_eq!(
            others(&now, &older, "b/a"),
            told(&[("b/a", false, true), ("b/a/c", true, true)])
        );
        assert_eq!(others(&now, &older, "none"), []);
        // All are in the root, and it is one of them.
        let all: BTreeSet<String> = ways
            .iter()
            .copied()
            .chain(["a/new", "new"])
            .map(str::to_owned)
            .collect();
        let of_root = others(&now, &older, "");
        assert_eq!(of_root.len(), all.len());
        assert_eq!(
            of_root
                .into_iter()
                .map(|(way, ..)| way)
                .collect::<BTreeSet<_>>(),
            all
        );
        // Nor is what was not there before, or is no more.
        let none = Folders::default();
        assert_eq!(
            others(&older, &none, "b/a"),
            told(&[("b/a", true, false), ("b/a/c", true, false)])
        );
        assert_eq!(
            others(&none, &older, "b/a"),
            told(&[("b/a", false, true), ("b/a/c", false, true)])
        );
    }
}
