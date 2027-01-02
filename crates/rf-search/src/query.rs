//! What a search looks for ([`Query`]) and where it looks ([`Scope`]).

use std::ffi::OsString;
use std::fmt;
use std::sync::Arc;
use std::time::SystemTime;

use rf_core::{Attributes, Entry, EntryKind, VPath};
use rf_vfs::VisibilityFilter;

use crate::content::ContentPattern;
use crate::pattern::NamePattern;

/// Which kinds of items a search finds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kinds {
    #[default]
    All,
    /// Everything but folders. A link counts as a file, wherever it leads: a listing does not
    /// tell that.
    Files,
    Folders,
    /// Files with one of these extensions, written in lower case without a dot.
    Extensions(&'static [&'static str]),
}

impl Kinds {
    fn matches(self, entry: &Entry) -> bool {
        match self {
            Kinds::All => true,
            Kinds::Files => entry.kind != EntryKind::Dir,
            Kinds::Folders => entry.kind == EntryKind::Dir,
            Kinds::Extensions(extensions) => entry.file_extension().is_some_and(|ext| {
                let ext = ext.to_string_lossy().to_lowercase();
                extensions.contains(&ext.as_str())
            }),
        }
    }
}

/// How large a file is, in bytes, both ends included. With either end only a file matches: a
/// folder's size is not known, and nothing else has one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SizeRange {
    pub min: Option<u64>,
    pub max: Option<u64>,
}

impl SizeRange {
    fn matches(self, entry: &Entry) -> bool {
        if self == SizeRange::default() {
            return true;
        }
        entry.kind == EntryKind::File
            && self.min.is_none_or(|min| entry.size >= min)
            && self.max.is_none_or(|max| entry.size <= max)
    }
}

/// Which time of an item a [`TimeRange`] is about.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TimeBy {
    #[default]
    Modified,
    Created,
}

/// When an item was changed or made: from `from` on, and before `until`. With either end an
/// item whose time is not known does not match.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TimeRange {
    pub by: TimeBy,
    pub from: Option<SystemTime>,
    pub until: Option<SystemTime>,
}

impl TimeRange {
    fn matches(self, entry: &Entry) -> bool {
        if self.from.is_none() && self.until.is_none() {
            return true;
        }
        let time = match self.by {
            TimeBy::Modified => entry.modified,
            TimeBy::Created => entry.created,
        };
        time.is_some_and(|time| {
            self.from.is_none_or(|from| time >= from) && self.until.is_none_or(|until| time < until)
        })
    }
}

/// Places that are known without a walk, as those of the items with a label are. A search for them reads
/// no folder: it looks at them alone, however large the tree is that they are in.
pub trait Places: Send + Sync + fmt::Debug {
    /// Whether `path` is one of them, asked before it is looked at. It may ask the disk which one it is:
    /// another one than the one that was meant may have the place now.
    fn has(&self, path: &VPath) -> bool;

    /// Those below `root`, by their ways from it (`보고서/3월/a.txt`), in any order and without a look at a
    /// disk: [`Places::has`] is asked about each. One that is there twice counts once.
    fn below(&self, root: &VPath) -> Vec<OsString>;
}

/// The places a [`Query`] is for. Two are the same when they are one and the same object: what they
/// hold is not compared.
#[derive(Clone, Debug)]
pub struct KnownPlaces(pub Arc<dyn Places>);

impl PartialEq for KnownPlaces {
    fn eq(&self, other: &KnownPlaces) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for KnownPlaces {}

/// What a search looks for: an item that meets every condition. The default one has none, and
/// every item meets it (the flat view, FIND-06).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    /// The item's name, without the folders it is in.
    pub name: Option<NamePattern>,
    pub kinds: Kinds,
    pub size: SizeRange,
    pub time: TimeRange,
    /// Attributes the item has, each of them.
    pub attributes: Attributes,
    /// Text the item holds; only a file holds any.
    pub content: Option<ContentPattern>,
    /// The item is at one of these places; `None` for anywhere. [`Query::matches_entry`] does not look
    /// at it, as an entry does not tell where it is: the walk does.
    pub places: Option<KnownPlaces>,
}

impl Query {
    /// Whether `entry`, as a listing gives it, meets every condition but the content's, which
    /// takes reading the file ([`Query::reads_content`]), and that of the place.
    pub fn matches_entry(&self, entry: &Entry) -> bool {
        self.kinds.matches(entry)
            && self.size.matches(entry)
            && self.time.matches(entry)
            && entry.attributes.contains(self.attributes)
            && (self.content.is_none() || entry.kind == EntryKind::File)
            && self
                .name
                .as_ref()
                .is_none_or(|name| name.matches(entry.shown_name()))
    }

    /// Whether a file must be read to tell.
    pub fn reads_content(&self) -> bool {
        self.content.is_some()
    }
}

