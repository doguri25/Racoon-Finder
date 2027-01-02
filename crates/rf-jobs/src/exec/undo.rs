//! Reversing an earlier job from its record (OPS-12): an undo, and a redo, which is the undo of
//! an undo.
//!
//! An undo never destroys what the user changed after the job. What it takes away goes to the
//! trash, never for good, and never instead of the trash where there is none; only a new item
//! it removes again goes for good, while it is still an empty file or folder. An item that is
//! no longer as the job left it stays where it is, and the report says so, as a `Stage::Undo`
//! failure. An undo asks nothing: a conflict is skipped, a failure is reported and the undo
//! goes on, and the pre-flight review goes ahead as planned (`Ctx::interactive` is false for an
//! undo).
//!
//! The report's undo record reverses what the undo did, so that a redo runs it.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;
use std::time::SystemTime;

use rf_core::{Entry, EntryKind, Error, ErrorKind, VPath};
use rf_vfs::{Deleted, Provider, TrashStamp};

use super::delete::{deleted_not_trashed, sent_stamp, trash_one};
use super::rename::depth;
use super::{
    At, Attempt, Ctx, Failed, Stopped, folders, link, rename, repack, simple, sync, transfer,
};
use crate::copies::{self, Compared};
use crate::report::{FailureReason, Stage, Totals};
use crate::spec::{
    ConflictPolicy, CreateKind, ErrorPolicy, SymlinkMode, TransferItem, TransferMode,
    TransferOptions, TransferSpec, Verify,
};
use crate::undo::{CreatedItem, MovedItem, SyncedBy, TrashedItem, UndoRecord};

/// Every step of an undo reports its failure and goes on to the next item.
const ERRORS: ErrorPolicy = ErrorPolicy::Continue;

/// How the undo of a move moves its items back: an item whose old place is taken stays where
/// it is, a failure goes on to the next item, and a link moves as the link itself. What
/// has to be copied to another volume is checked before what it was made of is deleted.
const MOVE_BACK: TransferOptions = TransferOptions {
    conflict: ConflictPolicy::Skip,
    errors: ErrorPolicy::Continue,
    symlinks: SymlinkMode::CopyLink,
    verify: Verify::Xxh3,
    compose: false,
};

/// Reverses the job that left `record`:
///
/// - `Copied`: see [`undo_copy`]. `Restored`: see [`trash_again`].
/// - `Moved`: see [`undo_move`].
/// - `Renamed`: the rename back, `to` to `from`, run as a rename job is (a taken `from` fails
///   it and nothing is replaced); its record renames forth again.
/// - `RenamedMany`: see `rename::undo`, which gives each name back.
/// - `Created`: see [`remove_created`]. `Removed`: see [`make_again`].
/// - `Trashed`: see [`restore`].
/// - `Synced`: see [`undo_sync`], also of a job that put hard links in the places of files.
/// - `LinksMade`: see `link::undo_links`, which removes only a link that is still as the job made
///   it; `LinksRemoved`: `link::remake_links`.
/// - `FoldersMade`: see `folders::undo`, which takes away those that are empty still;
///   `FoldersRemoved`: `folders::make_again`.
pub(crate) fn run_undo(ctx: &mut Ctx<'_>, record: &UndoRecord) {
    match record {
        UndoRecord::Copied {
            created,
            overwritten,
            at,
            by: _,
        } => undo_copy(ctx, created, *overwritten, *at, &mut Swaps::default()),
        UndoRecord::Moved {
            moves,
            created_dirs,
            removed_dirs,
            overwritten,
            copied_dirs,
        } => {
            warn_overwritten(ctx, *overwritten, "move");
            undo_move(ctx, moves, created_dirs, removed_dirs, copied_dirs);
        }
        UndoRecord::Renamed { from, to } => simple::run_rename(ctx, to, from),
        UndoRecord::RenamedMany { items } => rename::undo(ctx, items),
        UndoRecord::Created { path, kind } => remove_created(ctx, path, *kind),
        UndoRecord::Removed { path, kind } => make_again(ctx, path, *kind),
        UndoRecord::Trashed { items } => restore(ctx, items),
        UndoRecord::Restored { items } => trash_again(ctx, items, &mut Swaps::default()),
        UndoRecord::LinksMade { at } => link::undo_links(ctx, at),
        UndoRecord::LinksRemoved { links } => link::remake_links(ctx, links),
        UndoRecord::FoldersMade { at } => folders::undo(ctx, at),
        UndoRecord::FoldersRemoved { at } => folders::make_again(ctx, at),
        UndoRecord::Synced { steps, by, .. } => undo_sync(ctx, steps, *by),
    }
}

