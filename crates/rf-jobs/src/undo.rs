//! What a finished job records so it can be reversed (OPS-12), and the history of those
//! records the engine keeps for undo and redo. The journal stores the records, so their
//! serialized shape is part of the on-disk format.

use std::collections::VecDeque;
use std::time::SystemTime;

use rf_core::{Entry, EntryKind, VPath};
use rf_platform::{LinkKind, TrashStamp};
use serde::{Deserialize, Serialize};

use crate::spec::CreateKind;

/// An item a copy made, with what it looked like when the job finished: an undo trashes it
/// only if it still looks like that.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedItem {
    pub path: VPath,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// The volume and file ids (`VolumeId` and `FileId`) when the file system gave both.
    pub identity: Option<(u64, u128)>,
}

impl CreatedItem {
    /// The item at `path`, as `entry` describes it. A modification time before 1970 is left
    /// out (`None`), since the journal cannot store it; an undo then cannot tell that the item
    /// is unchanged, and leaves it.
    pub fn from_entry(path: VPath, entry: &Entry) -> CreatedItem {
        CreatedItem {
            path,
            is_dir: entry.kind == EntryKind::Dir,
            size: entry.size,
            modified: entry.modified.filter(|t| *t >= SystemTime::UNIX_EPOCH),
            identity: entry.identity().map(|(volume, file)| (volume.0, file.0)),
        }
    }
}

/// One item a move carried from `from` to `to`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovedItem {
    pub from: VPath,
    pub to: VPath,
}

/// One item sent to the trash, and where the trash holds it when the platform says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrashedItem {
    pub original: VPath,
    pub location: Option<VPath>,
    /// What the item in the trash was right after the job sent it there
    /// (`Provider::trash_stamp`): an undo puts it back only while the item at `location` still
    /// has it, so never another item that took the same name in the trash since. `None` when the
    /// provider could not tell, in a record of a restore (whose undo trashes the item again), and
    /// in a record written before stamps were kept: such an item is put back by its place, as
    /// before. Left out of the stored record when `None`, so a record reads the same in builds
    /// before and after this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stamp: Option<TrashStamp>,
}

/// What a job that left [`UndoRecord::Copied`] did: each is undone as a copy is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CopiedBy {
    #[default]
    Copy,
    /// It took items out of archives.
    Unpack,
    /// It made an archive.
    Pack,
    /// It made files of another kind.
    Convert,
}

impl CopiedBy {
    #[allow(
        clippy::trivially_copy_pass_by_ref,
        reason = "serde gives what it asks about by reference"
    )]
    fn is_copy(&self) -> bool {
        *self == CopiedBy::Copy
    }
}

/// What a job that left [`UndoRecord::Synced`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SyncedBy {
    #[default]
    Sync,
    /// It put hard links in the places of files alike. An undo of it takes no link away for a file that
    /// is in the trash no more.
    Links,
}

impl SyncedBy {
    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "serde gives what it asks about by reference"
    )]
    fn is_sync(&self) -> bool {
        *self == SyncedBy::Sync
    }
}

impl UndoRecord {
    /// All the places that undoing it may look at or change. `None` when one of them is not known: the
    /// system does not tell where every trash keeps an item.
    pub fn paths(&self) -> Option<Vec<&VPath>> {
        Some(match self {
            UndoRecord::Copied { created, .. } => created.iter().map(|item| &item.path).collect(),
            UndoRecord::Moved {
                moves,
                created_dirs,
                removed_dirs,
                ..
            } => {
                let ends = moves.iter().flat_map(|item| [&item.from, &item.to]);
                ends.chain(created_dirs).chain(removed_dirs).collect()
            }
            UndoRecord::Renamed { from, to } => vec![from, to],
            UndoRecord::RenamedMany { items } => items
                .iter()
                .flat_map(|item| [&item.from, &item.to])
                .collect(),
            UndoRecord::Created { path, .. } | UndoRecord::Removed { path, .. } => vec![path],
            UndoRecord::Trashed { items } => {
                let ends = items
                    .iter()
                    .map(|item| Some([&item.original, item.location.as_ref()?]));
                ends.collect::<Option<Vec<_>>>()?.concat()
            }
            UndoRecord::Restored { items } => items.iter().map(|item| &item.original).collect(),
            UndoRecord::Synced { steps, .. } => {
                let paths = steps.iter().map(UndoRecord::paths);
                paths.collect::<Option<Vec<_>>>()?.concat()
            }
            UndoRecord::LinksMade { at: links } | UndoRecord::LinksRemoved { links } => {
                links.iter().map(|(at, ..)| at).collect()
            }
            UndoRecord::FoldersMade { at } | UndoRecord::FoldersRemoved { at } => {
                at.iter().collect()
            }
        })
    }
}

