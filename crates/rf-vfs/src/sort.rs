//! Sorting of directory entries.
//!
//! An entry sorts by the name it shows ([`Entry::shown_name`]: the name the trash kept for an
//! item named by its id there). Names compare with the OS natural order (`rf_platform::NaturalKey`). The OS rules are not
//! guaranteed to be total orders, and since Rust 1.81 `slice::sort_by` may panic on one, so
//! every sort here goes through `stable_order_by`, a merge sort that never panics.

use std::borrow::Borrow;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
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
    /// The byte length: of a folder what is in it takes ([`Beside::folder_size`]), when that is known;
    /// one that is not known sorts last in either direction.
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
    /// The label the user gave it, by its number ([`Beside::label`]); none sorts last in either
    /// direction.
    Label,
    /// The tags the user gave it, in the natural order of their names ([`Beside::tags`]); none sorts
    /// last in either direction.
    Tags,
}

impl SortKey {
    /// Whether the order by it looks at what is in the files ([`Beside::facts`]), which have to be read
    /// for it.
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

/// What an order may look at that an entry does not hold. Nothing of it is known unless told here, and it
/// is asked only for an order that looks at it. `()` knows nothing.
pub trait Beside {
    /// What is in the file.
    fn facts(&self, _: &Entry) -> Option<Arc<Facts>> {
        None
    }

    /// How many bytes all that is in the folder takes.
    fn folder_size(&self, _: &Entry) -> Option<u64> {
        None
    }

    /// The number of its label: the lowest sorts first.
    fn label(&self, _: &Entry) -> Option<u8> {
        None
    }

    /// Its tags as one text.
    fn tags(&self, _: &Entry) -> Option<Arc<str>> {
        None
    }
}

impl Beside for () {}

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
///
/// `by_folder` goes before all of them, for a list of what is below a folder, whose entries are
/// named by their paths from there: the entries of one folder are together, the folder's own entry
/// before them and what is in the listed folder itself first of all. The folders are in the natural
/// order of their paths whatever the direction, each before those in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SortSpec {
    pub primary: SortBy,
    pub secondary: Option<SortBy>,
    pub folders_first: bool,
    pub by_folder: bool,
}

impl Default for SortSpec {
    /// Name ascending, no secondary key, folders first, not by folder.
    fn default() -> SortSpec {
        SortSpec {
            primary: SortBy {
                key: SortKey::Name,
                order: SortOrder::Ascending,
            },
            secondary: None,
            folders_first: true,
            by_folder: false,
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

    /// Whether the order looks at the labels or the tags ([`Beside::label`], [`Beside::tags`]).
    pub fn needs_labels(self) -> bool {
        self.uses(&[SortKey::Label, SortKey::Tags])
    }
}

/// The folder whose entries `entry` is among in an order by folder ([`SortSpec::by_folder`]): a
/// folder is with what is in it. Empty for what is in the listed folder itself.
pub fn folder_of_row(entry: &Entry) -> &OsStr {
    let path = Path::new(&entry.name);
    if entry.kind == EntryKind::Dir {
        path.as_os_str()
    } else {
        path.parent().map_or(OsStr::new(""), Path::as_os_str)
    }
}

/// The way to a folder from the listed one, to compare name by name: a folder goes before those in
/// it, which no order of the paths as one text promises (`a`, `a-b`, `a/b`).
struct Way<'a>(Vec<(NaturalKey, &'a OsStr)>);

impl Way<'_> {
    fn new(folder: &OsStr) -> Way<'_> {
        let names = Path::new(folder).iter();
        Way(names.map(|name| (NaturalKey::new(name), name)).collect())
    }

    /// Never equal for two folders: names that the natural order takes for one (`A` and `a`) are
    /// told apart by their bytes, so that the entries of each stay together.
    fn compare(&self, other: &Way<'_>) -> Ordering {
        self.0
            .iter()
            .zip(&other.0)
            .map(|((a, name_a), (b, name_b))| a.compare(b).then_with(|| name_a.cmp(name_b)))
            .find(|ordering| ordering.is_ne())
            .unwrap_or_else(|| self.0.len().cmp(&other.0.len()))
    }
}

/// Where the folder of an entry goes among the others of an order by folder.
enum Group<'a> {
    /// The order is not by folder.
    None,
    /// Its place, in a list whose folders were put in order before its entries are.
    Place(usize),
    Way(Way<'a>),
}