/// Undoes the `steps` of a sync, from the last: the copies go to the trash, what they replaced has its place
/// again, and what was deleted comes back. A copy that changed since stays (see [`undo_copy`]), and so what
/// it replaced stays in the trash. The record has what was undone in the order it was, so that a redo
/// goes the other way again.
///
/// A copy and what it replaced change places in one step (see [`Swaps`]): wherever the undo stops, each name
/// has a file. For the same reason nothing leaves its place for an item that cannot come back from the
/// trash (see [`cannot_come_back`]): who empties it, to have the room, keeps the copies.
///
/// An undo that was cut off begins anew. What gave way and has its place again is no copy, and stays.
/// The record leaves out what this run gave its place without having taken the copy from there: a redo
/// would take it away, and have nothing to put there.
fn undo_sync(ctx: &mut Ctx<'_>, steps: &[UndoRecord], by: SyncedBy) {
    let lost = cannot_come_back(ctx, steps);
    let back = with_their_places_again(ctx, steps);
    let mut skipped = 0;
    let left: Vec<UndoRecord> = steps
        .iter()
        .enumerate()
        .map(|(at, step)| {
            let of_later = |places: &HashMap<VPath, usize>, path: &VPath| {
                places.get(path).is_some_and(|before| *before < at)
            };
            let left = without(step.clone(), |path| of_later(&back, path));
            skipped += step.item_count() - left.item_count();
            without(left, |path| of_later(&lost, path))
        })
        .collect();
    ctx.report.skipped += u64::try_from(skipped).unwrap_or(u64::MAX);
    let all = left.iter().map(|step| counted(ctx, step));
    let all = all.fold(Totals::default(), Totals::and);
    let mut undone = Vec::new();
    // What this run did not undo of the steps it has been through.
    let mut stayed = HashSet::new();
    // What had its turn with what came to its place, and what of it has that place again.
    let (mut had, mut swapped) = (HashSet::new(), Vec::new());
    for (at, step) in left.iter().enumerate().rev() {
        let step = without(step.clone(), |path| had.contains(path));
        ctx.beside = less(all, counted(ctx, &step));
        let mut swaps = Swaps::of(&step, &left[..at]);
        match &step {
            UndoRecord::Copied {
                created,
                overwritten,
                at,
                by: _,
            } => undo_copy(ctx, created, *overwritten, *at, &mut swaps),
            UndoRecord::Restored { items } => trash_again(ctx, items, &mut swaps),
            step => run_undo(ctx, step),
        }
        let did = ctx.report.undo.take();
        let places: HashSet<VPath> = did.iter().flat_map(places).cloned().collect();
        let is_known = |item: &TrashedItem| places.contains(&item.original);
        swapped.extend(swaps.back.into_iter().filter(is_known));
        had.extend(swaps.gave_way.into_keys().cloned());
        undone.extend(did.map(|did| without(did, |path| stayed.contains(path))));
        if ctx.stopped != Stopped::No {
            break;
        }
        let all = self::places(&steps[at]).into_iter();
        stayed.extend(all.filter(|path| !places.contains(*path)).cloned());
    }
    ctx.beside = Totals::default();
    undone.push(UndoRecord::Restored { items: swapped });
    ctx.report.undo = sync::synced(by, undone);
}

/// What the undo of a sync puts in the places that its other items leave, each at once as they do. With
/// all of them gone first, a name would be without a file wherever the undo stopped, or failed, between
/// the two.
#[derive(Default)]
struct Swaps<'a> {
    /// What is in the trash and comes back, by its place.
    gave_way: HashMap<&'a VPath, &'a TrashedItem>,
    /// What came back.
    back: Vec<TrashedItem>,
}

