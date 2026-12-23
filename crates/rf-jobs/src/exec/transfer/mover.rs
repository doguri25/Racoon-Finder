//! The move of an item: renamed to its target where that can be, and else copied there and then taken
//! away. The small files that are copied go in groups like those of a copy (`super::crew`).

use std::collections::HashMap;
use std::io;
use std::ops::ControlFlow;
use std::rc::Rc;

use rf_core::{Entry, EntryKind, Error, ErrorKind, VPath};
use rf_vfs::{Provider, RenameMode};

use super::crew::Taken;
use super::{
    Ended, Fate, First, Flow, Folder, Leaf, Log, Opened, Origin, Place, Ready, To, Walk, again,
    child_paths, crew, existing_at, finish_dir, finish_ready, flow, is_same_item, kind_taken,
    refused, settle,
};
use crate::exec::file::{Source, check_link, copy_file, onto_itself};
use crate::exec::lately::Committed;
use crate::exec::{
    At, Attempt, Ctx, Failed, Level, TempGuard, Walking, check_parent, fold_path,
    on_another_volume, other_volume, restat,
};
use crate::preflight::{FsKind, fold_name};
use crate::report::{FailureReason, Stage};
use crate::undo::MovedItem;

/// Moves `source`, which `entry` describes, to `to`; `level` says how far below an item of the
/// job it is, and `parent` is the folder it is in, as the walk found it when it opened it
/// (`None` for an item of the job, unless the job is a retry: see [`run_transfer`]). What the
/// move does goes to `log`.
///
/// A move never follows a link, whatever the link mode says: a link is moved as the link
/// itself, by a rename or by a copy of the link, and only the link is ever deleted.
///
/// Against another program changing the tree while it is moved, the move walk checks as the
/// delete walk does: each step looks at its item again (`stat`, which gives an identity where
/// the file system has one, also on Windows, where a listing gives none) and checks that the
/// folder the item is in is still the folder the walk listed, and only then acts. An item that
/// is no longer what was found, or whose folder was replaced (a swap of it for a link makes it
/// a link, another kind, on every system), fails as "changed while it was moved"
/// (`ChangedWhileMoved`) and stays where it is, with every folder above it. On a file system
/// without identities only the kind is left to tell, so a swap of a folder further above can
/// make a path lead to another folder unseen, as for the delete walk; and the race between the
/// last check of a step and its act remains, until the walk works relative to open folder
/// handles.
///
/// - First the checks of every item (see [`refused`]): too deep, or left out by the pre-flight
///   review. Such an item stays where it is.
/// - A folder: see [`move_dir`]. A file, a link and anything else: see [`move_file`]. Both
///   settle where the item goes with [`settle_move`], which renames it there when it can. Small files
///   that cannot be renamed there go with others (see [`crew::takes`]).
///
/// What stays where it is is noted in the folder it is in ([`Origin::keeps`]), which stays then too.
#[expect(
    clippy::too_many_arguments,
    reason = "one walk step: the item, where it goes and where it is in the walk"
)]
pub(super) fn move_entry(
    ctx: &mut Ctx<'_>,
    walk: &Walk,
    source: &VPath,
    entry: &Entry,
    to: To<'_>,
    level: Level<'_>,
    parent: Option<&Rc<Origin>>,
    log: &mut Log,
) -> Flow {
    if let Some(flow) = refused(ctx, walk, source, to, level) {
        stays(parent);
        return flow;
    }
    crew::clear(ctx, to.path, log)?;
    if entry.kind == EntryKind::Dir {
        move_dir(ctx, walk, source, entry, to, level, parent, log)
    } else {
        move_file(ctx, walk, source, entry, to, level.depth(), parent, log)
    }
}

/// Where the first step of moving a file put it.
#[derive(Debug)]
pub(super) struct Placed {
    /// Where it is now.
    path: VPath,
    /// How it was committed there: `Replace` when it replaced a file.
    commit: RenameMode,
    /// Whether it was copied there, so that its source is still to be deleted; `false` when it
    /// was renamed there.
    pub copied: bool,
    /// The source as the step found it, right before it acted on it.
    fresh: Entry,
    /// How often the job had waited for a drive by then.
    waits: u32,
}

/// What settling where a file goes came to.
#[derive(Debug)]
pub(super) enum Going {
    /// It stays where it is.
    Nowhere,
    /// It is there: renamed there now, or copied by an earlier run.
    There(Box<Placed>),
    /// It is to be copied to `path`, with `commit`, as `fresh` says it is now.
    Copied {
        path: VPath,
        commit: RenameMode,
        fresh: Box<Entry>,
    },
}

/// Notes that something in `folder`, a folder a move takes things out of, stays where it is.
pub(super) fn stays(folder: Option<&Rc<Origin>>) {
    if let Some(folder) = folder {
        folder.keeps.set(true);
    }
}

