//! Making two folders alike as a comparison of them came to (SYNC-03, SYNC-04): the folders are made,
//! the files copied, and what is to go goes last, so that a job that is cut short has deleted nothing
//! yet.
//!
//! Between the comparison and the job anything may have changed. Nobody is asked: what is at the place
//! of a copy gives way only while it is what the comparison saw, and only that is deleted
//! ([`rf_sync::Seen`]). Anything else stays, and its item fails with `ChangedSinceCompared`. What is
//! the same as what goes there already is passed over, so a job that was cut off can run again.
//!
//! What gives way and what is deleted goes to the trash, so one undo brings both folders back
//! ([`UndoRecord::Synced`]). A run that goes on after one that was cut off does not know what that one
//! did, and its undo takes back only what it did itself; what the first one replaced is in the trash.

use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;
use std::time::SystemTime;

use rf_core::{Entry, EntryKind, Error, ErrorKind, VPath};
use rf_sync::{Delete, Folder, Seen};
use rf_vfs::{Deleted, Provider};

use super::delete::{count_all, delete_for_good, deleted_not_trashed, sent_stamp, trash_one};
use super::file::Source;
use super::{At, Attempt, Ctx, Failed, Stopped, transfer, undo};
use crate::copies::{Compared, same_file};
use crate::report::{FailureReason, Stage, Totals};
use crate::spec::{
    ConflictPolicy, SymlinkMode, SyncSpec, TransferItem, TransferMode, TransferOptions,
    TransferSpec,
};
use crate::undo::{CopiedBy, CreatedItem, TrashedItem, UndoRecord};

/// What the copies of a sync need to know of it.
#[derive(Debug)]
pub(super) struct Syncing {
    /// The two folders, which are each on one disk.
    roots: [VPath; 2],
    /// What gives way at each place, as the comparison saw it.
    over: HashMap<VPath, Seen>,
    /// Whether that goes to the trash.
    trash: bool,
    /// What went there.
    sent: Vec<TrashedItem>,
}

impl Syncing {
    /// The one of the two folders that `path` is in.
    pub(super) fn root_of(&self, path: &VPath) -> Option<&VPath> {
        self.roots.iter().find(|root| path.starts_with(root))
    }
}

/// What a sync says of an item that goes to a place of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Taken {
    /// The place is free.
    Free,
    /// A folder is there, which the folder joins.
    Merge,
    /// What is there gives way.
    GivesWay,
    /// The same is there already.
    Done,
}

/// Does what `spec` says, in its order. The undo record has what each step did.
pub(crate) fn run_sync(ctx: &mut Ctx<'_>, spec: &SyncSpec) {
    let work = &spec.work;
    let over = work.copies.iter();
    let over = over.filter_map(|copy| Some((copy.to.clone(), copy.over?)));
    ctx.sync = Some(Syncing {
        roots: [spec.left.clone(), spec.right.clone()],
        over: over.collect(),
        trash: spec.trash,
        sent: Vec::new(),
    });
    let Some(beside) = beside(ctx, spec) else {
        ctx.stop(Stopped::Cancelled);
        return;
    };
    ctx.beside = beside;
    ctx.planned(Totals::default());
    let made = make_folders(ctx, spec);
    let mut copied = (Vec::new(), 0);
    if ctx.stopped == Stopped::No && !work.copies.is_empty() {
        copied = copy(ctx, spec);
    }
    let created = finish_folders(ctx, made).chain(copied.0).collect();
    let mut deleted = Vec::new();
    if ctx.stopped == Stopped::No {
        for delete in &work.deletes {
            if take_away(ctx, spec, delete, &mut deleted).is_break() {
                break;
            }
        }
    }
    let replaced = ctx.sync.take().map(|sync| sync.sent);
    let copied = UndoRecord::Copied {
        created,
        overwritten: copied.1,
        at: Some(SystemTime::now()).filter(|now| *now >= SystemTime::UNIX_EPOCH),
        by: CopiedBy::Copy,
    };
    let steps = [
        UndoRecord::Trashed {
            items: replaced.unwrap_or_default(),
        },
        copied,
        UndoRecord::Trashed { items: deleted },
    ];
    ctx.report.undo = synced(steps);
}

