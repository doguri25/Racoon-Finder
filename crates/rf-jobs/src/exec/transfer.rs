//! Running a copy or a move: plan it, then transfer the planned items one by one, each folder
//! with everything in it. A move renames where it can, and where it cannot it copies, then
//! deletes the source. Either leaves the record that undoes it.
//!
//! An archive is changed once for a whole job: what goes into one is in `put`, and what a move
//! takes out of one goes from it at the end (`carried`). The small files of a copy go in groups
//! (`crew`), and so do those that a move has to copy (`mover`).

mod again;
mod carried;
mod crew;
mod mover;
mod put;

use std::cell::Cell;
use std::collections::{BTreeMap, HashSet};
use std::ffi::OsStr;
use std::io;
use std::ops::ControlFlow;
use std::rc::Rc;
use std::time::SystemTime;

use rf_core::{Entry, EntryKind, Error, ErrorKind, Os, Scheme, VPath};
use rf_vfs::{MetadataPatch, Provider, Reading, RenameMode};

pub(crate) use self::again::Again;
pub(super) use self::again::{still_needs, was_moved};
use self::carried::Load;
use self::crew::{Crew, Taken};
use self::mover::move_entry;
use super::file::{Dressed, Source, check_link, copy_again, copy_file, give_extras, name_made};
use super::scan::{Blocked, Plan, Planned, follow_link, follows_links, name_there, scan_transfer};
use super::{
    At, Attempt, Ctx, Failed, Identity, Level, Parent, Temp, fold_path, folder_identity,
    folder_to_check, link_loop, too_deep,
};
use super::{repack, sync};
use crate::conflict::{Conflict, ConflictAction, Decision, decide};
use crate::naming::{MAX_NUMBERED, numbered_name};
use crate::preflight::{FsKind, IssueKind, check_name, check_path_len, fold_name};
use crate::report::{FailureReason, Stage};
use crate::spec::{ConflictPolicy, ErrorPolicy, TransferMode, TransferSpec};
use crate::undo::{CopiedBy, CreatedItem, MovedItem, UndoRecord};

/// Plans `spec` and transfers each planned item to its target under the job's conflict and
/// error policies; a folder goes with everything in it. A copy, and a move that the plan
/// turned into a copy, goes through [`transfer_entry`]; a move through [`move_entry`].
///
/// A target name that is free gets the file with a commit that never replaces. A taken one
/// is settled by [`place`] first: the item is skipped, written under a numbered name, or
/// written over the existing file, which is replaced only by the commit of the finished
/// temporary file, so the old content survives every failure before it. A policy to overwrite
/// never replaces what the job itself has put there (see `Ctx::policy_at`). The conflict is
/// settled again each time the item is tried again, since the target may have changed. A
/// target that appears between that check and the commit fails the item as `Stage::Commit`;
/// it is never replaced.
///
/// At the end, also when the job stopped early, the report gets the record that undoes what
/// the job did (`report.undo`): for a move what it moved, the folders it made and removed and
/// how many files it replaced, for a copy what it made and how many files it replaced. `None`
/// when it changed nothing.
///
/// A retried move ([`TransferSpec::retried`]) checks each item against the folder it is in
/// (see [`folder_of`]), as a walk checks an item below an item of the job: a folder on another
/// volume (a mount point) fails as `OtherVolume` and is not moved.
///
/// What a move takes out of an archive is copied first, all of it, and goes from the archive at the
/// end: see [`Load`]. A transfer into an archive is another thing: see [`put::run`].
pub(crate) fn run_transfer(ctx: &mut Ctx<'_>, spec: &TransferSpec) {
    if spec.items.iter().any(|item| item.target.holder().is_some()) {
        return put::run(ctx, spec);
    }
    ctx.check.by = spec.options.verify;
    let Some(plan) = scan_transfer(ctx, spec) else {
        return;
    };
    let moving = spec.mode == TransferMode::Move && !plan.moved_as_copy;
    let mut log = Log::default();
    if ctx.report.one_name {
        ctx.watch_own_items();
        // What an earlier run has moved is nowhere else any more.
        if let Some(fs) = plan.items.first().map(|planned| planned.fs) {
            for path in &plan.moved {
                ctx.note_own_item(path, fs);
            }
        }
    }
    if moving {
        log.load = load_of(ctx, &plan);
    }
    // What goes from an archive at the end is noted as it is copied, one after the other.
    if log.load.is_none() {
        log.crew = Crew::of(ctx, spec, &plan);
    }
    let read = plan.items.iter();
    let read = read.filter(|planned| !moving || is_packed(planned));
    let sources = read.map(|planned| &planned.item.source);
    let reading = announce(ctx, sources, follows_links(spec));
    for planned in &plan.items {
        let walk = Walk {
            conflict: spec.options.conflict,
            errors: spec.options.errors,
            follow: follows_links(spec),
            blocked: Rc::clone(&plan.blocked),
            fs: planned.fs,
            moving,
            joins: planned.joins,
        };
        let (source, target) = (&planned.item.source, &planned.item.target);
        if plan.moved_as_copy && targets_itself(ctx, planned) {
            // Dropped back onto its own folder, or onto another name of itself: a move does
            // nothing there (DND-09), and so does the copy it turned into, rather than make a
            // numbered copy.
            ctx.report.skipped += 1;
            continue;
        }
        let to = To {
            path: target,
            planned: target,
            folder: Folder::Existing,
        };
        let stopped = if moving && !is_packed(planned) {
            let folder = if spec.retried {
                match folder_of(ctx, walk.errors, source, target) {
                    Attempt::Done(folder) => folder,
                    Attempt::Skipped => continue,
                    Attempt::Stop => break,
                }
            } else {
                None
            };
            let parent = folder.map(|(path, entry)| Rc::new(Origin::new(path, entry, None)));
            let (entry, parent) = (&planned.entry, parent.as_ref());
            crew::turn_to(ctx, planned, &mut log).is_break()
                || move_entry(ctx, &walk, source, entry, to, Level::TOP, parent, &mut log)
                    .is_break()
        } else {
            let entry = planned.entry.clone();
            crew::turn_to(ctx, planned, &mut log).is_break()
                || transfer_entry(ctx, &walk, source, entry, to, Level::TOP, &mut log).is_break()
        };
        if stopped {
            break;
        }
    }
    crew::dismiss(ctx, &mut log);
    for path in std::mem::take(&mut log.begun) {
        log.copied(ctx, &path, false, Folder::Existing);
    }
    if let Some(load) = log.load.take() {
        // The archive gives up its name only when nobody reads it.
        drop(reading);
        load.take_away(ctx, spec.options.errors, &mut log);
    }
    // What was copied to be opened is no result to take back.
    ctx.report.undo = log
        .into_record(moving, copied_by(spec))
        .filter(|_| !spec.to_open);
}

/// Whether `planned` is in an archive.
fn is_packed(planned: &Planned) -> bool {
    planned.item.source.holder().is_some()
}

/// What a move planned as `plan` takes out of archives, nothing yet; `None` when it takes nothing out
/// of any. What those archives are read and written for that counts as work.
fn load_of(ctx: &mut Ctx<'_>, plan: &Plan) -> Option<Load> {
    let packed = plan.items.iter().filter(|planned| is_packed(planned));
    let archives = repack::by_archive(packed.map(|planned| &planned.item.source));
    if archives.is_empty() {
        return None;
    }
    let mut totals = ctx.report.planned;
    for sources in archives.values() {
        let weight = repack::weight(ctx, &sources[0]);
        totals.bytes = totals.bytes.saturating_add(weight);
    }
    ctx.planned(totals);
    Some(Load::default())
}