/// Moves the file or link `source`, which `entry` describes and which is in `parent` (`None`
/// for an item of the job), to `to`: with one rename where it can (see [`settle_move`]), else
/// by a copy (see `copy_file`) and a delete of the source once the copy is committed and its
/// name durable (see [`delete_source`]). An item of the job itself (at `depth` 0) that reaches its
/// target goes to the outputs, and one that replaced a file under an overwrite policy is counted in the record.
/// A copy is refused when the target folder turns out to be the source's own folder under
/// another path (`own_folder` of `copy_file`): without identities nothing else would tell, and
/// through a second mount of the folder the same item has another identity.
///
/// Before anything is done with it, the source is `stat`ed again and its folder checked (see
/// [`move_entry`]): one that changed since it was listed fails as `Stage::Read`
/// (`ChangedWhileMoved`) and stays. What that `stat` found is what is copied and what the
/// delete checks against, so on Windows, where a listing has no identities, the delete still
/// knows the file it copied by its identity.
///
/// The delete is a step of its own ([`take_away`]), so that trying it again after a failure does not
/// copy the file again. It comes right after the commit, with no checkpoint between them: a pause or a
/// cancel there would leave the file in two places. (Between the commits of a group and their deletes
/// there is none either.) A failed delete keeps both the source and its copy. A FIFO, socket or device
/// that cannot be renamed goes to `copy_file`, which refuses it, and stays.
///
/// A small file that is to be copied is one of a group (see [`crew::takes`]).
#[expect(
    clippy::too_many_arguments,
    reason = "one walk step: the item, where it goes and where it is in the walk"
)]
fn move_file(
    ctx: &mut Ctx<'_>,
    walk: &Walk,
    source: &VPath,
    entry: &Entry,
    to: To<'_>,
    depth: usize,
    parent: Option<&Rc<Origin>>,
    log: &mut Log,
) -> Flow {
    let fate = Fate::Goes(parent.cloned());
    let leaf = Leaf {
        walk,
        source,
        entry,
        target: to.path,
        folder: to.folder,
        depth,
        fate: &fate,
    };
    let first = match crew::takes(ctx, leaf, log)? {
        Taken::Yes => return ControlFlow::Continue(()),
        Taken::No(first) => first.map(Err),
    };
    match put_there(ctx, leaf, first, log)? {
        Some(placed) => take_away(ctx, leaf, placed, &mut Synced::default(), false, log),
        None => ControlFlow::Continue(()),
    }
}

/// The first step of moving `leaf`: it is at its target then, renamed there or copied. `None` when it
/// stays. `first` is what came of the first try, if that was made.
pub(super) fn put_there(
    ctx: &mut Ctx<'_>,
    leaf: Leaf<'_>,
    mut first: Option<First>,
    log: &mut Log,
) -> ControlFlow<(), Option<Placed>> {
    let Leaf {
        walk,
        source,
        target,
        ..
    } = leaf;
    let placed = ctx.attempt(walk.errors, Some(source), Some(target), |ctx| {
        if let Some(ready) = first.take().transpose()? {
            ctx.take_in(ready.counted);
            let placed = copied_there(ctx, leaf, leaf.entry.clone(), Copying::Ready(ready))?;
            if placed.is_some() {
                return Ok(placed);
            }
        }
        match settle_file(ctx, leaf)? {
            Going::Nowhere => Ok(None),
            Going::There(placed) => Ok(Some(*placed)),
            Going::Copied {
                path,
                commit,
                fresh,
            } => copied_there(ctx, leaf, *fresh, Copying::Now { path, commit }),
        }
    });
    match placed {
        Attempt::Done(Some(placed)) => {
            is_there(ctx, leaf, &placed, log);
            ControlFlow::Continue(Some(placed))
        }
        Attempt::Done(None) => {
            ctx.report.skipped += 1;
            leaf.stays();
            ControlFlow::Continue(None)
        }
        Attempt::Skipped => {
            leaf.stays();
            ControlFlow::Continue(None)
        }
        Attempt::Stop => ControlFlow::Break(()),
    }
}

/// How a file that is moved is copied.
#[derive(Debug)]
enum Copying {
    /// To `path`, with `commit`.
    Now { path: VPath, commit: RenameMode },
    /// It was, by the hands of the job.
    Ready(Ready),
}

/// Copies `leaf`, which was `fresh` when that was settled, to where it goes. `None` as in
/// [`finish_ready`].
fn copied_there(
    ctx: &mut Ctx<'_>,
    leaf: Leaf<'_>,
    fresh: Entry,
    copying: Copying,
) -> Result<Option<Placed>, Failed> {
    let Leaf { source, target, .. } = leaf;
    // A cancel between items moves nothing more. Where others of a group are in two places, there is
    // no wait for a pause.
    match &copying {
        Copying::Now { .. } => ctx.check(),
        Copying::Ready(_) => ctx.check_cancelled(),
    }
    .at(Stage::Write)?;
    let src = ctx.provider(source).at(Stage::Read)?;
    let dst = ctx.provider(target).at(Stage::Write)?;
    let from = Source {
        provider: &*src,
        path: source,
        entry: &fresh,
    };
    // Nothing else tells for sure whether the target folder is the source's own folder
    // under another path: without identities nothing does, and through a second mount the
    // same item has another one.
    let own_folder = source.parent();
    let own_folder = own_folder.as_ref();
    let (path, commit) = match copying {
        Copying::Ready(ready) => match finish_ready(ctx, from, &*dst, ready, own_folder)? {
            Some(there) => there,
            None => return Ok(None),
        },
        Copying::Now { path, commit } => {
            copy_file(ctx, from, &*dst, &path, commit, own_folder)
                .map_err(|failed| failed.writing(&path))?;
            (path, commit)
        }
    };
    Ok(Some(Placed {
        path,
        commit,
        copied: true,
        fresh,
        waits: ctx.places.waits(),
    }))
}

