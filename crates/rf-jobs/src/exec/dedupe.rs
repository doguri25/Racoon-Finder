//! Leaving one of the files alike (DUP-03): the others go to the trash, and with
//! [`DedupeAct::Link`] each of their names becomes another one of the file that stays, a hard link.
//!
//! Between the search and the job anything may have changed. Nobody is asked: a file gives way only
//! while it is what was found, by its size, time and identity, and only while the one that stays is
//! too. That one is looked at right before each file goes, and once more after: the two may be one file
//! by two paths (a share under a letter and by its name) that nothing told apart before, and then
//! neither is there any more. The file comes back from the trash in that case.
//!
//! A link is made under a temporary name of the job first. A disk that has none fails there, with
//! nothing changed, and from then on the content is in the folder in any case. Then the file goes to the
//! trash, and the link gets its name, which it never takes from anything that has come there meanwhile.
//! When it does not get it, the file comes back.
//!
//! A run that goes on after one that was cut off does not know what that one sent to the trash. It gives
//! a name that has no file the link, which its undo leaves there: nothing would be left at the name.

use std::collections::HashSet;
use std::io;
use std::ops::ControlFlow;
use std::time::SystemTime;

use rf_core::{Entry, EntryKind, Error, ErrorKind, VPath};
use rf_vfs::{Provider, RenameMode};

use super::{At, Attempt, Ctx, Failed, TempGuard, rename, sync};
use crate::report::{FailureReason, Stage, Totals};
use crate::spec::{DedupeAct, DedupeSpec};
use crate::undo::{CopiedBy, CreatedItem, SyncedBy, TrashedItem, UndoRecord};

/// Does what `spec` says, file by file. The undo record is that of a trash, and that of a sync for links:
/// the files went to the trash, and the links came in their places.
pub(crate) fn run_dedupe(ctx: &mut Ctx<'_>, spec: &DedupeSpec) {
    let files: usize = spec.alike.iter().map(|alike| alike.go.len()).sum();
    ctx.planned(Totals {
        files: u64::try_from(files).unwrap_or(u64::MAX),
        ..Totals::default()
    });
    let mut done = Done::default();
    let turns = spec.alike.iter().flat_map(|alike| {
        let of_one = |go| Turn::new(spec, &alike.keep, go);
        alike.go.iter().map(of_one)
    });
    for turn in turns {
        if give_way(ctx, turn, &mut done).is_break() {
            break;
        }
    }
    // Once the journal says that the job is over, nobody looks for a name that a disk did not keep.
    rename::flush(ctx, &done.folders);
    ctx.report.undo = done.record(spec.act);
}

/// What the job did.
#[derive(Default)]
struct Done {
    /// The files that are in the trash.
    sent: Vec<TrashedItem>,
    /// The links that came in their places.
    links: Vec<CreatedItem>,
    /// The folders links were made in.
    folders: HashSet<VPath>,
}

impl Done {
    fn record(self, act: DedupeAct) -> Option<UndoRecord> {
        let sent = UndoRecord::Trashed { items: self.sent };
        match act {
            DedupeAct::Trash => (sent.item_count() > 0).then_some(sent),
            DedupeAct::Link => {
                let links = UndoRecord::Copied {
                    created: self.links,
                    overwritten: 0,
                    at: Some(SystemTime::now()).filter(|now| *now >= SystemTime::UNIX_EPOCH),
                    by: CopiedBy::Copy,
                };
                sync::synced(SyncedBy::Links, [sent, links])
            }
        }
    }
}

/// How the turn of a file ended.
enum Gone {
    /// There was nothing to do: it is not there any more, or is another name of the one that stays.
    Before,
    /// It went, and this came in its place.
    Away(Option<CreatedItem>),
}

/// The turn of one file to give way.
struct Turn<'a> {
    spec: &'a DedupeSpec,
    keep: &'a CreatedItem,
    go: &'a CreatedItem,
    /// The file, while it is in the trash.
    sent: Option<TrashedItem>,
    /// Whether the name may be without a file because this job, or a run of it before, took that away.
    begun: bool,
}

/// Has the file of `turn` give way, as one step of the job.
fn give_way(ctx: &mut Ctx<'_>, mut turn: Turn<'_>, done: &mut Done) -> ControlFlow<()> {
    let path = &turn.go.path;
    let gone = ctx.attempt(turn.spec.errors, Some(path), None, |ctx| turn.take(ctx));
    // Without its file a link stays when the job is undone.
    let known = turn.sent.is_some();
    done.sent.extend(turn.sent);
    match gone {
        Attempt::Done(Gone::Before) => ctx.report.skipped += 1,
        Attempt::Done(Gone::Away(link)) => {
            if let Some(link) = link {
                done.folders.extend(path.parent());
                done.links.extend(known.then_some(link));
            }
            ctx.item_done(true, false);
        }
        Attempt::Skipped => {}
        Attempt::Stop => return ControlFlow::Break(()),
    }
    ControlFlow::Continue(())
}