/// Says to the providers of `sources` that they are about to be read (see [`Provider::reading`]),
/// and gives what the job holds until it ends. `follow` is whether it reads what a link leads to.
pub(crate) fn announce<'a>(
    ctx: &Ctx<'_>,
    sources: impl Iterator<Item = &'a VPath>,
    follow: bool,
) -> Vec<Box<dyn Reading>> {
    let mut by_scheme: BTreeMap<Scheme, Vec<&VPath>> = BTreeMap::new();
    for source in sources {
        by_scheme.entry(source.scheme()).or_default().push(source);
    }
    let cancel = ctx.env.control.cancel_token();
    by_scheme
        .into_values()
        .filter_map(|sources| {
            // One that serves no provider fails where it is read.
            let provider = ctx.provider(sources.first()?).ok()?;
            provider.reading(&sources, follow, &cancel)
        })
        .collect()
}

/// The folder `source`, an item of a retried move that goes to `target`, is in, and what `stat`
/// finds for it, for the move to check the item against as it checks an item below an item of
/// the job; `None` for an item without a folder (a volume root) or in a link to a folder (see
/// [`folder_to_check`]). A folder that cannot be examined fails the item as `Stage::Read` under
/// `errors`, and the item stays: without that folder, nothing would tell a mount point from a
/// folder of its own.
fn folder_of(
    ctx: &mut Ctx<'_>,
    errors: ErrorPolicy,
    source: &VPath,
    target: &VPath,
) -> Attempt<Option<(VPath, Entry)>> {
    ctx.attempt(errors, Some(source), Some(target), |ctx| {
        let src = ctx.provider(source).at(Stage::Read)?;
        folder_to_check(&*src, source, Stage::Read)
    })
}

/// Whether the target of `planned` is its source itself, as [`is_same_item`] tells: the same
/// path, the same identity when both are known, or without them the same folded path on a
/// target that ignores case. A target that cannot be examined is not.
fn targets_itself(ctx: &Ctx<'_>, planned: &Planned) -> bool {
    let (source, target) = (&planned.item.source, &planned.item.target);
    if source == target {
        return true;
    }
    let (Ok(src), Ok(dst)) = (ctx.provider(source), ctx.provider(target)) else {
        return false;
    };
    let Ok(existing) = dst.stat(target) else {
        return false;
    };
    let from = Source {
        provider: &*src,
        path: source,
        entry: &planned.entry,
    };
    is_same_item(from, target, &existing, planned.fs)
}

/// What every item under one planned item is transferred with.
#[derive(Clone, Debug)]
struct Walk {
    conflict: ConflictPolicy,
    errors: ErrorPolicy,
    /// Whether links are followed (a copy in Follow mode).
    follow: bool,
    /// What the pre-flight review left out.
    blocked: Rc<Blocked>,
    /// The kind of file system the targets are on.
    fs: FsKind,
    /// Whether the job takes away what it has put at its target.
    moving: bool,
    /// Whether the split letters of names are joined at the target.
    joins: bool,
}

impl Walk {
    /// Sees to it that the job knows what it puts at its targets itself, when two of `children`,
    /// the items of one folder, have one name there: they differ in case alone, or their letters are
    /// joined. The second never overwrites the first (see [`Ctx::policy_at`]). The plan has looked for
    /// that too, but not in a folder that it could not list, nor for what has come since.
    fn mind_one_name(&self, ctx: &mut Ctx<'_>, children: &[Entry]) {
        if ctx.report.one_name || !(self.joins || self.fs.case_insensitive()) {
            return;
        }
        let mut seen = HashSet::with_capacity(children.len());
        let mut names = children.iter().map(|child| &child.name);
        if names.any(|name| !seen.insert(fold_name(&name_there(name, self.joins), self.fs))) {
            ctx.found_one_name();
        }
    }
}

/// Where one item goes.
#[derive(Clone, Copy, Debug)]
struct To<'a> {
    /// The path it is written to: under the folder its parent was really written to, which
    /// can be a numbered one.
    path: &'a VPath,
    /// The path the plan gave it, under the names of the sources: what its pre-flight issues
    /// are found under.
    planned: &'a VPath,
    /// What the folder it goes into is to the job.
    folder: Folder,
}

/// What the folder an item goes into is to the job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Folder {
    /// It was there before the job: the target folder of an item of the job, or a folder
    /// merged into.
    Existing,
    /// The job made it. An undo of a copy removes it with what is in it, so what a copy puts
    /// in it is not recorded on its own; a move fills it by copying, because the source folder
    /// it was made for is on another volume.
    Made,
}

/// A file or a link that is copied, and where it goes.
#[derive(Clone, Copy, Debug)]
struct Leaf<'a> {
    walk: &'a Walk,
    source: &'a VPath,
    entry: &'a Entry,
    /// The path the walk has for it, which may be taken.
    target: &'a VPath,
    /// What the folder it goes into is to the job.
    folder: Folder,
    /// How far below an item of the job it is.
    depth: usize,
    /// What becomes of it once its copy is there.
    fate: &'a Fate,
}

impl<'a> Leaf<'a> {
    /// The folder a move takes it out of; `None` for an item of the job.
    fn parent(self) -> Option<Parent<'a>> {
        match self.fate {
            Fate::Goes(Some(folder)) => Some(folder.as_parent()),
            Fate::Goes(None) | Fate::Stays => None,
        }
    }

    /// Notes that it stays where it is.
    fn stays(self) {
        if let Fate::Goes(folder) = self.fate {
            mover::stays(folder.as_ref());
        }
    }
}

/// What becomes of a file or link once its copy is there.
#[derive(Clone, Debug)]
enum Fate {
    /// It stays: the job copies.
    Stays,
    /// It is taken away, out of this folder: the job moves. `None` for an item of the job.
    Goes(Option<Rc<Origin>>),
}

/// A folder that a move takes things out of, as `stat` found it when the walk opened it.
#[derive(Debug)]
struct Origin {
    path: VPath,
    entry: Entry,
    /// The folder it is in; `None` for an item of the job.
    above: Option<Rc<Origin>>,
    /// Whether something in it stays, and so does it.
    keeps: Cell<bool>,
}

impl Origin {
    fn new(path: VPath, entry: Entry, above: Option<Rc<Origin>>) -> Origin {
        Origin {
            path,
            entry,
            above,
            keeps: Cell::new(false),
        }
    }

    fn as_parent(&self) -> Parent<'_> {
        Parent {
            path: &self.path,
            entry: &self.entry,
        }
    }
}

/// What came of the first try at a file or link, when that was made before its turn: it is to have its
/// name now, or could not even be begun.
type First = Result<Ready, Failed>;

/// A file which the hands of the job have copied: a temporary file that is on its disk for sure and gets
/// its name now, or what kept them from it.
#[derive(Debug)]
struct Ready {
    /// Where the file goes, and how it gets there.
    path: VPath,
    commit: RenameMode,
    /// What was counted of it.
    counted: u64,
    made: Result<(Temp, Dressed), Failed>,
}

/// A folder that all of it has come to.
#[derive(Debug)]
struct Ended {
    source: VPath,
    entry: Entry,
    path: VPath,
    made: bool,
    unfinished: bool,
    /// What the folder it is in is to the job.
    folder: Folder,
    /// The source folder, when a move has taken out of it what came.
    origin: Option<Rc<Origin>>,
}