/// Settles where the file or link `leaf` goes, and renames it there when it can.
pub(super) fn settle_file(ctx: &mut Ctx<'_>, leaf: Leaf<'_>) -> Result<Going, Failed> {
    let Leaf {
        walk,
        source,
        entry,
        target,
        ..
    } = leaf;
    // A cancel between items moves nothing more.
    ctx.check().at(Stage::Write)?;
    let src = ctx.provider(source).at(Stage::Read)?;
    let dst = ctx.provider(target).at(Stage::Write)?;
    let fresh = restat(&*src, source, entry, Stage::Read, Walking::Moving);
    // The try before this one may have done it.
    if let Some(there) = ctx.went_through(source, &*dst) {
        let copied = !there.is_the_source();
        return Ok(Going::There(Box::new(Placed {
            path: there.target,
            commit: there.commit,
            copied,
            fresh: if copied { fresh? } else { there.entry },
            waits: ctx.places.waits(),
        })));
    }
    let fresh = fresh?;
    check_parent(&*src, leaf.parent(), Stage::Read, Walking::Moving)?;
    let from = Source {
        provider: &*src,
        path: source,
        entry: &fresh,
    };
    check_link(from, leaf.depth)?;
    let (path, commit, copied) = match settle_move(ctx, walk, from, &*dst, target, leaf.folder)? {
        Way::Stay => return Ok(Going::Nowhere),
        Way::Copy { path, commit } => {
            return Ok(Going::Copied {
                path,
                commit,
                fresh: Box::new(fresh),
            });
        }
        Way::Renamed { path, commit } => (path, commit, false),
        // An earlier run put it there, and only its delete is left.
        Way::There(path) => {
            refuse_itself(ctx, from, &*dst, &path)?;
            (path, RenameMode::NoReplace, true)
        }
        // Only two folders merge; a file is never written into one.
        Way::Merge(_) => return Err(kind_taken(target, EntryKind::Dir)),
    };
    Ok(Going::There(Box::new(Placed {
        path,
        commit,
        copied,
        fresh,
        waits: ctx.places.waits(),
    })))
}

/// Notes that `leaf` is where `placed` says. An item of the job goes to the outputs.
pub(super) fn is_there(ctx: &mut Ctx<'_>, leaf: Leaf<'_>, placed: &Placed, log: &mut Log) {
    if leaf.depth == 0 {
        ctx.report.outputs.push(placed.path.clone());
    }
    ctx.note_own_item(&placed.path, leaf.walk.fs);
    if placed.commit == RenameMode::Replace {
        log.overwritten += 1;
    }
}

/// The second step of moving `leaf`, which is where `placed` says: its source goes, if it was copied
/// there. `quietly` is for one whose copy has its name when the job stops: it is not left in two places
/// for that, and nobody is asked any more when it cannot go.
pub(super) fn take_away(
    ctx: &mut Ctx<'_>,
    leaf: Leaf<'_>,
    placed: Placed,
    synced: &mut Synced,
    quietly: bool,
    log: &mut Log,
) -> Flow {
    let (source, target) = (Some(leaf.source), Some(&placed.path));
    let deleted = if !placed.copied {
        Attempt::Done(())
    } else if quietly {
        match delete_source(ctx, leaf, &placed, synced) {
            Ok(()) => Attempt::Done(()),
            Err(failed) => {
                if failed.cause.kind() != ErrorKind::Cancelled {
                    ctx.report.failures.push(failed.record(source, target));
                }
                Attempt::Skipped
            }
        }
    } else {
        ctx.attempt(leaf.walk.errors, source, target, |ctx| {
            delete_source(ctx, leaf, &placed, synced)
        })
    };
    if matches!(deleted, Attempt::Done(())) {
        log.moves.push(MovedItem {
            from: leaf.source.clone(),
            to: placed.path,
        });
    } else {
        leaf.stays();
    }
    // The file is at its target, whether or not the delete of its source worked.
    ctx.item_done(true, false);
    flow(&deleted)
}

/// The folders whose names their drive has written out for sure since the last copy got its name there.
#[derive(Debug, Default)]
pub(super) struct Synced {
    /// Each with whether the job knows that what is in it is not to be made again.
    folders: HashMap<VPath, bool>,
    /// How often the job had waited for a drive then: one that was away may have lost them.
    waits: u32,
}

impl Synced {
    fn sync(&mut self, ctx: &Ctx<'_>, dst: &dyn Provider, folder: &VPath) -> rf_core::Result<()> {
        if self.waits != ctx.places.waits() {
            self.folders.clear();
            self.waits = ctx.places.waits();
        }
        if !self.folders.contains_key(folder) {
            dst.sync_dir(folder)?;
            self.folders.insert(folder.clone(), false);
        }
        Ok(())
    }

    /// The source of something in `folder` is gone: it is not to be made again, for it cannot be.
    fn is_final(&mut self, ctx: &mut Ctx<'_>, folder: &VPath) {
        if let Some(known) = self.folders.get_mut(folder)
            && !std::mem::replace(known, true)
        {
            ctx.lately.is_kept(folder);
        }
    }
}

