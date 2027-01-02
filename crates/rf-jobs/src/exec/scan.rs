//! The plan of a transfer: what each source is, whether its target folder exists, how much the
//! job will copy, and what the target file systems cannot hold (XFER-12).

use std::borrow::Cow;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Component, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use rf_core::{Entry, EntryKind, Error, ErrorKind, Os, VPath};
use rf_vfs::{Capabilities, Provider, composed};

use super::repack::written_anew;
use super::transfer::{still_needs, was_moved};
use super::{At, Attempt, Ctx, Failed, Level, MAX_DEPTH, Stopped, fold_path, folder_identity};
use crate::preflight::{
    CaseIndex, FsKind, Issue, IssueKind, Severity, check_inflation, check_name, check_path_len,
    check_size,
};
use crate::report::{FailureReason, Stage, Totals};
use crate::resolver::PreflightAnswer;
use crate::spec::{SymlinkMode, TransferItem, TransferMode, TransferSpec};
use crate::undo::MovedItem;

/// One item the plan keeps, with what the source was when it was planned.
#[derive(Debug)]
pub(crate) struct Planned {
    pub item: TransferItem,
    /// The source as `stat` saw it (a link is described itself, not what it leads to).
    pub entry: Entry,
    /// The kind of file system the target folder is on; every item under this one is written
    /// to the same.
    pub fs: FsKind,
    /// A move the plan expects to end with one rename, because the source and the target
    /// folder are on one volume of one provider. It is counted alone, as one item of no bytes,
    /// and the tree under it is neither walked nor checked: the names in it are on that file
    /// system already.
    pub rename: bool,
    /// Whether the split letters of its name, and of those under it, are joined at the target
    /// ([`TransferOptions::compose`](crate::TransferOptions::compose)). `item` has the joined one.
    pub joins: bool,
}

/// What a transfer will do. What it expects to process is in the report (`planned`).
#[derive(Debug)]
pub(crate) struct Plan {
    pub items: Vec<Planned>,
    /// What the pre-flight review left out; each fails as `Stage::Preflight` and is not written.
    pub blocked: Rc<Blocked>,
    /// Where earlier runs of the job have put the items that are not among `items` any more.
    pub moved: Vec<VPath>,
    /// A move that copies instead and deletes no source, because the folder of one of its
    /// sources cannot be written to (DND-06).
    pub moved_as_copy: bool,
}

/// Whether the links of `spec` are followed: in a copy that asks for it. A move always moves
/// links as links, so that it never deletes anything through one.
pub(crate) fn follows_links(spec: &TransferSpec) -> bool {
    spec.mode == TransferMode::Copy && spec.options.symlinks == SymlinkMode::Follow
}

