//! Copying and moving into an archive.
//!
//! An archive is written anew once for the whole job, so everything is settled before a byte is
//! written: which items go in, what each is called there, and what of the old ones goes for them. A
//! move within the archive is a new name for the item. A move of a file deletes it only when the
//! archive that holds it now is in its place.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io;
use std::ops::ControlFlow;
use std::rc::Rc;
use std::sync::Arc;

use rf_core::{Entry, EntryKind, Error, ErrorKind, Os, VPath};
use rf_vfs::{Changes, Provider};

use super::carried::{Load, created};
use super::{
    Flow, Folder, Log, To, Walk, announce, copied_by, decide_at, flow, folder_of, is_same_item,
    kind_taken, refused,
};
use crate::conflict::Decision;
use crate::exec::file::{Source, check_link, open_failed};
use crate::exec::pack::{FINDER_FILE, Stuck, no_free_name, no_regular_file, pack_one};
use crate::exec::repack::{Anew, Archive, by_archive, composed, key, weight};
use crate::exec::scan::{Plan, follow_link, follows_links, scan_transfer};
use crate::exec::{
    At, Attempt, Ctx, Failed, Identity, Level, Parent, Stopped, Walking, check_parent,
    folder_identity, link_loop, on_another_volume, other_volume, restat, volume_of,
};
use crate::naming::{MAX_NUMBERED, numbered_name};
use crate::preflight::{FsKind, IssueKind, check_name};
use crate::report::{FailureReason, Stage, Totals};
use crate::spec::{TransferMode, TransferSpec};
use crate::undo::MovedItem;

/// Runs the transfer `spec`, whose items go into an archive: all into one. The rules are those of a
/// transfer into a folder, but for these:
///
/// - Nothing is in the archive before all is: a job that is stopped has done nothing.
/// - What an item replaces stays when the item cannot be read, for which the archive is started
///   again.
/// - What the Finder keeps about a folder stays out, and goes with a folder that is moved.
/// - A move leaves what the archive would not show where it is.
pub(super) fn run(ctx: &mut Ctx<'_>, spec: &TransferSpec) {
    let Some(first) = spec.items.first() else {
        ctx.planned(Totals::default());
        return;
    };
    let errors = spec.options.errors;
    // What stops the archive is a failure of the item when there is but one.
    let (source, target) = match &*spec.items {
        [item] => (Some(item.source.clone()), Some(item.target.clone())),
        _ => (None, first.target.holder()),
    };
    let label = (source.as_ref(), target.as_ref());
    let opened = ctx.attempt(errors, label.0, label.1, |ctx| {
        ctx.check().at(Stage::Plan)?;
        if spec
            .items
            .iter()
            .any(|item| item.target.holder() != first.target.holder())
        {
            let error = Error::Unsupported("a job changes one archive".to_owned());
            return Err(Failed::new(Stage::Plan, error));
        }
        Archive::open(ctx, &first.target, Stage::Plan)
    });
    let Attempt::Done(archive) = opened else {
        return;
    };
    let Some(plan) = scan_transfer(ctx, spec) else {
        return;
    };
    let moving = spec.mode == TransferMode::Move && !plan.moved_as_copy;
    let sources = plan.items.iter().map(|planned| &planned.item.source);
    let reading = announce(ctx, sources, follows_links(spec));
    let mut layout = Layout::new(spec, &plan, &archive, moving);
    if layout.lay_all(ctx, spec, &plan).is_break() || layout.leave_unseen(ctx).is_break() {
        return;
    }
    ctx.planned(layout.totals(ctx));
    let before = ctx.report.done;
    let failed = loop {
        ctx.report.done = before;
        let temp = match archive.temp(ctx) {
            Ok(temp) => temp,
            Err(failed) => break Some(failed),
        };
        match layout.write(ctx, &temp, label) {
            Written::Whole(anew) => {
                // Windows wants nobody to read the old archive when the new one takes its name.
                drop(reading);
                if let Err(failed) = archive.commit(ctx, anew, &temp) {
                    break Some(failed);
                }
                return layout.finish(ctx, spec);
            }
            Written::Nothing => return layout.finish(ctx, spec),
            Written::Again => {}
            Written::Broken(failed) => break Some(failed),
            Written::Stopped => break None,
        }
    };
    // The archive is as it was, whatever was put into the new one.
    ctx.report.done = before;
    if let Some(failed) = failed {
        broken(ctx, failed, label);
    }
}