/// The record of a sync that did `steps`, or of its undo; `None` when none of them did anything.
pub(super) fn synced(steps: impl IntoIterator<Item = UndoRecord>) -> Option<UndoRecord> {
    let did = |step: &UndoRecord| match step {
        UndoRecord::Copied {
            created,
            overwritten,
            ..
        } => !created.is_empty() || *overwritten > 0,
        step => step.item_count() > 0,
    };
    let steps: Vec<_> = steps.into_iter().filter(did).collect();
    let places: HashSet<_> = steps.iter().flat_map(undo::places).collect();
    let items = places.len();
    (!steps.is_empty()).then_some(UndoRecord::Synced { items, steps })
}

/// What the job does besides its copies, which are counted as they are planned. `None` once it is
/// cancelled.
fn beside(ctx: &Ctx<'_>, spec: &SyncSpec) -> Option<Totals> {
    let mut totals = Totals {
        dirs: u64::try_from(spec.work.folders.len()).unwrap_or(u64::MAX),
        ..Totals::default()
    };
    for delete in &spec.work.deletes {
        if spec.trash {
            // Each goes there whole.
            let is_dir = matches!(delete.seen, Seen::Folder { .. });
            totals.dirs += u64::from(is_dir);
            totals.files += u64::from(!is_dir);
        } else {
            count_all(ctx, &delete.path, &mut totals).ok()?;
        }
    }
    Some(totals)
}

/// Makes the folders that only some of what is below them goes to, and gives each that it made with
/// what its source is.
fn make_folders(ctx: &mut Ctx<'_>, spec: &SyncSpec) -> Vec<(Folder, Entry)> {
    let mut made = Vec::new();
    for folder in &spec.work.folders {
        let (from, to) = (&folder.from, &folder.to);
        let done = ctx.attempt(spec.errors, Some(from), Some(to), |ctx| {
            ctx.check().at(Stage::Write)?;
            let entry = ctx.provider(from).at(Stage::Read)?.stat(from);
            let entry = entry.at(Stage::Read)?;
            let dst = ctx.provider(to).at(Stage::Write)?;
            ctx.working_on(from);
            match dst.create_dir(to) {
                Ok(()) => Ok(Some(entry)),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                    match dst.stat(to).at(Stage::Conflict)?.kind {
                        EntryKind::Dir => Ok(None),
                        _ => Err(changed(Stage::Conflict, to)),
                    }
                }
                Err(error) => Err(Failed::new(Stage::Write, error)),
            }
        });
        match done {
            Attempt::Done(Some(entry)) => {
                made.push((folder.clone(), entry));
                ctx.report.outputs.push(to.clone());
                ctx.item_done(false, true);
            }
            Attempt::Done(None) => ctx.report.skipped += 1,
            Attempt::Skipped => {}
            Attempt::Stop => break,
        }
    }
    made
}

/// Gives each folder that was `made` what its source has besides its content, those in others first,
/// and tells what they are then.
fn finish_folders(
    ctx: &mut Ctx<'_>,
    made: Vec<(Folder, Entry)>,
) -> impl Iterator<Item = CreatedItem> {
    for (folder, entry) in made.iter().rev() {
        transfer::finish_dir(ctx, &folder.from, entry, &folder.to);
    }
    let created: Vec<_> = made
        .into_iter()
        .filter_map(|(folder, _)| {
            let entry = ctx.provider(&folder.to).ok()?.stat(&folder.to).ok()?;
            Some(CreatedItem::from_entry(folder.to, &entry))
        })
        .collect();
    created.into_iter()
}