/// Plans `spec` and puts its pre-flight review to the resolver.
///
/// Each source is `stat`ed (a link itself, not what it leads to) under the job's error policy;
/// its target folder must exist, and a folder may not be copied into itself or one of its
/// subfolders (on a target that ignores case, spelled in any case). Then the tree under it is
/// walked, `MAX_DEPTH` levels deep at most. A file counts with its size; a link copied as a
/// link counts as a file of no bytes; a folder counts as a folder. In Follow mode a link counts
/// as what it leads to, and a folder it leads to is walked, unless it is one of the folders
/// above it (a loop of links, known by identity; without identities the depth limit ends it).
/// A FIFO, socket or device is not counted, checked or opened: the run reports it. Nothing
/// found below a source fails the plan; the run meets it again and reports it then.
///
/// A move whose sources include one in a folder that cannot be written to (no
/// `Capabilities::WRITE`) is planned as a copy, all of it (`moved_as_copy`, and
/// `copied_instead_of_moved` in the report, DND-06). Otherwise a source of a move that is on
/// the volume of its target folder (both `stat`s give the same volume ID, of one provider) is
/// expected to end with one rename (`Planned::rename`): it counts as one file or folder of no
/// bytes, and its tree is not walked, so moving a large folder within a volume never lists
/// it. A source whose volume is another or unknown is walked as for a copy.
///
/// Every target name, path and file size is checked against the file system of its top-level
/// target folder, names that only differ in case within one folder are looked for, each such
/// folder must have room for the bytes copied into it, and an archive must not give far more than
/// what is in it ([`check_inflation`]). The issues go to the report, and
/// the totals are announced. If there are issues and the job may ask, the resolver decides:
/// go on as planned, leave out the targets with a blocking issue (a lack of space only warns
/// here), or cancel the job.
///
/// A transfer that goes on with what earlier runs of it did ([`TransferSpec::resumes`]) leaves out an
/// item that one of them has moved, which is no failure but one of the outputs, and needs no room for
/// what they have put at its target.
///
/// `None` when the job was cancelled or aborted.
pub(crate) fn scan_transfer(ctx: &mut Ctx<'_>, spec: &TransferSpec) -> Option<Plan> {
    let mut survey = Survey::new(ctx.env.naming_os, follows_links(spec));
    let mut found = Vec::with_capacity(spec.items.len());
    let mut moved = Vec::new();
    for item in &spec.items {
        let (source, target) = (&item.source, &item.target);
        match ctx.attempt(spec.options.errors, Some(source), Some(target), |ctx| {
            if spec.mode == TransferMode::Move
                && let Some(path) = was_moved(ctx, item, spec.options.compose)?
            {
                return Ok(Found::Moved(path));
            }
            scan_item(ctx, &mut survey, item).map(Found::Source)
        }) {
            Attempt::Done(Found::Source(scanned)) => found.push((item, scanned)),
            Attempt::Done(Found::Moved(path)) => {
                ctx.report.outputs.push(path.clone());
                ctx.report.moved_before.push(MovedItem {
                    from: source.clone(),
                    to: path.clone(),
                });
                moved.push(path);
            }
            Attempt::Skipped => {}
            Attempt::Stop => return None,
        }
    }
    let moving = spec.mode == TransferMode::Move;
    // Many sources of one job are in one folder, which is asked about once.
    let mut writable = HashMap::new();
    let moved_as_copy = moving
        && found
            .iter()
            .any(|(item, _)| !source_folder_writable(ctx, &item.source, &mut writable));
    ctx.report.copied_instead_of_moved = moved_as_copy;
    let mut items = Vec::with_capacity(found.len());
    for (item, scanned) in found {
        let fs = survey.folders[scanned.folder].fs;
        let rename = moving && !moved_as_copy && scanned.same_volume;
        let joins = spec.options.compose && !rename && fs.windows_names();
        let item = item_there(item, joins);
        let planned = Planned {
            item: item.clone(),
            entry: scanned.entry,
            fs,
            rename,
            joins,
        };
        survey.joins = joins;
        if planned.rename {
            survey.count_alone(&item.source, &planned.entry, &item.target, scanned.folder);
        } else {
            let before = survey.totals.bytes;
            let walked = survey.walk(
                ctx,
                &*scanned.src,
                &item.source,
                planned.entry.clone(),
                &item.target,
                scanned.folder,
                Level::TOP,
            );
            if walked.is_err() {
                ctx.stop(Stopped::Cancelled);
                return None;
            }
            let size = survey.totals.bytes - before;
            survey.unpacks(&*scanned.src, &item.source, size);
        }
        items.push(planned);
    }
    survey.check_space(ctx);
    survey.check_inflation();
    ctx.report.one_name = survey.one_name || spec.repeats_a_name();
    ctx.report.issues = survey.issues;
    ctx.planned(survey.totals);
    let blocked = Rc::new(review(ctx, survey.blocked)?);
    Some(Plan {
        items,
        blocked,
        moved,
        moved_as_copy,
    })
}