impl<'a> Swaps<'a> {
    /// What the steps `before` sent to the trash from the places that the undo of `step` empties.
    fn of(step: &UndoRecord, before: &'a [UndoRecord]) -> Swaps<'a> {
        let mut swaps = Swaps::default();
        if !matches!(step, UndoRecord::Trashed { .. }) {
            let emptied: HashSet<_> = places(step).into_iter().collect();
            for step in before {
                if let UndoRecord::Trashed { items } = step {
                    let here = items.iter().filter(|it| emptied.contains(&it.original));
                    swaps.gave_way.extend(here.map(|it| (&it.original, it)));
                }
            }
        }
        swaps
    }
}

/// `all` without `some` of it.
fn less(all: Totals, some: Totals) -> Totals {
    Totals {
        files: all.files.saturating_sub(some.files),
        dirs: all.dirs.saturating_sub(some.dirs),
        bytes: all.bytes.saturating_sub(some.bytes),
    }
}

/// Where the items of `step` of a sync are, or were.
pub(super) fn places(step: &UndoRecord) -> Vec<&VPath> {
    match step {
        UndoRecord::Copied { created, .. } => created.iter().map(|item| &item.path).collect(),
        UndoRecord::Trashed { items } | UndoRecord::Restored { items } => {
            items.iter().map(|item| &item.original).collect()
        }
        // A sync has no others.
        _ => Vec::new(),
    }
}

/// `step` of a sync without the items whose places are `out`.
fn without(mut step: UndoRecord, out: impl Fn(&VPath) -> bool) -> UndoRecord {
    match &mut step {
        UndoRecord::Copied { created, .. } => created.retain(|item| !out(&item.path)),
        UndoRecord::Trashed { items } | UndoRecord::Restored { items } => {
            items.retain(|item| !out(&item.original));
        }
        _ => {}
    }
    step
}

/// The items that gave way to one of a later step and have their places again, each with the number of
/// the step that sent it to the trash.
fn with_their_places_again(ctx: &Ctx<'_>, steps: &[UndoRecord]) -> HashMap<VPath, usize> {
    let mut back = HashMap::new();
    let mut later = HashSet::new();
    for (at, step) in steps.iter().enumerate().rev() {
        if let UndoRecord::Trashed { items } = step {
            let gave_way = items.iter().filter(|item| later.contains(&item.original));
            for item in gave_way.filter(|item| is_back(ctx, item)) {
                back.insert(item.original.clone(), at);
            }
        }
        later.extend(places(step));
    }
    back
}

/// The items of `steps` that cannot come back from the trash, each with the number of its step.
fn cannot_come_back(ctx: &Ctx<'_>, steps: &[UndoRecord]) -> HashMap<VPath, usize> {
    let mut lost = HashMap::new();
    for (at, step) in steps.iter().enumerate() {
        if let UndoRecord::Trashed { items } = step {
            let gone = |item: &&TrashedItem| !can_come_back(ctx, item) && !is_back(ctx, item);
            let gone = items.iter().filter(gone);
            lost.extend(gone.map(|item| (item.original.clone(), at)));
        }
    }
    lost
}

/// Whether the trash still has `item`, or nobody can tell while its drive is gone.
fn can_come_back(ctx: &Ctx<'_>, item: &TrashedItem) -> bool {
    let (Some(location), Ok(provider)) = (&item.location, ctx.provider(&item.original)) else {
        return false;
    };
    let is_it = match &item.stamp {
        Some(sent) => check_sent(&*provider, location, sent),
        None => provider.stat(location).map(drop).at(Stage::Undo),
    };
    is_it.map_or_else(
        |failed| {
            let is_gone = failed.cause.kind() == ErrorKind::NotFound && ctx.all_there();
            failed.reason.is_none() && !is_gone
        },
        |()| true,
    )
}

/// Whether the trash has `item` no more, and it is at its original place: an undo that was cut off has
/// put it there, or somebody else has.
fn is_back(ctx: &Ctx<'_>, item: &TrashedItem) -> bool {
    let sent = item.stamp.and_then(|stamp| stamp.identity);
    let (Some(location), Some(sent), Ok(provider)) =
        (&item.location, sent, ctx.provider(&item.original))
    else {
        return false;
    };
    let identity = |entry: Entry| entry.identity().map(|(volume, file)| (volume.0, file.0));
    let gone = provider.stat(location);
    gone.is_err_and(|error| ctx.is_gone(&error))
        && provider.stat(&item.original).ok().and_then(identity) == Some(sent)
}

/// What the undo of `step` will plan.
fn counted(ctx: &Ctx<'_>, step: &UndoRecord) -> Totals {
    let mut totals = Totals::default();
    match step {
        UndoRecord::Copied { created, .. } => {
            for item in created {
                count(&mut totals, item.is_dir);
            }
        }
        UndoRecord::Trashed { items } => {
            for item in items {
                count(&mut totals, is_dir_at(ctx, item.location.as_ref()));
            }
        }
        UndoRecord::Restored { items } => {
            for item in items {
                count(&mut totals, is_dir_at(ctx, Some(&item.original)));
            }
        }
        // A sync has no others.
        _ => {}
    }
    totals
}

/// Counts one folder (`is_dir`) or one file in `totals`.
fn count(totals: &mut Totals, is_dir: bool) {
    if is_dir {
        totals.dirs += 1;
    } else {
        totals.files += 1;
    }
}

/// Whether the item at `path`, if any, is a folder by `stat`; `false` when it cannot be told.
fn is_dir_at(ctx: &Ctx<'_>, path: Option<&VPath>) -> bool {
    path.and_then(|path| ctx.provider(path).ok()?.stat(path).ok())
        .is_some_and(|entry| entry.kind == EntryKind::Dir)
}

/// The failure of an item that an undo leaves where it is, because it is not as the job left
/// it: `Stage::Undo` with `Unsupported`, the text "{path} {why}; left in place" and `reason`.
fn left(path: &VPath, why: &str, reason: FailureReason) -> Failed {
    let error = Error::Unsupported(format!("{path} {why}; left in place"));
    Failed::refused(Stage::Undo, error, reason)
}

/// One `Stage::Undo` warning (`Overwritten`) for each of the `overwritten` files that the
/// `job` (a "copy" or a "move") replaced: their old content is gone, and each stays as the job
/// left it.
fn warn_overwritten(ctx: &mut Ctx<'_>, overwritten: u64, job: &str) {
    for _ in 0..overwritten {
        let error = Error::Unsupported(format!(
            "a file was overwritten by the {job}; its old content cannot be brought back"
        ));
        let failed = Failed::refused(Stage::Undo, error, FailureReason::Overwritten);
        ctx.warn(failed, None, None);
    }
}

/// Undoes a copy. Each file it replaced (`overwritten`) is a `Stage::Undo` warning: its old
/// content is gone, and the file stays as the copy left it. Each item it made (`created`) goes
/// to the trash (see [`trash_item`]) only if it is still as the copy left it (see
/// [`check_copied`]); one that changed stays, with a `Stage::Undo` failure, and one that is
/// gone is skipped. The plan counts the items it made.
///
/// Without a trash (Linux, a network share, a USB stick) nothing is deleted at all: each item
/// fails as `Stage::Delete` with the trash's error (`TrashRefused`) and stays. Only the user may
/// have such copies deleted for good, through a job of their own; the engine keeps the record of
/// an undo that changed nothing meanwhile. The undo's record puts back what went to the trash
/// (`UndoRecord::Trashed`); `None` when nothing did. See [`trash_item`] for `swaps`.
fn undo_copy(
    ctx: &mut Ctx<'_>,
    created: &[CreatedItem],
    overwritten: u64,
    at: Option<SystemTime>,
    swaps: &mut Swaps<'_>,
) {
    let mut totals = Totals::default();
    for item in created {
        count(&mut totals, item.is_dir);
    }
    ctx.planned(totals);
    warn_overwritten(ctx, overwritten, "copy");
    let mut trashed = Vec::new();
    for item in created {
        let changed = if swaps.gave_way.contains_key(&item.path) {
            FailureReason::ChangedSinceReplaced
        } else {
            FailureReason::ChangedSinceCopy
        };
        let check = |ctx: &Ctx<'_>, provider: &dyn Provider, now: &Entry| {
            check_copied(ctx, provider, item, now, at, &changed)
        };
        if trash_item(ctx, &item.path, check, &mut trashed, swaps).is_break() {
            break;
        }
    }
    if !trashed.is_empty() {
        ctx.report.undo = Some(UndoRecord::Trashed { items: trashed });
    }
}

