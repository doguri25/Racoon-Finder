//! Sorting of directory entries.
//!
//! An entry sorts by the name it shows ([`Entry::shown_name`]: the name the trash kept for an
//! item named by its id there). Names compare with the OS natural order (`rf_platform::NaturalKey`). The OS rules are not
//! guaranteed to be total orders, and since Rust 1.81 `slice::sort_by` may panic on one, so
//! every sort here goes through `stable_order_by`, a merge sort that never panics.

use std::borrow::Borrow;
use std::cmp::Ordering;
use std::ffi::OsStr;
use std::path::Path;
use std::sync::Arc;

use rf_core::{Entry, EntryKind, Facts};
use rf_platform::NaturalKey;

/// What a column sorts by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SortKey {
    /// Natural order of the name: `file2` before `file10`, case-insensitive.
    Name,
    /// The byte length.
    Size,
    /// The modification time; an unknown time sorts first.
    Modified,
    /// The kind (folder, file, symlink, other), then the lowercase extension of a file.
    Kind,
    /// The creation time; an unknown time (a file system that keeps none) sorts first.
    Created,
    /// The lowercase extension alone; none sorts first. Only a file has one, as the 확장자
    /// column shows: not a folder, nor a link, which may lead to a folder (`앨범.2025`).
    Extension,
    /// The last access time, as the listing read it. An unknown time (a provider or a file
    /// system that keeps none) sorts last in either direction: unlike a creation time, which is
    /// missing for every file of a file system or none, an access time is missing here and there,
    /// and those files would otherwise hide the ones used last at the top of a descending sort.
    Accessed,
    /// The folder an item of the trash came from, or a drive's top folder ([`Entry::origin`]),
    /// in the natural order of its path; an unknown one sorts first.
    Origin,
    /// When an item of the trash was trashed ([`Entry::deleted`]); an unknown time sorts first.
    Deleted,
    /// The folder an item is in below the listed one, in the natural order of its path, for a
    /// list of items from below a folder, each named by its path from there
    /// (`보고서/3월/a.txt`); the items right in the folder sort first.
    Folder,
    /// How many pixels a picture or a video has, and of as many how wide it is ([`Facts::size`]).
    /// This and what follows is in the files ([`SortKey::needs_facts`]); what a file does not say
    /// sorts last in either direction.
    Dimensions,
    /// When a photo was taken ([`Facts::taken`]).
    Taken,
    /// How long a sound or a video plays ([`Facts::length`]).
    Length,
    /// Who plays a sound, in the natural order of the names ([`Facts::artist`]).
    Artist,
    /// The album of a sound, in the natural order of the names ([`Facts::album`]).
    Album,
    /// How many pages a document has ([`Facts::pages`]).
    Pages,
}

impl SortKey {
    /// Whether the order by it looks at what is in the files, which an entry does not hold: the
    /// `facts` of [`sort_entries_with`] tell it.
    pub fn needs_facts(self) -> bool {
        matches!(
            self,
            SortKey::Dimensions
                | SortKey::Taken
                | SortKey::Length
                | SortKey::Artist
                | SortKey::Album
                | SortKey::Pages
        )
    }
}

/// What tells the facts of an entry, when they are known.
pub type FactsOf<'a> = &'a dyn Fn(&Entry) -> Option<Arc<Facts>>;

/// Which way a key sorts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SortOrder {
    Ascending,
    Descending,
}

/// One sort column and its direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SortBy {
    pub key: SortKey,
    pub order: SortOrder,
}

/// How a folder listing is ordered.
///
/// Entries compare in this order, and the first difference decides: folders first (when
/// `folders_first`, whatever the direction), `primary`, `secondary`, the natural order of the
/// name ascending, and finally the name bytes ascending.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SortSpec {
    pub primary: SortBy,
    pub secondary: Option<SortBy>,
    pub folders_first: bool,
}

impl Default for SortSpec {
    /// Name ascending, no secondary key, folders first.
    fn default() -> SortSpec {
        SortSpec {
            primary: SortBy {
                key: SortKey::Name,
                order: SortOrder::Ascending,
            },
            secondary: None,
            folders_first: true,
        }
    }
}