/// `item` with the name it gets at its target when the job `joins` the letters of names there. What
/// is put where it is itself keeps its name, and gets a number.
fn item_there(item: &TransferItem, joins: bool) -> TransferItem {
    let mut item = item.clone();
    if joins && item.target != item.source {
        item.target = joined(&item.target).unwrap_or(item.target);
    }
    item
}

/// `path` with the letters of its name joined; `None` when none are split.
pub(crate) fn joined(path: &VPath) -> Option<VPath> {
    let name = composed(path.file_name()?)?;
    path.parent()?.join(name).ok()
}

/// What an item called `name` is called at the target, by a job that `joins` the letters of names there
/// or does not.
pub(crate) fn name_there(name: &OsStr, joins: bool) -> Cow<'_, OsStr> {
    let whole = if joins { composed(name) } else { None };
    whole.map_or(Cow::Borrowed(name), Cow::Owned)
}

/// What the plan finds of an item of the job.
#[derive(Debug)]
enum Found {
    Source(Scanned),
    /// An earlier run has moved it here.
    Moved(VPath),
}

/// A source of the job as `scan_item` found it.
#[derive(Debug)]
struct Scanned {
    /// The provider of the source.
    src: Arc<dyn Provider>,
    /// The source as `stat` sees it.
    entry: Entry,
    /// The number of its top-level target folder in the survey.
    folder: usize,
    /// Whether the source and its target folder are of one provider and, by the volume IDs of
    /// their `stat`s, on one volume. An unknown volume ID is not the same volume.
    same_volume: bool,
}

/// The source of `item` with its provider and entry, and the number of its target folder in
/// `survey`, once that folder is known to exist and to lie outside the source.
fn scan_item(
    ctx: &mut Ctx<'_>,
    survey: &mut Survey,
    item: &TransferItem,
) -> Result<Scanned, Failed> {
    let (source, target) = (&item.source, &item.target);
    ctx.check().at(Stage::Plan)?;
    let src = ctx.provider(source).at(Stage::Plan)?;
    let entry = src.stat(source).at(Stage::Plan)?;
    let (parent, folder_entry) = survey.target_folder(ctx, target)?;
    let dst = ctx.provider(&parent).at(Stage::Plan)?;
    // What a sync copies goes to many folders of one disk, which need the room together.
    let sync = ctx.sync.as_ref();
    let top = sync.and_then(|sync| sync.root_of(&parent));
    let folder = survey.folder(&*dst, top.unwrap_or(&parent));
    if lands_inside(source, target, survey.folders[folder].fs) {
        let error = Error::Unsupported(format!("cannot copy or move {source} into itself"));
        return Err(Failed::refused(
            Stage::Plan,
            error,
            FailureReason::IntoItself,
        ));
    }
    let same_volume = src.scheme() == dst.scheme()
        && matches!(
            (entry.volume_id, folder_entry.volume_id),
            (Some(a), Some(b)) if a == b
        );
    Ok(Scanned {
        src,
        entry,
        folder,
        same_volume,
    })
}

/// Whether the folder that holds `source` can be written to, so that a move can take the
/// source out of it. A source in no folder (a volume root) cannot be taken out of one. `known`
/// keeps the answer for each folder asked about, so that its provider is asked once.
fn source_folder_writable(ctx: &Ctx<'_>, source: &VPath, known: &mut HashMap<VPath, bool>) -> bool {
    let Some(parent) = source.parent() else {
        return false;
    };
    *known.entry(parent).or_insert_with_key(|parent| {
        ctx.provider(parent)
            .is_ok_and(|src| src.capabilities(parent).contains(Capabilities::WRITE))
    })
}