/// The archive cannot be written: there is nothing more to do.
fn broken(ctx: &mut Ctx<'_>, failed: Failed, (source, target): (Option<&VPath>, Option<&VPath>)) {
    if failed.cause.kind() == ErrorKind::Cancelled {
        ctx.stop(Stopped::Cancelled);
        return;
    }
    ctx.report.failures.push(failed.record(source, target));
    ctx.stop(Stopped::Aborted);
}

/// An item of the archive as it is going to be.
#[derive(Debug)]
struct Node {
    entry: Entry,
    /// Where it is in the archive as it is now.
    was: Option<VPath>,
    /// The place in the list of the item of the job that it is.
    add: Option<usize>,
    /// What is in it, once somebody asked, each under its key.
    inside: Option<HashMap<String, Node>>,
}

impl Node {
    fn new(entry: Entry, was: Option<VPath>, add: Option<usize>) -> Node {
        Node {
            entry,
            // There is nothing in a new folder.
            inside: was.is_none().then(HashMap::new),
            was,
            add,
        }
    }
}

/// An item that goes into the archive.
struct Add {
    provider: Arc<dyn Provider>,
    path: VPath,
    entry: Entry,
    to: VPath,
    /// The item of the archive that goes for it.
    replaces: Option<VPath>,
    /// The place in the list of the folder it is in, when that is of the job too.
    folder: Option<usize>,
    depth: usize,
    /// For a folder, how many items are in it.
    held: usize,
    kind: Way,
    state: State,
}

/// How an item goes in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    New,
    /// A folder goes into one that is there.
    Merged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Waits,
    IsIn,
    /// It could not be read, or another item of the job took its place.
    Out,
}

/// What goes into the archive and where, settled before it is written.
struct Layout<'a> {
    archive: &'a Archive,
    walk: Walk,
    tree: Node,
    adds: Vec<Add>,
    /// What is only called something else then, and what goes for good.
    renamed: Vec<(VPath, VPath)>,
    gone: Vec<VPath>,
    /// For the report: what was renamed or merged, the folders and the others of it, and the items
    /// of the job among it.
    moved: Log,
    renamed_totals: Totals,
    outputs: Vec<VPath>,
}

/// Where an item goes.
enum Spot {
    /// Nowhere: what is there stays.
    Skip,
    Free(VPath),
    Replace(VPath),
    Merge(VPath),
}

/// An item as it was looked at.
struct Seen {
    from: From,
    spot: Spot,
    /// For a folder, what is in it, and what tells it from others.
    children: Vec<Entry>,
    identity: Option<Identity>,
}

struct From {
    provider: Arc<dyn Provider>,
    path: VPath,
    entry: Entry,
}

/// How far the archive has come.
enum Written<'a> {
    Whole(Anew<'a>),
    /// It stays as it is: there is nothing to put into it.
    Nothing,
    /// An item that was to replace another could not be read.
    Again,
    Broken(Failed),
    Stopped,
}