impl<'a> Turn<'a> {
    fn new(spec: &'a DedupeSpec, keep: &'a CreatedItem, go: &'a CreatedItem) -> Turn<'a> {
        Turn {
            spec,
            keep,
            go,
            sent: None,
            begun: spec.resumed,
        }
    }

    /// One try, which begins anew where the one before it was broken off.
    fn take(&mut self, ctx: &mut Ctx<'_>) -> Result<Gone, Failed> {
        ctx.check().at(Stage::Delete)?;
        let provider = ctx.provider(&self.go.path).at(Stage::Delete)?;
        let provider = &*provider;
        ctx.working_on(&self.go.path);
        self.give_back(provider);
        let there = match self.look(ctx, provider)? {
            Look::There(there) => there,
            Look::Over(gone) => return Ok(gone),
        };
        match self.spec.act {
            DedupeAct::Trash if there => {
                self.send(ctx, provider)?;
                match look_at_kept(ctx, self.keep, &self.go.path) {
                    Ok(_) => Ok(Gone::Away(None)),
                    Err(failed) => Err(self.gives_back(ctx, provider, failed)),
                }
            }
            // It is in the trash since the try before.
            DedupeAct::Trash => Ok(Gone::Away(None)),
            DedupeAct::Link => self.link(ctx, provider),
        }
    }

    /// Looks whether the file may go now, and whether it is there at all. Fails when it is not what was
    /// found, or when the one that stays is not, or is this very file.
    fn look(&self, ctx: &Ctx<'_>, provider: &dyn Provider) -> Result<Look, Failed> {
        let path = &self.go.path;
        let links = self.spec.act == DedupeAct::Link;
        let now = match provider.stat(path) {
            Ok(now) => Some(now),
            Err(error) if ctx.is_gone(&error) => None,
            Err(error) => return Err(Failed::new(Stage::Delete, error)),
        };
        let taken = self.sent.is_some() || (links && self.begun);
        if now.is_none() && !taken {
            return Ok(Look::Over(Gone::Before));
        }
        let kept = match look_at_kept(ctx, self.keep, path) {
            // This run or one before it has the file in the trash.
            Err(failed) if now.is_none() && failed.reason.is_some() => {
                return Err(only_in_trash(failed));
            }
            kept => kept?,
        };
        let Some(now) = now else {
            return Ok(Look::There(false));
        };
        let this = CreatedItem::from_entry(path.clone(), &now);
        let is_one = this.identity.is_some() && this.identity == kept.identity;
        let was_another = self.go.identity.is_some_and(|it| Some(it) != this.identity);
        if links && is_one && self.sent.is_some() {
            // The try before gave the link its name, though it was told that it did not.
            return Ok(Look::Over(Gone::Away(Some(this))));
        }
        if links && is_one && was_another {
            // A run before this one did it.
            return Ok(Look::Over(Gone::Before));
        }
        if is_one || *path == self.keep.path {
            return Err(none_left(self.keep, path));
        }
        if !is_as_found(self.go, &now) {
            let error =
                Error::Unsupported(format!("{path} changed since it was found to be alike"));
            let reason = FailureReason::ChangedSinceFound;
            return Err(Failed::refused(Stage::Delete, error, reason));
        }
        Ok(Look::There(true))
    }

    /// Makes the link under a temporary name, and puts it in the place of the file.
    fn link(&mut self, ctx: &mut Ctx<'_>, provider: &dyn Provider) -> Result<Gone, Failed> {
        let path = &self.go.path;
        let temp = ctx.temp_for(path)?;
        if let Err(error) = provider.hard_link(&self.keep.path, &temp) {
            let mut failed = match error.kind() {
                ErrorKind::CrossesDevices => {
                    Failed::refused(Stage::Write, error, FailureReason::OtherVolume)
                }
                _ if has_all_its_names(&error) => {
                    Failed::refused(Stage::Write, error, FailureReason::NoMoreNames)
                }
                _ => Failed::new(Stage::Write, error),
            };
            // A drive that went away may have made it.
            ctx.sweeps(&mut failed, &temp);
            return Err(failed);
        }
        let mut guard = TempGuard::new(ctx, provider, &temp, Some(path));
        let mut done = self.put_in_place(ctx, provider, &temp);
        let stays = match &mut done {
            Ok(Gone::Away(_)) => true,
            Ok(Gone::Before) => false,
            Err(failed) => ctx.sweeps(failed, &temp),
        };
        if stays {
            guard.disarm();
        }
        done
    }

    /// Sends the file to the trash, and gives `temp`, another name of the one that stays, its name.
    fn put_in_place(
        &mut self,
        ctx: &mut Ctx<'_>,
        provider: &dyn Provider,
        temp: &VPath,
    ) -> Result<Gone, Failed> {
        let path = &self.go.path;
        let link = provider.stat(temp).at(Stage::Write)?;
        // The link took its time: both are looked at once more, and what it leads to.
        let there = match self.look(ctx, provider)? {
            Look::There(there) => there,
            Look::Over(gone) => return Ok(gone),
        };
        if !is_as_found(self.keep, &link) {
            return Err(none_left(self.keep, path));
        }
        if there {
            self.send(ctx, provider)?;
            if let Err(failed) = look_at_kept(ctx, self.keep, path)
                && self.give_back(provider)
            {
                return Err(failed);
            }
        }
        let made = CreatedItem::from_entry(path.clone(), &link);
        if let Err(error) = provider.rename(temp, path, RenameMode::NoReplace)
            && !has_its_name(provider, temp, &made)
        {
            return Err(self.gives_back(ctx, provider, Failed::new(Stage::Commit, error)));
        }
        ctx.lately.link(self.keep, path, temp);
        Ok(Gone::Away(Some(made)))
    }

    /// Sends the file to the trash. An error of a trash that took it all the same is a warning when its
    /// name waits for a link: that has to come, and nobody can tell where the file is.
    fn send(&mut self, ctx: &mut Ctx<'_>, provider: &dyn Provider) -> Result<(), Failed> {
        let path = &self.go.path;
        self.begun = true;
        match ctx.send(provider, path) {
            Ok(sent) => self.sent = sent,
            Err(failed) => {
                let is_gone = provider.stat(path).is_err_and(|error| ctx.is_gone(&error));
                if !is_gone || self.spec.act == DedupeAct::Trash {
                    return Err(failed);
                }
                ctx.warn(failed, Some(path), None);
            }
        }
        Ok(())
    }

    /// Puts the file back in its place since its turn `failed`, which says so when it stays in the trash.
    fn gives_back(&mut self, ctx: &Ctx<'_>, provider: &dyn Provider, failed: Failed) -> Failed {
        if self.give_back(provider) {
            return failed;
        }
        let stays = match provider.stat(&self.go.path) {
            // Something else has come there.
            Ok(_) => self.sent.is_some(),
            Err(error) => ctx.is_gone(&error),
        };
        if stays { only_in_trash(failed) } else { failed }
    }

    /// Puts the file back in its place when it is in the trash, and says whether it did. What cannot go
    /// back stays there, and the undo has it.
    fn give_back(&mut self, provider: &dyn Provider) -> bool {
        let Some(TrashedItem {
            original,
            location: Some(location),
            ..
        }) = &self.sent
        else {
            return false;
        };
        let back = provider.restore_trashed(location, original).is_ok();
        if back {
            self.sent = None;
        }
        back
    }
}

/// What a look at a file and at the one that stays says.
enum Look {
    /// The file may go, or (`false`) its name waits for what is to come there.
    There(bool),
    /// Its turn is over.
    Over(Gone),
}

/// What `keep`, the file that stays, is now. Fails when it is not what was found, so that nothing would be
/// left of what is at `path`.
pub(super) fn look_at_kept(
    ctx: &Ctx<'_>,
    keep: &CreatedItem,
    path: &VPath,
) -> Result<CreatedItem, Failed> {
    let provider = ctx.provider(&keep.path).at(Stage::Read)?;
    match provider.stat(&keep.path) {
        Ok(now) if is_as_found(keep, &now) => Ok(CreatedItem::from_entry(keep.path.clone(), &now)),
        Ok(_) => Err(none_left(keep, path)),
        Err(error) if ctx.is_gone(&error) => Err(none_left(keep, path)),
        Err(error) => Err(Failed::new(Stage::Read, error)),
    }
}

/// Whether `now` is the file `found`. What was not known of it then says nothing.
fn is_as_found(found: &CreatedItem, now: &Entry) -> bool {
    let kind = now.kind;
    let now = CreatedItem::from_entry(found.path.clone(), now);
    kind == EntryKind::File
        && now.size == found.size
        && now.modified == found.modified
        && (found.identity.is_none() || now.identity == found.identity)
}

/// The failure of `path`, which stays, since `keep` is not there to stay in its stead.
fn none_left(keep: &CreatedItem, path: &VPath) -> Failed {
    let kept = &keep.path;
    let error = Error::Unsupported(format!(
        "{kept} is not there as it was found, or is the same file; {path} is left as it is"
    ));
    Failed::refused(Stage::Delete, error, FailureReason::NoneWouldBeLeft)
}

/// `failed` of a file that is in the trash, while nothing is at its name.
fn only_in_trash(failed: Failed) -> Failed {
    Failed {
        reason: Some(Box::new(FailureReason::OnlyInTrash)),
        ..failed
    }
}

/// Whether `error` says that a file can have no more names.
fn has_all_its_names(error: &Error) -> bool {
    matches!(error, Error::Io { source, .. } if source.kind() == io::ErrorKind::TooManyLinks)
}

/// Whether the link `made` has its name and `temp` is gone, though the rename answered with an error, as
/// a server may.
fn has_its_name(provider: &dyn Provider, temp: &VPath, made: &CreatedItem) -> bool {
    let gone = |error: Error| error.kind() == ErrorKind::NotFound;
    provider.stat(temp).is_err_and(gone)
        && provider
            .stat(&made.path)
            .is_ok_and(|now| is_as_found(made, &now))
}
