//! Making an archive: the items go one by one into a temporary file next to the target, which gets
//! its name once it is whole. Of an archive that is too large for one file, each piece is such a
//! file.

use std::ffi::{OsStr, OsString};
use std::io::{self, Read};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use rf_core::{Entry, EntryKind, Error, ErrorKind, Os, PathError, VPath};
use rf_vfs::{MakeMode, PackError, Packing, Provider, ReadStream, RenameMode};

use super::file::{Source, open_failed};
use super::scan::check_target_folder;
use super::transfer::{announce, holds, is_same_item, kind_taken};
use super::{At, Attempt, Ctx, Failed, Leftovers, Level, Stopped, fold_name, too_deep};
use crate::conflict::{Conflict, ConflictAction, Decision, decide};
use crate::id::JobId;
use crate::naming::{MAX_NUMBERED, numbered_name, temp_job, temp_name};
use crate::pieces::Pieces;
use crate::preflight::{FsKind, IssueKind, check_name, check_path_len};
use crate::report::{FailureReason, Stage, Totals};
use crate::spec::{ConflictPolicy, PackSpec};
use crate::undo::{CopiedBy, CreatedItem, UndoRecord};

/// What the Finder keeps in each folder about how it shows it: nothing anybody packs.
pub(crate) const FINDER_FILE: &str = ".DS_Store";

/// Makes the archive `spec` asks for.
///
/// The plan counts the items and settles what becomes of a target that is taken, before anything is
/// packed: that takes long, and the user has gone by then. An item that cannot be read is told and
/// left out; the archive is made of the others, unless there are none. When the archive cannot be
/// written the job stops, and nothing of it is left.
///
/// A link goes in as a link. What the Finder keeps about a folder stays out, and so does the archive
/// itself where it is in a folder that is packed: its temporary file, and the one it replaces.
pub(crate) fn run_pack(ctx: &mut Ctx<'_>, spec: &PackSpec) {
    let Some(sources) = find(ctx, spec) else {
        return;
    };
    if sources.is_empty() {
        return;
    }
    let whole = ctx.attempt(spec.errors, None, Some(&spec.target), |ctx| {
        let place = place(ctx, spec, &sources)?;
        if let Some(place) = &place {
            let mut totals = Totals::default();
            for source in &sources {
                let out = Out::of(ctx, place);
                count(ctx, &out, source, 0, &mut totals).at(Stage::Plan)?;
            }
            ctx.planned(totals);
        }
        Ok(place)
    });
    let place = match whole {
        Attempt::Done(Some(place)) => place,
        Attempt::Done(None) => {
            ctx.report.skipped += 1;
            return;
        }
        Attempt::Skipped | Attempt::Stop => return,
    };
    let _reading = announce(ctx, sources.iter().map(|source| &source.path), false);
    if let Err(failed) = make(ctx, spec, &sources, &place) {
        if failed.cause.kind() == ErrorKind::Cancelled {
            ctx.stop(Stopped::Cancelled);
        } else {
            let failure = failed.record(None, Some(&place.target));
            ctx.report.failures.push(failure);
            ctx.stop(Stopped::Aborted);
        }
    }
}

/// An item that goes into the archive.
struct Item {
    provider: Arc<dyn Provider>,
    path: VPath,
    entry: Entry,
    /// Where it goes: a path in the archive. A name that is no text has none there.
    to: Result<VPath, PathError>,
}

impl Item {
    fn source(&self) -> Source<'_> {
        Source {
            provider: &*self.provider,
            path: &self.path,
            entry: &self.entry,
        }
    }
}