/// Refuses to take `from` away for the copy of it that an earlier run has put at `path`, when the
/// folders of the two are one under two paths: then the two files are one, and the only one there is.
/// So it does when that cannot be told. (A copy made now is told apart as it gets its name, see
/// `file::copy_file`.)
fn refuse_itself(
    ctx: &mut Ctx<'_>,
    from: Source<'_>,
    dst: &dyn Provider,
    path: &VPath,
) -> Result<(), Failed> {
    let (Some(own), Some(other)) = (from.path.parent(), path.parent()) else {
        return Ok(());
    };
    let folders = (own, other);
    if ctx.runs.apart.as_ref() == Some(&folders) {
        return Ok(());
    }
    if shows_through(ctx, from.provider, dst, &folders.0, &folders.1).at(Stage::Commit)? {
        return Err(onto_itself(from.path));
    }
    ctx.runs.apart = Some(folders);
    Ok(())
}

/// Deletes the source of `leaf`, which a move has copied and committed to where `placed` says, and which
/// its `fresh` described right before it was copied, for good. Every failure is a `Stage::DeleteSource`
/// failure that leaves the source.
///
/// First the folder of the copy is synced (`Provider::sync_dir`), once for all the files of a group
/// (`synced`), so that the commit that gave the copy its name is durable before the source goes: after a
/// power loss the delete could otherwise be on disk while the copy is still only a temporary file, which
/// crash recovery removes. The copy is looked for then: a drive that went away for a moment may have come
/// back without it. When the job has waited for a drive since the copy was made, what the copy holds is
/// compared too. One that is not there as it was made fails (`CopyGone`). Then the source is
/// `stat`ed and left when it is no longer what was copied (see `super::replaced`): of another kind or,
/// when both identities are known, another file, as when a program replaced it while it was copied or a
/// folder above it was swapped for a link.
/// The folder it is in is checked too (see [`move_entry`]): one swapped for a link is a link
/// now. A file must also be of the size and modification time `fresh` gave it: the copy reads
/// it a chunk at a time and waits at each chunk while the job is paused, so a file written
/// meanwhile (in place, as many editors save) is no longer what the copy holds. Each fails as
/// "changed while it was moved" (`ChangedWhileMoved`), and the source stays beside its copy.
/// The source goes with `Provider::delete_leaf`, which removes a link itself, never what it
/// leads to, and never removes a folder: an item that turned into one after those checks, or a
/// path that leads into another folder by then, fails and stays with everything in it.
fn delete_source(
    ctx: &mut Ctx<'_>,
    leaf: Leaf<'_>,
    placed: &Placed,
    synced: &mut Synced,
) -> Result<(), Failed> {
    const STAGE: Stage = Stage::DeleteSource;
    let source = leaf.source;
    let (fresh, copy) = (&placed.fresh, &placed.path);
    let src = ctx.provider(source).at(STAGE)?;
    let dst = ctx.provider(copy).at(STAGE)?;
    let folder = copy.parent();
    if let Some(folder) = &folder {
        synced.sync(ctx, &*dst, folder).at(STAGE)?;
    }
    let mut there = is_as_long(&*dst, copy, fresh)?;
    if there && fresh.kind == EntryKind::File && ctx.places.waits() != placed.waits {
        let from = Source {
            provider: &*src,
            path: source,
            entry: fresh,
        };
        let counted = ctx.counted();
        there = again::same_content(ctx, from, &*dst, copy).map_err(|failed| Failed {
            stage: STAGE,
            ..failed
        })?;
        // It is no part of the move that was planned.
        ctx.take_back_to(counted);
    }
    let now = restat(&*src, source, fresh, STAGE, Walking::Moving)?;
    if now.kind == EntryKind::File && (now.size != fresh.size || now.modified != fresh.modified) {
        return Err(Walking::Moving.changed(STAGE, source));
    }
    if !there {
        return Err(copy_gone(copy));
    }
    check_parent(&*src, leaf.parent(), STAGE, Walking::Moving)?;
    src.delete_leaf(source).at(STAGE)?;
    if let Some(folder) = &folder {
        synced.is_final(ctx, folder);
    }
    Ok(())
}

