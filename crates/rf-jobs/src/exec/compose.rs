//! Joining the split letters of names (I18N-04): `ㅎㅏㄴㄱㅡㄹ.txt`, as macOS writes it, becomes `한글.txt`
//! (see [`composed`]). Nothing but names changes, and none ever takes the place of another item: a
//! name that is taken fails with `AlreadyExists`, and both items stay as they are.
//!
//! A folder is renamed after what is in it, so that the paths found in it hold until their turn. The
//! undo goes the other way round.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::iter::successors;
use std::ops::ControlFlow;
use std::sync::Arc;

use rf_core::{Entry, EntryKind, Error, ErrorKind, VPath, VolumeId};
use rf_vfs::{Provider, RenameMode, composed};

use super::simple::ERRORS;
use super::{
    At, Attempt, Ctx, Failed, Level, on_another_volume, other_volume, too_deep, volume_of,
};
use crate::report::{ItemFailure, Stage, Totals};
use crate::spec::FolderNames;
use crate::undo::{MovedItem, UndoRecord};

/// The names that a job has given, each by the path its item had before.
type Given = HashMap<VPath, OsString>;

/// What a job has done.
#[derive(Default)]
struct Done {
    /// In the order it was done.
    items: Vec<MovedItem>,
    given: Given,
}

impl Done {
    fn note(&mut self, from: VPath, to: VPath) {
        let name = to.file_name().map(OsStr::to_owned);
        self.given.extend(name.map(|name| (from.clone(), name)));
        self.items.push(MovedItem { from, to });
    }
}

/// A name to give.
struct Rename {
    from: VPath,
    to: VPath,
    is_dir: bool,
}

/// What the plan has found.
#[derive(Default)]
struct Found {
    /// What is in a folder comes before the folder.
    renames: Vec<Rename>,
    /// Those of `renames`: an item of the job may be in another.
    seen: HashSet<VPath>,
}

impl Found {
    /// Notes the item at `path`, which `entry` describes, if its name is split.
    fn note(&mut self, path: &VPath, entry: &Entry) {
        let Some(to) = joined(path) else {
            return;
        };
        if self.seen.insert(path.clone()) {
            self.renames.push(Rename {
                from: path.clone(),
                to,
                is_dir: entry.kind == EntryKind::Dir,
            });
        }
    }
}

/// Joins the letters of the names of `items` and, with `inside`, of everything in the folders among
/// them. A link is renamed itself and never followed, and a folder that another volume is mounted
/// on is not entered (`OtherVolume`).
///
/// The plan looks for the names and counts them; one that cannot be looked at fails and the rest goes
/// on. An item that is not there, while one with its joined name is, was joined by a run that was cut
/// off: the job goes on with that. An item of an archive is refused (`Unsupported`).
///
/// The outputs are where `items` are in the end, and the record that undoes the job is
/// [`UndoRecord::RenamedMany`], also after a cancel. It has what runs of the job that were cut off did
/// of `before`, the names they were giving.
pub(crate) fn run_compose(
    ctx: &mut Ctx<'_>,
    items: &[VPath],
    inside: bool,
    before: &[FolderNames],
) {
    let mut done = done_of(ctx, before);
    compose(ctx, items, inside, &mut done);
    // A folder has got its name after what is in it: that is somewhere else now.
    for failure in &mut ctx.report.failures {
        let ItemFailure { source, target, .. } = failure;
        for path in [source, target].into_iter().flatten() {
            *path = now_at(path, &done.given);
        }
    }
    if !done.items.is_empty() {
        ctx.report.undo = Some(UndoRecord::RenamedMany { items: done.items });
    }
}

/// What of `before` is done: the folder has the item under its new name, and none under the old one. The
/// folders are looked at from the outside in, each where it is now, and one that cannot be listed has
/// nothing done in it.
fn done_of(ctx: &Ctx<'_>, before: &[FolderNames]) -> Done {
    let mut done = Done::default();
    let mut listed: HashMap<VPath, HashSet<OsString>> = HashMap::new();
    for FolderNames { folder, names } in before.iter().rev() {
        let there = now_at(folder, &done.given);
        let there = listed.entry(there).or_insert_with_key(|folder| {
            let found = ctx
                .provider(folder)
                .and_then(|provider| ctx.list(&*provider, folder));
            let found = found.unwrap_or_default().into_iter();
            found.map(|entry| entry.name).collect()
        });
        for name in names.iter().rev() {
            let Ok(from) = folder.join(name) else {
                continue;
            };
            // A run that went on with the job had it in its plan again.
            if done.given.contains_key(&from) || there.contains(OsStr::new(name)) {
                continue;
            }
            if let Some(to) = joined(&from)
                && to.file_name().is_some_and(|name| there.contains(name))
            {
                done.note(from, to);
            }
        }
    }
    done.items.reverse();
    done
}