/// Copies what is to be copied, and gives what that made and how many files it replaced for good.
fn copy(ctx: &mut Ctx<'_>, spec: &SyncSpec) -> (Vec<CreatedItem>, u64) {
    let items = spec.work.copies.iter().map(|copy| TransferItem {
        source: copy.from.clone(),
        target: copy.to.clone(),
    });
    let copies = TransferSpec {
        mode: TransferMode::Copy,
        items: items.collect(),
        options: TransferOptions {
            // It is not asked for: see `settle`.
            conflict: ConflictPolicy::Skip,
            errors: spec.errors,
            symlinks: SymlinkMode::CopyLink,
            verify: spec.verify,
            // The names stay as they are, or the two would never be alike.
            compose: false,
        },
        retried: false,
        to_open: false,
        resumes: None,
    };
    transfer::run_transfer(ctx, &copies);
    match ctx.report.undo.take() {
        Some(UndoRecord::Copied {
            created,
            overwritten,
            ..
        }) => (created, overwritten),
        _ => (Vec::new(), 0),
    }
}

/// What becomes of the item `from` of a sync at `target` of `dst`, where `existing` is. What is there
/// gives way only while it is what the comparison saw there; a folder joins a folder, and what goes in
/// it is settled for itself. A file of the size and time of `from`, or a link to the same, is what goes
/// there: an earlier run of the job has put it there, or somebody else.
pub(super) fn settle(
    ctx: &Ctx<'_>,
    sync: &Syncing,
    from: Source<'_>,
    dst: &dyn Provider,
    target: &VPath,
    existing: Option<&Entry>,
) -> Result<Taken, Failed> {
    let Some(existing) = existing else {
        return Ok(Taken::Free);
    };
    match (from.entry.kind, existing.kind) {
        (EntryKind::Dir, EntryKind::Dir) => return Ok(Taken::Merge),
        (EntryKind::Dir, _) | (_, EntryKind::Dir) => {}
        (kind, other) => {
            let seen = sync.over.get(target);
            if seen.is_some() && look(ctx, dst, target, existing)?.as_ref() == seen {
                return Ok(Taken::GivesWay);
            }
            let same = match (kind, other) {
                (EntryKind::File, EntryKind::File) => {
                    same_file(existing, from.entry) == Compared::Same
                }
                (EntryKind::Symlink, EntryKind::Symlink) => {
                    let ours = from.provider.read_link(from.path).at(Stage::Read)?;
                    ours.target == dst.read_link(target).at(Stage::Conflict)?.target
                }
                _ => false,
            };
            if same {
                return Ok(Taken::Done);
            }
        }
    }
    Err(changed(Stage::Conflict, target))
}

/// What `path` is now, `entry` being what `stat` says of it. Fails only when the job is cancelled.
fn look(
    ctx: &Ctx<'_>,
    provider: &dyn Provider,
    path: &VPath,
    entry: &Entry,
) -> Result<Option<Seen>, Failed> {
    let cancel = ctx.env.control.cancel_token();
    Seen::now(provider, path, entry, &cancel).at(Stage::Delete)
}

/// The failure of an item that is not what the comparison saw: it stays as it is.
fn changed(stage: Stage, path: &VPath) -> Failed {
    let error = Error::Unsupported(format!(
        "{path} changed since the folders were compared; left as it is"
    ));
    Failed::refused(stage, error, FailureReason::ChangedSinceCompared)
}