/// Whether the item `copy` of `dst` is there, of the kind of `source` and, a file, of its size.
fn is_as_long(dst: &dyn Provider, copy: &VPath, source: &Entry) -> Result<bool, Failed> {
    match dst.stat(copy) {
        Ok(found) => Ok(found.kind == source.kind
            && (found.kind != EntryKind::File || found.size == source.size)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(Failed::new(Stage::DeleteSource, error)),
    }
}

/// The failure of an item whose copy, at `copy`, is not there any more or not what it was made:
/// nothing is taken away for it.
fn copy_gone(copy: &VPath) -> Failed {
    let error = Error::io("find", copy.clone(), io::ErrorKind::NotFound.into());
    Failed::refused(Stage::DeleteSource, error, FailureReason::CopyGone)
}

/// How a move got a folder to its target in its first step.
#[derive(Debug)]
enum MovedDir {
    /// It stays where it is.
    Stayed,
    /// It is at this path, renamed there with everything in it.
    Renamed(VPath),
    /// It is listed, and its children go into the folder made or merged into at the path of
    /// the `Opened`; the `Entry` is what `stat` found for the source folder right before it
    /// was listed. Boxed, since the others are small.
    Opened(Box<(Opened, Entry)>),
}

/// Moves the folder `source`, which `entry` describes and which is in `parent` (`None` for an
/// item of the job), to `to`.
///
/// One step settles where it goes (see [`open_moved_dir`]). Renamed there, it is moved with
/// everything in it. Otherwise the same step lists its children and, unless it merges into the
/// folder at the target, makes a folder there whose name is durable (see
/// [`make_durable_dir`]), which its children are copied into. Each child is then moved as its
/// own step, in this folder as the step found it.
///
/// The source folder is removed after its children, with `remove_dir`, and only once each of
/// them has gone with everything in it: nothing failed, was skipped, was left out by the
/// pre-flight review or was too deep. A file that another program put in it meanwhile keeps
/// it, since `remove_dir` removes only an empty folder; that and any other failed removal is a
/// `Stage::DeleteSource` warning (see [`remove_source_dir`]). A folder merged into an existing
/// one is removed only once it is known to be a folder of its own, by its identity and, across
/// volumes, by a marker (see [`merged_from_elsewhere`]); a folder made at the target cannot be
/// the source. A folder this job made gets the extras, times and attributes of the source
/// before that, while the source is still there to give them, and is noted with the source
/// folder it was made for (`copied_dirs`), so that an undo can give them back. Only a
/// top-level folder that was renamed or made goes to the outputs; one merged into was there
/// before.
#[expect(
    clippy::too_many_arguments,
    reason = "one walk step: the item, where it goes and where it is in the walk"
)]
fn move_dir(
    ctx: &mut Ctx<'_>,
    walk: &Walk,
    source: &VPath,
    entry: &Entry,
    to: To<'_>,
    level: Level<'_>,
    parent: Option<&Rc<Origin>>,
    log: &mut Log,
) -> Flow {
    let top = level.depth() == 0;
    let opened = crew::ahead(ctx, walk, (source, to.path), log, |ctx| {
        // The try before this one may have done it.
        let dst = ctx.provider(to.path).at(Stage::Write)?;
        if let Some(there) = ctx.went_through(source, &*dst) {
            return Ok(MovedDir::Renamed(there.target));
        }
        open_moved_dir(ctx, walk, source, entry, to, parent)
    })?;
    let (opened, before) = match opened {
        Attempt::Done(MovedDir::Opened(opened)) => *opened,
        Attempt::Done(MovedDir::Renamed(path)) => {
            // It is done with after what is before it, whatever comes of that.
            let before = crew::close(ctx, log);
            if top {
                ctx.report.outputs.push(path.clone());
            }
            ctx.note_own_item(&path, walk.fs);
            log.moves.push(MovedItem {
                from: source.clone(),
                to: path,
            });
            ctx.item_done(false, true);
            return before;
        }
        Attempt::Done(MovedDir::Stayed) => {
            ctx.report.skipped += 1;
            stays(parent);
            return ControlFlow::Continue(());
        }
        Attempt::Skipped => {
            stays(parent);
            return ControlFlow::Continue(());
        }
        Attempt::Stop => return ControlFlow::Break(()),
    };
    if opened.made {
        if top {
            crew::put_out(ctx, &opened.path, log);
        }
        ctx.note_own_item(&opened.path, walk.fs);
        log.created_dirs.push(opened.path.clone());
        log.copied_dirs.push(MovedItem {
            from: source.clone(),
            to: opened.path.clone(),
        });
    }
    let folder = if opened.made { Folder::Made } else { to.folder };
    let here = level.enter(None);
    let origin = Rc::new(Origin::new(source.clone(), before, parent.cloned()));
    for child in opened.children {
        let Some((child_source, child_target, child_planned)) = child_paths(
            ctx,
            walk.errors,
            source,
            &opened.path,
            to.planned,
            &child.name,
        )?
        else {
            stays(Some(&origin));
            continue;
        };
        let child_to = To {
            path: &child_target,
            planned: &child_planned,
            folder,
        };
        move_entry(
            ctx,
            walk,
            &child_source,
            &child,
            child_to,
            here.below(),
            Some(&origin),
            log,
        )?;
    }
    let ended = Ended {
        source: source.clone(),
        entry: origin.entry.clone(),
        path: opened.path,
        made: opened.made,
        unfinished: opened.unfinished,
        folder: to.folder,
        origin: Some(origin),
    };
    crew::after_all_in_it(ctx, ended, log)
}

/// Finishes the folder `ended`, now that all that a move takes out of the source folder `origin` is
/// there, and removes that one if nothing stayed in it.
pub(super) fn leave_origin(ctx: &mut Ctx<'_>, ended: &Ended, origin: &Origin, log: &mut Log) {
    let Ended {
        source,
        entry,
        path,
        made,
        unfinished,
        ..
    } = ended;
    if *unfinished {
        finish_dir(ctx, source, entry, path);
    }
    let gone = !origin.keeps.get()
        && (*made || merged_from_elsewhere(ctx, source, entry, path))
        && remove_source_dir(ctx, origin, path, log);
    ctx.item_done(false, true);
    if !gone {
        stays(origin.above.as_ref());
    }
}

/// Whether the source folder `source`, which `entry` describes and whose children went into
/// the existing folder `target`, is known to be a folder of its own, so that removing it once
/// it is empty removes nothing that was not moved. If `target` were `source` under another
/// path, every child would have merged into itself, and an empty folder in it would look moved
/// when nothing was. A folder that is not known to be its own is kept, with a
/// `Stage::DeleteSource` warning that says why (see [`check_own_folder`]): it is the target
/// folder under another path (`KeptAsTargetFolder`), or that cannot be told
/// (`CannotTellOwnFolder`).
fn merged_from_elsewhere(ctx: &mut Ctx<'_>, source: &VPath, entry: &Entry, target: &VPath) -> bool {
    let Err((why, reason)) = check_own_folder(ctx, source, entry, target) else {
        return true;
    };
    let error = Error::Unsupported(format!("kept {source}: {why}"));
    ctx.warn(
        Failed::refused(Stage::DeleteSource, error, reason),
        Some(source),
        Some(target),
    );
    false
}