/// The folder `target` goes into, and what `stat` says it is. Every failure is `Stage::Plan`.
/// A target in no folder (a volume root) fails with `Unsupported` (`NoTargetFolder`), and one
/// whose folder does not exist with `NotFound`; a link to a folder counts as a folder (macOS
/// `/tmp`, a Windows junction), and the entry is then that of the folder it leads to. A folder
/// that turns out to be no folder fails with `NotFound` too (`TargetNotAFolder`).
pub(crate) fn check_target_folder(ctx: &Ctx<'_>, target: &VPath) -> Result<(VPath, Entry), Failed> {
    let Some(parent) = target.parent() else {
        let error = Error::Unsupported(format!("no folder to copy into: {target}"));
        return Err(Failed::refused(
            Stage::Plan,
            error,
            FailureReason::NoTargetFolder,
        ));
    };
    let dst = ctx.provider(&parent).at(Stage::Plan)?;
    let mut folder = dst.stat(&parent).at(Stage::Plan)?;
    if folder.kind == EntryKind::Symlink {
        folder = dst.stat_target(&parent).at(Stage::Plan)?;
    }
    if folder.kind == EntryKind::Dir {
        Ok((parent, folder))
    } else {
        let error = io::Error::new(io::ErrorKind::NotFound, "not a folder");
        let error = Error::io("stat", parent, error);
        Err(Failed::refused(
            Stage::Plan,
            error,
            FailureReason::TargetNotAFolder,
        ))
    }
}

/// Whether `target` lies inside `source`, a copy into itself (DND-09). The paths are compared
/// name by name, and on a file system `fs` that ignores case by their folded keys too, so
/// `C:\Work\A` and `C:\work\a\sub` count. A target that only spells `source` in another case
/// is not inside it.
fn lands_inside(source: &VPath, target: &VPath, fs: FsKind) -> bool {
    if target != source && target.starts_with(source) {
        return true;
    }
    if !fs.case_insensitive() {
        return false;
    }
    let (source, target) = (fold_path(source, fs), fold_path(target, fs));
    target.len() > source.len() && target.starts_with(&source)
}

/// Asks the resolver about the issues in the report, if there are any and the job may ask
/// (a job that may not goes on as planned). The answer gives the items to leave out: none to
/// go on, those of `blocked` to skip them. `None` when the answer cancels the job, which cancels its
/// control.
fn review(ctx: &mut Ctx<'_>, blocked: Blocked) -> Option<Blocked> {
    if ctx.report.issues.is_empty() || !ctx.interactive {
        return Some(Blocked::new());
    }
    let answer = ctx.waiting(|| ctx.env.resolver.preflight(ctx.id, &ctx.report.issues));
    match answer {
        PreflightAnswer::Proceed => Some(Blocked::new()),
        PreflightAnswer::SkipBlocked => Some(blocked),
        PreflightAnswer::Cancel => {
            ctx.env.control.cancel();
            None
        }
    }
}

/// The items whose names or sizes their target cannot take, by their planned target and their source,
/// each with the first issue of it. Two items can have one target, and only the second an issue there.
pub(crate) type Blocked = HashMap<(VPath, VPath), IssueKind>;

/// A top-level target folder: the file system it is on and the bytes the job copies into it. For a sync
/// it is the one of its two folders that is written to.
#[derive(Debug)]
struct Folder {
    path: VPath,
    fs: FsKind,
    needed: u64,
}

/// An archive the job copies out of.
#[derive(Debug)]
struct Packed {
    /// Its file.
    file: VPath,
    /// How many bytes that has.
    len: u64,
    /// How many the job copies out of it.
    size: u64,
}

/// What the walk of the sources has found so far.
#[derive(Debug)]
struct Survey {
    /// The naming rule of the job, whose OS limits the length of a path.
    os: Os,
    /// Whether links are followed (see [`follows_links`]).
    follow: bool,
    /// Whether the letters of names are joined at the target of the item that is walked (see
    /// [`Planned::joins`]).
    joins: bool,
    folders: Vec<Folder>,
    /// The folder the last item goes into, and what it is.
    last: Option<(VPath, Entry)>,
    packed: Vec<Packed>,
    /// The names going into each target folder, for each kind of file system.
    cases: HashMap<FsKind, CaseIndex>,
    issues: Vec<Issue>,
    /// What has a blocking one of those.
    blocked: Blocked,
    /// Whether two items have one name in one folder.
    one_name: bool,
    totals: Totals,
}