/// Plans and does what [`run_compose`] says, and notes in `done` what is done.
fn compose(ctx: &mut Ctx<'_>, items: &[VPath], inside: bool, done: &mut Done) {
    let mut found = Found::default();
    let mut tops = Vec::with_capacity(items.len());
    // What is in another item first.
    let mut order: Vec<_> = items.iter().enumerate().collect();
    order.sort_by_cached_key(|(_, item)| std::cmp::Reverse(depth(item)));
    for (at, item) in order {
        let looked = ctx.attempt(ERRORS, Some(item), None, |ctx| {
            look(ctx, &now_at(item, &done.given))
        });
        let (provider, path, entry) = match looked {
            Attempt::Done(looked) => looked,
            Attempt::Skipped => continue,
            Attempt::Stop => return,
        };
        if inside
            && entry.kind == EntryKind::Dir
            && search(ctx, &mut found, &*provider, &path, &entry, Level::TOP, None).is_break()
        {
            return;
        }
        found.note(&path, &entry);
        tops.push((at, path));
    }
    let mut totals = Totals::default();
    for rename in &found.renames {
        count(&mut totals, rename.is_dir);
    }
    ctx.planned(totals);
    if !found.renames.is_empty() {
        ctx.note_names(by_folder(&found.renames));
    }
    for Rename { from, to, is_dir } in found.renames {
        match rename(ctx, &from, &to) {
            Attempt::Done(()) => {}
            Attempt::Skipped => continue,
            Attempt::Stop => break,
        }
        ctx.item_done(!is_dir, is_dir);
        done.note(from, to);
    }
    tops.sort_by_key(|(at, _)| *at);
    let ends = tops.iter().map(|(_, path)| now_at(path, &done.given));
    ctx.report.outputs.extend(ends);
}

/// What `renames` change, in their order.
fn by_folder(renames: &[Rename]) -> Vec<FolderNames> {
    let mut folders: Vec<FolderNames> = Vec::new();
    for rename in renames {
        // A name that is split is text.
        let name = rename.from.file_name().and_then(OsStr::to_str);
        let (Some(folder), Some(name)) = (rename.from.parent(), name) else {
            continue;
        };
        match folders.last_mut() {
            Some(last) if last.folder == folder => last.names.push(name.to_owned()),
            _ => folders.push(FolderNames {
                folder,
                names: vec![name.to_owned()],
            }),
        }
    }
    folders
}

/// Gives back the names that a job has changed, the last one first. An item that has its old name
/// already was given it by a run that was cut off, and is in the record as the others are.
///
/// What cannot get its old name back keeps the new one, and what is in it is still looked for there.
/// The record gives the names forth again.
pub(super) fn undo(ctx: &mut Ctx<'_>, items: &[MovedItem]) {
    // Those not undone yet.
    let mut given: Given = items
        .iter()
        .filter_map(|item| Some((item.from.clone(), item.to.file_name()?.to_owned())))
        .collect();
    let mut totals = Totals::default();
    let is_dir: Vec<_> = items
        .iter()
        .map(|item| {
            let is_dir = is_dir_at(ctx, &now_at(&item.from, &given));
            count(&mut totals, is_dir);
            is_dir
        })
        .collect();
    ctx.planned(totals);
    let mut back = Vec::new();
    for (item, is_dir) in items.iter().zip(is_dir).rev() {
        let from = in_folder_now(&item.to, &given);
        let to = in_folder_now(&item.from, &given);
        if is_back(ctx, &from, &to) {
            ctx.report.skipped += 1;
            given.remove(&item.from);
            back.push(MovedItem { from, to });
            continue;
        }
        match rename(ctx, &from, &to) {
            Attempt::Done(()) => {}
            Attempt::Skipped => continue,
            Attempt::Stop => break,
        }
        ctx.item_done(!is_dir, is_dir);
        given.remove(&item.from);
        back.push(MovedItem { from, to });
    }
    if !back.is_empty() {
        ctx.report.undo = Some(UndoRecord::RenamedMany { items: back });
    }
}

/// One step of a job: `from` is called `to`, which is never replaced.
fn rename(ctx: &mut Ctx<'_>, from: &VPath, to: &VPath) -> Attempt<()> {
    ctx.attempt(ERRORS, Some(from), Some(to), |ctx| {
        ctx.check().at(Stage::Rename)?;
        let provider = ctx.provider(from).at(Stage::Rename)?;
        ctx.working_on(from);
        provider
            .rename(from, to, RenameMode::NoReplace)
            .at(Stage::Rename)
    })
}