/// What a transfer has changed so far, for the record that undoes it, and what it is at.
#[derive(Debug, Default)]
struct Log {
    /// The items a copy made, as `UndoRecord::Copied` lists them.
    created: Vec<CreatedItem>,
    /// The folders a copy made and has not finished, which belong in `created` too: a job that
    /// stops in one leaves it there with what it has copied into it.
    begun: Vec<VPath>,
    /// How many files a copy or a move replaced.
    overwritten: u64,
    /// The items a move put at their targets, each with everything in it.
    moves: Vec<MovedItem>,
    /// The folders a move made at the target, in the order it made them: parents first.
    created_dirs: Vec<VPath>,
    /// Each folder of `created_dirs` (`to`) with the source folder it was made for (`from`), in
    /// the same order.
    copied_dirs: Vec<MovedItem>,
    /// The source folders a move removed, in the order it removed them: children first.
    removed_dirs: Vec<VPath>,
    /// What a move has copied out of archives, which it is still in.
    load: Option<Load>,
    /// Whether a move has copied and taken nothing away: what undoes it is what undoes a copy.
    only_copied: bool,
    /// The small files the job has at hand, which are not at their targets yet.
    crew: Option<Crew>,
}

impl Log {
    /// Notes what a copy committed at `path`, in a folder that is `folder` to the job: a file
    /// that `replaced` another is counted; an item in a folder the job made goes with that
    /// folder; any other is recorded as `stat` sees it now, after its commit (a folder after
    /// its children and metadata). One that `stat` cannot see is left out, so an undo leaves
    /// it where it is.
    fn copied(&mut self, ctx: &Ctx<'_>, path: &VPath, replaced: bool, folder: Folder) {
        if replaced {
            self.overwritten += 1;
            return;
        }
        if folder == Folder::Made {
            return;
        }
        self.begun.retain(|begun| begun != path);
        if let Ok(entry) = ctx.provider(path).and_then(|dst| dst.stat(path)) {
            self.created
                .push(CreatedItem::from_entry(path.clone(), &entry));
        }
    }

    /// The record that undoes a move (`moving`) or a copy that did what this log holds, or
    /// `None` when it changed nothing. A move that only made and removed folders changed
    /// something: an empty folder moved across volumes. A copy's record notes the time it is
    /// made, after the job wrote its last item, so that an undo can tell what changed since; a
    /// clock before 1970, which the journal cannot store, is left out as for an item's time.
    fn into_record(self, moving: bool, by: CopiedBy) -> Option<UndoRecord> {
        let Log {
            created,
            begun: _,
            overwritten,
            moves,
            created_dirs,
            copied_dirs,
            removed_dirs,
            load: _,
            only_copied,
            crew: _,
        } = self;
        if moving && !only_copied {
            let changed = !(moves.is_empty() && created_dirs.is_empty() && removed_dirs.is_empty());
            changed.then_some(UndoRecord::Moved {
                moves,
                created_dirs,
                removed_dirs,
                overwritten,
                copied_dirs,
            })
        } else {
            let changed = !created.is_empty() || overwritten > 0;
            changed.then(|| UndoRecord::Copied {
                created,
                overwritten,
                at: Some(SystemTime::now()).filter(|now| *now >= SystemTime::UNIX_EPOCH),
                by,
            })
        }
    }
}

/// What a copy is called: one of nothing but items of archives unpacks them.
fn copied_by(spec: &TransferSpec) -> CopiedBy {
    if spec.unpacks() {
        CopiedBy::Unpack
    } else {
        CopiedBy::Copy
    }
}

/// Whether the job goes on after an item: `Break` once it is cancelled or aborted.
type Flow = ControlFlow<()>;

/// The flow after an attempt that ends no differently whether it worked or not.
fn flow<T>(attempt: &Attempt<T>) -> Flow {
    match attempt {
        Attempt::Stop => ControlFlow::Break(()),
        Attempt::Done(_) | Attempt::Skipped => ControlFlow::Continue(()),
    }
}

/// The checks an item meets before anything is done with it, `Some` with the flow when it
/// ends there:
///
/// - Deeper than [`MAX_DEPTH`](super::MAX_DEPTH): fails as `Stage::Plan` and is not entered
///   (see [`too_deep`]).
/// - An item the pre-flight review left out (found under its planned target, also below a
///   folder written under a numbered name): fails as `Stage::Preflight` with its issue,
///   without a question, since the user chose to skip it.
fn refused(
    ctx: &mut Ctx<'_>,
    walk: &Walk,
    source: &VPath,
    to: To<'_>,
    level: Level<'_>,
) -> Option<Flow> {
    let target = to.path;
    if let Some(failed) = too_deep(ctx, level, walk.errors, source, Some(target)) {
        return Some(flow(&failed));
    }
    if walk.blocked.is_empty() {
        return None;
    }
    let item = (to.planned.clone(), source.clone());
    if let Some(issue) = walk.blocked.get(&item) {
        let failure =
            Failed::issue(Stage::Preflight, issue.clone()).record(Some(source), Some(target));
        ctx.report.failures.push(failure);
        return Some(ControlFlow::Continue(()));
    }
    None
}

/// Copies `source`, which `entry` describes, to `to`; `level` says how far below an item of
/// the job it is (the items themselves are at 0) and which folders are above it. What the copy
/// makes goes to `log`.
///
/// - First the checks of every item (see [`refused`]): too deep, or left out by the
///   pre-flight review.
/// - A link in Follow mode: what it leads to is transferred in its place, under the link's
///   name. It is read, listed and given extras at its own path with every link resolved (see
///   `follow_link`), which also names it in its later failures, so a loop of links never makes
///   a source path longer. A link that cannot be followed fails as `Stage::Read`. A followed
///   folder that is one of the folders above it (by identity, when both are known) is a loop
///   of links: it fails as `Stage::Plan` and is not entered. Without identities, the depth
///   limit ends such a loop.
/// - A folder: see [`transfer_dir`]. A small file goes with others (see [`crew::takes`]). Any other
///   file, a link and anything else: see [`copy_leaf`].
fn transfer_entry(
    ctx: &mut Ctx<'_>,
    walk: &Walk,
    source: &VPath,
    entry: Entry,
    to: To<'_>,
    level: Level<'_>,
    log: &mut Log,
) -> Flow {
    let target = to.path;
    if let Some(flow) = refused(ctx, walk, source, to, level) {
        return flow;
    }
    crew::clear(ctx, target, log)?;
    let (link, (source, entry)) = if entry.kind == EntryKind::Symlink && walk.follow {
        let followed = crew::ahead(ctx, walk, (source, target), log, |ctx| {
            ctx.check().at(Stage::Read)?;
            let src = ctx.provider(source).at(Stage::Read)?;
            follow_link(&*src, source)
        })?;
        match followed {
            Attempt::Done(followed) => (Some(source), followed),
            other => return flow(&other),
        }
    } else {
        (None, (source.clone(), entry))
    };
    if entry.kind != EntryKind::Dir {
        let leaf = Leaf {
            walk,
            source: &source,
            entry: &entry,
            target,
            folder: to.folder,
            depth: level.depth(),
            fate: &Fate::Stays,
        };
        return match crew::takes(ctx, leaf, log)? {
            Taken::Yes => ControlFlow::Continue(()),
            Taken::No(first) => copy_leaf(ctx, leaf, first.map(Err), log),
        };
    }
    if let Some(link) = link.filter(|_| level.leads_back(entry.identity())) {
        let looped = ctx.attempt(walk.errors, Some(link), Some(target), |_| {
            Err::<(), _>(link_loop(link))
        });
        return flow(&looped);
    }
    transfer_dir(ctx, walk, &source, &entry, to, level, log)
}