impl Survey {
    fn new(os: Os, follow: bool) -> Survey {
        Survey {
            os,
            follow,
            joins: false,
            folders: Vec::new(),
            last: None,
            packed: Vec::new(),
            cases: HashMap::new(),
            issues: Vec::new(),
            blocked: Blocked::new(),
            one_name: false,
            totals: Totals::default(),
        }
    }

    /// The folder `target` goes into (see [`check_target_folder`]), which is looked at once for items in a
    /// row that go into one.
    fn target_folder(&mut self, ctx: &Ctx<'_>, target: &VPath) -> Result<(VPath, Entry), Failed> {
        if let Some((path, entry)) = &self.last
            && target.parent().as_ref() == Some(path)
        {
            return Ok((path.clone(), entry.clone()));
        }
        let found = check_target_folder(ctx, target)?;
        self.last = Some(found.clone());
        Ok(found)
    }

    /// The number of the top-level target folder `path` of `dst`. The file system of a folder
    /// is asked once, the first time it is seen.
    fn folder(&mut self, dst: &dyn Provider, path: &VPath) -> usize {
        if let Some(known) = self.folders.iter().position(|f| f.path == *path) {
            return known;
        }
        self.folders.push(Folder {
            path: path.clone(),
            fs: FsKind::from_fs_name(dst.fs_name(path).as_deref()),
            needed: 0,
        });
        self.folders.len() - 1
    }