impl SortSpec {
    /// Whether the order looks at one of `keys`.
    fn uses(self, keys: &[SortKey]) -> bool {
        keys.contains(&self.primary.key) || self.secondary.is_some_and(|by| keys.contains(&by.key))
    }

    /// Whether the order looks at what is in the files ([`SortKey::needs_facts`]).
    pub fn needs_facts(self) -> bool {
        self.primary.key.needs_facts() || self.secondary.is_some_and(|by| by.key.needs_facts())
    }
}

/// What comparing an entry needs besides the entry itself, built once per entry: what the
/// order at hand looks at, and nothing else.
struct Keys {
    /// The name it shows ([`Entry::shown_name`]).
    name: NaturalKey,
    /// The lowercase extension of a file; empty for one without, and for any other kind.
    extension: String,
    /// The folder it came from, when it has one ([`Entry::origin`]).
    origin: Option<NaturalKey>,
    /// The folder it is in below the listed one, when it is not right in that
    /// ([`SortKey::Folder`]).
    folder: Option<NaturalKey>,
    /// What is in the file, and of it the names.
    facts: Option<Arc<Facts>>,
    artist: Option<NaturalKey>,
    album: Option<NaturalKey>,
}

impl Keys {
    fn new(entry: &Entry, spec: SortSpec, facts: FactsOf<'_>) -> Keys {
        let facts = spec.needs_facts().then(|| facts(entry)).flatten();
        let named = |key, name: Option<&str>| {
            name.filter(|_| spec.uses(&[key]))
                .map(|name| NaturalKey::new(OsStr::new(name)))
        };
        Keys {
            artist: named(
                SortKey::Artist,
                facts.as_ref().and_then(|facts| facts.artist.as_deref()),
            ),
            album: named(
                SortKey::Album,
                facts.as_ref().and_then(|facts| facts.album.as_deref()),
            ),
            facts,
            name: NaturalKey::new(entry.shown_name()),
            origin: entry
                .origin
                .as_deref()
                .filter(|_| spec.uses(&[SortKey::Origin]))
                .map(|origin| NaturalKey::new(origin.as_os_str())),
            extension: entry
                .file_extension()
                .filter(|_| spec.uses(&[SortKey::Kind, SortKey::Extension]))
                .map(|ext| ext.to_string_lossy().to_lowercase())
                .unwrap_or_default(),
            folder: spec
                .uses(&[SortKey::Folder])
                .then(|| Path::new(&entry.name).parent())
                .flatten()
                .map(Path::as_os_str)
                .filter(|folder| !folder.is_empty())
                .map(NaturalKey::new),
        }
    }
}

/// Compares two folders of which either may be none, which sorts first.
fn compare_folders(a: Option<&NaturalKey>, b: Option<&NaturalKey>) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Less,
        (Some(_), None) => Ordering::Greater,
        (Some(a), Some(b)) => a.compare(b),
    }
}

/// The position of an entry kind in a `SortKey::Kind` sort.
fn kind_rank(kind: EntryKind) -> u8 {
    match kind {
        EntryKind::Dir => 0,
        EntryKind::File => 1,
        EntryKind::Symlink => 2,
        EntryKind::Other => 3,
    }
}

/// Compares what may not be known of either entry: that sorts last whatever the direction, and what
/// is known in the direction asked, by `compare`.
fn known_first<T>(
    order: SortOrder,
    a: Option<T>,
    b: Option<T>,
    compare: impl FnOnce(&T, &T) -> Ordering,
) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(a), Some(b)) => match order {
            SortOrder::Ascending => compare(&a, &b),
            SortOrder::Descending => compare(&b, &a),
        },
    }
}

/// Compares by a fact of the files, `of` them.
fn by_fact<T: Ord>(
    order: SortOrder,
    a: &Keys,
    b: &Keys,
    of: impl Fn(&Facts) -> Option<T>,
) -> Ordering {
    let of = |keys: &Keys| keys.facts.as_deref().and_then(&of);
    known_first(order, of(a), of(b), T::cmp)
}