/// The items of the job, each with a name of its own: they can come from several folders. `None`
/// when the job stops.
fn find(ctx: &mut Ctx<'_>, spec: &PackSpec) -> Option<Vec<Item>> {
    let root = VPath::archive(&spec.target);
    let mut names = Vec::with_capacity(spec.sources.len());
    let mut taken = std::collections::HashSet::new();
    for source in &spec.sources {
        let found = ctx.attempt(spec.errors, Some(source), Some(&spec.target), |ctx| {
            ctx.check().at(Stage::Plan)?;
            let provider = ctx.provider(source).at(Stage::Plan)?;
            let entry = provider.stat(source).at(Stage::Plan)?;
            let Some(name) = source.file_name() else {
                let error = Error::Unsupported(format!("cannot pack a volume root: {source}"));
                return Err(Failed::new(Stage::Plan, error));
            };
            let is_dir = entry.kind == EntryKind::Dir;
            let os = ctx.env.naming_os;
            // Every system tells these names apart, or takes them for one: as the strictest does.
            let key = |name: &OsStr| fold_name(name, FsKind::Apfs);
            let name = std::iter::once(name.to_owned())
                .chain((2..=MAX_NUMBERED).map(|n| numbered_name(name, n, is_dir, os)))
                .find(|name| !taken.contains(&key(name)))
                .ok_or_else(|| no_free_name(source))?;
            let to = Ok(root.join(&name).at_plan()?);
            taken.insert(key(&name));
            Ok(Item {
                provider,
                path: source.clone(),
                entry,
                to,
            })
        });
        match found {
            Attempt::Done(item) => names.push(item),
            Attempt::Skipped => {}
            Attempt::Stop => return None,
        }
    }
    Some(names)
}

/// Where the archive goes.
struct Place {
    provider: Arc<dyn Provider>,
    folder: VPath,
    fs: FsKind,
    /// The archive, or what its pieces are named after.
    target: VPath,
    /// What has the name, or one of the names of the pieces, and is replaced.
    replaces: Vec<(VPath, Entry)>,
}

/// Settles where the archive goes; `None` when the user would rather have none.
///
/// Of a split archive, the names of all possible pieces are its name: one of them that is taken by a
/// piece of another archive would be read as a piece of this one.
///
/// A target that is one of the sources, or holds one, is never replaced: it would be gone for what
/// is to be read of it.
fn place(ctx: &mut Ctx<'_>, spec: &PackSpec, sources: &[Item]) -> Result<Option<Place>, Failed> {
    ctx.check().at(Stage::Plan)?;
    let (folder, _) = check_target_folder(ctx, &spec.target)?;
    let provider = ctx.provider(&folder).at(Stage::Plan)?;
    let fs = FsKind::from_fs_name(provider.fs_name(&folder).as_deref());
    let mut place = Place {
        provider,
        folder,
        fs,
        target: spec.target.clone(),
        replaces: Vec::new(),
    };
    let names = Names::of(ctx, spec, &place)?;
    let own = spec.target.file_name().unwrap_or_default().to_owned();
    if let Some(issue) = names.issue(&place, &own, ctx.env.naming_os) {
        return Err(Failed::issue(Stage::Preflight, issue));
    }
    let existing = names.taken(&place, &own)?;
    // A folder is never replaced, and none of the others then.
    let folder = existing
        .iter()
        .find(|(_, entry)| entry.kind == EntryKind::Dir);
    let Some((path, entry)) = folder.or(existing.first()) else {
        return Ok(Some(place));
    };
    let read = existing.iter().any(|(path, entry)| {
        sources.iter().any(|item| {
            is_same_item(item.source(), path, entry, fs)
                || holds(ctx, path, entry, item.source(), fs)
        })
    });
    let decision = if read {
        Decision::Rename
    } else {
        settle(ctx, spec, sources, path, entry)?
    };
    match decision {
        Decision::Overwrite => place.replaces = existing,
        Decision::Rename => {
            let free = (2..=MAX_NUMBERED).map(|n| names.numbered(n, ctx.env.naming_os));
            for name in free {
                if let Some(issue) = names.issue(&place, &name, ctx.env.naming_os) {
                    return Err(Failed::issue(Stage::Conflict, issue));
                }
                if names.taken(&place, &name)?.is_empty() {
                    place.target = place.folder.join(&name).at_plan()?;
                    return Ok(Some(place));
                }
            }
            return Err(no_free_name(&spec.target));
        }
        Decision::Skip => return Ok(None),
        Decision::Refuse | Decision::Ask => return Err(kind_taken(path, entry.kind)),
    }
    Ok(Some(place))
}