impl Ctx<'_> {
    /// Whether what a copy replaces goes to the trash, so that the copy is a new item and an undo
    /// brings the other back.
    pub(super) fn replaced_goes_to_trash(&self) -> bool {
        self.sync.as_ref().is_some_and(|sync| sync.trash)
    }

    /// Sends what is at `target` of `dst` to the trash, once more only if it is what the comparison
    /// saw: a copy that took its time is about to take its place. `None` when nothing is there any more,
    /// or the trash did not keep it.
    pub(super) fn send_replaced(
        &mut self,
        dst: &dyn Provider,
        target: &VPath,
    ) -> Result<Option<TrashedItem>, Failed> {
        let now = match dst.stat(target) {
            Ok(now) => now,
            Err(error) if self.is_gone(&error) => return Ok(None),
            Err(error) => return Err(Failed::new(Stage::Commit, error)),
        };
        let seen = self.sync.as_ref().and_then(|sync| sync.over.get(target));
        if seen.is_none() || look(self, dst, target, &now)?.as_ref() != seen {
            return Err(changed(Stage::Conflict, target));
        }
        self.send(dst, target)
    }

    /// Sends `path` of `provider` to the trash. `None`: it deleted it for good instead, which is warned
    /// of.
    fn send(
        &mut self,
        provider: &dyn Provider,
        path: &VPath,
    ) -> Result<Option<TrashedItem>, Failed> {
        let deleted = trash_one(provider, path)?;
        let stamp = sent_stamp(provider, &deleted);
        let Deleted::Trashed { location } = deleted else {
            self.warn(deleted_not_trashed(path), Some(path), None);
            return Ok(None);
        };
        Ok(Some(TrashedItem {
            original: path.clone(),
            location,
            stamp,
        }))
    }

    /// Remembers that `item` gave way.
    pub(super) fn gave_way(&mut self, item: TrashedItem) {
        if let Some(sync) = &mut self.sync {
            sync.sent.push(item);
        }
    }

    /// Puts `item`, which gave way to a file that did not get its name, back in its place of `dst`.
    /// What cannot go back stays in the trash, and the undo has it.
    pub(super) fn give_back(&mut self, dst: &dyn Provider, item: TrashedItem) {
        let location = item.location.as_ref();
        let back = location.is_some_and(|location| {
            let restored = dst.restore_trashed(location, &item.original);
            restored.is_ok()
        });
        if !back {
            self.gave_way(item);
        }
    }
}

/// How far the step that deletes an item came.
enum Gone {
    /// It was not there any more.
    Before,
    /// It is in the trash, if that kept it.
    Sent(Option<TrashedItem>),
    /// It is what the comparison saw, and to be deleted for good.
    ToGo(Entry),
}

/// Deletes the item of `delete` if it is still what the comparison saw, with all that is below it: to
/// the trash, where it goes to `deleted`, or for good. One that is gone is passed over.
fn take_away(
    ctx: &mut Ctx<'_>,
    spec: &SyncSpec,
    delete: &Delete,
    deleted: &mut Vec<TrashedItem>,
) -> ControlFlow<()> {
    let path = &delete.path;
    let gone = ctx.attempt(spec.errors, Some(path), None, |ctx| {
        ctx.check().at(Stage::Delete)?;
        let provider = ctx.provider(path).at(Stage::Delete)?;
        let now = match provider.stat(path) {
            Ok(now) => now,
            Err(error) if ctx.is_gone(&error) => return Ok(Gone::Before),
            Err(error) => return Err(Failed::new(Stage::Delete, error)),
        };
        ctx.working_on(path);
        if look(ctx, &*provider, path, &now)? != Some(delete.seen) {
            return Err(changed(Stage::Delete, path));
        }
        Ok(if spec.trash {
            Gone::Sent(ctx.send(&*provider, path)?)
        } else {
            Gone::ToGo(now)
        })
    });
    match gone {
        Attempt::Done(Gone::Sent(sent)) => {
            deleted.extend(sent);
            let is_dir = matches!(delete.seen, Seen::Folder { .. });
            ctx.item_done(!is_dir, is_dir);
        }
        Attempt::Done(Gone::ToGo(now)) => return delete_for_good(ctx, spec.errors, path, &now),
        Attempt::Done(Gone::Before) => ctx.report.skipped += 1,
        Attempt::Skipped => {}
        Attempt::Stop => return ControlFlow::Break(()),
    }
    ControlFlow::Continue(())
}