/// Checks that the merged source folder `source`, which `entry` describes, is not the folder
/// `target` it was merged into under another path, or says why that cannot be told, and the
/// reason of the warning that keeps it.
///
/// 1. Its identity must be known: the one `stat` gave when the walk opened it, which a listing
///    on Windows does not give; else the one `stat` gives now. Without one, a link to the
///    folder could not have been told from it.
/// 2. When `target` is on the source's volume of the same provider (their volume IDs are
///    equal), the identity has told already: on one file system the same folder through a
///    link has the same identity, and the move took it for the source itself instead of
///    merging into it. This is the merge whose children are renamed.
/// 3. Otherwise the children were copied (another volume, another provider, or one not
///    known), and `target` may still be `source` through a second mount of it (bindfs, an NFS
///    or SMB loopback, one share mounted twice), where the same folder has another identity.
///    A marker made in `target` tells (see [`shows_through`]).
fn check_own_folder(
    ctx: &mut Ctx<'_>,
    source: &VPath,
    entry: &Entry,
    target: &VPath,
) -> Result<(), (String, FailureReason)> {
    const UNKNOWN: &str = "cannot tell whether it is the target folder";
    let unknown = |why: String| (why, FailureReason::CannotTellOwnFolder);
    let (src, dst) = match (ctx.provider(source), ctx.provider(target)) {
        (Ok(src), Ok(dst)) => (src, dst),
        (Err(error), _) | (_, Err(error)) => return Err(unknown(format!("{UNKNOWN}: {error}"))),
    };
    let identity = entry
        .identity()
        .or_else(|| src.stat(source).ok()?.identity());
    let Some((volume, _)) = identity else {
        return Err(unknown(UNKNOWN.to_owned()));
    };
    let same_volume = src.scheme() == dst.scheme()
        && dst
            .stat(target)
            .is_ok_and(|merged| merged.volume_id == Some(volume));
    if same_volume {
        return Ok(());
    }
    match shows_through(ctx, &*src, &*dst, source, target) {
        Ok(false) => Ok(()),
        Ok(true) => Err((
            "it is the target folder under another path".to_owned(),
            FailureReason::KeptAsTargetFolder,
        )),
        Err(error) => Err(unknown(format!("{UNKNOWN}: {error}"))),
    }
}