impl<'a> Layout<'a> {
    fn new(spec: &TransferSpec, plan: &'a Plan, archive: &'a Archive, moving: bool) -> Layout<'a> {
        let entry = Entry::new("", EntryKind::Dir);
        Layout {
            archive,
            walk: Walk {
                conflict: spec.options.conflict,
                errors: spec.options.errors,
                follow: follows_links(spec),
                blocked: Rc::clone(&plan.blocked),
                fs: archive.fs,
                moving,
                joins: false,
            },
            tree: Node::new(entry, Some(archive.root.clone()), None),
            adds: Vec::new(),
            renamed: Vec::new(),
            gone: Vec::new(),
            moved: Log::default(),
            renamed_totals: Totals::default(),
            outputs: Vec::new(),
        }
    }

    fn lay_all(&mut self, ctx: &mut Ctx<'_>, spec: &TransferSpec, plan: &Plan) -> Flow {
        ctx.watch_own_items();
        for planned in &plan.items {
            let (source, target) = (&planned.item.source, &planned.item.target);
            if self.walk.moving && source.holder() == target.holder() {
                self.shift(ctx, source, target, target, Level::TOP)?;
                continue;
            }
            let above = if self.walk.moving && spec.retried {
                match folder_of(ctx, self.walk.errors, source, target) {
                    Attempt::Done(above) => above,
                    Attempt::Skipped => continue,
                    Attempt::Stop => return ControlFlow::Break(()),
                }
            } else {
                None
            };
            let above = above.as_ref().map(|(path, entry)| Parent { path, entry });
            let Ok(provider) = ctx.provider(source) else {
                continue;
            };
            let from = From {
                provider,
                path: source.clone(),
                entry: planned.entry.clone(),
            };
            self.lay(ctx, &from, target, target, Level::TOP, None, above)?;
        }
        ControlFlow::Continue(())
    }

    /// Leaves what a move would put where no listing shows it: neither the user nor an undo would find
    /// it there.
    fn leave_unseen(&mut self, ctx: &mut Ctx<'_>) -> Flow {
        if !self.walk.moving {
            return ControlFlow::Continue(());
        }
        let (provider, fs) = (Arc::clone(&self.archive.provider), self.walk.fs);
        for at in 0..self.adds.len() {
            let add = &self.adds[at];
            if add.state != State::Waits {
                continue;
            }
            let is_out = |folder: usize| self.adds[folder].state == State::Out;
            if add.folder.is_some_and(is_out) {
                self.adds[at].state = State::Out;
                continue;
            }
            let (path, to, kind) = (add.path.clone(), add.to.clone(), add.entry.kind);
            let folder = to.parent();
            let inside = folder.and_then(|folder| self.open(ctx, &folder).ok());
            let beside = |name: &str| {
                let key = key(OsStr::new(name), fs);
                inside
                    .as_ref()
                    .is_some_and(|inside| inside.contains_key(&key))
            };
            if !provider.leaves_out(&to, kind, &beside) {
                continue;
            }
            self.adds[at].state = State::Out;
            let left: Attempt<()> = ctx.attempt(self.walk.errors, Some(&path), Some(&to), |_| {
                let error = Error::Unsupported(format!("it would not show there: {to}"));
                let reason = FailureReason::UnseenThere;
                Err(Failed::refused(Stage::Plan, error, reason))
            });
            flow(&left)?;
        }
        ControlFlow::Continue(())
    }

    /// Settles where `from` goes, `to` being where it is meant to and `planned` what the plan called
    /// that, and all that is below it. `folder` is the place of the folder it is in, and `above`
    /// what that is where it is now.
    #[expect(
        clippy::too_many_arguments,
        reason = "one walk step: the item, where it goes and where it is in the walk"
    )]
    fn lay(
        &mut self,
        ctx: &mut Ctx<'_>,
        from: &From,
        to: &VPath,
        planned: &VPath,
        level: Level<'_>,
        folder: Option<usize>,
        above: Option<Parent<'_>>,
    ) -> Flow {
        let place = To {
            path: to,
            planned,
            folder: Folder::Existing,
        };
        if let Some(flow) = refused(ctx, &self.walk, &from.path, place, level) {
            return flow;
        }
        let seen = ctx.attempt(self.walk.errors, Some(&from.path), Some(to), |ctx| {
            self.look(ctx, from, to, level, above)
        });
        let seen = match seen {
            Attempt::Done(seen) => seen,
            other => return flow(&other),
        };
        let (to, replaces, kind) = match seen.spot {
            Spot::Skip => {
                ctx.report.skipped += 1;
                return ControlFlow::Continue(());
            }
            Spot::Free(to) => (to, None, Way::New),
            Spot::Replace(to) => {
                let was = self.make_way(ctx, &to);
                (to, was, Way::New)
            }
            Spot::Merge(to) => (to, None, Way::Merged),
        };
        let at = self.adds.len();
        if kind == Way::New {
            ctx.note_own_item(&to, self.walk.fs);
            let mut entry = seen.from.entry.clone();
            to.file_name()
                .unwrap_or_default()
                .clone_into(&mut entry.name);
            self.insert(ctx, &to, Node::new(entry, None, Some(at)));
        }
        let From {
            provider,
            path,
            entry,
        } = seen.from;
        let here = level.enter(seen.identity);
        self.adds.push(Add {
            provider: Arc::clone(&provider),
            path: path.clone(),
            entry: entry.clone(),
            to: to.clone(),
            replaces,
            folder,
            depth: level.depth(),
            held: seen.children.len(),
            kind,
            state: State::Waits,
        });
        let this = Parent {
            path: &path,
            entry: &entry,
        };
        for child in seen.children {
            let Some((source, target, planned)) =
                super::child_paths(ctx, &self.walk, &path, &to, planned, &child.name)?
            else {
                continue;
            };
            let from = From {
                provider: Arc::clone(&provider),
                path: source,
                entry: child,
            };
            self.lay(
                ctx,
                &from,
                &target,
                &planned,
                here.below(),
                Some(at),
                Some(this),
            )?;
        }
        ControlFlow::Continue(())
    }

    /// Looks at `from` and settles where it goes.
    fn look(
        &mut self,
        ctx: &mut Ctx<'_>,
        from: &From,
        to: &VPath,
        level: Level<'_>,
        above: Option<Parent<'_>>,
    ) -> Result<Seen, Failed> {
        ctx.check().at(Stage::Read)?;
        ctx.working_on(&from.path);
        let provider = &*from.provider;
        let from = if from.entry.kind == EntryKind::Symlink && self.walk.follow {
            let (path, entry) = follow_link(provider, &from.path)?;
            if entry.kind == EntryKind::Dir && level.leads_back(entry.identity()) {
                return Err(link_loop(&from.path));
            }
            From {
                provider: Arc::clone(&from.provider),
                path,
                entry,
            }
        } else {
            let entry = if self.walk.moving {
                let entry = restat(
                    provider,
                    &from.path,
                    &from.entry,
                    Stage::Read,
                    Walking::Moving,
                )?;
                check_parent(provider, above, Stage::Read, Walking::Moving)?;
                entry
            } else {
                from.entry.clone()
            };
            From {
                provider: Arc::clone(&from.provider),
                path: from.path.clone(),
                entry,
            }
        };
        let source = Source {
            provider,
            path: &from.path,
            entry: &from.entry,
        };
        if self.is_the_archive(source) {
            let error = Error::Unsupported(format!("{} cannot go into itself", from.path));
            return Err(Failed::refused(
                Stage::Plan,
                error,
                FailureReason::ArchiveInItself,
            ));
        }
        check_link(source, level.depth())?;
        let mut children = Vec::new();
        match from.entry.kind {
            EntryKind::Other => return Err(no_regular_file(&from.path)),
            EntryKind::Dir => {
                let above = above.and_then(|above| above.entry.volume_id);
                let volume = volume_of(provider, &from.path, &from.entry);
                if self.walk.moving && on_another_volume(above, volume) {
                    return Err(other_volume(Stage::Read, &from.path));
                }
                children = ctx.list(provider, &from.path).at(Stage::Read)?;
                children.retain(|child| child.name != FINDER_FILE);
                children.sort_by(|a, b| a.name.cmp(&b.name));
            }
            EntryKind::File | EntryKind::Symlink => {}
        }
        let spot = self.settle(ctx, &from.path, &from.entry, to)?;
        if matches!(spot, Spot::Replace(_))
            && from.entry.kind == EntryKind::File
            && from.path.holder().is_none()
        {
            // One that cannot be read is found out here, before the archive is started for it.
            drop(provider.open_read(&from.path).map_err(open_failed)?);
        }
        let identity = folder_identity(self.walk.follow, provider, &from.path, &from.entry);
        Ok(Seen {
            from,
            spot,
            children,
            identity,
        })
    }

    /// Whether `from` is the file the job changes.
    fn is_the_archive(&self, from: Source<'_>) -> bool {
        let Archive {
            file, before, fs, ..
        } = self.archive;
        // An entry of a list may have no identity, and it takes a look at the file to get one.
        from.entry.kind == EntryKind::File
            && from.entry.size == before.size
            && from.entry.modified == before.modified
            && is_same_item(from, file, before, *fs)
    }

    /// Where the item `entry` at `source` goes, `to` being where it is meant to. The rules are those
    /// of `settle`, and what the job has put there itself is there already for them.
    fn settle(
        &mut self,
        ctx: &mut Ctx<'_>,
        source: &VPath,
        entry: &Entry,
        to: &VPath,
    ) -> Result<Spot, Failed> {
        let (Some(folder), Some(name)) = (to.parent(), to.file_name()) else {
            let error = Error::Unsupported(format!("no folder to copy into: {to}"));
            let reason = FailureReason::NoTargetFolder;
            return Err(Failed::refused(Stage::Plan, error, reason));
        };
        let (fs, os, moving) = (self.walk.fs, ctx.env.naming_os, self.walk.moving);
        let join = |name: &OsStr| {
            folder
                .join(name)
                .map_err(|error| Failed::new(Stage::Write, error.into()))
        };
        let name = composed(name);
        let is_dir = entry.kind == EntryKind::Dir;
        let inside = self.open(ctx, &folder)?;
        let Some(existing) = inside.get(&key(&name, fs)) else {
            return Ok(Spot::Free(join(&name)?));
        };
        let itself = existing.was.as_ref() == Some(source);
        if itself && moving {
            // Only its spelling can change.
            return Ok(if existing.entry.name == name {
                Spot::Skip
            } else {
                Spot::Free(join(&name)?)
            });
        }
        let existing = existing.entry.clone();
        if is_dir && existing.kind == EntryKind::Dir && !itself {
            return Ok(Spot::Merge(join(&existing.name)?));
        }
        let to = join(&name)?;
        let decision = if itself {
            Decision::Rename
        } else {
            decide_at(ctx, &self.walk, source, entry, &to, &existing)?
        };
        match decision {
            Decision::Overwrite => Ok(Spot::Replace(to)),
            Decision::Skip => Ok(Spot::Skip),
            Decision::Rename => {
                let inside = self.open(ctx, &folder)?;
                Ok(Spot::Free(join(&free_name(
                    inside, &name, is_dir, fs, os, &to,
                )?)?))
            }
            Decision::Refuse | Decision::Ask => Err(kind_taken(&to, existing.kind)),
        }
    }

    /// What is in the folder `folder` of the archive as it is going to be.
    fn open(
        &mut self,
        ctx: &Ctx<'_>,
        folder: &VPath,
    ) -> Result<&mut HashMap<String, Node>, Failed> {
        let (provider, fs) = (&*self.archive.provider, self.walk.fs);
        let mut node = &mut self.tree;
        for name in folder.segments().unwrap_or_default() {
            node = fill(ctx, provider, node, fs)?
                .get_mut(&key(OsStr::new(name), fs))
                .ok_or_else(|| {
                    let error = Error::io("stat", folder.clone(), io::ErrorKind::NotFound.into());
                    Failed::new(Stage::Plan, error)
                })?;
        }
        if node.entry.kind != EntryKind::Dir {
            let error = Error::io("stat", folder.clone(), io::ErrorKind::NotADirectory.into());
            let reason = FailureReason::TargetNotAFolder;
            return Err(Failed::refused(Stage::Plan, error, reason));
        }
        fill(ctx, provider, node, fs)
    }

    /// Puts `node` at `to`, in the place of what was there.
    fn insert(&mut self, ctx: &Ctx<'_>, to: &VPath, node: Node) {
        let fs = self.walk.fs;
        if let (Some(folder), Some(name)) = (to.parent(), to.file_name())
            && let Ok(inside) = self.open(ctx, &folder)
        {
            inside.insert(key(name, fs), node);
        }
    }

    /// Takes what is at `at` out of the tree.
    fn remove(&mut self, ctx: &Ctx<'_>, at: &VPath) -> Option<Node> {
        let key = key(at.file_name()?, self.walk.fs);
        self.open(ctx, &at.parent()?).ok()?.remove(&key)
    }

    /// Lets what is at `to` go for the item that comes there. Gives where it is in the archive now;
    /// an item of the job goes from the list instead, and stays where it came from.
    fn make_way(&mut self, ctx: &mut Ctx<'_>, to: &VPath) -> Option<VPath> {
        let node = self.remove(ctx, to)?;
        if let Some(add) = node.add {
            self.adds[add].state = State::Out;
            ctx.report.skipped += 1;
        }
        let was = node.was?;
        // One that was to move there goes from where it is.
        self.renamed.retain(|(from, _)| *from != was);
        Some(was)
    }

    /// Moves `from`, which is in the archive, to `to` in it: `true` once it is gone from there.
    fn shift(
        &mut self,
        ctx: &mut Ctx<'_>,
        from: &VPath,
        to: &VPath,
        planned: &VPath,
        level: Level<'_>,
    ) -> ControlFlow<(), bool> {
        let place = To {
            path: to,
            planned,
            folder: Folder::Existing,
        };
        if let Some(flow) = refused(ctx, &self.walk, from, place, level) {
            return flow.map_continue(|()| false);
        }
        let provider = Arc::clone(&self.archive.provider);
        let seen = ctx.attempt(self.walk.errors, Some(from), Some(to), |ctx| {
            ctx.check().at(Stage::Read)?;
            let entry = provider.stat(from).at(Stage::Read)?;
            let spot = if from == to {
                Spot::Skip
            } else {
                self.settle(ctx, from, &entry, to)?
            };
            let children = match spot {
                Spot::Merge(_) => ctx.list(&*provider, from).at(Stage::Read)?,
                _ => Vec::new(),
            };
            Ok((entry, spot, children))
        });
        let (entry, spot, children) = match seen {
            Attempt::Done(seen) => seen,
            other => return flow(&other).map_continue(|()| false),
        };
        let is_dir = entry.kind == EntryKind::Dir;
        let to = match spot {
            Spot::Skip => {
                ctx.report.skipped += 1;
                return ControlFlow::Continue(false);
            }
            Spot::Merge(to) => {
                let here = level.enter(None);
                let mut all = true;
                for child in children {
                    let walk = &self.walk;
                    let paths = super::child_paths(ctx, walk, from, &to, planned, &child.name)?;
                    all &= match paths {
                        Some((source, target, planned)) => {
                            self.shift(ctx, &source, &target, &planned, here.below())?
                        }
                        None => false,
                    };
                }
                self.renamed_totals.dirs += 1;
                if all {
                    self.remove(ctx, from);
                    self.gone.push(from.clone());
                    self.moved.removed_dirs.push(from.clone());
                }
                return ControlFlow::Continue(all);
            }
            Spot::Replace(to) => {
                let was = self.make_way(ctx, &to);
                self.gone.extend(was);
                self.moved.overwritten += 1;
                to
            }
            Spot::Free(to) => to,
        };
        let mut node = self
            .remove(ctx, from)
            .unwrap_or_else(|| Node::new(entry.clone(), Some(from.clone()), None));
        to.file_name()
            .unwrap_or_default()
            .clone_into(&mut node.entry.name);
        self.insert(ctx, &to, node);
        ctx.note_own_item(&to, self.walk.fs);
        self.renamed.push((from.clone(), to.clone()));
        self.moved.moves.push(MovedItem {
            from: from.clone(),
            to: to.clone(),
        });
        if is_dir {
            self.renamed_totals.dirs += 1;
        } else {
            self.renamed_totals.files += 1;
        }
        if level.depth() == 0 {
            self.outputs.push(to);
        }
        ControlFlow::Continue(true)
    }

    /// What the job is going to do, with the archive as it is and those that something is moved from:
    /// it goes through all of each.
    fn totals(&self, ctx: &Ctx<'_>) -> Totals {
        let mut totals = self.renamed_totals;
        for add in self.adds.iter().filter(|add| add.state != State::Out) {
            match add.entry.kind {
                EntryKind::Dir => totals.dirs += 1,
                EntryKind::File => {
                    totals.files += 1;
                    totals.bytes = totals.bytes.saturating_add(add.entry.size);
                }
                EntryKind::Symlink | EntryKind::Other => totals.files += 1,
            }
        }
        let mut archives = Vec::new();
        if !self.is_nothing() {
            archives.push(self.archive.root.clone());
        }
        if self.walk.moving {
            // What goes in goes from the archives it was in.
            let coming = self.adds.iter().filter(|add| add.state != State::Out);
            let coming = by_archive(coming.map(|add| &add.path));
            archives.extend(coming.into_keys().map(|file| VPath::archive(&file)));
        }
        for path in archives {
            totals.bytes = totals.bytes.saturating_add(weight(ctx, &path));
        }
        totals
    }

    /// Whether the archive stays as it is.
    fn is_nothing(&self) -> bool {
        let comes = |add: &Add| add.state != State::Out && add.kind == Way::New;
        self.gone.is_empty() && self.renamed.is_empty() && !self.adds.iter().any(comes)
    }

    /// Writes the archive anew into the file `temp`.
    fn write<'t>(
        &mut self,
        ctx: &mut Ctx<'_>,
        temp: &'t VPath,
        label: (Option<&VPath>, Option<&VPath>),
    ) -> Written<'t>
    where
        'a: 't,
    {
        if self.is_nothing() {
            for add in &mut self.adds {
                if add.state == State::Waits {
                    add.state = State::IsIn;
                    ctx.item_done(false, true);
                }
            }
            return Written::Nothing;
        }
        let archive = self.archive;
        let coming = || self.adds.iter().filter(|add| add.state != State::Out);
        let mut changes = Changes {
            gone: self.gone.clone(),
            renamed: self.renamed.clone(),
            adds: coming().any(|add| add.kind == Way::New),
            ..Changes::default()
        };
        changes
            .gone
            .extend(coming().filter_map(|add| add.replaces.clone()));
        let begun = ctx.attempt(self.walk.errors, label.0, label.1, |ctx| {
            archive.begin(ctx, temp, &changes)
        });
        let mut anew = match begun {
            Attempt::Done(anew) => anew,
            Attempt::Skipped | Attempt::Stop => return Written::Stopped,
        };
        ctx.all_done(self.renamed_totals);
        for at in 0..self.adds.len() {
            if let Some(ended) = self.put(ctx, &mut anew, at) {
                return ended;
            }
        }
        if self.is_nothing() {
            return Written::Nothing;
        }
        Written::Whole(anew)
    }

    /// Puts the item at the place `at` of the list into `anew`; gives why that is the end, if it is.
    fn put<'t>(
        &mut self,
        ctx: &mut Ctx<'_>,
        anew: &mut Anew<'t>,
        at: usize,
    ) -> Option<Written<'t>> {
        let folder = self.adds[at].folder;
        if folder.is_some_and(|folder| self.adds[folder].state == State::Out) {
            self.adds[at].state = State::Out;
        }
        let add = &self.adds[at];
        if add.state == State::Out {
            return None;
        }
        let is_dir = add.entry.kind == EntryKind::Dir;
        if add.kind == Way::New {
            let above = folder.map(|folder| &self.adds[folder]).map(|above| Parent {
                path: &above.path,
                entry: &above.entry,
            });
            let errors = self.walk.errors;
            let put = ctx.attempt(errors, Some(&add.path), Some(&add.to), |ctx| {
                ctx.check().at(Stage::Read)?;
                let mut entry = add.entry.clone();
                if self.walk.moving {
                    let (path, stage) = (&add.path, Stage::Read);
                    entry = restat(&*add.provider, path, &entry, stage, Walking::Moving)?;
                    check_parent(&*add.provider, above, stage, Walking::Moving)?;
                }
                let from = Source {
                    provider: &*add.provider,
                    path: &add.path,
                    entry: &entry,
                };
                match pack_one(ctx, &mut *anew.packing, from, &add.to) {
                    Ok(()) => Ok(Ok(entry)),
                    Err(Stuck::Archive(error)) => Ok(Err(error)),
                    Err(Stuck::Item(failed)) => Err(failed),
                }
            });
            match put {
                Attempt::Done(Ok(entry)) => self.adds[at].entry = entry,
                Attempt::Done(Err(error)) => {
                    return Some(Written::Broken(self.archive.broken(error)));
                }
                Attempt::Skipped => {
                    let add = &mut self.adds[at];
                    add.state = State::Out;
                    // What it was to replace has gone from this one already.
                    return add.replaces.is_some().then_some(Written::Again);
                }
                Attempt::Stop => return Some(Written::Stopped),
            }
        }
        self.adds[at].state = State::IsIn;
        ctx.item_done(!is_dir, is_dir);
        None
    }

    /// Notes what the job has done, now that the archive is in its place, and takes away what was
    /// moved into it.
    fn finish(self, ctx: &mut Ctx<'_>, spec: &TransferSpec) {
        let is_in = |add: &&Add| add.state == State::IsIn;
        ctx.report.outputs.extend(self.outputs);
        for add in self.adds.iter().filter(is_in) {
            if add.depth == 0 && add.kind == Way::New {
                ctx.report.outputs.push(add.to.clone());
            }
        }
        let mut log = self.moved;
        if !self.walk.moving {
            for add in self.adds.iter().filter(is_in) {
                let made = |at: usize| self.adds[at].kind == Way::New;
                if add.replaces.is_some() {
                    log.overwritten += 1;
                } else if add.kind == Way::New && !add.folder.is_some_and(made) {
                    log.created.extend(created(ctx, &add.to));
                }
            }
            ctx.report.undo = log.into_record(false, copied_by(spec));
            return;
        }
        let mut load = Load::default();
        let mut places = vec![None; self.adds.len()];
        for (at, add) in self.adds.iter().enumerate().filter(|(_, add)| is_in(add)) {
            let folder = add.folder.and_then(|folder| places[folder]);
            let made = add.kind == Way::New && add.replaces.is_none();
            places[at] = Some(load.add(&add.path, &add.entry, &add.to, made, folder, add.held));
        }
        if !load.is_empty() {
            let settled = ctx.attempt(self.walk.errors, None, Some(&self.archive.file), |_| {
                self.archive.settle()
            });
            if matches!(settled, Attempt::Done(())) {
                load.take_away(ctx, self.walk.errors, &mut log);
            } else {
                load.leave_all(ctx, &mut log);
            }
        }
        ctx.report.undo = log.into_record(true, copied_by(spec));
    }
}

