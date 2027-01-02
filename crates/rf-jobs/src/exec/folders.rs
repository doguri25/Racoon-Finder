//! Making many empty folders in one job (EDU-02), and taking them away again (OPS-12).
//!
//! What has one of the names already is what the job was asked for, or something of the user's: either way
//! it is passed over, and no numbered folder comes beside it. Only what the job has made itself is in its
//! record, so that an undo never takes away a folder that was there before, and of its own it takes only
//! those that are empty still.

use std::ffi::OsString;
use std::ops::ControlFlow;

use rf_core::{ErrorKind, VPath};

use super::simple::name_issue;
use super::undo::take_away;
use super::{At, Attempt, Ctx, Failed};
use crate::preflight::FsKind;
use crate::report::{Stage, Totals};
use crate::spec::{CreateKind, ErrorPolicy};
use crate::undo::UndoRecord;

/// A folder that cannot be made, or taken away, is reported, and the job goes on to the next one.
const ERRORS: ErrorPolicy = ErrorPolicy::Continue;

/// Makes a folder in `parent` for each of `names`, one step each, in order. The plan counts all of them.
///
/// A name that is taken, whatever has it, is skipped, and so is the second of two names that are one to
/// the disk. A name that leads anywhere but to an item of `parent`, or that the file system cannot keep
/// ([`name_issue`]), fails alone, before anything is asked of the disk. Every failure is `Stage::Create`
/// and names the folder that was to be made, or `parent` where the name gives none.
///
/// What was made is in the outputs, and the undo record is `UndoRecord::FoldersMade`, also of a job that
/// was cancelled in the middle.
pub(crate) fn run(ctx: &mut Ctx<'_>, parent: &VPath, names: &[OsString]) {
    plan(ctx, names.len());
    let mut made = Vec::new();
    for name in names {
        let place = parent.join(name);
        let target = place.as_ref().unwrap_or(parent).clone();
        let step = ctx.attempt(ERRORS, None, Some(&target), |ctx| {
            ctx.check().at(Stage::Create)?;
            let path = parent
                .join(name)
                .map_err(|error| Failed::new(Stage::Create, error.into()))?;
            let provider = ctx.provider(parent).at(Stage::Create)?;
            let fs = FsKind::from_fs_name(provider.fs_name(parent).as_deref());
            if let Some(issue) = name_issue(name, &path, fs, ctx.env.naming_os) {
                return Err(Failed::issue(Stage::Create, issue));
            }
            make(ctx, &path, Stage::Create)
        });
        if count(ctx, &step, target, &mut made).is_break() {
            break;
        }
    }
    made_all(ctx, made);
}

/// Undoes `FoldersMade`: takes away each of the folders `at` that is empty still, one step each. One with
/// anything in it stays, whatever that is, and fails as `Stage::Undo` with `DirectoryNotEmpty`; so does
/// an item of another kind that took its place, with the reason `ChangedSinceCreated`. One that is gone is
/// skipped. The undo's record makes those again that it took away (`UndoRecord::FoldersRemoved`).
pub(crate) fn undo(ctx: &mut Ctx<'_>, at: &[VPath]) {
    plan(ctx, at.len());
    let mut removed = Vec::new();
    for path in at {
        let step = ctx.attempt(ERRORS, Some(path), None, |ctx| {
            take_away(ctx, path, CreateKind::Dir)
        });
        if count(ctx, &step, path.clone(), &mut removed).is_break() {
            break;
        }
    }
    if !removed.is_empty() {
        ctx.report.undo = Some(UndoRecord::FoldersRemoved { at: removed });
    }
}

/// Undoes `FoldersRemoved` (a redo): makes each of the folders `at` again at its own place, one step
/// each. What has come to that place since stays, and the folder is skipped, as [`run`] does it. A
/// failure is `Stage::Undo`, and the record is `UndoRecord::FoldersMade` again.
pub(crate) fn make_again(ctx: &mut Ctx<'_>, at: &[VPath]) {
    plan(ctx, at.len());
    let mut made = Vec::new();
    for path in at {
        let step = ctx.attempt(ERRORS, None, Some(path), |ctx| {
            ctx.check().at(Stage::Undo)?;
            make(ctx, path, Stage::Undo)
        });
        if count(ctx, &step, path.clone(), &mut made).is_break() {
            break;
        }
    }
    made_all(ctx, made);
}

fn plan(ctx: &mut Ctx<'_>, folders: usize) {
    ctx.planned(Totals {
        files: 0,
        dirs: folders as u64,
        bytes: 0,
    });
}

/// Makes the folder `path`: `false` when something is there. Only a `NotFound` from `stat` makes a place
/// free, since one that cannot be looked at may well be taken; and another program may have made
/// something there since then, which is not the job's.
fn make(ctx: &mut Ctx<'_>, path: &VPath, stage: Stage) -> Result<bool, Failed> {
    let provider = ctx.provider(path).at(stage)?;
    ctx.working_on(path);
    match provider.stat(path) {
        Ok(_) => return Ok(false),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(Failed::new(stage, error)),
    }
    match provider.create_dir(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(Failed::new(stage, error)),
    }
}

/// Counts what came of the `step` at `path`, and adds `path` to `done` when something was done there.
/// `Break` once the job has stopped.
fn count(
    ctx: &mut Ctx<'_>,
    step: &Attempt<bool>,
    path: VPath,
    done: &mut Vec<VPath>,
) -> ControlFlow<()> {
    match step {
        Attempt::Done(true) => {
            done.push(path);
            ctx.item_done(false, true);
        }
        Attempt::Done(false) => ctx.report.skipped += 1,
        Attempt::Skipped => {}
        Attempt::Stop => return ControlFlow::Break(()),
    }
    ControlFlow::Continue(())
}

/// The folders `made` are the outputs of the job and what its undo takes away.
fn made_all(ctx: &mut Ctx<'_>, made: Vec<VPath>) {
    if !made.is_empty() {
        ctx.report.outputs.clone_from(&made);
        ctx.report.undo = Some(UndoRecord::FoldersMade { at: made });
    }
}