/// What is done about `existing`, which has the name of the archive.
fn settle(
    ctx: &mut Ctx<'_>,
    spec: &PackSpec,
    sources: &[Item],
    path: &VPath,
    existing: &Entry,
) -> Result<Decision, Failed> {
    let mut incoming = Entry::new(path.file_name().unwrap_or_default(), EntryKind::File);
    incoming.modified = Some(SystemTime::now());
    Ok(match decide(spec.conflict, &incoming, existing) {
        Decision::Ask => {
            let conflict = Conflict {
                source: sources[0].path.clone(),
                target: path.clone(),
                incoming: incoming.clone(),
                existing: existing.clone(),
            };
            let policy = match ctx.resolve_conflict(&conflict).at(Stage::Conflict)? {
                ConflictAction::Overwrite => ConflictPolicy::Overwrite,
                ConflictAction::OverwriteIfNewer => ConflictPolicy::OverwriteIfNewer,
                ConflictAction::OverwriteIfSizeDiffers => ConflictPolicy::OverwriteIfSizeDiffers,
                ConflictAction::Skip => ConflictPolicy::Skip,
                ConflictAction::Rename => ConflictPolicy::AutoRename,
                ConflictAction::Cancel => {
                    return Err(Failed::new(Stage::Conflict, Error::Cancelled));
                }
            };
            decide(policy, &incoming, existing)
        }
        decided => decided,
    })
}

/// The names the archive can have in its folder.
struct Names {
    /// The name without what the format ends it in, and that.
    stem: OsString,
    ending: String,
    /// What is in the folder, for a split archive: its pieces have too many names to ask for each.
    listed: Option<Vec<Entry>>,
}

impl Names {
    fn of(ctx: &Ctx<'_>, spec: &PackSpec, place: &Place) -> Result<Names, Failed> {
        let name = spec.target.file_name().unwrap_or_default();
        let ending = format!(".{}", spec.how.format.ending());
        // A name of the user's own that ends in something else is numbered at its end.
        let (stem, ending) = match name.to_str() {
            Some(text) if text.to_lowercase().ends_with(&ending) => {
                let (stem, ending) = text.split_at(text.len() - ending.len());
                (stem.into(), ending.to_owned())
            }
            _ => (name.to_owned(), String::new()),
        };
        let listed = match spec.piece {
            Some(_) => Some(
                ctx.list(&*place.provider, &place.folder)
                    .at(Stage::Conflict)?,
            ),
            None => None,
        };
        Ok(Names {
            stem,
            ending,
            listed,
        })
    }

    fn numbered(&self, n: u32, os: Os) -> OsString {
        let mut name = numbered_name(&self.stem, n, true, os);
        name.push(&self.ending);
        name
    }

    /// Why the archive cannot be called `name`.
    fn issue(&self, place: &Place, name: &OsStr, os: Os) -> Option<IssueKind> {
        let name = if self.listed.is_some() {
            piece_name(name, 0)
        } else {
            name.to_owned()
        };
        let path = place.folder.join(&name).ok()?;
        check_name(&name, place.fs)
            .into_iter()
            .next()
            .or_else(|| check_path_len(&path, os))
    }

    /// What is in the folder already under `name`, or as one of its pieces.
    fn taken(&self, place: &Place, name: &OsStr) -> Result<Vec<(VPath, Entry)>, Failed> {
        let Some(listed) = &self.listed else {
            let path = place.folder.join(name).at_plan()?;
            return match place.provider.stat(&path) {
                Ok(entry) => Ok(vec![(path, entry)]),
                Err(error) if error.kind() == ErrorKind::NotFound => Ok(Vec::new()),
                Err(error) => Err(Failed::new(Stage::Conflict, error)),
            };
        };
        let own = fold_name(name, place.fs);
        let mut taken = Vec::new();
        for entry in listed {
            let folded = fold_name(&entry.name, place.fs);
            let is_piece = |rest: &str| {
                rest.strip_prefix('.').is_some_and(|number| {
                    number.len() >= 3 && number.bytes().all(|digit| digit.is_ascii_digit())
                })
            };
            if folded
                .strip_prefix(&own)
                .is_some_and(|rest| rest.is_empty() || is_piece(rest))
            {
                taken.push((place.folder.join(&entry.name).at_plan()?, entry.clone()));
            }
        }
        taken.sort_by(|(_, a), (_, b)| a.name.cmp(&b.name));
        Ok(taken)
    }
}