/// Copies the file or link `leaf` to its target, or settles its
/// conflict first (see [`place`]); an item of the job itself that is written goes to
/// the outputs. A link that leads out of an archive is refused (see [`check_link`]). A FIFO,
/// socket or device goes to `copy_file` too, which refuses it before it opens or creates
/// anything; nobody is asked about it.
///
/// One that an earlier run of the job has copied counts as done; the record that undoes this job has
/// only what this run made.
///
/// `ready` is what came of the first try, when the hands of the job made that: the file then only gets
/// its name here, or its failure is told.
fn copy_leaf(ctx: &mut Ctx<'_>, leaf: Leaf<'_>, mut first: Option<First>, log: &mut Log) -> Flow {
    let Leaf {
        walk,
        source,
        entry,
        target,
        depth,
        ..
    } = leaf;
    // The item as the last try found it.
    let mut now = entry.clone();
    let mut tried = false;
    let copied = ctx.attempt(walk.errors, Some(source), Some(target), |ctx| {
        let again = std::mem::replace(&mut tried, true);
        let ready = first.take().transpose()?;
        if let Some(ready) = &ready {
            ctx.take_in(ready.counted);
        }
        // A cancel between items creates nothing more.
        ctx.check().at(Stage::Write)?;
        let src = ctx.provider(source).at(Stage::Read)?;
        let dst = ctx.provider(target).at(Stage::Write)?;
        if again {
            if let Some(there) = ctx.went_through(source, &*dst) {
                return Ok(Some((there.target, Some(there.commit))));
            }
            now = look_again(&*src, source, entry)?;
        }
        let entry = &now;
        let from = Source {
            provider: &*src,
            path: source,
            entry,
        };
        if let Some(ready) = ready
            && let Some((path, commit)) = finish_ready(ctx, from, &*dst, ready, None)?
        {
            return Ok(Some((path, Some(commit))));
        }
        check_link(from, depth)?;
        let (path, commit) = if matches!(entry.kind, EntryKind::File | EntryKind::Symlink) {
            match place(ctx, walk, from, &*dst, target)? {
                Place::Skip => return Ok(None),
                Place::There(path) => return Ok(Some((path, None))),
                Place::At { path, commit } => (path, commit),
                // Only two folders merge; a file is never written into one.
                Place::Merge(_) => return Err(kind_taken(target, EntryKind::Dir)),
            }
        } else {
            (target.clone(), RenameMode::NoReplace)
        };
        copy_file(ctx, from, &*dst, &path, commit, None).map_err(|failed| failed.writing(&path))?;
        Ok(Some((path, Some(commit))))
    });
    match copied {
        Attempt::Done(Some((path, commit))) => was_put(ctx, leaf, path, commit, log),
        Attempt::Done(None) => ctx.report.skipped += 1,
        Attempt::Skipped => {}
        Attempt::Stop => return ControlFlow::Break(()),
    }
    ControlFlow::Continue(())
}

/// What is at `source` now, which was `entry` when it was found: it may be long ago, and a file is only
/// gone on with while it is what it was. It keeps the name it had.
fn look_again(src: &dyn Provider, source: &VPath, entry: &Entry) -> Result<Entry, Failed> {
    let mut now = src.stat(source).at(Stage::Read)?;
    now.name.clone_from(&entry.name);
    Ok(now)
}

/// Gives what the hands of the job have made of `from` its name in `dst`, or fails as they did. One that
/// did not read back as it was written is made again here.
///
/// `None` when something has come to its path, which was free as it was settled that it goes there: that
/// is to be settled anew. What was made is gone, and is not counted any more.
fn finish_ready(
    ctx: &mut Ctx<'_>,
    from: Source<'_>,
    dst: &dyn Provider,
    ready: Ready,
    own_folder: Option<&VPath>,
) -> Result<Option<(VPath, RenameMode)>, Failed> {
    let Ready {
        path,
        commit,
        counted,
        made,
    } = ready;
    let before = ctx.counted().saturating_sub(counted);
    let done = match made {
        Ok(made) => match name_made(ctx, from, dst, &path, commit, own_folder, made) {
            Err(failed)
                if failed.stage == Stage::Commit
                    && failed.cause.kind() == ErrorKind::AlreadyExists
                    && commit == RenameMode::NoReplace =>
            {
                ctx.take_back_to(before);
                return Ok(None);
            }
            done => done,
        },
        Err(wrong) if wrong.is(&FailureReason::NotTheSame) => {
            copy_again(ctx, from, dst, &path, commit, own_folder, wrong)
        }
        Err(failed) => Err(failed),
    };
    done.map_err(|failed| failed.writing(&path))?;
    Ok(Some((path, commit)))
}

/// Notes that `leaf` is at `path`: put there now with `commit`, or by an earlier run of the job.
fn was_put(
    ctx: &mut Ctx<'_>,
    leaf: Leaf<'_>,
    path: VPath,
    commit: Option<RenameMode>,
    log: &mut Log,
) {
    ctx.note_own_item(&path, leaf.walk.fs);
    if let Some(load) = &mut log.load {
        let made = commit == Some(RenameMode::NoReplace);
        load.file(leaf.source, leaf.entry, &path, made);
    } else if let Some(commit) = commit {
        let replaced = commit == RenameMode::Replace && !ctx.replaced_goes_to_trash(&path);
        log.copied(ctx, &path, replaced, leaf.folder);
    }
    // Before `item_done`, which may call the listener: a committed file is in the outputs and the log
    // whatever the listener does.
    if leaf.depth == 0 {
        ctx.report.outputs.push(path);
    }
    ctx.item_done(true, false);
}

/// Copies the folder `source`, which `entry` describes, to `to` with everything in it.
///
/// One step lists all the children first, then settles where the folder goes (see
/// [`place`]): a new folder is made there, an existing folder is merged into without a
/// question and keeps its own metadata, or the policy skips it, renames it or refuses it. A
/// folder copied onto itself is made under a numbered name, never merged into itself. Each
/// child is then its own step, so a child that has been written stays counted once whatever
/// happens after it. A folder this job made gets the extras, times and attributes of the
/// source last, after its children are in it: its modification time stays, and a read-only
/// folder still takes its children. A metadata failure is a warning. Only a top-level folder
/// this job made goes to the outputs; one merged into was there before. A folder that an earlier run
/// of the job made and had not finished is merged into and gets all that last.
fn transfer_dir(
    ctx: &mut Ctx<'_>,
    walk: &Walk,
    source: &VPath,
    entry: &Entry,
    to: To<'_>,
    level: Level<'_>,
    log: &mut Log,
) -> Flow {
    let opened = crew::ahead(ctx, walk, (source, to.path), log, |ctx| {
        open_dir(ctx, walk, source, entry, to.path)
    })?;
    let opened = match opened {
        Attempt::Done(Some(opened)) => opened,
        Attempt::Done(None) => {
            ctx.report.skipped += 1;
            return ControlFlow::Continue(());
        }
        other => return flow(&other),
    };
    if opened.made {
        ctx.note_own_item(&opened.path, walk.fs);
        if level.depth() == 0 {
            crew::put_out(ctx, &opened.path, log);
        }
        if to.folder == Folder::Existing && log.load.is_none() {
            log.begun.push(opened.path.clone());
        }
    }
    walk.mind_one_name(ctx, &opened.children);
    let folder = if opened.made { Folder::Made } else { to.folder };
    let here = level.enter(opened.identity);
    let held = opened.children.len();
    let outer = log
        .load
        .as_mut()
        .map(|load| load.enter(source, entry, &opened.path, opened.made, held));
    for child in opened.children {
        let Some((child_source, child_target, child_planned)) =
            child_paths(ctx, walk, source, &opened.path, to.planned, &child.name)?
        else {
            continue;
        };
        let child_to = To {
            path: &child_target,
            planned: &child_planned,
            folder,
        };
        transfer_entry(ctx, walk, &child_source, child, child_to, here.below(), log)?;
    }
    if let (Some(load), Some(outer)) = (&mut log.load, outer) {
        load.leave(outer);
    }
    let ended = Ended {
        source: source.clone(),
        entry: entry.clone(),
        path: opened.path,
        made: opened.made,
        unfinished: opened.unfinished,
        folder: to.folder,
        origin: None,
    };
    crew::after_all_in_it(ctx, ended, log)
}