/// Checks that `item`, which a copy made and `stat` now finds as `now`, is still as the copy
/// left it, the copy's time being `at` (see `copies::as_left`, which the delete of copies and
/// a window's look at copies use too). Anything else, or anything that cannot be told, fails as
/// [`left`] with "changed after it was copied" (`changed`). A folder under it that
/// cannot be listed fails as `Stage::Undo` with the listing's error, and a cancel of the job
/// stops the look.
fn check_copied(
    ctx: &Ctx<'_>,
    provider: &dyn Provider,
    item: &CreatedItem,
    now: &Entry,
    at: Option<SystemTime>,
    changed: &FailureReason,
) -> Result<(), Failed> {
    let cancel = ctx.env.control.cancel_token();
    // An undo looks at everything the copy made, however much that is.
    let mut budget = usize::MAX;
    match copies::as_left(provider, item, now, at, &cancel, &mut budget) {
        Ok(Compared::Same) => Ok(()),
        Ok(_) => Err(left(
            &item.path,
            "changed after it was copied",
            changed.clone(),
        )),
        Err(error) => Err(Failed::new(Stage::Undo, error)),
    }
}

/// Sends the item at `path` to the trash, as one step under [`ERRORS`], once `check` has passed
/// for what `stat` finds there; it goes to `trashed` with where the trash holds it. An item
/// that is gone is skipped; a `stat` error and a refused `check` fail as `Stage::Undo`, and the
/// trash's error (`Unsupported`, `TrashRefused`, where there is none) as `Stage::Delete`, and
/// the item stays: a trash never turns into a permanent delete. A provider that deleted it for
/// good instead is a `Stage::Delete` warning (`DeletedNotTrashed`). `Break` once the job is
/// cancelled.
///
/// When something of `swaps` had that place before, it comes back in the same step. If it does not, the step
/// fails, and the item comes back from the trash itself.
fn trash_item<'e>(
    ctx: &mut Ctx<'e>,
    path: &VPath,
    check: impl Fn(&Ctx<'e>, &dyn Provider, &Entry) -> Result<(), Failed>,
    trashed: &mut Vec<TrashedItem>,
    swaps: &mut Swaps<'_>,
) -> ControlFlow<()> {
    let gave_way = swaps.gave_way.get(path).copied();
    // It is in the trash already when the drive went before the other one came.
    let mut went = None;
    let done = ctx.attempt(ERRORS, Some(path), None, |ctx| {
        ctx.check().at(Stage::Undo)?;
        let provider = ctx.provider(path).at(Stage::Undo)?;
        if went.is_none() {
            went = Went::send(ctx, &*provider, path, &check)?;
        }
        let comes = |item: &TrashedItem| {
            let is_dir = is_dir_at(ctx, item.location.as_ref());
            let back = put_back(ctx, item);
            if back.is_err()
                && went
                    .as_ref()
                    .is_some_and(|it| it.give_back(&*provider, path))
            {
                went = None;
            }
            back.map(|now| (is_dir, now))
        };
        gave_way.map(comes).transpose()
    });
    let done = match done {
        Attempt::Done(back) => Some(back),
        Attempt::Stop if went.is_none() => return ControlFlow::Break(()),
        Attempt::Skipped | Attempt::Stop => None,
    };
    match went {
        Some(Went {
            deleted,
            is_dir,
            stamp,
        }) => {
            match deleted {
                Deleted::Trashed { location } => trashed.push(TrashedItem {
                    original: path.clone(),
                    location,
                    stamp,
                }),
                // A provider that breaks its promise: the item is gone, but no redo brings it back.
                Deleted::Permanently => ctx.warn(deleted_not_trashed(path), Some(path), None),
            }
            ctx.item_done(!is_dir, is_dir);
        }
        None if done.is_some() => ctx.report.skipped += 1,
        None => {}
    }
    if let (Some(item), Some(Some((is_dir, now)))) = (gave_way, done) {
        swaps.back.push(item.clone());
        came_back(ctx, &item.original, is_dir, now);
    }
    if ctx.stopped == Stopped::No {
        ControlFlow::Continue(())
    } else {
        ControlFlow::Break(())
    }
}