/// How to reverse one finished job.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum UndoRecord {
    Copied {
        /// The top-level items the job made. A folder the job created is listed once and
        /// what is inside it is not; for a folder merged into one that already existed, the
        /// items the job added inside it are listed.
        created: Vec<CreatedItem>,
        /// How many existing files the job replaced. Their old content is gone, so undo
        /// cannot bring it back.
        overwritten: u64,
        /// When the job finished, after it wrote its last item: a copied folder is unchanged
        /// only while nothing in it is newer. `None` in a record written before this was kept
        /// (or for a clock before 1970), and an undo then leaves every copied folder where it
        /// is.
        ///
        /// It is one time for the whole job, so it leaves a window: an item changed in a
        /// copied folder after that folder was done but before the job ended has a time before
        /// `at`, and the change goes unseen. The folder then goes to the trash with it, where
        /// it can still be got back.
        #[serde(default)]
        at: Option<SystemTime>,
        /// What kind of job it was, for its name alone.
        #[serde(default, skip_serializing_if = "CopiedBy::is_copy")]
        by: CopiedBy,
    },
    Moved {
        moves: Vec<MovedItem>,
        /// Folders the job made at the target, parents first.
        created_dirs: Vec<VPath>,
        /// Source folders the job removed once they were empty, children first.
        removed_dirs: Vec<VPath>,
        /// How many existing files the job replaced, under an overwrite policy. Their old
        /// content is gone, so undo cannot bring it back; it says so once for each. `0` in a
        /// record written before this was kept.
        #[serde(default)]
        overwritten: u64,
        /// Each folder of `created_dirs` (`to`) with the source folder it was made for
        /// (`from`), parents first: a folder moved across volumes, whose children were copied
        /// into a new folder that took the source folder's times and attributes. An undo that
        /// makes such a source folder again gives it those of `to` before it removes `to`.
        /// Empty in a record written before this was kept, and an undo then makes the source
        /// folders again with new times.
        #[serde(default)]
        copied_dirs: Vec<MovedItem>,
    },
    Renamed {
        from: VPath,
        to: VPath,
    },
    /// Items that got other names, each in its own folder. The paths are as if all of them got theirs at
    /// once: `from` is where an item was before the job, and `to` is its new name in that same folder,
    /// also when the folder got another name itself. An item may have got the name of another.
    RenamedMany {
        items: Vec<MovedItem>,
    },
    Created {
        path: VPath,
        kind: CreateKind,
    },
    Removed {
        path: VPath,
        kind: CreateKind,
    },
    Trashed {
        items: Vec<TrashedItem>,
    },
    Restored {
        items: Vec<TrashedItem>,
    },
    /// Links a job made, each as `(the link, its kind, the target it points to)`, with any
    /// numbered name applied. An undo removes a link only while it is still a link of that kind
    /// to that target (it never touches the target), and leaves any other item at its path.
    LinksMade {
        at: Vec<(VPath, LinkKind, VPath)>,
    },
    /// Links an undo removed, in the shape of [`UndoRecord::LinksMade`]: a redo makes them again
    /// under the very same names.
    LinksRemoved {
        links: Vec<(VPath, LinkKind, VPath)>,
    },
    /// The empty folders a job made, in the order it made them, and not one that was there before. An undo
    /// takes away those that are empty still, and leaves every other.
    FoldersMade {
        at: Vec<VPath>,
    },
    /// The folders an undo took away: a redo makes them again at the very same places.
    FoldersRemoved {
        at: Vec<VPath>,
    },
    /// What a sync did, or an undo of one, step by step in the order it was done, each as the record of
    /// a job that does only that: what gave way to copies went to the trash, the copies were made, and
    /// what was to go went to the trash. An undo goes from the last step to the first.
    ///
    /// A job that puts hard links in the places of files is one too: the files went to the trash, and the
    /// links are the copies.
    Synced {
        /// How many items there were: one that gave way to a copy is the same as that.
        items: usize,
        steps: Vec<UndoRecord>,
        /// What kind of job it was.
        #[serde(default, skip_serializing_if = "SyncedBy::is_sync")]
        by: SyncedBy,
    },
}