/// What is in the folder `node`, which is listed for it the first time.
fn fill<'n>(
    ctx: &Ctx<'_>,
    provider: &dyn Provider,
    node: &'n mut Node,
    fs: FsKind,
) -> Result<&'n mut HashMap<String, Node>, Failed> {
    if node.inside.is_none() {
        let mut inside = HashMap::new();
        if let Some(was) = &node.was {
            for entry in ctx.list(provider, was).at(Stage::Conflict)? {
                let Ok(path) = was.join(&entry.name) else {
                    continue;
                };
                inside
                    .entry(key(&entry.name, fs))
                    .or_insert_with(|| Node::new(entry, Some(path), None));
            }
        }
        node.inside = Some(inside);
    }
    Ok(node.inside.get_or_insert_default())
}

/// The first numbered name of `name` that is free in `inside`; `to` is where the item was meant to
/// go.
fn free_name(
    inside: &HashMap<String, Node>,
    name: &OsStr,
    is_dir: bool,
    fs: FsKind,
    os: Os,
    to: &VPath,
) -> Result<OsString, Failed> {
    for n in 2..=MAX_NUMBERED {
        let numbered = numbered_name(name, n, is_dir, os);
        let too_long = check_name(&numbered, fs)
            .into_iter()
            .find(|issue| matches!(issue, IssueKind::NameTooLong { .. }));
        if let Some(issue) = too_long {
            return Err(Failed::issue(Stage::Conflict, issue));
        }
        if !inside.contains_key(&key(&numbered, fs)) {
            return Ok(numbered);
        }
    }
    Err(no_free_name(to))
}