fn compare_by(by: SortBy, a: (&Entry, &Keys), b: (&Entry, &Keys)) -> Ordering {
    let ((entry_a, keys_a), (entry_b, keys_b)) = (a, b);
    let ordering = match by.key {
        // What may not be known keeps to its own rule about the direction.
        SortKey::Accessed => {
            return known_first(by.order, entry_a.accessed, entry_b.accessed, Ord::cmp);
        }
        SortKey::Dimensions => {
            return by_fact(by.order, keys_a, keys_b, |facts| {
                let (width, height) = facts.size?;
                Some((u64::from(width) * u64::from(height), width))
            });
        }
        SortKey::Taken => return by_fact(by.order, keys_a, keys_b, |facts| facts.taken),
        SortKey::Length => return by_fact(by.order, keys_a, keys_b, |facts| facts.length),
        SortKey::Pages => return by_fact(by.order, keys_a, keys_b, |facts| facts.pages),
        SortKey::Artist => {
            let (a, b) = (keys_a.artist.as_ref(), keys_b.artist.as_ref());
            return known_first(by.order, a, b, |a, b| a.compare(b));
        }
        SortKey::Album => {
            let (a, b) = (keys_a.album.as_ref(), keys_b.album.as_ref());
            return known_first(by.order, a, b, |a, b| a.compare(b));
        }
        SortKey::Name => keys_a.name.compare(&keys_b.name),
        SortKey::Size => entry_a.size.cmp(&entry_b.size),
        SortKey::Modified => entry_a.modified.cmp(&entry_b.modified),
        SortKey::Kind => kind_rank(entry_a.kind)
            .cmp(&kind_rank(entry_b.kind))
            .then_with(|| keys_a.extension.cmp(&keys_b.extension)),
        SortKey::Created => entry_a.created.cmp(&entry_b.created),
        SortKey::Extension => keys_a.extension.cmp(&keys_b.extension),
        SortKey::Origin => compare_folders(keys_a.origin.as_ref(), keys_b.origin.as_ref()),
        SortKey::Folder => compare_folders(keys_a.folder.as_ref(), keys_b.folder.as_ref()),
        SortKey::Deleted => entry_a.deleted.cmp(&entry_b.deleted),
    };
    match by.order {
        SortOrder::Ascending => ordering,
        SortOrder::Descending => ordering.reverse(),
    }
}