/// The name of the piece `number`, from 0, of an archive called `name`: `a.zip.001`.
fn piece_name(name: &OsStr, number: usize) -> OsString {
    let mut name = name.to_owned();
    name.push(format!(".{:03}", number + 1));
    name
}

/// What is not packed.
struct Out<'a> {
    job: JobId,
    place: &'a Place,
}

impl<'a> Out<'a> {
    fn of(ctx: &Ctx<'_>, place: &'a Place) -> Out<'a> {
        Out { job: ctx.id, place }
    }

    /// Whether `item`, which is below an item of the job, stays out.
    fn has(&self, item: Source<'_>) -> bool {
        let name = &item.entry.name;
        if name == FINDER_FILE || temp_job(name) == Some(self.job) {
            return true;
        }
        let place = self.place;
        let key = fold_name(name, place.fs);
        place.replaces.iter().any(|(path, entry)| {
            fold_name(&entry.name, place.fs) == key && is_same_item(item, path, entry, place.fs)
        })
    }
}

/// What is in the folder `dir`, in the order of the names, but for what stays out.
fn children(ctx: &Ctx<'_>, out: &Out<'_>, dir: &Item) -> Result<Vec<Item>, Failed> {
    let mut entries = ctx.list(&*dir.provider, &dir.path).at(Stage::Read)?;
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    let mut items = Vec::with_capacity(entries.len());
    for entry in entries {
        let item = Item {
            provider: Arc::clone(&dir.provider),
            path: dir.path.join(&entry.name).at_read()?,
            to: dir.to.clone().and_then(|to| to.join(&entry.name)),
            entry,
        };
        if !out.has(item.source()) {
            items.push(item);
        }
    }
    Ok(items)
}

/// Counts `item` and what is below it. What cannot be listed is told when it is packed.
fn count(
    ctx: &Ctx<'_>,
    out: &Out<'_>,
    item: &Item,
    depth: usize,
    totals: &mut Totals,
) -> rf_core::Result<()> {
    ctx.check()?;
    match item.entry.kind {
        EntryKind::File => {
            totals.files += 1;
            totals.bytes = totals.bytes.saturating_add(item.entry.size);
        }
        EntryKind::Symlink => totals.files += 1,
        EntryKind::Other => {}
        EntryKind::Dir => {
            totals.dirs += 1;
            if depth < super::MAX_DEPTH {
                for child in children(ctx, out, item).unwrap_or_default() {
                    count(ctx, out, &child, depth + 1, totals)?;
                }
            }
        }
    }
    Ok(())
}

/// The temporary files of the archive, removed when this goes while they are still temporary.
struct Temps {
    provider: Arc<dyn Provider>,
    folder: VPath,
    job: JobId,
    /// The number of the first; the others follow.
    first: u64,
    made: Arc<AtomicU64>,
    /// How many have got their names.
    named: u64,
    leftovers: Leftovers,
}

impl Temps {
    fn path(&self, number: u64) -> rf_core::Result<VPath> {
        temp_path(&self.folder, self.job, self.first + number)
    }
}

fn temp_path(folder: &VPath, job: JobId, seq: u64) -> rf_core::Result<VPath> {
    Ok(folder.join(temp_name(job, seq))?)
}

impl Drop for Temps {
    fn drop(&mut self) {
        for number in self.named..self.made.load(Ordering::Relaxed) {
            let Ok(path) = self.path(number) else {
                continue;
            };
            if let Err(error) = self.provider.delete_leaf(&path) {
                self.leftovers.note(error, None, &path);
            }
        }
    }
}