    /// Counts and checks `source` of `src`, which `entry` describes and which goes to `target`
    /// in the top-level folder number `folder`, and everything under it; `level` says how far
    /// below a source of the job it is and which folders are above it. An item deeper than
    /// [`MAX_DEPTH`], a followed folder that is one of the folders above it (a loop of links),
    /// and an item that cannot be followed or listed are left uncounted. Fails only when the
    /// job is cancelled.
    #[expect(
        clippy::too_many_arguments,
        reason = "one walk step: the item, where it goes and where it is in the walk"
    )]
    fn walk(
        &mut self,
        ctx: &Ctx<'_>,
        src: &dyn Provider,
        source: &VPath,
        entry: Entry,
        target: &VPath,
        folder: usize,
        level: Level<'_>,
    ) -> rf_core::Result<()> {
        if level.depth() > MAX_DEPTH {
            return Ok(());
        }
        let item = source;
        let (source, entry) = if entry.kind == EntryKind::Symlink && self.follow {
            match follow_link(src, source) {
                Ok((_, found))
                    if found.kind == EntryKind::Dir && level.leads_back(found.identity()) =>
                {
                    return Ok(());
                }
                Ok(followed) => followed,
                Err(_) => return Ok(()),
            }
        } else {
            (source.clone(), entry)
        };
        let fs = self.folders[folder].fs;
        match entry.kind {
            EntryKind::Other => {}
            EntryKind::File | EntryKind::Symlink => {
                let size = if entry.kind == EntryKind::File {
                    entry.size
                } else {
                    0
                };
                self.totals.files += 1;
                // An archive says of its items what it likes.
                self.totals.bytes = self.totals.bytes.saturating_add(size);
                let more = still_needs(ctx, &source, size, &entry, target);
                let needed = &mut self.folders[folder].needed;
                *needed = needed.saturating_add(more);
                self.check(item, target, fs);
                if let Some(kind) = check_size(size, fs) {
                    self.issue(item, target, kind);
                }
            }
            EntryKind::Dir => {
                self.totals.dirs += 1;
                self.check(item, target, fs);
                ctx.check()?;
                let children = match ctx.list(src, &source) {
                    Ok(children) => children,
                    Err(error) if error.kind() == ErrorKind::Cancelled => return Err(error),
                    Err(_) => return Ok(()),
                };
                let here = level.enter(folder_identity(self.follow, src, &source, &entry));
                for child in children {
                    let there = name_there(&child.name, self.joins);
                    let (Ok(child_source), Ok(child_target)) =
                        (source.join(&child.name), target.join(&there))
                    else {
                        continue;
                    };
                    self.walk(
                        ctx,
                        src,
                        &child_source,
                        child,
                        &child_target,
                        folder,
                        here.below(),
                    )?;
                }
            }
        }
        Ok(())
    }

    /// Counts `entry`, the item `source`, which a move takes to `target` in the top-level folder
    /// number `folder` with one rename, as one file or folder of no bytes, and checks its name. What is
    /// under it is on that file system already, and is not walked.
    fn count_alone(&mut self, source: &VPath, entry: &Entry, target: &VPath, folder: usize) {
        if entry.kind == EntryKind::Dir {
            self.totals.dirs += 1;
        } else {
            self.totals.files += 1;
        }
        let fs = self.folders[folder].fs;
        self.check(source, target, fs);
    }

    /// Checks the name and the whole path of `target`, where `source` goes, on `fs`, and its name
    /// against the other names that go into the same folder.
    fn check(&mut self, source: &VPath, target: &VPath, fs: FsKind) {
        let Some(name) = target.file_name() else {
            return;
        };
        let mut found = check_name(name, fs);
        found.extend(check_path_len(target, self.os));
        if let Some(parent) = target.parent() {
            let index = self.cases.entry(fs).or_insert_with(|| CaseIndex::new(fs));
            if let Some(other) = index.note(&parent, name) {
                self.one_name = true;
                if other != name {
                    found.push(IssueKind::CaseCollision { other });
                }
            }
        }
        for kind in found {
            self.issue(source, target, kind);
        }
    }

    fn issue(&mut self, source: &VPath, target: &VPath, kind: IssueKind) {
        if kind.severity() == Severity::Blocking {
            let item = (target.clone(), source.clone());
            self.blocked.entry(item).or_insert_with(|| kind.clone());
        }
        self.issues.push(Issue {
            target: target.clone(),
            kind,
        });
    }

    /// Notes that the job copies `size` bytes of `source`, an item of `src`, when that is packed in a
    /// file.
    fn unpacks(&mut self, src: &dyn Provider, source: &VPath, size: u64) {
        let Some(file) = source.holder() else {
            return;
        };
        if let Some(known) = self.packed.iter_mut().find(|packed| packed.file == file) {
            known.size = known.size.saturating_add(size);
        } else if let Some(len) = src.packed_size(source) {
            self.packed.push(Packed { file, len, size });
        }
    }

    /// Looks for archives that give far more than what is in them.
    fn check_inflation(&mut self) {
        let found = self.packed.iter().filter_map(|packed| {
            Some(Issue {
                target: packed.file.clone(),
                kind: check_inflation(packed.len, packed.size)?,
            })
        });
        self.issues.extend(found);
    }

    /// Adds [`IssueKind::NotEnoughSpace`] for each top-level target folder that has less space
    /// available than the job copies into it. A folder whose space cannot be told is not
    /// checked. An archive is written anew where it is, with all that is in it now: a job changes
    /// one.
    fn check_space(&mut self, ctx: &Ctx<'_>) {
        let (packed, plain): (Vec<_>, Vec<_>) = self
            .folders
            .iter()
            .partition(|folder| folder.path.holder().is_some());
        let mut needs: Vec<(&VPath, VPath, u64)> = plain
            .into_iter()
            .map(|folder| (&folder.path, folder.path.clone(), folder.needed))
            .collect();
        if let Some(first) = packed.first()
            && let Some((place, size)) = written_anew(ctx, &first.path)
        {
            let needed = packed
                .iter()
                .fold(size, |all, folder| all.saturating_add(folder.needed));
            needs.push((&first.path, place, needed));
        }
        for (target, place, needed) in needs {
            if needed == 0 {
                continue;
            }
            let space = ctx.provider(&place).and_then(|dst| dst.space(&place));
            if let Ok(Some(space)) = space
                && needed > space.available
            {
                self.issues.push(Issue {
                    target: target.clone(),
                    kind: IssueKind::NotEnoughSpace {
                        needed,
                        available: space.available,
                    },
                });
            }
        }
    }
}