/// Finishes the folder `ended`, now that all that goes into it is there.
fn leave_dir(ctx: &mut Ctx<'_>, ended: &Ended, log: &mut Log) {
    if let Some(origin) = &ended.origin {
        return mover::leave_origin(ctx, ended, origin, log);
    }
    let Ended {
        source,
        entry,
        path,
        made,
        unfinished,
        folder,
        origin: _,
    } = ended;
    if *unfinished {
        finish_dir(ctx, source, entry, path);
        ctx.lately.dir_done(source, entry, path);
    }
    if *made && log.load.is_none() {
        log.copied(ctx, path, false, *folder);
    }
    ctx.item_done(false, true);
}

/// The source, target and planned target of the child `name` of the folder `source`, whose
/// children go to `path` and were planned to go to `planned`. A name that cannot be joined
/// to one of them fails the child, as `Stage::Read` on the source side and as `Stage::Write`
/// on the target side: `Continue(None)`, or `Break` once that stops the job. At the target its
/// name is the one `walk` gives it (see [`name_there`]).
fn child_paths(
    ctx: &mut Ctx<'_>,
    walk: &Walk,
    source: &VPath,
    path: &VPath,
    planned: &VPath,
    name: &OsStr,
) -> ControlFlow<(), Option<(VPath, VPath, VPath)>> {
    let there = name_there(name, walk.joins);
    let child_source = match source.join(name) {
        Ok(child) => child,
        Err(error) => {
            // No path names the child on the source side; the error names it.
            let named = path.join(&there).ok();
            let target = named.as_ref().unwrap_or(path);
            let failed = ctx.attempt(walk.errors, Some(source), Some(target), |_| {
                Err::<(), _>(Failed::new(Stage::Read, error.clone().into()))
            });
            flow(&failed)?;
            return ControlFlow::Continue(None);
        }
    };
    match (path.join(&there), planned.join(&there)) {
        (Ok(target), Ok(planned)) => ControlFlow::Continue(Some((child_source, target, planned))),
        (Err(error), _) | (_, Err(error)) => {
            let failed = ctx.attempt(walk.errors, Some(&child_source), Some(path), |_| {
                Err::<(), _>(Failed::new(Stage::Write, error.clone().into()))
            });
            flow(&failed)?;
            ControlFlow::Continue(None)
        }
    }
}

/// A folder the job has entered.
#[derive(Debug)]
struct Opened {
    /// Where its children go.
    path: VPath,
    /// Its children, as they were when it was listed.
    children: Vec<Entry>,
    /// Whether this job made the folder at `path`, rather than merge into one that was there.
    made: bool,
    /// Whether the folder at `path` is to get the metadata of the source: this job made it, or an
    /// earlier run of it that was cut off before it did that.
    unfinished: bool,
    /// The identity of the source folder (see `folder_identity`).
    identity: Option<Identity>,
}

/// Lists the folder `source` and settles where its children go; `None` when the folder is
/// skipped.
fn open_dir(
    ctx: &mut Ctx<'_>,
    walk: &Walk,
    source: &VPath,
    entry: &Entry,
    target: &VPath,
) -> Result<Option<Opened>, Failed> {
    ctx.check().at(Stage::Write)?;
    let src = ctx.provider(source).at(Stage::Read)?;
    let dst = ctx.provider(target).at(Stage::Write)?;
    ctx.working_on(source);
    let children = ctx.list(&*src, source).at(Stage::Read)?;
    let identity = folder_identity(walk.follow, &*src, source, entry);
    let from = Source {
        provider: &*src,
        path: source,
        entry,
    };
    let (path, made) = match place(ctx, walk, from, &*dst, target)? {
        Place::Skip => return Ok(None),
        // Only a file or a link is found done; a folder is gone through.
        Place::Merge(path) | Place::There(path) => (path, false),
        Place::At { path, .. } => {
            dst.create_dir(&path)
                .map_err(|error| Failed::new(Stage::Write, error).writing(&path))?;
            ctx.lately.dir(&path);
            (path, true)
        }
    };
    let unfinished = made || again::made_before(ctx, &*dst, &path);
    Ok(Some(Opened {
        path,
        children,
        made,
        unfinished,
        identity,
    }))
}

/// Gives the folder `to`, which this job made, what the folder `source`, which `entry`
/// describes, has besides its children: its extras (see [`give_extras`]), then the times and
/// attributes of `entry`. A failure is a `Stage::Metadata` warning (see
/// `Ctx::warn_metadata`). A copy and a move give a folder they made what its source has; an
/// undo of a move gives a source folder it made again what the folder made for it had.
pub(crate) fn finish_dir(ctx: &mut Ctx<'_>, source: &VPath, entry: &Entry, to: &VPath) {
    let (src, dst) = match (ctx.provider(source), ctx.provider(to)) {
        (Ok(src), Ok(dst)) => (src, dst),
        (Err(error), _) | (_, Err(error)) => {
            ctx.warn(Failed::new(Stage::Metadata, error), Some(source), Some(to));
            return;
        }
    };
    if let Err(error) = give_extras(&*src, source, &*dst, to) {
        ctx.warn_metadata(error, Some(source), Some(to));
    }
    let mut patch = MetadataPatch::times_of(entry);
    patch.attributes = MetadataPatch::attributes_of(entry).attributes;
    let came = dst.set_metadata(to, &patch);
    // A cancel ends the job at its next step.
    let _ = ctx.see_to_metadata((&*dst, to), &patch, came, source, to);
}

/// Where an item goes.
#[derive(Debug)]
enum Place {
    /// Nowhere: the existing item stays and the new one is left out.
    Skip,
    /// To `path`, committed with `commit` (a folder is made there).
    At { path: VPath, commit: RenameMode },
    /// Into the existing folder at this path, which a folder joins.
    Merge(VPath),
    /// Nowhere: an earlier run of the job has put it at this path.
    There(VPath),
}

/// Decides where the item `from` is written: what happens when `target` is taken by something
/// already.
///
/// 1. `stat` says `NotFound`: the name is free. Any other `stat` error fails the item, since a
///    target that cannot be examined may well exist.
/// 2. The existing item is the source itself (see [`is_same_item`]): the item gets a numbered
///    name whatever the policy says, so that a copy onto itself never replaces or empties its
///    own source, and a folder is never merged into itself. So it does when the existing item is
///    the archive the source is in (see [`holds`]): it would be gone for what is still to come.
/// 3. Another item: see [`settle`].
///
/// What an earlier run of the job says of the item goes before all that (see [`again::found`]), and the
/// copies of a sync have rules of their own (see [`sync::settle`]).
fn place(
    ctx: &mut Ctx<'_>,
    walk: &Walk,
    from: Source<'_>,
    dst: &dyn Provider,
    target: &VPath,
) -> Result<Place, Failed> {
    if let Some(sync) = &ctx.sync {
        let existing = existing_at(dst, target)?;
        let taken = sync::settle(ctx, sync, from, dst, target, existing.as_ref())?;
        let at = |commit| Place::At {
            path: target.clone(),
            commit,
        };
        return Ok(match taken {
            sync::Taken::Free => at(RenameMode::NoReplace),
            sync::Taken::GivesWay => at(RenameMode::Replace),
            sync::Taken::Merge => Place::Merge(target.clone()),
            sync::Taken::Done => Place::Skip,
        });
    }
    if let Some(place) = again::found(ctx, walk, from, dst, target)? {
        return Ok(place);
    }
    let Some(existing) = existing_at(dst, target)? else {
        return Ok(Place::At {
            path: target.clone(),
            commit: RenameMode::NoReplace,
        });
    };
    if is_same_item(from, target, &existing, walk.fs)
        || holds(ctx, target, &existing, from, walk.fs)
    {
        return numbered(ctx, from, dst, target);
    }
    settle(ctx, walk, from, dst, target, &existing)
}