/// Packs `sources` into the archive at `place`. An error is one of the archive, which is not made
/// then.
fn make(ctx: &mut Ctx<'_>, spec: &PackSpec, sources: &[Item], place: &Place) -> Result<(), Failed> {
    // The first name is noted in the journal, with the folder of them all.
    let first = ctx.temp_seq;
    ctx.temp_in(&place.folder).at(Stage::Write)?;
    let made = Arc::new(AtomicU64::new(0));
    let mut temps = Temps {
        provider: Arc::clone(&place.provider),
        folder: place.folder.clone(),
        job: ctx.id,
        first,
        made: Arc::clone(&made),
        named: 0,
        leftovers: ctx.leftovers.clone(),
    };
    let (provider, folder, job) = (Arc::clone(&place.provider), place.folder.clone(), ctx.id);
    let pieces = Pieces::new(
        Box::new(move |number, mode| {
            let number = number as u64;
            let file = provider.open_make(&temp_path(&folder, job, first + number)?, mode)?;
            if mode != MakeMode::Again {
                made.fetch_max(number + 1, Ordering::Relaxed);
            }
            Ok(file)
        }),
        spec.piece,
    );
    let count = pieces.count();
    let written = |error: io::Error| {
        Failed::new(Stage::Write, Error::io("pack", place.target.clone(), error))
    };
    let archives = ctx
        .provider(&VPath::archive(&place.target))
        .at(Stage::Write)?;
    let cancel = ctx.env.control.cancel_token();
    let mut to = archives
        .pack(Box::new(pieces), &spec.how, &cancel)
        .map_err(written)?;

    let mut packer = Packer {
        out: Out::of(ctx, place),
        spec,
        to: &mut *to,
        packed: false,
    };
    for source in sources {
        match packer.put(ctx, source, Level::TOP) {
            Ok(()) => {}
            Err(Ended::Stopped) => return Ok(()),
            Err(Ended::Broken(error)) => {
                ctx.check_cancelled().at(Stage::Write)?;
                return Err(written(error));
            }
        }
    }
    if !packer.packed {
        // Each has been told of; an archive of nothing is no use to anyone.
        return Ok(());
    }
    let file = to.finish();
    ctx.check_cancelled().at(Stage::Write)?;
    file.map_err(written)?.finish().at(Stage::Write)?;
    ctx.temp_seq = first + temps.made.load(Ordering::Relaxed).max(1);
    commit(ctx, place, &mut temps, count.get(), spec.piece.is_some())
}

/// The files of the archive that is replaced by one of several pieces, under names of their own until
/// all of those have theirs: one file takes the place of another in one step, and several do not. The
/// names say what they are to who finds them after a crash.
struct Aside {
    provider: Arc<dyn Provider>,
    /// What each is called, and its own name.
    moved: Vec<(VPath, VPath)>,
}