/// What the link at `path` of `provider` leads to: the path of that item, with every link on
/// the way resolved (see [`resolve_links`]), and the entry `Provider::stat_target` gives for it,
/// under the name of the link. The entry is never of kind `Symlink`; one of kind `Other` is
/// never opened. Every failure is `Stage::Read`: a provider that cannot follow links fails with
/// `Unsupported`, and a link that changed between the two looks with `Other`
/// (`LinkChanged`).
pub(crate) fn follow_link(provider: &dyn Provider, path: &VPath) -> Result<(VPath, Entry), Failed> {
    let entry = provider.stat_target(path).at(Stage::Read)?;
    let (resolved, found) = resolve_links(provider, path)?;
    // Both describe one item, unless a link changed between the two.
    let changed = matches!(
        (entry.identity(), found.identity()),
        (Some(a), Some(b)) if a != b
    );
    if changed {
        let error = io::Error::other("the link changed while it was followed");
        let error = Error::io("stat", path.clone(), error);
        return Err(Failed::refused(
            Stage::Read,
            error,
            FailureReason::LinkChanged,
        ));
    }
    Ok((resolved, entry))
}

/// The most links [`resolve_links`] follows for one path, as Linux does (`MAXSYMLINKS`).
const MAX_LINKS: usize = 40;

/// One name, or one step up, still to be taken by [`resolve_links`].
#[derive(Debug)]
enum Step {
    Name(OsString),
    Up,
}