impl UndoRecord {
    /// The number of items the record covers: the length of its list for a copy, a move, a
    /// trash, a restore, for links, for folders, for many names and for a sync, and 1 for the others.
    pub fn item_count(&self) -> usize {
        match self {
            Self::Copied { created, .. } => created.len(),
            Self::Moved { moves, .. } => moves.len(),
            Self::RenamedMany { items } => items.len(),
            Self::Trashed { items } | Self::Restored { items } => items.len(),
            Self::LinksMade { at: links } | Self::LinksRemoved { links } => links.len(),
            Self::FoldersMade { at } | Self::FoldersRemoved { at } => at.len(),
            Self::Synced { items, .. } => *items,
            Self::Renamed { .. } | Self::Created { .. } | Self::Removed { .. } => 1,
        }
    }
}

/// How many jobs the engine can undo: the history keeps the latest this many.
pub const UNDO_LIMIT: usize = 100;

/// When the records that go next came on their lists, for an app that has things of its own to undo in
/// their turn among the jobs. Each record gets the next number as it comes on a list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HistoryOrder {
    /// The number of the record to undo next.
    pub undo: Option<u64>,
    /// The number of the record to redo next.
    pub redo: Option<u64>,
    /// The number the next record gets, whichever list it comes on.
    pub next: u64,
    /// How many records of jobs the user ran were noted. Another number says that what was undone
    /// before cannot be done again.
    pub jobs: u64,
}

/// The records of the jobs that can be undone and of the undos that can be done again (redo),
/// each list holding at most `limit` of them: the oldest goes first.
#[derive(Clone, Debug)]
pub struct UndoHistory {
    limit: usize,
    /// Each record with its number ([`HistoryOrder`]).
    undo: VecDeque<(u64, UndoRecord)>,
    redo: VecDeque<(u64, UndoRecord)>,
    /// How many records came on a list.
    count: u64,
    /// How many records of jobs the user ran were noted ([`push`](Self::push)).
    generation: u64,
}

impl UndoHistory {
    /// An empty history that keeps at most `limit` records in each list.
    pub fn new(limit: usize) -> UndoHistory {
        UndoHistory {
            limit,
            undo: VecDeque::new(),
            redo: VecDeque::new(),
            count: 0,
            generation: 0,
        }
    }

    /// Notes `record`, the record of a job the user ran: it can be undone next. A new action
    /// makes what was undone before it impossible to redo, so the redo list is emptied.
    pub fn push(&mut self, record: UndoRecord) {
        self.redo.clear();
        self.generation += 1;
        self.can_undo(record);
    }

    /// When the records that go next came on their lists.
    pub fn order(&self) -> HistoryOrder {
        let number = |list: &VecDeque<(u64, UndoRecord)>| list.back().map(|(number, _)| *number);
        HistoryOrder {
            undo: number(&self.undo),
            redo: number(&self.redo),
            next: self.count,
            jobs: self.generation,
        }
    }

    /// How many records of jobs the user ran were noted so far ([`push`](Self::push)). The
    /// engine puts a record it took off a list back, and notes what its undo or redo left,
    /// only in the generation it took the record in (see
    /// [`put_back_undo`](Self::put_back_undo)).
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// Puts `record`, which [`pop_undo`](Self::pop_undo) took in the generation `popped_at`,
    /// back at the end of the undo list, for an undo that never ran; the redo list stays as it
    /// is. Only while no record of a job the user ran was noted since: that newer record must
    /// be undone first, so the old one is dropped then. Says whether it was put back.
    pub(crate) fn put_back_undo(&mut self, record: UndoRecord, popped_at: u64) -> bool {
        let current = popped_at == self.generation;
        if current {
            self.can_undo(record);
        }
        current
    }

    /// Puts `record`, which [`pop_redo`](Self::pop_redo) took in the generation `popped_at`,
    /// back at the end of the redo list, for a redo that never ran. Only while no record of a
    /// job the user ran was noted since, after which nothing can be redone: the record is
    /// dropped then. Says whether it was put back.
    pub(crate) fn put_back_redo(&mut self, record: UndoRecord, popped_at: u64) -> bool {
        let current = popped_at == self.generation;
        if current {
            self.can_redo(record);
        }
        current
    }

    /// Takes the record of the job to undo next, the last one noted.
    pub fn pop_undo(&mut self) -> Option<UndoRecord> {
        self.undo.pop_back().map(|(_, record)| record)
    }