/// Whether the folder `target` of `dst` shows through as the folder `source` of `src`: an empty
/// marker under a temporary name of the job is made in `target` without replacing anything,
/// looked for in `source`, and removed again by a [`TempGuard`], also when a panic unwinds,
/// with `Provider::delete_leaf`, which never removes a folder. A marker that cannot be removed
/// keeps its temporary name and is a `Stage::Write` warning that names it
/// (`TempLeftBehind`). An error that leaves it unknown, from the making or from the look (any
/// but `NotFound`), is returned.
fn shows_through(
    ctx: &mut Ctx<'_>,
    src: &dyn Provider,
    dst: &dyn Provider,
    source: &VPath,
    target: &VPath,
) -> rf_core::Result<bool> {
    let marker = ctx.temp_in(target)?;
    let name = marker
        .file_name()
        .ok_or_else(|| Error::Unsupported(format!("no name for a marker in {target}")))?;
    let there = source.join(name)?;
    dst.create_file(&marker)?;
    // Only now is there a marker of ours to remove.
    let _marker = TempGuard::new(ctx, dst, &marker, Some(source));
    match src.stat(&there) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// The first step of moving the folder `source`, which `entry` describes and which is in
/// `parent` (`None` for an item of the job), to `to`: where it goes, and unless it stays or was
/// renamed, its children and the folder they go into.
///
/// It is looked at again first and its folder checked (see [`move_entry`]); one that changed
/// fails as `Stage::Read` (`ChangedWhileMoved`) and is neither entered nor moved. A folder on
/// another volume than the folder it is in (a mount point; both volume IDs known) is never
/// entered either: it fails as `Stage::Read` with `Unsupported` ("is on another volume",
/// `OtherVolume`), and so the folders above it stay. After the listing it is checked once more
/// against what that look found, and its folder too: if it, or a folder above it, was swapped
/// for a link while it was listed, the listing came from somewhere else, and the step fails
/// before anything is made at the target or any child is touched.
fn open_moved_dir(
    ctx: &mut Ctx<'_>,
    walk: &Walk,
    source: &VPath,
    entry: &Entry,
    to: To<'_>,
    parent: Option<&Rc<Origin>>,
) -> Result<MovedDir, Failed> {
    let parent = parent.map(|folder| folder.as_parent());
    ctx.check().at(Stage::Write)?;
    let src = ctx.provider(source).at(Stage::Read)?;
    let dst = ctx.provider(to.path).at(Stage::Write)?;
    let before = restat(&*src, source, entry, Stage::Read, Walking::Moving)?;
    check_parent(&*src, parent, Stage::Read, Walking::Moving)?;
    let above = parent.and_then(|parent| parent.entry.volume_id);
    if on_another_volume(above, before.volume_id) {
        return Err(other_volume(Stage::Read, source));
    }
    let from = Source {
        provider: &*src,
        path: source,
        entry: &before,
    };
    let (path, made) = match settle_move(ctx, walk, from, &*dst, to.path, to.folder)? {
        Way::Stay => return Ok(MovedDir::Stayed),
        Way::Renamed { path, .. } => return Ok(MovedDir::Renamed(path)),
        // Only a file or a link is found done; a folder is gone through.
        Way::Merge(path) | Way::There(path) => (path, false),
        Way::Copy { path, .. } => (path, true),
    };
    let children = ctx.list(&*src, source).at(Stage::Read)?;
    restat(&*src, source, &before, Stage::Read, Walking::Moving)?;
    check_parent(&*src, parent, Stage::Read, Walking::Moving)?;
    if made {
        make_durable_dir(ctx, &*dst, source, &path)?;
    }
    let unfinished = made || again::made_before(ctx, &*dst, &path);
    let opened = Opened {
        path,
        children,
        made,
        unfinished,
        identity: None,
    };
    Ok(MovedDir::Opened(Box::new((opened, before))))
}

/// Makes the folder `path` of `dst` for the move of the folder `source` to copy into, and
/// syncs the folder it is in, so that its name is durable before any source copied into it is
/// deleted. When that sync fails, the new folder, still empty, is removed again and the step
/// fails as `Stage::Write`; a folder that cannot be removed stays, with a `Stage::Write`
/// warning.
fn make_durable_dir(
    ctx: &mut Ctx<'_>,
    dst: &dyn Provider,
    source: &VPath,
    path: &VPath,
) -> Result<(), Failed> {
    dst.create_dir(path)
        .map_err(|error| Failed::new(Stage::Write, error).writing(path))?;
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    let Err(error) = dst.sync_dir(&parent) else {
        return Ok(());
    };
    if let Err(left) = dst.remove_dir(path) {
        ctx.warn(Failed::new(Stage::Write, left), Some(source), Some(path));
    }
    Err(Failed::new(Stage::Write, error).writing(path))
}

/// Removes the folder `origin`, whose children a move has all taken to `target`, with
/// `remove_dir`, and says whether it is gone. Right before, it is looked at again against what `stat`
/// found when the walk opened it, and the folder it is in is checked (see [`move_entry`]): a folder that was swapped
/// for a link, or whose path leads elsewhere by then, is not removed, so the empty folder of
/// the same name the path leads to stays. A failure, that one and any of the removal, is a
/// `Stage::DeleteSource` warning: the folder stays, with whatever is still in it.
fn remove_source_dir(ctx: &mut Ctx<'_>, origin: &Origin, target: &VPath, log: &mut Log) -> bool {
    let source = &origin.path;
    let above = origin.above.as_ref().map(|above| above.as_parent());
    let removed = ctx
        .provider(source)
        .at(Stage::DeleteSource)
        .and_then(|src| {
            let before = &origin.entry;
            restat(&*src, source, before, Stage::DeleteSource, Walking::Moving)?;
            check_parent(&*src, above, Stage::DeleteSource, Walking::Moving)?;
            src.remove_dir(source).at(Stage::DeleteSource)
        });
    match removed {
        Ok(()) => {
            log.removed_dirs.push(source.clone());
            true
        }
        Err(failed) => {
            ctx.warn(failed, Some(source), Some(target));
            false
        }
    }
}

/// Where a move puts an item, as [`settle_move`] settles it.
#[derive(Debug)]
enum Way {
    /// Nowhere: it is at its target already, or the conflict policy leaves it.
    Stay,
    /// It is at `path`, renamed there in one step with everything in it, with `commit`:
    /// `Replace` when it replaced a file there.
    Renamed { path: VPath, commit: RenameMode },
    /// A folder goes into the existing folder at this path, one child at a time.
    Merge(VPath),
    /// It is at this path already: an earlier run of the job copied it there and was cut off before
    /// it deleted the source.
    There(VPath),
    /// It is copied to `path` and committed with `commit` (a folder is made there), since it
    /// cannot be renamed there: it is on another volume, or of another provider.
    Copy { path: VPath, commit: RenameMode },
}

/// Settles where the move of `from` to `target`, in a folder that is `folder` to the job, puts it, and
/// renames it there when it can.
///
/// 1. The target is the source's own path: it stays (DND-09).
/// 2. `stat` of the target says `NotFound`: the name is free. Any other `stat` error fails the
///    item as `Stage::Conflict`, since a target that cannot be examined may well exist.
/// 3. The item there is the source itself (see [`same_item`]): a change of only the letter
///    case of its name in its own folder is renamed, and a failure of that rename fails the
///    item, as `Stage::Commit`; it never turns into a copy of the item onto itself and a
///    delete. Any other pair (a second name of the same file at the target, a hard link)
///    stays, whatever the policy says.
/// 4. Another item: the conflict rules of a copy (see [`settle`]) leave the item, merge a
///    folder into a folder (never into a link to one), or give the path and the commit mode
///    (`Replace` when the policy overwrites) to put it at.
/// 5. Of one provider, and unless the folder it goes into was made for a copy across volumes
///    (`Folder::Made`), it is renamed there with that mode. A rename that worked but left a
///    source without an identity where it was is a rename onto itself, and the item stays
///    (see [`renamed_onto_itself`]). A `CrossesDevices` error makes it a copy.
///    `AlreadyExists`, a target that appeared since step 2, merges two real folders (by
///    `stat`) and fails anything else. Any other error fails the item as `Stage::Commit`,
///    unless the item is at its target all the same; nothing is tried again on its own, since
///    the next try would meet the same error (a move into a subfolder of itself through a
///    link, say).
///
/// What an earlier run of the job says of the item goes before 2 (see [`again::found`]).
fn settle_move(
    ctx: &mut Ctx<'_>,
    walk: &Walk,
    from: Source<'_>,
    dst: &dyn Provider,
    target: &VPath,
    folder: Folder,
) -> Result<Way, Failed> {
    if from.path == target {
        return Ok(Way::Stay);
    }
    ctx.working_on(from.path);
    let place = if let Some(place) = again::found(ctx, walk, from, dst, target)? {
        place
    } else if let Some(existing) = existing_at(dst, target)? {
        match same_item(from, target, &existing, walk.fs) {
            Same::Other => settle(ctx, walk, from, dst, target, &existing)?,
            Same::Itself => return Ok(Way::Stay),
            Same::Spelling(renamed) => {
                let commit = RenameMode::NoReplace;
                dst.rename(from.path, &renamed, commit)
                    .map_err(|error| Failed::new(Stage::Commit, error).writing(&renamed))?;
                return Ok(Way::Renamed {
                    path: renamed,
                    commit,
                });
            }
        }
    } else {
        Place::At {
            path: target.clone(),
            commit: RenameMode::NoReplace,
        }
    };
    let (path, commit) = match place {
        Place::Skip => return Ok(Way::Stay),
        Place::There(path) => return Ok(Way::There(path)),
        Place::Merge(path) => return Ok(Way::Merge(path)),
        Place::At { path, commit } => (path, commit),
    };
    if folder == Folder::Made || from.provider.scheme() != dst.scheme() {
        return Ok(Way::Copy { path, commit });
    }
    match dst.rename(from.path, &path, commit) {
        Ok(()) if renamed_onto_itself(from) => Ok(Way::Stay),
        Ok(()) => Ok(Way::Renamed { path, commit }),
        Err(error) if error.kind() == ErrorKind::CrossesDevices => Ok(Way::Copy { path, commit }),
        Err(error)
            if error.kind() == ErrorKind::AlreadyExists && both_folders(from, dst, &path) =>
        {
            Ok(Way::Merge(path))
        }
        Err(error) => {
            let item = Committed {
                source: from.path.clone(),
                entry: from.entry.clone(),
                target: path.clone(),
                temp: from.path.clone(),
                commit,
                over: None,
            };
            // A server can answer with an error and have done it.
            if item.has_its_name(dst) {
                return Ok(Way::Renamed { path, commit });
            }
            ctx.lately.unsure(item);
            Err(Failed::new(Stage::Commit, error).writing(&path))
        }
    }
}

/// Whether the rename of `from`, which worked, did nothing. When the source has no identity,
/// nothing told beforehand that its target is the source itself under another path (a link to
/// its folder), and a rename onto itself leaves the source where it was: it is still there.
fn renamed_onto_itself(from: Source<'_>) -> bool {
    from.entry.identity().is_none() && from.provider.stat(from.path).is_ok()
}

/// Whether the source `from` and the item at `path` of `dst` are both real folders by `stat`.
/// A link to a folder is no folder to merge into.
fn both_folders(from: Source<'_>, dst: &dyn Provider, path: &VPath) -> bool {
    from.entry.kind == EntryKind::Dir
        && dst
            .stat(path)
            .is_ok_and(|entry| entry.kind == EntryKind::Dir)
}

/// What the item at the target of a move is to its source.
#[derive(Debug)]
enum Same {
    /// Another item.
    Other,
    /// The source itself, where it already is.
    Itself,
    /// The source itself, under its name in another letter case: renamed to this path, the
    /// new name in the source's own folder, it changes only the case of its name.
    Spelling(VPath),
}

/// What the item `existing` at `target` is to the source `from` of a move, `target` not being
/// the source's own path.
///
/// Whether it is the source itself, [`is_same_item`] tells: by identity when both are known,
/// so a second name of the same file (a hard link) is the source too; without them, on a
/// target file system `fs` that ignores case, by the folded paths. The source itself is
/// renamed only to change the case of its own name within its own folder: on a file system
/// that ignores case, the two folders fold to one and the two names differ but fold to one.
/// Anything else is the source where it already is.
fn same_item(from: Source<'_>, target: &VPath, existing: &Entry, fs: FsKind) -> Same {
    if !is_same_item(from, target, existing, fs) {
        return Same::Other;
    }
    let (Some(folder), Some(old), Some(new)) = (
        from.path.parent(),
        from.path.file_name(),
        target.file_name(),
    ) else {
        return Same::Itself;
    };
    let one_folder = target
        .parent()
        .is_some_and(|other| fold_path(&other, fs) == fold_path(&folder, fs));
    if fs.case_insensitive()
        && one_folder
        && old != new
        && fold_name(old, fs) == fold_name(new, fs)
        && let Ok(renamed) = folder.join(new)
    {
        return Same::Spelling(renamed);
    }
    Same::Itself
}