/// What is at `target` of `dst`, or `None` when `stat` says `NotFound`. Any other error fails
/// as `Stage::Conflict`: a target that cannot be examined may well exist.
fn existing_at(dst: &dyn Provider, target: &VPath) -> Result<Option<Entry>, Failed> {
    match dst.stat(target) {
        Ok(existing) => Ok(Some(existing)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Failed::new(Stage::Conflict, error)),
    }
}

/// Where the item `from` goes when `target` is taken by `existing`, another item.
///
/// 1. A folder meets a folder (not a link to one): they merge, without a question.
/// 2. Otherwise the policy decides, one that overwrites keeping both when `existing` is what the
///    job itself has put there (see `Ctx::policy_at`). [`Decision::Ask`] goes to the resolver, and its
///    `Overwrite` answer (or a conditional one, `OverwriteIfNewer` or
///    `OverwriteIfSizeDiffers`, which is decided for this pair as the policy of the same name
///    would) is refused when either side is a folder, as it would be for the
///    overwrite policies: a file and a folder never replace each other. A refused conflict
///    fails the item as `Stage::Conflict` with `AlreadyExists` (`KindMismatch`, see
///    [`kind_taken`]) and touches neither side.
fn settle(
    ctx: &mut Ctx<'_>,
    walk: &Walk,
    from: Source<'_>,
    dst: &dyn Provider,
    target: &VPath,
    existing: &Entry,
) -> Result<Place, Failed> {
    let incoming = from.entry;
    let is_dir = incoming.kind == EntryKind::Dir;
    if is_dir && existing.kind == EntryKind::Dir {
        return Ok(Place::Merge(target.clone()));
    }
    match decide_at(ctx, walk, from.path, incoming, target, existing)? {
        Decision::Overwrite => Ok(Place::At {
            path: target.clone(),
            commit: RenameMode::Replace,
        }),
        Decision::Skip => Ok(Place::Skip),
        Decision::Rename => numbered(ctx, from, dst, target),
        // An `Ask` is answered by now; one that is not fails closed like a refusal.
        Decision::Refuse | Decision::Ask => Err(kind_taken(target, existing.kind)),
    }
}

/// What the policy of the job says about the item `incoming` at `source`, whose name `target` is
/// taken by `existing`, or the user where it is to ask (see [`settle`]).
fn decide_at(
    ctx: &mut Ctx<'_>,
    walk: &Walk,
    source: &VPath,
    incoming: &Entry,
    target: &VPath,
    existing: &Entry,
) -> Result<Decision, Failed> {
    let policy = ctx.policy_at(target, walk.fs, walk.conflict);
    let decided = decide(policy, incoming, existing);
    // The policy is about what was there before the job.
    let asks = decided == Decision::Ask
        || (decided == Decision::Overwrite
            && again::is_newer_than_job(ctx, walk, target, existing));
    Ok(match decided {
        _ if asks => {
            let conflict = Conflict {
                source: source.clone(),
                target: target.clone(),
                incoming: incoming.clone(),
                existing: existing.clone(),
            };
            match ctx.resolve_conflict(&conflict).at(Stage::Conflict)? {
                // The same rules the overwrite policies follow, for this pair: an answer given
                // for all the conflicts is decided anew for each of them.
                ConflictAction::Overwrite => decide(ConflictPolicy::Overwrite, incoming, existing),
                ConflictAction::OverwriteIfNewer => {
                    decide(ConflictPolicy::OverwriteIfNewer, incoming, existing)
                }
                ConflictAction::OverwriteIfSizeDiffers => {
                    decide(ConflictPolicy::OverwriteIfSizeDiffers, incoming, existing)
                }
                ConflictAction::Skip => Decision::Skip,
                ConflictAction::Rename => Decision::Rename,
                // `resolve_conflict` has failed already; this only keeps the match closed.
                ConflictAction::Cancel => {
                    return Err(Failed::new(Stage::Conflict, Error::Cancelled));
                }
            }
        }
        decided => decided,
    })
}

/// Whether the item `existing` at `target` is the source `from` itself.
///
/// The same path is the same item. Otherwise two identities decide, but only when both are
/// known: a file system without file IDs gives none, and two unknowns are not proof of the
/// same file. A source listed without an identity (a Windows listing) is `stat`ed for it.
/// Without both identities, a target file system `fs` that ignores case takes two paths that
/// differ only in case for one item, as it would open them.
pub(crate) fn is_same_item(from: Source<'_>, target: &VPath, existing: &Entry, fs: FsKind) -> bool {
    if from.path == target {
        return true;
    }
    let incoming = from.entry.identity().or_else(|| {
        let entry = from.provider.stat(from.path).ok()?;
        entry.identity()
    });
    match (incoming, existing.identity()) {
        (Some(a), Some(b)) => a == b,
        _ => fs.case_insensitive() && fold_path(from.path, fs) == fold_path(target, fs),
    }
}

/// Whether the item `existing` at `target` is the archive that `from` is in, or one that archive is
/// in.
pub(crate) fn holds(
    ctx: &Ctx<'_>,
    target: &VPath,
    existing: &Entry,
    from: Source<'_>,
    fs: FsKind,
) -> bool {
    let mut inside = from.path.holder();
    while let Some(archive) = inside {
        let provider = ctx.provider(&archive);
        let found = provider.and_then(|provider| {
            let entry = provider.stat(&archive)?;
            let archive = Source {
                provider: &*provider,
                path: &archive,
                entry: &entry,
            };
            Ok(is_same_item(archive, target, existing, fs))
        });
        if found.unwrap_or(false) {
            return true;
        }
        inside = archive.holder();
    }
    false
}

/// A free numbered name next to `target` for `from`, to commit a file to or make a folder at without
/// replacing anything. The journal gets to know it, for a later run of the job.
fn numbered(
    ctx: &Ctx<'_>,
    from: Source<'_>,
    dst: &dyn Provider,
    target: &VPath,
) -> Result<Place, Failed> {
    let is_dir = from.entry.kind == EntryKind::Dir;
    let coming = |path: &VPath| ctx.is_coming(path);
    let path = free_name(dst, target, is_dir, ctx.env.naming_os, coming)?;
    ctx.note_named(from.path, &path);
    Ok(Place::At {
        path,
        commit: RenameMode::NoReplace,
    })
}

/// The failure of an item whose target name is taken by an item of the kind `existing` that
/// it may not replace, nor be written into: a file and a folder never replace each other.
/// `Stage::Conflict` with `AlreadyExists` and the reason `KindMismatch` (see [`taken`]).
pub(crate) fn kind_taken(target: &VPath, existing: EntryKind) -> Failed {
    let what = match existing {
        EntryKind::Dir => "a folder",
        EntryKind::File => "a file",
        EntryKind::Symlink => "a link",
        EntryKind::Other => "an item that is no file",
    };
    let why = format!("the name is taken by {what}; a file and a folder never replace each other");
    Failed::refused(
        Stage::Conflict,
        taken(target, why),
        FailureReason::KindMismatch,
    )
}

/// The `AlreadyExists` error of an item whose target name `target` is taken and is not
/// replaced, with the words `why`. Nothing was renamed or written for it, so its op is
/// `"place"`: the item was not put at its target.
fn taken(target: &VPath, why: String) -> Error {
    let error = io::Error::new(io::ErrorKind::AlreadyExists, why);
    Error::io("place", target.clone(), error)
}