    /// Takes `record` off the undo list when it is the one to undo next, for a job that was
    /// undone another way; the redo list stays as it is. Says whether it was taken off.
    pub fn forget_undo(&mut self, record: &UndoRecord) -> bool {
        let next = self.undo.back().is_some_and(|(_, next)| next == record);
        if next {
            self.undo.pop_back();
        }
        next
    }

    /// Notes `reverse`, the record an undo left: it redoes what was undone, next.
    pub fn push_undone(&mut self, reverse: UndoRecord) {
        self.can_redo(reverse);
    }

    /// Takes the record of the undo to redo next, the last one undone.
    pub fn pop_redo(&mut self) -> Option<UndoRecord> {
        self.redo.pop_back().map(|(_, record)| record)
    }

    /// Notes `reverse`, the record a redo left: it can be undone next. The redo list stays as
    /// it is, so the undos before it can still be redone.
    pub fn push_redone(&mut self, reverse: UndoRecord) {
        self.can_undo(reverse);
    }

    /// What can be undone, the oldest first: the last one is undone next.
    pub fn undo_list(&self) -> Vec<UndoRecord> {
        self.undo.iter().map(|(_, record)| record.clone()).collect()
    }

    /// What can be redone: the last one is redone next.
    pub fn redo_list(&self) -> Vec<UndoRecord> {
        self.redo.iter().map(|(_, record)| record.clone()).collect()
    }

    /// `record` is the one to undo next; the oldest ones beyond the limit go.
    fn can_undo(&mut self, record: UndoRecord) {
        Self::bounded_push(&mut self.undo, &mut self.count, record, self.limit);
    }

    /// `record` is the one to redo next; the oldest ones beyond the limit go.
    fn can_redo(&mut self, record: UndoRecord) {
        Self::bounded_push(&mut self.redo, &mut self.count, record, self.limit);
    }

    fn bounded_push(
        list: &mut VecDeque<(u64, UndoRecord)>,
        count: &mut u64,
        record: UndoRecord,
        limit: usize,
    ) {
        list.push_back((*count, record));
        *count += 1;
        while list.len() > limit {
            list.pop_front();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use rf_core::{FileId, VolumeId};

    use super::*;

    #[test]
    fn a_time_before_1970_is_not_recorded() {
        let path = VPath::local(std::env::temp_dir().join("a.txt")).unwrap();
        let mut entry = Entry::new("a.txt", EntryKind::File);
        (entry.size, entry.volume_id, entry.file_id) = (3, Some(VolumeId(1)), Some(FileId(7)));
        let at = |offset: i64| {
            let step = Duration::from_secs(offset.unsigned_abs());
            if offset < 0 {
                SystemTime::UNIX_EPOCH - step
            } else {
                SystemTime::UNIX_EPOCH + step
            }
        };
        for (modified, kept) in [(-1, None), (0, Some(at(0))), (1, Some(at(1)))] {
            entry.modified = Some(at(modified));
            let item = CreatedItem::from_entry(path.clone(), &entry);
            assert_eq!(
                item,
                CreatedItem {
                    path: path.clone(),
                    is_dir: false,
                    size: 3,
                    modified: kept,
                    identity: Some((1, 7)),
                }
            );
            // What the record keeps, the journal can store.
            serde_json::to_string(&item).unwrap();
        }
    }

    #[test]
    fn a_record_goes_back_only_in_the_generation_it_was_taken_in() {
        let r = |n: &str| UndoRecord::Renamed {
            from: VPath::local(std::env::temp_dir().join(n)).unwrap(),
            to: VPath::local(std::env::temp_dir().join(format!("{n}2"))).unwrap(),
        };
        let mut h = UndoHistory::new(10);
        h.push(r("a"));
        h.push(r("b"));
        h.push_undone(r("x"));
        let at = h.generation();
        let b = h.pop_undo().unwrap();
        assert!(h.put_back_undo(b, at));
        // Back on top, and the redo list as it was.
        assert_eq!(
            (h.undo_list(), h.redo_list()),
            (vec![r("a"), r("b")], vec![r("x")])
        );
        let x = h.pop_redo().unwrap();
        assert!(h.put_back_redo(x, at));
        assert_eq!(h.redo_list(), [r("x")]);
        let (b, x) = (h.pop_undo().unwrap(), h.pop_redo().unwrap());
        h.push(r("c"));
        assert_eq!(h.generation(), at + 1);
        assert!(!h.put_back_undo(b, at) && !h.put_back_redo(x, at));
        assert_eq!(
            (h.undo_list(), h.redo_list()),
            (vec![r("a"), r("c")], Vec::new())
        );
    }
}