/// An item that an undo has sent to the trash.
struct Went {
    deleted: Deleted,
    is_dir: bool,
    stamp: Option<TrashStamp>,
}

impl Went {
    /// Sends the item at `path` to the trash once `check` has passed; `None` when nothing is there.
    fn send<'e>(
        ctx: &mut Ctx<'e>,
        provider: &dyn Provider,
        path: &VPath,
        check: impl Fn(&Ctx<'e>, &dyn Provider, &Entry) -> Result<(), Failed>,
    ) -> Result<Option<Went>, Failed> {
        let now = match provider.stat(path) {
            Ok(now) => now,
            Err(error) if ctx.is_gone(&error) => return Ok(None),
            // It went with the folder it was in, and the file which that had replaced is back.
            Err(error) if error.kind() == ErrorKind::NotADirectory => return Ok(None),
            Err(error) => return Err(Failed::new(Stage::Undo, error)),
        };
        check(ctx, provider, &now)?;
        ctx.working_on(path);
        let deleted = trash_one(provider, path)?;
        Ok(Some(Went {
            stamp: sent_stamp(provider, &deleted),
            deleted,
            is_dir: now.kind == EntryKind::Dir,
        }))
    }

    /// Puts the item back at `path`, and says whether it did.
    fn give_back(&self, provider: &dyn Provider, path: &VPath) -> bool {
        match &self.deleted {
            Deleted::Trashed {
                location: Some(location),
            } => provider.restore_trashed(location, path).is_ok(),
            _ => false,
        }
    }
}

/// Undoes a move, in three steps:
///
/// 1. Each source folder the move removed (`removed_dirs`, from the last: parents first) is
///    made again where it is missing, so that its items have a folder to go back to. A failure
///    is `Stage::Undo`.
/// 2. Each moved item goes back, from the last: the move executor runs from `to` to `from`
///    under [`MOVE_BACK`], with every rule of a move. An item whose old place is taken stays
///    where it is (skipped), never replacing what is there now, and a source is deleted only
///    after its copy is committed.
/// 3. Unless the job was cancelled or aborted, each source folder step 1 made again that the
///    move had made a folder at the target for (`copied_dirs`, a folder moved across volumes)
///    gets that folder's extras, times and attributes, as they were before step 2 moved its
///    items out of it (see `transfer::finish_dir`; a failure is a `Stage::Metadata` warning).
///    Then each folder the move made at the target (`created_dirs`, from the last: children
///    first) is removed with `remove_dir`, which removes only an empty folder. One that is gone
///    already is passed over; any other failure, as for a folder with something in it, is a
///    `Stage::Undo` warning, and the folder stays.
///
/// The undo's record moves the items forth again: what step 2 moved, the folders steps 1 and 2
/// made, those steps 2 and 3 removed, and for each folder step 1 made again the folder at the
/// target it took its metadata from, so that a redo gives it back. A move back that the plan
/// turned into a copy (DND-06: the folder the items are in now cannot be written to) leaves
/// them in both places; its copies are in no record. Each file the move replaced is a
/// `Stage::Undo` warning, given before this runs.
///
/// The folders of steps 1 and 3 that are in an archive are made and removed all at once, as each
/// change of an archive writes it anew; a failure is one of all of them.
fn undo_move(
    ctx: &mut Ctx<'_>,
    moves: &[MovedItem],
    created_dirs: &[VPath],
    removed_dirs: &[VPath],
    copied_dirs: &[MovedItem],
) {
    let mut made = Vec::new();
    let done = ctx.report.done;
    for (file, dirs) in repack::by_archive(removed_dirs.iter().rev()) {
        let again = |ctx: &mut Ctx<'_>| repack::make_again(ctx, &dirs, CreateKind::Dir);
        if let Attempt::Done(again) = ctx.attempt(ERRORS, None, Some(&file), again) {
            let again = dirs.iter().zip(again).filter(|(_, made)| *made);
            made.extend(again.map(|(dir, _)| dir.clone()));
        }
        if ctx.stopped != Stopped::No {
            ctx.report.undo = moved_record(Vec::new(), made, Vec::new(), Vec::new());
            return;
        }
    }
    // The plan of the move back does not count this.
    ctx.report.done = done;
    let on_disks = removed_dirs
        .iter()
        .rev()
        .filter(|dir| dir.holder().is_none());
    for dir in on_disks {
        match ctx.attempt(ERRORS, None, Some(dir), |ctx| make_dir_back(ctx, dir)) {
            Attempt::Done(true) => made.push(dir.clone()),
            Attempt::Done(false) | Attempt::Skipped => {}
            Attempt::Stop => {
                ctx.report.undo = moved_record(Vec::new(), made, Vec::new(), Vec::new());
                return;
            }
        }
    }
    // Moving the items out of a folder changes its times, so they are taken now.
    let made_again: HashSet<&VPath> = made.iter().collect();
    let remade: Vec<(&MovedItem, Option<Entry>)> = copied_dirs
        .iter()
        .filter(|pair| made_again.contains(&pair.from))
        .map(|pair| (pair, folder_as_it_is(ctx, &pair.to, &pair.from)))
        .collect();
    let back = TransferSpec {
        mode: TransferMode::Move,
        items: moves
            .iter()
            .rev()
            .map(|moved| TransferItem {
                source: moved.to.clone(),
                target: moved.from.clone(),
            })
            .collect(),
        options: MOVE_BACK,
        retried: false,
        to_open: false,
        resumes: None,
    };
    transfer::run_transfer(ctx, &back);
    let (moved, mut made_back, mut removed, copied_back) = match ctx.report.undo.take() {
        Some(UndoRecord::Moved {
            moves,
            created_dirs,
            removed_dirs,
            copied_dirs,
            ..
        }) => (moves, created_dirs, removed_dirs, copied_dirs),
        _ => (Vec::new(), Vec::new(), Vec::new(), Vec::new()),
    };
    if ctx.stopped == Stopped::No {
        // Children first, as a copy finishes its folders.
        for (pair, entry) in remade.iter().rev() {
            if let Some(entry) = entry {
                transfer::finish_dir(ctx, &pair.to, entry, &pair.from);
            }
        }
        removed.extend(remove_made_dirs(ctx, created_dirs));
    }
    made.append(&mut made_back);
    let mut copied: Vec<MovedItem> = remade
        .iter()
        .map(|(pair, _)| MovedItem {
            from: pair.to.clone(),
            to: pair.from.clone(),
        })
        .collect();
    copied.extend(copied_back);
    ctx.report.undo = moved_record(moved, made, removed, copied);
}