impl Aside {
    fn put(&mut self, path: &VPath) -> Result<(), Failed> {
        let name = path.file_name().unwrap_or_default();
        let folder = path.parent().unwrap_or_else(|| path.clone());
        for number in 1..=MAX_NUMBERED {
            let mut aside = name.to_owned();
            aside.push(".old");
            if number > 1 {
                aside.push(number.to_string());
            }
            let aside = folder
                .join(&aside)
                .map_err(|error| Failed::new(Stage::Commit, error.into()))?;
            let moved = self.provider.rename(path, &aside, RenameMode::NoReplace);
            match moved {
                Ok(()) => {
                    self.moved.push((aside, path.clone()));
                    return Ok(());
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(Failed::new(Stage::Commit, error).writing(path)),
            }
        }
        Err(no_free_name(path).writing(path))
    }

    /// Gives them their names again.
    fn back(self, ctx: &mut Ctx<'_>) {
        for (aside, path) in self.moved {
            let back = self.provider.rename(&aside, &path, RenameMode::NoReplace);
            if let Err(error) = back {
                ctx.warn(Failed::new(Stage::Commit, error), Some(&aside), Some(&path));
            }
        }
    }

    fn delete(self, ctx: &mut Ctx<'_>) {
        for (aside, _) in self.moved {
            if let Err(error) = self.provider.delete_leaf(&aside) {
                ctx.warn(Failed::new(Stage::Commit, error), None, Some(&aside));
            }
        }
    }
}

/// Gives the finished files their names, the last thing that can fail. When one cannot have its name
/// the others go too, for a part of an archive is none, and what they were to replace is there again.
fn commit(
    ctx: &mut Ctx<'_>,
    place: &Place,
    temps: &mut Temps,
    count: usize,
    split: bool,
) -> Result<(), Failed> {
    let name = place.target.file_name().unwrap_or_default();
    let mut names = Vec::new();
    for number in 0..count {
        // One piece is the archive.
        let name = if split && count > 1 {
            piece_name(name, number)
        } else {
            name.to_owned()
        };
        names.push(place.folder.join(&name).at_plan()?);
    }
    let old = |path: &VPath| {
        let name = path.file_name().map(|name| fold_name(name, place.fs));
        place
            .replaces
            .iter()
            .find(|(_, entry)| Some(fold_name(&entry.name, place.fs)) == name)
    };
    let mut aside = Aside {
        provider: Arc::clone(&place.provider),
        moved: Vec::new(),
    };
    if names.len() > 1 {
        for (path, _) in names.iter().filter_map(old) {
            if let Err(failed) = aside.put(path) {
                aside.back(ctx);
                return Err(failed);
            }
        }
    }
    let mut created = Vec::new();
    for path in &names {
        let mode = match old(path) {
            Some(_) if names.len() == 1 => RenameMode::Replace,
            _ => RenameMode::NoReplace,
        };
        let temp = temps.path(temps.named).at(Stage::Commit)?;
        if let Err(error) = place.provider.rename(&temp, path, mode) {
            for path in &names[..created.len()] {
                if let Err(error) = place.provider.delete_leaf(path) {
                    ctx.warn(Failed::new(Stage::Commit, error), None, Some(path));
                }
            }
            aside.back(ctx);
            return Err(Failed::new(Stage::Commit, error).writing(path));
        }
        temps.named += 1;
        created.push(old(path).is_none());
    }
    aside.delete(ctx);
    // What is left of the one that was replaced would be taken for a part of this.
    for (path, entry) in &place.replaces {
        let gone = names.iter().any(|name| {
            name.file_name().map(|name| fold_name(name, place.fs))
                == Some(fold_name(&entry.name, place.fs))
        });
        if !gone && let Err(error) = place.provider.delete_leaf(path) {
            ctx.warn(Failed::new(Stage::Commit, error), None, Some(path));
        }
    }
    let overwritten = created.iter().filter(|new| !**new).count() as u64;
    let created = names.iter().zip(created).filter(|(_, new)| *new);
    let created = created
        .filter_map(|(path, _)| {
            let entry = place.provider.stat(path).ok()?;
            Some(CreatedItem::from_entry(path.clone(), &entry))
        })
        .collect();
    ctx.report.undo = Some(UndoRecord::Copied {
        created,
        overwritten,
        at: Some(SystemTime::now()).filter(|now| *now >= SystemTime::UNIX_EPOCH),
        by: CopiedBy::Pack,
    });
    ctx.report.outputs.extend(names);
    Ok(())
}

/// Why no more is packed.
enum Ended {
    /// The job was stopped.
    Stopped,
    /// The archive cannot be written.
    Broken(io::Error),
}

struct Packer<'a> {
    out: Out<'a>,
    spec: &'a PackSpec,
    to: &'a mut dyn Packing,
    /// Whether anything is in it.
    packed: bool,
}

impl Packer<'_> {
    /// Puts `item` into the archive, with what is below it.
    fn put(&mut self, ctx: &mut Ctx<'_>, item: &Item, level: Level<'_>) -> Result<(), Ended> {
        let (errors, source) = (self.spec.errors, &item.path);
        let to = item.to.as_ref().ok();
        if let Some(refused) = too_deep(ctx, level, errors, source, to) {
            return match refused {
                Attempt::Stop => Err(Ended::Stopped),
                Attempt::Done(()) | Attempt::Skipped => Ok(()),
            };
        }
        // An error of the archive is no failure of the item, and nothing can be done about it.
        let put = ctx.attempt(errors, Some(source), to, |ctx| {
            ctx.check().at(Stage::Read)?;
            let to = item.to.clone().at_read()?;
            match pack_one(ctx, self.to, item.source(), &to) {
                Ok(()) => Ok(Ok(())),
                Err(Stuck::Archive(error)) => Ok(Err(error)),
                Err(Stuck::Item(failed)) => Err(failed),
            }
        });
        match put {
            Attempt::Done(Ok(())) => self.packed = true,
            Attempt::Done(Err(error)) => return Err(Ended::Broken(error)),
            Attempt::Skipped => return Ok(()),
            Attempt::Stop => return Err(Ended::Stopped),
        }
        let is_dir = item.entry.kind == EntryKind::Dir;
        ctx.item_done(!is_dir, is_dir);
        if !is_dir {
            return Ok(());
        }
        let listed = ctx.attempt(errors, Some(source), to, |ctx| {
            children(ctx, &self.out, item)
        });
        let children = match listed {
            Attempt::Done(children) => children,
            Attempt::Skipped => return Ok(()),
            Attempt::Stop => return Err(Ended::Stopped),
        };
        let here = level.enter(None);
        for child in &children {
            self.put(ctx, child, here.below())?;
        }
        Ok(())
    }
}