impl Group<'_> {
    fn of(entry: &Entry, spec: SortSpec) -> Group<'_> {
        if spec.by_folder {
            Group::Way(Way::new(folder_of_row(entry)))
        } else {
            Group::None
        }
    }

    fn compare(&self, other: &Group<'_>) -> Ordering {
        match (self, other) {
            (Group::Place(a), Group::Place(b)) => a.cmp(b),
            (Group::Way(a), Group::Way(b)) => a.compare(b),
            _ => Ordering::Equal,
        }
    }
}

/// The folders of `entries`, each with its place in an order by folder.
fn places<T: Borrow<Entry>>(entries: &[T]) -> HashMap<&OsStr, usize> {
    let folders: HashSet<&OsStr> = entries
        .iter()
        .map(|entry| folder_of_row(entry.borrow()))
        .collect();
    let folders: Vec<&OsStr> = folders.into_iter().collect();
    let ways: Vec<Way<'_>> = folders.iter().map(|folder| Way::new(folder)).collect();
    let order = stable_order_by(folders.len(), |a, b| ways[a].compare(&ways[b]));
    let folders = order.into_iter().map(|index| folders[index]);
    folders.zip(0..).collect()
}

/// What comparing an entry needs besides the entry itself, built once per entry: what the
/// order at hand looks at, and nothing else.
struct Keys<'a> {
    group: Group<'a>,
    /// The name it shows ([`Entry::shown_name`]).
    name: NaturalKey,
    /// The lowercase extension of a file; empty for one without, and for any other kind.
    extension: String,
    /// The folder it came from, when it has one ([`Entry::origin`]).
    origin: Option<NaturalKey>,
    /// The folder it is in below the listed one, when it is not right in that
    /// ([`SortKey::Folder`]).
    folder: Option<NaturalKey>,
    /// What is in the file, and of it the names. Few orders look at the names here and below: they are
    /// boxed, since the keys of every order have room for them, and smaller ones sort faster.
    facts: Option<Arc<Facts>>,
    artist: Option<Box<NaturalKey>>,
    album: Option<Box<NaturalKey>>,
    /// How large it is; `None` for a folder of which that is not known.
    size: Option<u64>,
    label: Option<u8>,
    tags: Option<Box<NaturalKey>>,
}

impl Keys<'_> {
    fn new<'a>(
        entry: &'a Entry,
        group: Group<'a>,
        spec: SortSpec,
        beside: &dyn Beside,
    ) -> Keys<'a> {
        let facts = spec.needs_facts().then(|| beside.facts(entry)).flatten();
        let named = |key, name: Option<&str>| {
            name.filter(|_| spec.uses(&[key]))
                .map(|name| Box::new(NaturalKey::new(OsStr::new(name))))
        };
        Keys {
            group,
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
            size: spec
                .uses(&[SortKey::Size])
                .then(|| size_of(entry, beside))
                .flatten(),
            label: spec
                .uses(&[SortKey::Label])
                .then(|| beside.label(entry))
                .flatten(),
            tags: spec
                .uses(&[SortKey::Tags])
                .then(|| beside.tags(entry))
                .flatten()
                .map(|tags| Box::new(NaturalKey::new(OsStr::new(&*tags)))),
        }
    }
}