/// Where a search looks, below the folder it starts in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scope {
    /// How many folders deep: 0 for the folder's own items alone, 1 for those of its subfolders
    /// too; `None` for all the way.
    pub depth: Option<u32>,
    /// Folders whose names match are left out, with everything in them.
    pub excluded: Option<NamePattern>,
    /// Items it hides are left out, and a hidden folder with everything in it.
    pub visibility: VisibilityFilter,
}

impl Scope {
    /// Whether a walk takes the item `entry` of a folder it reads for one that is there: not a
    /// hidden one it is not to show, nor a folder that is left out.
    pub fn lets_in(&self, entry: &Entry) -> bool {
        let left_out = entry.kind == EntryKind::Dir
            && self
                .excluded
                .as_ref()
                .is_some_and(|names| names.matches(&entry.name));
        self.visibility.is_visible(entry) && !left_out
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use rf_core::Os;

    use super::*;
    use crate::pattern::PatternSyntax;

    fn entry(name: &str, kind: EntryKind, size: u64) -> Entry {
        let mut entry = Entry::new(name, kind);
        entry.size = size;
        entry
    }

    fn at(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }

    #[test]
    fn a_query_without_conditions_takes_everything() {
        for kind in [
            EntryKind::File,
            EntryKind::Dir,
            EntryKind::Symlink,
            EntryKind::Other,
        ] {
            assert!(Query::default().matches_entry(&entry("a", kind, 0)));
        }
        assert!(!Query::default().reads_content());
    }

    #[test]
    fn the_name_is_the_item_s_own_without_its_folders() {
        let query = Query {
            name: NamePattern::new("보고", PatternSyntax::Loose, true, Os::Other).expect("fine"),
            ..Query::default()
        };
        let mut found = entry("보고/a.txt", EntryKind::File, 0);
        found.label = Some("a.txt".into());
        assert!(!query.matches_entry(&found));
        assert!(query.matches_entry(&entry("보고서.txt", EntryKind::File, 0)));
    }

    #[test]
    fn kinds_tell_folders_files_and_extensions() {
        let items = [
            entry("d.jpg", EntryKind::Dir, 0),
            entry("a.JPG", EntryKind::File, 0),
            entry("b.txt", EntryKind::File, 0),
            entry("l.jpg", EntryKind::Symlink, 0),
        ];
        let found = |kinds| {
            let query = Query {
                kinds,
                ..Query::default()
            };
            items
                .iter()
                .filter(|entry| query.matches_entry(entry))
                .map(|entry| entry.name.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(found(Kinds::Folders), ["d.jpg"]);
        assert_eq!(found(Kinds::Files), ["a.JPG", "b.txt", "l.jpg"]);
        assert_eq!(found(Kinds::Extensions(&["jpg", "png"])), ["a.JPG"]);
    }

    #[test]
    fn a_size_is_a_file_s_with_both_ends_included() {
        let sized = |min, max| Query {
            size: SizeRange { min, max },
            ..Query::default()
        };
        let file = |size| entry("a", EntryKind::File, size);
        assert!(sized(Some(10), Some(20)).matches_entry(&file(10)));
        assert!(sized(Some(10), Some(20)).matches_entry(&file(20)));
        assert!(!sized(Some(10), Some(20)).matches_entry(&file(9)));
        assert!(!sized(Some(10), Some(20)).matches_entry(&file(21)));
        assert!(sized(None, Some(0)).matches_entry(&file(0)));
        // A folder and a link have no size to compare.
        assert!(!sized(None, Some(10)).matches_entry(&entry("d", EntryKind::Dir, 0)));
        assert!(!sized(None, Some(10)).matches_entry(&entry("l", EntryKind::Symlink, 0)));
    }

    #[test]
    fn a_time_range_ends_before_its_end_and_needs_a_known_time() {
        let query = |by, from: Option<u64>, until: Option<u64>| Query {
            time: TimeRange {
                by,
                from: from.map(at),
                until: until.map(at),
            },
            ..Query::default()
        };
        let mut item = entry("a", EntryKind::File, 0);
        item.modified = Some(at(100));
        let modified = |from, until| query(TimeBy::Modified, from, until);
        assert!(modified(Some(100), Some(101)).matches_entry(&item));
        assert!(!modified(Some(50), Some(100)).matches_entry(&item));
        assert!(!modified(Some(101), None).matches_entry(&item));
        // Its creation time is not known.
        assert!(!query(TimeBy::Created, Some(0), None).matches_entry(&item));
        assert!(query(TimeBy::Created, None, None).matches_entry(&item));
    }

    #[test]
    fn attributes_are_each_needed() {
        let query = Query {
            attributes: Attributes::READONLY | Attributes::HIDDEN,
            ..Query::default()
        };
        let mut item = entry("a", EntryKind::File, 0);
        item.attributes = Attributes::READONLY;
        assert!(!query.matches_entry(&item));
        item.attributes = Attributes::READONLY | Attributes::HIDDEN | Attributes::ARCHIVE;
        assert!(query.matches_entry(&item));
    }
}