/// The first of `target`'s numbered names (`name (2)`, `name (3)`, ..., up to
/// [`MAX_NUMBERED`]; `name 2` on macOS) that `provider` has nothing at, and that is not `coming`: the
/// job is about to put something there. `is_dir` is whether
/// the item to name is a folder, which keeps its whole name as the stem.
///
/// Every failure is `Stage::Conflict`. Only `NotFound` from `stat` makes a name free; any other
/// error is returned. A name that would be too long for the file system or the OS (a number
/// adds up to seven units) fails with that issue ([`ErrorKind::InvalidPath`]) before the file
/// system is asked, since every later number is at least as long. When all the names are
/// taken, fails with `AlreadyExists` for `target` (`NoFreeName`).
pub(crate) fn free_name(
    provider: &dyn Provider,
    target: &VPath,
    is_dir: bool,
    os: Os,
    coming: impl Fn(&VPath) -> bool,
) -> Result<VPath, Failed> {
    let (Some(parent), Some(name)) = (target.parent(), target.file_name()) else {
        let error = Error::Unsupported(format!("no name to number: {target}"));
        return Err(Failed::new(Stage::Conflict, error));
    };
    let fs = FsKind::from_fs_name(provider.fs_name(&parent).as_deref());
    for n in 2..=MAX_NUMBERED {
        let numbered = numbered_name(name, n, is_dir, os);
        let candidate = parent
            .join(&numbered)
            .map_err(|error| Failed::new(Stage::Conflict, error.into()))?;
        let too_long = check_name(&numbered, fs)
            .into_iter()
            .find(|issue| matches!(issue, IssueKind::NameTooLong { .. }))
            .or_else(|| check_path_len(&candidate, os));
        if let Some(issue) = too_long {
            return Err(Failed::issue(Stage::Conflict, issue));
        }
        match provider.stat(&candidate) {
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound && !coming(&candidate) => {
                return Ok(candidate);
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(Failed::new(Stage::Conflict, error)),
        }
    }
    let why = format!("every numbered name up to {MAX_NUMBERED} is taken");
    Err(Failed::refused(
        Stage::Conflict,
        taken(target, why),
        FailureReason::NoFreeName,
    ))
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::Path;

    use rf_core::{FileId, VolumeId};
    use rf_vfs::LocalProvider;

    use super::*;

    fn v(path: &Path) -> VPath {
        VPath::local(path).unwrap()
    }

    fn name_of(path: &VPath) -> OsString {
        path.file_name().unwrap().to_owned()
    }

    fn entry(volume: Option<u64>, file: Option<u128>) -> Entry {
        let mut entry = Entry::new("a", EntryKind::File);
        entry.volume_id = volume.map(VolumeId);
        entry.file_id = file.map(FileId);
        entry
    }

    #[test]
    fn two_identities_make_one_item_only_when_both_are_known() {
        let base = std::env::temp_dir();
        let (source, target) = (v(&base.join("s")), v(&base.join("t")));
        let local = LocalProvider::new();
        let same = |incoming: &Entry, existing: &Entry| {
            let from = Source {
                provider: &local,
                path: &source,
                entry: incoming,
            };
            is_same_item(from, &target, existing, FsKind::Other)
        };
        let known = entry(Some(1), Some(7));
        assert!(same(&known, &entry(Some(1), Some(7))));
        assert!(!same(&known, &entry(Some(1), Some(8))));
        assert!(!same(&known, &entry(Some(2), Some(7))));
        // Unknown is not proof of anything: two files without IDs are not one file.
        assert!(!same(&entry(None, None), &entry(None, None)));
        assert!(!same(&known, &entry(Some(1), None)));
        assert!(!same(&entry(None, Some(7)), &entry(None, Some(7))));
        // The same path is the same item whatever the IDs say.
        let from = Source {
            provider: &local,
            path: &source,
            entry: &entry(None, None),
        };
        assert!(is_same_item(
            from,
            &source,
            &entry(None, None),
            FsKind::Other
        ));
    }

    #[test]
    fn without_identities_a_target_that_ignores_case_compares_folded_paths() {
        let base = std::env::temp_dir();
        let (source, upper) = (v(&base.join("a.txt")), v(&base.join("A.TXT")));
        let local = LocalProvider::new();
        let unknown = entry(None, None);
        let same = |incoming: &Entry, existing: &Entry, fs| {
            let from = Source {
                provider: &local,
                path: &source,
                entry: incoming,
            };
            is_same_item(from, &upper, existing, fs)
        };
        assert!(same(&unknown, &unknown, FsKind::Ntfs));
        assert!(!same(&unknown, &unknown, FsKind::Other));
        // Two known identities that differ are two items, in a folder that tells case apart.
        assert!(!same(
            &entry(Some(1), Some(7)),
            &entry(Some(1), Some(8)),
            FsKind::Ntfs
        ));
        let other = v(&base.join("b.txt"));
        let from = Source {
            provider: &local,
            path: &source,
            entry: &unknown,
        };
        assert!(!is_same_item(from, &other, &unknown, FsKind::Ntfs));
    }

    #[test]
    fn free_name_takes_the_first_number_nobody_has() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a.txt", "a (2).txt", "a (4).txt"] {
            std::fs::write(dir.path().join(name), "").unwrap();
        }
        let target = v(&dir.path().join("a.txt"));
        let local = LocalProvider::new();
        let free = free_name(&local, &target, false, Os::Windows, |_| false).unwrap();
        assert_eq!(name_of(&free), "a (3).txt");
        let free = free_name(&local, &target, false, Os::MacOs, |_| false).unwrap();
        assert_eq!(name_of(&free), "a 2.txt");
        // A folder keeps its dots.
        let folder = v(&dir.path().join("v1.2"));
        let free = free_name(&local, &folder, true, Os::Other, |_| false).unwrap();
        assert_eq!(name_of(&free), "v1.2 (2)");
    }

    #[test]
    fn free_name_gives_up_after_the_last_number() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a"), "").unwrap();
        for n in 2..=MAX_NUMBERED {
            std::fs::write(dir.path().join(format!("a ({n})")), "").unwrap();
        }
        let target = v(&dir.path().join("a"));
        let failed =
            free_name(&LocalProvider::new(), &target, false, Os::Other, |_| false).unwrap_err();
        let error = failed.record(None, None);
        assert_eq!(
            (error.stage, error.kind, error.reason),
            (
                Stage::Conflict,
                ErrorKind::AlreadyExists,
                Some(FailureReason::NoFreeName)
            )
        );
        assert!(
            error.message.contains(&target.to_string()),
            "{}",
            error.message
        );
        assert!(
            error.message.starts_with("place failed for "),
            "{}",
            error.message
        );
    }

    /// A numbered name that cannot be examined may well be taken: it is never given out as
    /// free, and the search stops there with that error.
    #[test]
    fn free_name_never_takes_a_name_it_cannot_examine_for_free() {
        use crate::testkit::{Fault, FaultyProvider};

        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "").unwrap();
        let target = v(&dir.path().join("a.txt"));
        let p = FaultyProvider::local(vec![Fault::FailStat {
            name: "a (2).txt".into(),
        }]);
        let error = free_name(&*p, &target, false, Os::Windows, |_| false).unwrap_err();
        let error = error.record(None, None);
        assert_eq!(
            (error.stage, error.kind, error.reason),
            (Stage::Conflict, ErrorKind::PermissionDenied, None)
        );
        assert!(error.message.contains("a (2).txt"), "{}", error.message);
    }

    #[test]
    fn free_name_stops_at_a_name_too_long_for_the_file_system() {
        let dir = tempfile::tempdir().unwrap();
        let target = v(&dir.path().join("n".repeat(253)));
        let local = LocalProvider::new();
        // ` (2)` takes the name to 257 units and ` 2` to 255.
        let error = free_name(&local, &target, false, Os::Windows, |_| false).unwrap_err();
        let error = error.record(None, None);
        assert_eq!(error.kind, ErrorKind::InvalidPath);
        // The issue's own text, with no prefix, and the issue as the reason.
        let issue = IssueKind::NameTooLong { len: 257, max: 255 };
        assert_eq!(error.message, issue.to_string());
        assert_eq!(error.reason, Some(FailureReason::Issue(issue)));
        assert!(free_name(&local, &target, false, Os::MacOs, |_| false).is_ok());
    }

    /// A source whose path leads to a folder by the time a move deletes it (its folder was
    /// swapped for a link after the source was checked) takes nothing with it: the source goes
    /// with `delete_leaf`, which never removes a folder.
    #[cfg(unix)]
    #[test]
    fn a_source_whose_path_leads_to_a_folder_by_its_delete_removes_nothing() {
        use crate::exec::swapping::{Swapping, When};
        use crate::exec::{ExecEnv, execute};
        use crate::id::JobId;
        use crate::resolver::NonInteractive;
        use crate::spec::{JobSpec, TransferOptions};
        use crate::testkit::{Fault, FaultyProvider, tree, write_tree};

        let t = tempfile::tempdir().unwrap();
        write_tree(
            t.path(),
            &[("dir/c", "C"), ("outside/c/keep.txt", "K"), ("dst/", "")],
        );
        let (dir, dst, outside) = (
            t.path().join("dir"),
            t.path().join("dst"),
            t.path().join("outside"),
        );
        let before = tree(&outside);
        // Across volumes, the move copies `c` and then deletes it.
        let faulty = FaultyProvider::local(vec![Fault::CrossDevice]);
        let vfs =
            std::sync::Arc::new(Swapping::new(faulty, &dir, &outside, When::DeletingALeaf)).vfs();
        let sources = [v(&dir.join("c"))];
        let options = TransferOptions::default();
        let spec = TransferSpec::into_dir(TransferMode::Move, &sources, &v(&dst), options).unwrap();
        let env = ExecEnv::new(&vfs, &NonInteractive);
        let report = execute(JobId(1), &JobSpec::Transfer(spec), &env);
        assert!(dir.is_symlink(), "the swap did not happen");
        assert_eq!(tree(&outside), before);
        assert_eq!(std::fs::read_to_string(dst.join("c")).unwrap(), "C");
        assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
        assert_eq!(
            (report.failures[0].stage, report.failures[0].kind),
            (Stage::DeleteSource, ErrorKind::IsADirectory)
        );
    }

    /// Moves `root/dir` into `root/dst` across volumes while `root/dir` is swapped for a link to
    /// `root/outside` at `when`. The swapping provider is armed once the plan is made, and lists
    /// entries without identities, as the local provider does on Windows, if `no_ids`.
    #[cfg(unix)]
    fn move_while_swapping(
        root: &Path,
        when: crate::exec::swapping::When,
        no_ids: bool,
    ) -> crate::report::JobReport {
        use crate::exec::swapping::Swapping;
        use crate::exec::{ExecEnv, ExecEvent, execute};
        use crate::id::JobId;
        use crate::resolver::NonInteractive;
        use crate::spec::{JobSpec, TransferOptions};
        use crate::testkit::{Fault, FaultyProvider};

        let dir = root.join("dir");
        let faulty = FaultyProvider::local(vec![Fault::CrossDevice]);
        let mut swapping = Swapping::new(faulty, &dir, &root.join("outside"), when);
        if no_ids {
            swapping = swapping.without_listed_ids();
        }
        let swapping = std::sync::Arc::new(swapping);
        let vfs = swapping.vfs();
        let on = |event: ExecEvent| {
            if matches!(event, ExecEvent::Planned { .. }) {
                swapping.arm();
            }
        };
        let (sources, options) = ([v(&dir)], TransferOptions::default());
        let dst = v(&root.join("dst"));
        let spec = TransferSpec::into_dir(TransferMode::Move, &sources, &dst, options).unwrap();
        let env = ExecEnv::new(&vfs, &NonInteractive).on_event(&on);
        let report = execute(JobId(1), &JobSpec::Transfer(spec), &env);
        assert!(dir.is_symlink(), "the swap did not happen");
        report
    }

    /// The one failure of `report` is at `stage`, for `source`, which changed while it was
    /// moved.
    #[cfg(unix)]
    fn changed_while_moved(report: &crate::report::JobReport, stage: Stage, source: &Path) {
        assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
        let failure = &report.failures[0];
        assert_eq!(
            (failure.stage, failure.kind, failure.source.clone()),
            (stage, ErrorKind::Unsupported, Some(v(source)))
        );
        assert!(
            failure.message.contains("changed while it was moved"),
            "{}",
            failure.message
        );
        assert_eq!(failure.reason, Some(FailureReason::ChangedWhileMoved));
    }

    /// The folder of a moved child is swapped for a link right after the child's copy was
    /// committed, just before its source is looked at and deleted: the path now leads to the
    /// file of the same name in `outside`, which exists nowhere else. It is never deleted, also
    /// when listings carry no identities (Windows).
    #[cfg(unix)]
    #[test]
    fn a_swap_before_a_moved_childs_delete_deletes_nothing_it_leads_to() {
        use crate::exec::swapping::{Swapping, When};
        use crate::testkit::{tree, write_tree};

        for no_ids in [false, true] {
            let t = tempfile::tempdir().unwrap();
            write_tree(
                t.path(),
                &[
                    ("dir/x", "X"),
                    ("outside/x", "only here"),
                    ("outside/keep.txt", "K"),
                    ("dst/", ""),
                ],
            );
            let outside = t.path().join("outside");
            let before = tree(&outside);
            let when = When::SyncDir {
                of: t.path().join("dst").join("dir"),
            };
            let report = move_while_swapping(t.path(), when, no_ids);
            assert_eq!(tree(&outside), before, "no_ids: {no_ids}");
            changed_while_moved(
                &report,
                Stage::DeleteSource,
                &t.path().join("dir").join("x"),
            );
            // The copy was made before the swap, and its source is kept where it went.
            let moved = Swapping::moved(&t.path().join("dir"));
            let read = |p: &Path| std::fs::read_to_string(p).unwrap();
            assert_eq!(read(&moved.join("x")), "X");
            assert_eq!(read(&t.path().join("dst").join("dir").join("x")), "X");
        }
    }

    /// The moved folder is swapped for a link as the run lists it, so the listing is that of
    /// `outside`: nothing of it is moved, also when listings carry no identities (Windows).
    #[cfg(unix)]
    #[test]
    fn a_folder_swapped_for_a_link_as_it_is_listed_moves_nothing() {
        use std::collections::BTreeMap;

        use crate::exec::swapping::When;
        use crate::testkit::{tree, write_tree};

        for no_ids in [false, true] {
            let t = tempfile::tempdir().unwrap();
            write_tree(
                t.path(),
                &[
                    ("dir/x", "X"),
                    ("outside/keep.txt", "K"),
                    ("outside/sub/deep.txt", "D"),
                    ("dst/", ""),
                ],
            );
            let outside = t.path().join("outside");
            let before = tree(&outside);
            // The plan expects one rename, so the run's listing is the first.
            let report = move_while_swapping(t.path(), When::Listing(0), no_ids);
            assert_eq!(tree(&outside), before, "no_ids: {no_ids}");
            assert_eq!(
                tree(&t.path().join("dst")),
                BTreeMap::new(),
                "no_ids: {no_ids}"
            );
            changed_while_moved(&report, Stage::Read, &t.path().join("dir"));
        }
    }
}