/// What `stat` finds for the folder `made`, which a move made at the target for the source
/// folder `source`; `None` when it cannot be told. One that is gone gives nothing to say; any
/// other error is a `Stage::Metadata` warning.
fn folder_as_it_is(ctx: &mut Ctx<'_>, made: &VPath, source: &VPath) -> Option<Entry> {
    match ctx.provider(made).and_then(|provider| provider.stat(made)) {
        Ok(entry) => Some(entry),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => {
            ctx.warn_metadata(error, Some(made), Some(source));
            None
        }
    }
}

/// Makes the folder `dir` again for [`undo_move`]: `true` when it was made, `false` when
/// something is there already. Any other error fails as `Stage::Undo`.
fn make_dir_back(ctx: &Ctx<'_>, dir: &VPath) -> Result<bool, Failed> {
    ctx.check().at(Stage::Undo)?;
    let provider = ctx.provider(dir).at(Stage::Undo)?;
    match provider.create_dir(dir) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(Failed::new(Stage::Undo, error)),
    }
}

/// Removes each of `dirs`, from the last, with `remove_dir`, for step 3 of [`undo_move`], and
/// gives those it removed, in that order. A cancel stops it between two folders.
fn remove_made_dirs(ctx: &mut Ctx<'_>, dirs: &[VPath]) -> Vec<VPath> {
    let mut removed = Vec::new();
    let done = ctx.report.done;
    for (file, dirs) in repack::by_archive(dirs) {
        match ctx.attempt(ERRORS, None, Some(&file), |ctx| {
            repack::remove_empty(ctx, &dirs)
        }) {
            Attempt::Done(gone) => removed.extend(gone),
            Attempt::Skipped => {}
            Attempt::Stop => return removed,
        }
    }
    ctx.report.done = done;
    for dir in dirs.iter().rev().filter(|dir| dir.holder().is_none()) {
        if ctx.check().is_err() {
            ctx.stop(Stopped::Cancelled);
            break;
        }
        match ctx
            .provider(dir)
            .and_then(|provider| provider.remove_dir(dir))
        {
            Ok(()) => removed.push(dir.clone()),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => ctx.warn(Failed::new(Stage::Undo, error), Some(dir), None),
        }
    }
    removed
}

/// The record of a move that did this, or `None` when it did nothing. An undo of a move
/// replaces nothing (`MOVE_BACK` skips a taken name), so its record has nothing overwritten.
fn moved_record(
    moves: Vec<MovedItem>,
    created_dirs: Vec<VPath>,
    removed_dirs: Vec<VPath>,
    copied_dirs: Vec<MovedItem>,
) -> Option<UndoRecord> {
    let changed = !(moves.is_empty() && created_dirs.is_empty() && removed_dirs.is_empty());
    changed.then_some(UndoRecord::Moved {
        moves,
        created_dirs,
        removed_dirs,
        overwritten: 0,
        copied_dirs,
    })
}

/// Removes the new empty item `path` that a create job made (a folder or a file, `kind`), if it
/// is still that (see [`take_away`]). An item that is gone is skipped. The undo's record makes it again
/// (`UndoRecord::Removed`).
fn remove_created(ctx: &mut Ctx<'_>, path: &VPath, kind: CreateKind) {
    let is_dir = kind == CreateKind::Dir;
    let mut totals = Totals::default();
    count(&mut totals, is_dir);
    totals.bytes = repack::weight(ctx, path);
    ctx.planned(totals);
    let removed = ctx.attempt(ERRORS, Some(path), None, |ctx| take_away(ctx, path, kind));
    match removed {
        Attempt::Done(true) => {
            ctx.report.undo = Some(UndoRecord::Removed {
                path: path.clone(),
                kind,
            });
            ctx.item_done(!is_dir, is_dir);
        }
        Attempt::Done(false) => ctx.report.skipped += 1,
        Attempt::Skipped | Attempt::Stop => {}
    }
}