/// The item `path` of the job, where it is now.
fn look(ctx: &Ctx<'_>, path: &VPath) -> Result<(Arc<dyn Provider>, VPath, Entry), Failed> {
    ctx.check().at(Stage::Plan)?;
    if path.holder().is_some() {
        let error = Error::Unsupported(format!("{path} is in an archive; its name is left"));
        return Err(Failed::new(Stage::Plan, error));
    }
    let provider = ctx.provider(path).at(Stage::Plan)?;
    let error = match provider.stat(path) {
        Ok(entry) => return Ok((provider, path.clone(), entry)),
        Err(error) => error,
    };
    if ctx.is_gone(&error)
        && let Some(joined) = joined(path)
        && let Ok(entry) = provider.stat(&joined)
    {
        return Ok((provider, joined, entry));
    }
    Err(Failed::new(Stage::Plan, error))
}

/// Notes in `found` what in the folder `dir` of `provider`, which `entry` describes, has a split name;
/// `level` says how far below an item of the job it is, and `above` is the volume of the folder it is
/// in. `Break` once the job is cancelled.
fn search(
    ctx: &mut Ctx<'_>,
    found: &mut Found,
    provider: &dyn Provider,
    dir: &VPath,
    entry: &Entry,
    level: Level<'_>,
    above: Option<VolumeId>,
) -> ControlFlow<()> {
    if let Some(refused) = too_deep(ctx, level, ERRORS, dir, None) {
        return flow(&refused);
    }
    let volume = volume_of(provider, dir, entry);
    let listed = ctx.attempt(ERRORS, Some(dir), None, |ctx| {
        ctx.check().at(Stage::Plan)?;
        if on_another_volume(above, volume) {
            return Err(other_volume(Stage::Plan, dir));
        }
        ctx.list(provider, dir).at(Stage::Plan)
    });
    let children = match listed {
        Attempt::Done(children) => children,
        Attempt::Skipped => return ControlFlow::Continue(()),
        Attempt::Stop => return ControlFlow::Break(()),
    };
    let here = level.enter(None);
    for child in &children {
        let is_dir = child.kind == EntryKind::Dir;
        // Most are neither, and need no path.
        if !is_dir && composed(&child.name).is_none() {
            continue;
        }
        let Ok(path) = dir.join(&child.name) else {
            continue;
        };
        if is_dir {
            search(ctx, found, provider, &path, child, here.below(), volume)?;
        }
        found.note(&path, child);
    }
    ControlFlow::Continue(())
}

/// The flow after an attempt that ends no differently whether it worked or not.
fn flow<T>(attempt: &Attempt<T>) -> ControlFlow<()> {
    match attempt {
        Attempt::Stop => ControlFlow::Break(()),
        Attempt::Done(_) | Attempt::Skipped => ControlFlow::Continue(()),
    }
}

/// `path` with its own name joined, when that is split.
fn joined(path: &VPath) -> Option<VPath> {
    path.parent()?.join(composed(path.file_name()?)?).ok()
}

/// How many folders `path` is below.
fn depth(path: &VPath) -> usize {
    successors(path.parent(), VPath::parent).count()
}

/// Where the item is that was at `path` before the names of `given` were given.
fn now_at(path: &VPath, given: &Given) -> VPath {
    let now = in_folder_now(path, given);
    let renamed = given
        .get(path)
        .and_then(|name| now.parent()?.join(name).ok());
    renamed.unwrap_or(now)
}

/// `path` in the folder it was in, where that is now that the names of `given` are given.
fn in_folder_now(path: &VPath, given: &Given) -> VPath {
    let moved = || {
        let parent = path.parent()?;
        // Nothing above most has got another name.
        if !successors(path.parent(), VPath::parent).any(|folder| given.contains_key(&folder)) {
            return None;
        }
        now_at(&parent, given).join(path.file_name()?).ok()
    };
    moved().unwrap_or_else(|| path.clone())
}

/// Whether the item that is to go from `from` back to `to` is there already.
fn is_back(ctx: &Ctx<'_>, from: &VPath, to: &VPath) -> bool {
    let Ok(provider) = ctx.provider(from) else {
        return false;
    };
    let gone = provider.stat(from).err();
    gone.is_some_and(|error| error.kind() == ErrorKind::NotFound) && provider.stat(to).is_ok()
}

/// Whether the item at `path`, if any, is a folder; `false` when it cannot be told.
fn is_dir_at(ctx: &Ctx<'_>, path: &VPath) -> bool {
    let entry = ctx.provider(path).and_then(|provider| provider.stat(path));
    entry.is_ok_and(|entry| entry.kind == EntryKind::Dir)
}

/// Counts one folder (`is_dir`) or one file in `totals`.
fn count(totals: &mut Totals, is_dir: bool) {
    if is_dir {
        totals.dirs += 1;
    } else {
        totals.files += 1;
    }
}