fn compare_with_keys(spec: SortSpec, a: (&Entry, &Keys), b: (&Entry, &Keys)) -> Ordering {
    let (entry_a, keys_a) = a;
    let (entry_b, keys_b) = b;
    if spec.folders_first {
        let (dir_a, dir_b) = (
            entry_a.kind == EntryKind::Dir,
            entry_b.kind == EntryKind::Dir,
        );
        // A folder sorts first whatever the direction, so this is not reversed below.
        if dir_a != dir_b {
            return if dir_a {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }
    }
    compare_by(spec.primary, a, b)
        .then_with(|| {
            spec.secondary
                .map_or(Ordering::Equal, |by| compare_by(by, a, b))
        })
        .then_with(|| keys_a.name.compare(&keys_b.name))
        .then_with(|| entry_a.name.cmp(&entry_b.name))
}

/// Compares two entries by `spec`, the rule `sort_entries` sorts by.
///
/// It builds the comparison keys on every call, so use it for a single comparison. To sort many
/// entries, use `sort_entries`, and to put some into a sorted list, `merge_entries`. Nothing is
/// known of what is in the files.
pub fn compare_entries(a: &Entry, b: &Entry, spec: &SortSpec) -> Ordering {
    let spec = *spec;
    let keys = |entry| Keys::new(entry, spec, &|_| None);
    compare_with_keys(spec, (a, &keys(a)), (b, &keys(b)))
}

/// Sorts `entries` by `spec`. The sort is stable and does not panic whatever the OS natural
/// order does; the result is always a permutation of the input. Nothing is known of what is in the
/// files ([`sort_entries_with`]).
pub fn sort_entries<T: Borrow<Entry>>(entries: &mut Vec<T>, spec: &SortSpec) {
    sort_entries_with(entries, spec, &|_| None);
}

/// [`sort_entries`] with what `facts` tells of what is in the files, for the orders that look at it
/// ([`SortSpec::needs_facts`]; the others do not ask).
pub fn sort_entries_with<T: Borrow<Entry>>(
    entries: &mut Vec<T>,
    spec: &SortSpec,
    facts: FactsOf<'_>,
) {
    // The keys may be tied to one thread (`NaturalKey` is not `Send` on macOS), so they live
    // only inside this call.
    let keys: Vec<Keys> = entries
        .iter()
        .map(|entry| Keys::new(entry.borrow(), *spec, facts))
        .collect();
    let order = stable_order_by(entries.len(), |a, b| {
        compare_with_keys(
            *spec,
            (entries[a].borrow(), &keys[a]),
            (entries[b].borrow(), &keys[b]),
        )
    });
    let mut slots: Vec<Option<T>> = entries.drain(..).map(Some).collect();
    entries.extend(order.into_iter().filter_map(|index| slots[index].take()));
}

/// Puts `arrived` into `entries`, which are sorted by `spec` and stay so; of equal ones those
/// of `arrived` go first.
///
/// The new ones are sorted among themselves and merged in with one pass over the old ones, a
/// binary search each finding where they go. For `n` entries and `k` new ones that is about
/// `n + k log n` steps, so many at once cost little more than one. `facts` are as in
/// [`sort_entries_with`].
pub fn merge_entries<T: Borrow<Entry>>(
    entries: &mut Vec<T>,
    mut arrived: Vec<T>,
    spec: &SortSpec,
    facts: FactsOf<'_>,
) {
    if arrived.is_empty() {
        return;
    }
    sort_entries_with(&mut arrived, spec, facts);
    // Where each new entry goes among the old ones: the new ones are in order, so each search
    // starts where the last one ended.
    let mut places = Vec::with_capacity(arrived.len());
    let mut start = 0;
    for entry in &arrived {
        let entry: &Entry = entry.borrow();
        let keys = Keys::new(entry, *spec, facts);
        start += entries[start..].partition_point(|old| {
            let old: &Entry = old.borrow();
            let old_keys = Keys::new(old, *spec, facts);
            compare_with_keys(*spec, (old, &old_keys), (entry, &keys)) == Ordering::Less
        });
        places.push(start);
    }
    // One pass that moves the old ones over and puts the new ones in between.
    let mut old = std::mem::take(entries).into_iter();
    entries.reserve(old.len() + arrived.len());
    let mut moved = 0;
    for (entry, place) in arrived.into_iter().zip(places) {
        entries.extend(old.by_ref().take(place - moved));
        moved = place;
        entries.push(entry);
    }
    entries.extend(old);
}

/// Sorts `items` by the names `name` gives them, as `sort_entries` sorts entries by name
/// ascending with no other key and no folders first: the natural order of the name, then its
/// bytes. For a list of names that need no other field of an [`Entry`]. The sort is stable and
/// does not panic whatever the OS natural order does.
pub fn sort_by_name<T>(items: &mut Vec<T>, name: impl Fn(&T) -> &OsStr) {
    // As in `sort_entries`, the keys live only inside this call.
    let keys: Vec<NaturalKey> = items
        .iter()
        .map(|item| NaturalKey::new(name(item)))
        .collect();
    let order = stable_order_by(items.len(), |a, b| {
        keys[a]
            .compare(&keys[b])
            .then_with(|| name(&items[a]).cmp(name(&items[b])))
    });
    let mut slots: Vec<Option<T>> = items.drain(..).map(Some).collect();
    items.extend(order.into_iter().filter_map(|index| slots[index].take()));
}

/// The indices `0..len` in sorted order, by a bottom-up merge sort: adjacent runs of width 1,
/// 2, 4, ... are merged, and on a tie the left element goes first, so the result is stable.
///
/// `cmp(i, j)` compares element `i` with element `j`. It does not have to be a total order:
/// an inconsistent `cmp` gives an unspecified order but never a panic, and every index
/// appears exactly once.
pub(crate) fn stable_order_by(
    len: usize,
    mut cmp: impl FnMut(usize, usize) -> Ordering,
) -> Vec<usize> {
    let mut from: Vec<usize> = (0..len).collect();
    let mut to = vec![0; len];
    let mut width = 1;
    while width < len {
        let mut start = 0;
        while start < len {
            let middle = start.saturating_add(width).min(len);
            let end = middle.saturating_add(width).min(len);
            merge(
                &from[start..middle],
                &from[middle..end],
                &mut to[start..end],
                &mut cmp,
            );
            start = end;
        }
        std::mem::swap(&mut from, &mut to);
        width = width.saturating_mul(2);
    }
    from
}

/// Merges two runs into `out` (as long as both together); on a tie the left one goes first.
fn merge(
    left: &[usize],
    right: &[usize],
    out: &mut [usize],
    cmp: &mut impl FnMut(usize, usize) -> Ordering,
) {
    let (mut l, mut r) = (0, 0);
    for slot in out {
        let take_left = if l == left.len() {
            false
        } else if r == right.len() {
            true
        } else {
            cmp(left[l], right[r]) != Ordering::Greater
        };
        if take_left {
            *slot = left[l];
            l += 1;
        } else {
            *slot = right[r];
            r += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_order_never_panics_on_inconsistent_cmp() {
        let rps = |a: usize, b: usize| match (a % 3, b % 3) {
            (x, y) if x == y => Ordering::Equal,
            (0, 1) | (1, 2) | (2, 0) => Ordering::Less,
            _ => Ordering::Greater,
        };
        let mut order = stable_order_by(1_000, rps);
        order.sort_unstable();
        assert_eq!(order, (0..1_000).collect::<Vec<_>>());
    }

    #[test]
    fn names_sort_as_entries_sort_by_name() {
        let mut names: Vec<(&str, usize)> =
            vec![("b10", 0), ("Alpha", 1), ("b2", 2), ("beta", 3), ("b2", 4)];
        sort_by_name(&mut names, |(name, _)| OsStr::new(name));
        // Natural order, case-insensitive; equal names keep their order.
        assert_eq!(
            names,
            [("Alpha", 1), ("b2", 2), ("b2", 4), ("b10", 0), ("beta", 3)]
        );
        let mut entries: Vec<Entry> = ["b10", "Alpha", "b2", "beta"]
            .into_iter()
            .map(|name| Entry::new(name, EntryKind::Dir))
            .collect();
        sort_entries(&mut entries, &SortSpec::default());
        let mut alone: Vec<&str> = vec!["b10", "Alpha", "b2", "beta"];
        sort_by_name(&mut alone, |name| OsStr::new(name));
        let sorted: Vec<&OsStr> = entries.iter().map(|entry| entry.name.as_os_str()).collect();
        assert_eq!(sorted, alone.iter().map(OsStr::new).collect::<Vec<_>>());
    }

    #[test]
    fn entries_merged_into_a_sorted_list_keep_it_sorted() {
        let entry = |name: &str, kind| Entry::new(name, kind);
        let spec = SortSpec::default();
        let list = |names: &[(&str, EntryKind)]| -> Vec<Entry> {
            names
                .iter()
                .map(|&(name, kind)| entry(name, kind))
                .collect()
        };
        let old = list(&[
            ("d2", EntryKind::Dir),
            ("a1", EntryKind::File),
            ("a10", EntryKind::File),
            ("z", EntryKind::File),
        ]);
        let new = list(&[
            ("zz", EntryKind::File),
            ("a2", EntryKind::File),
            ("d1", EntryKind::Dir),
            ("a11", EntryKind::File),
            ("a", EntryKind::File),
        ]);
        let mut merged = old.clone();
        merge_entries(&mut merged, new.clone(), &spec, &|_| None);
        let mut sorted: Vec<Entry> = old.into_iter().chain(new.clone()).collect();
        sort_entries(&mut sorted, &spec);
        assert_eq!(merged, sorted);
        // Into nothing, and nothing into it.
        let mut empty = Vec::new();
        merge_entries(&mut empty, new, &spec, &|_| None);
        assert_eq!(empty.len(), 5);
        merge_entries(&mut merged, Vec::new(), &spec, &|_| None);
        assert_eq!(merged, sorted);
    }

    #[test]
    fn stable_order_is_stable() {
        let keys = [3, 1, 3, 2, 1, 3];
        assert_eq!(
            stable_order_by(keys.len(), |a, b| keys[a].cmp(&keys[b])),
            [1, 4, 3, 0, 2, 5]
        );
    }
}