/// Takes away the item `path` that a job made empty (a folder or a file, `kind`), if it is still that:
/// a folder with `remove_dir`, which removes only an empty one, and a file of no bytes with
/// `delete_leaf`, which never removes a folder. `false` when it is gone. A folder with something in it
/// fails as `Stage::Undo` with `DirectoryNotEmpty`, a file with something in it as [`left`] ("is not
/// empty", `NotEmpty`), and an item of another kind (a link, say) as [`left`] ("changed after it was
/// created", `ChangedSinceCreated`); each stays.
pub(super) fn take_away(ctx: &mut Ctx<'_>, path: &VPath, kind: CreateKind) -> Result<bool, Failed> {
    ctx.check().at(Stage::Undo)?;
    let packed = path.holder().is_some();
    let provider = ctx.provider(path).at(Stage::Undo)?;
    let now = match provider.stat(path) {
        Ok(now) => now,
        Err(error) if ctx.is_gone(&error) => return Ok(false),
        Err(error) => return Err(Failed::new(Stage::Undo, error)),
    };
    ctx.working_on(path);
    match (kind, now.kind) {
        (CreateKind::Dir, EntryKind::Dir) if packed => {
            if !ctx.list(&*provider, path).at(Stage::Undo)?.is_empty() {
                return Err(repack::not_empty(path));
            }
            repack::take_out(ctx, vec![path.clone()], Stage::Undo)?;
        }
        (CreateKind::File, EntryKind::File) if packed && now.size == 0 => {
            repack::take_out(ctx, vec![path.clone()], Stage::Undo)?;
        }
        (CreateKind::Dir, EntryKind::Dir) => match provider.remove_dir(path) {
            // Somebody was quicker.
            Err(error) if ctx.is_gone(&error) => return Ok(false),
            removed => removed.at(Stage::Undo)?,
        },
        (CreateKind::File, EntryKind::File) if now.size == 0 => {
            provider.delete_leaf(path).at(Stage::Undo)?;
        }
        (CreateKind::File, EntryKind::File) => {
            return Err(left(path, "is not empty", FailureReason::NotEmpty));
        }
        _ => {
            let reason = FailureReason::ChangedSinceCreated;
            return Err(left(path, "changed after it was created", reason));
        }
    }
    Ok(true)
}

/// Makes the empty folder or file (`kind`) that an undo removed again, at its own `path`: no
/// numbered name, and nothing is replaced, so a taken `path` fails as `Stage::Undo` with
/// `AlreadyExists`. The undo's record removes it again (`UndoRecord::Created`).
fn make_again(ctx: &mut Ctx<'_>, path: &VPath, kind: CreateKind) {
    let is_dir = kind == CreateKind::Dir;
    let mut totals = Totals::default();
    count(&mut totals, is_dir);
    totals.bytes = repack::weight(ctx, path);
    ctx.planned(totals);
    let made = ctx.attempt(ERRORS, None, Some(path), |ctx| {
        ctx.check().at(Stage::Undo)?;
        if path.holder().is_some() {
            let made = repack::make_again(ctx, std::slice::from_ref(path), kind)?;
            if made.contains(&true) {
                return Ok(());
            }
            let taken = std::io::ErrorKind::AlreadyExists.into();
            let error = Error::io("create", path.clone(), taken);
            return Err(Failed::new(Stage::Undo, error));
        }
        let provider = ctx.provider(path).at(Stage::Undo)?;
        ctx.working_on(path);
        if is_dir {
            provider.create_dir(path).at(Stage::Undo)
        } else {
            provider.create_file(path).at(Stage::Undo)
        }
    });
    if let Attempt::Done(()) = made {
        ctx.report.outputs.push(path.clone());
        ctx.report.undo = Some(UndoRecord::Created {
            path: path.clone(),
            kind,
        });
        ctx.item_done(!is_dir, is_dir);
    }
}