/// Puts `from` alone into the archive `into`, at the path `to` in it: of a folder, what is in it
/// comes later.
pub(crate) fn pack_one(
    ctx: &mut Ctx<'_>,
    into: &mut dyn Packing,
    from: Source<'_>,
    to: &VPath,
) -> Result<(), Stuck> {
    let Source {
        provider,
        path,
        entry,
    } = from;
    let name = to.segments().unwrap_or_default();
    let done = match entry.kind {
        EntryKind::Dir => into.dir(name, entry),
        EntryKind::Symlink => {
            let target = provider.read_link(path).at(Stage::Read)?;
            into.link(name, entry, &target)
        }
        EntryKind::Other => return Err(no_regular_file(path).into()),
        EntryKind::File => {
            let mut file = provider.open_read(path).map_err(open_failed)?;
            let mode = provider.extras(path).mode;
            let mut counted = Counted {
                ctx,
                from: &mut *file,
                path,
                large: entry.size > super::COPY_CHUNK as u64,
                started: false,
            };
            into.file(name, entry, mode, &mut counted)
        }
    };
    done.map_err(|error| match error {
        PackError::Archive(error) => Stuck::Archive(error),
        PackError::Item(error) => {
            if ctx.check_cancelled().is_err() {
                return Failed::new(Stage::Read, Error::Cancelled).into();
            }
            Failed::new(Stage::Read, Error::io("read", path.clone(), error)).into()
        }
    })
}

/// The failure of a pipe, a socket or a device, which is never opened.
pub(crate) fn no_regular_file(path: &VPath) -> Failed {
    let error = Error::Unsupported(format!("not a regular file: {path}"));
    Failed::refused(Stage::Plan, error, FailureReason::NotARegularFile)
}

/// Why an item is not in the archive.
pub(crate) enum Stuck {
    Item(Failed),
    Archive(io::Error),
}

impl From<Failed> for Stuck {
    fn from(failed: Failed) -> Stuck {
        Stuck::Item(failed)
    }
}

/// A file as it is packed: it counts what is read, waits while the job is paused, and ends when it is
/// cancelled.
struct Counted<'a, 'e> {
    ctx: &'a mut Ctx<'e>,
    from: &'a mut dyn ReadStream,
    path: &'a VPath,
    large: bool,
    started: bool,
}

impl Read for Counted<'_, '_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.ctx.check().is_err() {
            return Err(io::Error::other("cancelled"));
        }
        let len = self.from.read(buf)?;
        let first = !std::mem::replace(&mut self.started, true);
        self.ctx
            .add_bytes(len as u64, self.path, self.large && first);
        Ok(len)
    }
}

pub(crate) fn no_free_name(path: &VPath) -> Failed {
    let error = Error::io("pack", path.clone(), io::ErrorKind::AlreadyExists.into());
    Failed::refused(Stage::Conflict, error, FailureReason::NoFreeName)
}

/// A path that cannot be made, at the step where it is.
trait AtPlan<T> {
    fn at_plan(self) -> Result<T, Failed>;
    fn at_read(self) -> Result<T, Failed>;
}

impl<T> AtPlan<T> for Result<T, PathError> {
    fn at_plan(self) -> Result<T, Failed> {
        self.map_err(|error| Failed::new(Stage::Plan, error.into()))
    }

    fn at_read(self) -> Result<T, Failed> {
        self.map_err(|error| Failed::new(Stage::Read, error.into()))
    }
}