/// The path that `path` of `provider` leads to with every link on the way resolved, the last
/// name too, and the entry of the item there, which is no link: the item `stat_target`
/// describes, under a path of its own.
///
/// The names are taken from the root one at a time. A name that is a link is replaced by what
/// the link stores: an absolute target starts again at its root, a relative one goes on from
/// the folder resolved so far. That folder is reached through no link, so a `..` in a target
/// goes up from the folder the link is really in, as Unix resolves it. Every failure is
/// `Stage::Read`: more than [`MAX_LINKS`] links fail like a loop of links (`TooManyLinks`), and
/// an absolute target in a location that is not local cannot be followed (`AbsoluteLink`).
fn resolve_links(provider: &dyn Provider, path: &VPath) -> Result<(VPath, Entry), Failed> {
    let mut steps = Vec::new();
    let mut at = path.clone();
    while let (Some(parent), Some(name)) = (at.parent(), at.file_name()) {
        steps.push(Step::Name(name.to_owned()));
        at = parent;
    }
    // `at` is the root; the next step to take is the last one in `steps`.
    let mut links = 0;
    while let Some(step) = steps.pop() {
        let name = match step {
            Step::Up => {
                at = at.parent().unwrap_or(at);
                continue;
            }
            Step::Name(name) => name,
        };
        let next = at
            .join(&name)
            .map_err(|e| Failed::new(Stage::Read, e.into()))?;
        if provider.stat(&next).at(Stage::Read)?.kind != EntryKind::Symlink {
            at = next;
            continue;
        }
        links += 1;
        if links > MAX_LINKS {
            let error = io::Error::other("too many levels of links");
            let error = Error::io("stat", path.clone(), error);
            return Err(Failed::refused(
                Stage::Read,
                error,
                FailureReason::TooManyLinks,
            ));
        }
        let target = provider.read_link(&next).at(Stage::Read)?.target;
        let root: PathBuf = target
            .components()
            .take_while(|c| matches!(c, Component::Prefix(_) | Component::RootDir))
            .collect();
        if !root.as_os_str().is_empty() {
            // An absolute target is a host path; another provider would have to say what one
            // means.
            if at.as_local().is_none() {
                let what = format!("following an absolute link: {next}");
                return Err(Failed::refused(
                    Stage::Read,
                    Error::Unsupported(what),
                    FailureReason::AbsoluteLink,
                ));
            }
            at = VPath::local(&root).map_err(|e| Failed::new(Stage::Read, e.into()))?;
        }
        for component in target.components().rev() {
            match component {
                Component::Normal(name) => steps.push(Step::Name(name.to_owned())),
                Component::ParentDir => steps.push(Step::Up),
                Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
            }
        }
    }
    let entry = provider.stat(&at).at(Stage::Read)?;
    Ok((at, entry))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(path: impl AsRef<std::path::Path>) -> VPath {
        VPath::local(path).unwrap()
    }

    #[test]
    fn into_itself_is_name_by_name_and_folds_case_only_where_the_target_does() {
        let base = std::env::temp_dir();
        let (a, sub) = (
            v(base.join("Work").join("A")),
            v(base.join("work").join("a").join("sub")),
        );
        assert!(lands_inside(&a, &a.join("sub").unwrap(), FsKind::Other));
        assert!(!lands_inside(&a, &a, FsKind::Ntfs));
        assert!(!lands_inside(
            &a,
            &v(base.join("Work").join("AB")),
            FsKind::Ntfs
        ));
        assert!(!lands_inside(&a, &sub, FsKind::Other));
        assert!(lands_inside(&a, &sub, FsKind::Ntfs));
        // Only the case differs: the same folder, not one inside it.
        assert!(!lands_inside(
            &a,
            &v(base.join("work").join("a")),
            FsKind::Ntfs
        ));
    }

    #[test]
    fn into_itself_folds_the_unicode_form_where_the_target_does() {
        // `폴더` decomposed (NFD, as another app may hand a path over) and composed (NFC, as
        // the folder may be listed): one folder on APFS and HFS+, which ignore the form.
        let base = std::env::temp_dir();
        let nfd = v(base.join("\u{1111}\u{1169}\u{11af}\u{1103}\u{1165}"));
        let nfc_sub = v(base.join("\u{D3F4}\u{B354}").join("sub"));
        for fs in [FsKind::Apfs, FsKind::HfsPlus] {
            assert!(lands_inside(&nfd, &nfc_sub, fs), "{fs:?}");
        }
        // A file system that keeps the forms apart has two folders there.
        assert!(!lands_inside(&nfd, &nfc_sub, FsKind::Other));
    }

    #[cfg(unix)]
    #[test]
    fn links_resolve_from_the_folder_they_are_really_in() {
        use std::os::unix::fs::symlink;

        use rf_vfs::LocalProvider;
        let dir = tempfile::tempdir().unwrap();
        // Through the link `top/in`, the `..` of `x` goes up to `real`; as text it would be
        // `top`.
        let root = dir.path().canonicalize().unwrap();
        for d in ["top", "real/deep"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::write(root.join("real").join("y.txt"), "y").unwrap();
        symlink("../real/deep", root.join("top").join("in")).unwrap();
        symlink("../y.txt", root.join("real").join("deep").join("x")).unwrap();
        symlink(root.join("top"), root.join("abs")).unwrap();
        symlink("loop", root.join("loop")).unwrap();
        let local = LocalProvider::new();
        let resolve = |p: PathBuf| resolve_links(&local, &v(p)).map(|(path, _)| path);
        let x = root.join("abs").join("in").join("x");
        assert_eq!(
            resolve(x.clone()).unwrap(),
            v(root.join("real").join("y.txt"))
        );
        let (path, entry) = follow_link(&local, &v(&x)).unwrap();
        assert_eq!(
            (path, entry.name, entry.size),
            (v(root.join("real").join("y.txt")), "x".into(), 1)
        );
        assert_eq!(resolve(root.join("top")).unwrap(), v(root.join("top")));
        assert!(resolve(root.join("loop")).is_err());
    }
}