/// Puts each of `items` back from the trash, at its own original place, with
/// `Provider::restore_trashed`, each as one step under [`ERRORS`]. Every failure is
/// `Stage::Undo` and leaves the item where it is: an item whose trash location is not known
/// fails with `Unsupported` (`TrashLocationUnknown`), one whose record keeps a stamp that the
/// item at its location no longer has fails with `TrashItemChanged` (see [`check_sent`]), and
/// the restore's error is passed on as it is, its path being the
/// trash location: `AlreadyExists` when the original place is taken (nothing is replaced),
/// `NotFound` when the trash no longer holds the item or the original folder is gone, and
/// `CrossesDevices` when the trash is on another volume. An item that is back already, as an undo that
/// was cut off leaves it, is passed over (see [`is_back`]). A folder goes back before what was in
/// it and went to the trash by itself. The plan counts each item by what is
/// at its trash location (a file when that cannot be told). What came back goes to the outputs,
/// and the undo's record trashes it again (`UndoRecord::Restored`).
fn restore(ctx: &mut Ctx<'_>, items: &[TrashedItem]) {
    let mut items: Vec<_> = items.iter().collect();
    items.sort_by_cached_key(|item| depth(&item.original));
    let kinds: Vec<bool> = items
        .iter()
        .map(|item| is_dir_at(ctx, item.location.as_ref()))
        .collect();
    let mut totals = Totals::default();
    for &is_dir in &kinds {
        count(&mut totals, is_dir);
    }
    ctx.planned(totals);
    let mut restored = Vec::new();
    for (item, is_dir) in items.into_iter().zip(kinds) {
        let original = &item.original;
        let back = ctx.attempt(ERRORS, item.location.as_ref(), Some(original), |ctx| {
            ctx.check().at(Stage::Undo)?;
            put_back(ctx, item)
        });
        match back {
            Attempt::Done(now) => {
                restored.push(item.clone());
                came_back(ctx, original, is_dir, now);
            }
            Attempt::Skipped => {}
            Attempt::Stop => break,
        }
    }
    if !restored.is_empty() {
        ctx.report.undo = Some(UndoRecord::Restored { items: restored });
    }
}

/// Puts `item` back from the trash, for [`restore`]: `false` when it was back already.
fn put_back(ctx: &mut Ctx<'_>, item: &TrashedItem) -> Result<bool, Failed> {
    let original = &item.original;
    let Some(location) = &item.location else {
        let error = Error::Unsupported(format!("trash location of {original} is unknown"));
        let reason = FailureReason::TrashLocationUnknown;
        return Err(Failed::refused(Stage::Undo, error, reason));
    };
    let provider = ctx.provider(original).at(Stage::Undo)?;
    ctx.working_on(original);
    let sent = item.stamp.as_ref();
    let is_it = sent.map_or(Ok(()), |sent| check_sent(&*provider, location, sent));
    let put = is_it.and_then(|()| provider.restore_trashed(location, original).at(Stage::Undo));
    match put {
        Err(failed) if failed.cause.kind() == ErrorKind::NotFound && is_back(ctx, item) => {
            Ok(false)
        }
        put => put.map(|()| true),
    }
}

/// Counts the item that has its place `original` again, `now` or since before.
fn came_back(ctx: &mut Ctx<'_>, original: &VPath, is_dir: bool, now: bool) {
    ctx.report.outputs.push(original.clone());
    if now {
        ctx.item_done(!is_dir, is_dir);
    } else {
        ctx.report.skipped += 1;
        ctx.report.done_before.push(original.clone());
    }
}

/// Checks that the item at `location` in the trash is the one the job sent there, by the stamp
/// `sent` it had then (see `TrashedItem::stamp`): another item that took the name since, or an
/// item the provider can no longer tell, fails as `Stage::Undo` with `TrashItemChanged`, and
/// nothing is moved. A missing item fails with the provider's `NotFound`.
///
/// Whatever is done to one name of a file, as when it leaves the trash, sets the time at which all of
/// them last changed state. So that time says nothing where the rest tells the item for certain: by
/// its number and the trash's record of it, and on macOS, which keeps none, by its number, which is
/// not given out again there.
fn check_sent(provider: &dyn Provider, location: &VPath, sent: &TrashStamp) -> Result<(), Failed> {
    let is_known = sent.record.is_some() || cfg!(target_os = "macos");
    let told = |mut now: TrashStamp| {
        if sent.identity.is_some() && is_known {
            now.changed = sent.changed;
        }
        now
    };
    match provider.trash_stamp(location).at(Stage::Undo)?.map(told) {
        Some(now) if now == *sent => Ok(()),
        _ => {
            let error = location.as_local().map_or_else(
                || Error::Unsupported(format!("{location} cannot be told apart in the trash")),
                rf_platform::changed_since_listed,
            );
            Err(Failed::refused(
                Stage::Undo,
                error,
                FailureReason::TrashItemChanged,
            ))
        }
    }
}

/// Sends each item an undo put back from the trash (`items`, at their original places) to the
/// trash again, as [`trash_item`] does, whatever it holds now: the trash keeps it. What is in a
/// folder that goes too goes before it, so that each is an item of the trash by itself again. The
/// plan counts each item by what is at its place (a file when that cannot be told). The undo's
/// record puts back what went (`UndoRecord::Trashed`); `None` when nothing did.
fn trash_again(ctx: &mut Ctx<'_>, items: &[TrashedItem], swaps: &mut Swaps<'_>) {
    let mut totals = Totals::default();
    for item in items {
        count(&mut totals, is_dir_at(ctx, Some(&item.original)));
    }
    ctx.planned(totals);
    let mut trashed = Vec::new();
    let mut items: Vec<_> = items.iter().collect();
    items.sort_by_cached_key(|item| Reverse(depth(&item.original)));
    for item in items {
        let anything = |_: &Ctx<'_>, _: &dyn Provider, _: &Entry| Ok(());
        if trash_item(ctx, &item.original, anything, &mut trashed, swaps).is_break() {
            break;
        }
    }
    if !trashed.is_empty() {
        ctx.report.undo = Some(UndoRecord::Trashed { items: trashed });
    }
}