/// How large `entry` is. What lists a folder seldom knows that of it, and says 0 then; the trash may.
fn size_of(entry: &Entry, beside: &dyn Beside) -> Option<u64> {
    if entry.kind == EntryKind::Dir {
        let told = Some(entry.size).filter(|&size| size > 0);
        beside.folder_size(entry).or(told)
    } else {
        Some(entry.size)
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
    a: &Keys<'_>,
    b: &Keys<'_>,
    of: impl Fn(&Facts) -> Option<T>,
) -> Ordering {
    let of = |keys: &Keys<'_>| keys.facts.as_deref().and_then(&of);
    known_first(order, of(a), of(b), T::cmp)
}

fn compare_by(by: SortBy, a: (&Entry, &Keys<'_>), b: (&Entry, &Keys<'_>)) -> Ordering {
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
            let (a, b) = (keys_a.artist.as_deref(), keys_b.artist.as_deref());
            return known_first(by.order, a, b, |a, b| a.compare(b));
        }
        SortKey::Album => {
            let (a, b) = (keys_a.album.as_deref(), keys_b.album.as_deref());
            return known_first(by.order, a, b, |a, b| a.compare(b));
        }
        SortKey::Size => return known_first(by.order, keys_a.size, keys_b.size, Ord::cmp),
        SortKey::Label => return known_first(by.order, keys_a.label, keys_b.label, Ord::cmp),
        SortKey::Tags => {
            let (a, b) = (keys_a.tags.as_deref(), keys_b.tags.as_deref());
            return known_first(by.order, a, b, |a, b| a.compare(b));
        }
        SortKey::Name => keys_a.name.compare(&keys_b.name),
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

fn compare_with_keys(spec: SortSpec, a: (&Entry, &Keys<'_>), b: (&Entry, &Keys<'_>)) -> Ordering {
    let (entry_a, keys_a) = a;
    let (entry_b, keys_b) = b;
    let by_folder = keys_a.group.compare(&keys_b.group);
    if by_folder.is_ne() {
        return by_folder;
    }
    // The one folder of those in a group by folder is the group's own.
    if spec.folders_first || spec.by_folder {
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
/// known but what the entries hold.
pub fn compare_entries(a: &Entry, b: &Entry, spec: &SortSpec) -> Ordering {
    let spec = *spec;
    let keys_a = Keys::new(a, Group::of(a, spec), spec, &());
    let keys_b = Keys::new(b, Group::of(b, spec), spec, &());
    compare_with_keys(spec, (a, &keys_a), (b, &keys_b))
}

/// Sorts `entries` by `spec`. The sort is stable and does not panic whatever the OS natural
/// order does; the result is always a permutation of the input. Nothing is known but what the
/// entries hold ([`sort_entries_with`]).
pub fn sort_entries<T: Borrow<Entry>>(entries: &mut Vec<T>, spec: &SortSpec) {
    sort_entries_with(entries, spec, &());
}

/// [`sort_entries`] with what `beside` tells of each entry, for the orders that look at it; the others do
/// not ask.
pub fn sort_entries_with<T: Borrow<Entry>>(
    entries: &mut Vec<T>,
    spec: &SortSpec,
    beside: &dyn Beside,
) {
    // The keys may be tied to one thread (`NaturalKey` is not `Send` on macOS), so they live
    // only inside this call.
    let order = {
        // Many entries are in few folders: those are compared once, and then their places.
        let places = spec.by_folder.then(|| places(entries));
        let place = |entry| {
            let places = places.as_ref()?;
            places.get(folder_of_row(entry)).copied()
        };
        let keys: Vec<Keys<'_>> = entries
            .iter()
            .map(|entry| {
                let entry = entry.borrow();
                let group = place(entry).map_or(Group::None, Group::Place);
                Keys::new(entry, group, *spec, beside)
            })
            .collect();
        stable_order_by(entries.len(), |a, b| {
            compare_with_keys(
                *spec,
                (entries[a].borrow(), &keys[a]),
                (entries[b].borrow(), &keys[b]),
            )
        })
    };
    let mut slots: Vec<Option<T>> = entries.drain(..).map(Some).collect();
    entries.extend(order.into_iter().filter_map(|index| slots[index].take()));
}

/// Puts `arrived` into `entries`, which are sorted by `spec` and stay so; of equal ones those
/// of `arrived` go first.
///
/// The new ones are sorted among themselves and merged in with one pass over the old ones, a
/// binary search each finding where they go. For `n` entries and `k` new ones that is about
/// `n + k log n` steps, so many at once cost little more than one. `beside` is as in
/// [`sort_entries_with`], for those that arrive. `placed` tells of `entries` what they were put in
/// order by, which may not be so any more: the search would go astray otherwise.
pub fn merge_entries<T: Borrow<Entry>>(
    entries: &mut Vec<T>,
    mut arrived: Vec<T>,
    spec: &SortSpec,
    placed: &dyn Beside,
    beside: &dyn Beside,
) {
    if arrived.is_empty() {
        return;
    }
    sort_entries_with(&mut arrived, spec, beside);
    // Where each new entry goes among the old ones: the new ones are in order, so each search
    // starts where the last one ended.
    let mut places = Vec::with_capacity(arrived.len());
    let mut start = 0;
    for entry in &arrived {
        let entry: &Entry = entry.borrow();
        let keys = Keys::new(entry, Group::of(entry, *spec), *spec, beside);
        start += entries[start..].partition_point(|old| {
            let old: &Entry = old.borrow();
            let old_keys = Keys::new(old, Group::of(old, *spec), *spec, placed);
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

    /// The names of `rows`, a folder's marked by a slash.
    fn named(rows: &[Entry]) -> Vec<String> {
        let mark = |row: &Entry| if row.kind == EntryKind::Dir { "/" } else { "" };
        rows.iter()
            .map(|row| {
                let names: Vec<&OsStr> = Path::new(&row.name).iter().collect();
                let names: Vec<_> = names.iter().map(|name| name.to_string_lossy()).collect();
                names.join("/") + mark(row)
            })
            .collect()
    }

    /// The rows of `names`, in which a slash at the end tells a folder.
    fn rows(names: &[&str]) -> Vec<Entry> {
        let row = |name: &str| {
            let path: std::path::PathBuf = name.split_terminator('/').collect();
            let mut row = Entry::new(
                path.as_os_str(),
                if name.ends_with('/') {
                    EntryKind::Dir
                } else {
                    EntryKind::File
                },
            );
            row.label = path.file_name().map(OsStr::to_owned);
            row
        };
        names.iter().map(|name| row(name)).collect()
    }

    fn by_folder(order: SortOrder) -> SortSpec {
        SortSpec {
            primary: SortBy {
                key: SortKey::Name,
                order,
            },
            by_folder: true,
            folders_first: false,
            ..SortSpec::default()
        }
    }

    #[test]
    fn rows_gather_by_folder() {
        let up = [
            "2.txt",
            "10.txt",
            "a/",
            "a/1.txt",
            "a/z.txt",
            "a/b/",
            "a/b/3.txt",
            "a/b/c/x",
            "a2/",
            "a10/",
            "a10/y",
        ];
        let mut list = rows(&up);
        list.reverse();
        sort_entries(&mut list, &by_folder(SortOrder::Ascending));
        assert_eq!(named(&list), named(&rows(&up)));
        // The other way, the rows of each folder turn and the folders do not.
        sort_entries(&mut list, &by_folder(SortOrder::Descending));
        assert_eq!(
            named(&list),
            [
                "10.txt",
                "2.txt",
                "a/",
                "a/z.txt",
                "a/1.txt",
                "a/b/",
                "a/b/3.txt",
                "a/b/c/x",
                "a2/",
                "a10/",
                "a10/y",
            ]
        );
        // One by one they go to the same places.
        for order in [SortOrder::Ascending, SortOrder::Descending] {
            let spec = by_folder(order);
            sort_entries(&mut list, &spec);
            let mut merged = Vec::new();
            for row in rows(&up).into_iter().rev() {
                merge_entries(&mut merged, vec![row], &spec, &(), &());
            }
            assert_eq!(named(&merged), named(&list));
            assert!(
                list.windows(2)
                    .all(|two| compare_entries(&two[0], &two[1], &spec) == Ordering::Less)
            );
        }
    }

    /// As texts, `a-b` goes between `a` and `a/b`.
    #[test]
    fn a_folder_is_followed_by_those_in_it() {
        let mut list = rows(&["a/b/1", "a-b/", "a/", "a-b/1", "a/b/", "a/1"]);
        sort_entries(&mut list, &by_folder(SortOrder::Ascending));
        let names = named(&list);
        let first = names.iter().position(|name| name == "a/").expect("a");
        assert_eq!(names[first..first + 4], ["a/", "a/1", "a/b/", "a/b/1"]);
    }

    #[test]
    fn folders_that_differ_in_case_alone_stay_apart() {
        let mut list = rows(&["a/2", "A/1", "a/", "A/3", "A/", "a/B/1", "A/b/2", "a/1"]);
        sort_entries(&mut list, &by_folder(SortOrder::Ascending));
        // Which of the two comes first is the system's to say.
        let mut halves = [&list[..4], &list[4..]].map(named);
        halves.sort_unstable();
        assert_eq!(
            halves,
            [["A/", "A/1", "A/3", "A/b/2"], ["a/", "a/1", "a/2", "a/B/1"],]
        );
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
        merge_entries(&mut merged, new.clone(), &spec, &(), &());
        let mut sorted: Vec<Entry> = old.into_iter().chain(new.clone()).collect();
        sort_entries(&mut sorted, &spec);
        assert_eq!(merged, sorted);
        // Into nothing, and nothing into it.
        let mut empty = Vec::new();
        merge_entries(&mut empty, new, &spec, &(), &());
        assert_eq!(empty.len(), 5);
        merge_entries(&mut merged, Vec::new(), &spec, &(), &());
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
