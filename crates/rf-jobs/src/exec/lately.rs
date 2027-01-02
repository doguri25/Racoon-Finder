//! What a job has put on a drive lately (XFER-10). A system writes the names of new files to a drive
//! some time after it was asked to, so a drive that is pulled out and put back may lack the last ones,
//! which the job has counted as done. It makes them again before it goes on.
//!
//! A server that the line to broke may have given a file its name or not, and may have put the one that it
//! replaces aside for that. It is asked to do it once more, and then knows.

use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

use rf_core::{Entry, EntryKind, Error, ErrorKind, RemoteProblem, Scheme, VPath};
use rf_vfs::{MetadataPatch, Provider, RenameMode};

use super::file::{Source, copy_file};
use super::{At, Ctx, Failed, dedupe, transfer};
use crate::copies::{Compared, same_file};
use crate::report::Stage;
use crate::undo::CreatedItem;

/// How long ago something was made that a drive has surely kept: every system writes out what it holds
/// back within half a minute.
const LATELY: Duration = Duration::from_secs(120);

/// The most items that are remembered.
const MOST: usize = 20_000;

/// Something the job has made.
#[derive(Debug)]
enum Put {
    File(Box<Committed>),
    Dir(VPath),
    /// The name `path` became another one of the file `file`, and was `temp` before.
    Link {
        file: CreatedItem,
        path: VPath,
        temp: VPath,
    },
    /// The folder `path` got what `source`, which `entry` describes, has besides its children.
    DirDone {
        source: VPath,
        entry: Box<Entry>,
        path: VPath,
    },
}

/// A file or link that got its name, or an item that was renamed to its target.
#[derive(Clone, Debug)]
pub(super) struct Committed {
    pub source: VPath,
    pub entry: Entry,
    pub target: VPath,
    /// The name it had before: a temporary one, or its place at the source.
    pub temp: VPath,
    pub commit: RenameMode,
    /// What it replaced.
    pub over: Option<Entry>,
}

impl Committed {
    /// Whether `found`, at the target, is what was there before.
    fn is_undone(&self, found: &Entry) -> bool {
        self.over.as_ref().is_some_and(|over| {
            found.kind == over.kind
                && found.size == over.size
                && found.modified == over.modified
                && same_file(over, &self.entry) != Compared::Same
        })
    }

    /// Whether `found`, at the target, is this file.
    fn is(&self, found: &Entry) -> bool {
        found.kind == self.entry.kind
            && (found.kind != EntryKind::File || same_file(found, &self.entry) == Compared::Same)
            && !self.is_undone(found)
    }

    /// Whether it is at its target of `dst`, and not where it was before.
    pub(super) fn has_its_name(&self, dst: &dyn Provider) -> bool {
        is_missing(dst, &self.temp) && dst.stat(&self.target).is_ok_and(|found| self.is(&found))
    }

    /// Whether it is at its target of `dst` although the rename to there ended with `error`.
    pub(super) fn is_named_after(&self, error: &Error, dst: &dyn Provider) -> bool {
        if self.is_halfway(error, dst) {
            return dst.rename(&self.temp, &self.target, self.commit).is_ok();
        }
        self.has_its_name(dst)
    }

    /// Whether `error` may have left the rename where only the server of `dst` can tell how far it is. The
    /// same rename, asked for once more, then goes on, or says that it was done.
    fn is_halfway(&self, error: &Error, dst: &dyn Provider) -> bool {
        if self.target.scheme() != Scheme::Remote {
            return false;
        }
        match error.remote_problem() {
            Some(problem) => [RemoteProblem::Lost, RemoteProblem::Slow].contains(&problem),
            // The job ends. What was there before must not stay away for it.
            None => {
                error.kind() == ErrorKind::Cancelled
                    && self.commit == RenameMode::Replace
                    && is_missing(dst, &self.target)
            }
        }
    }

    /// Whether the rename can be asked for again after a wait for the server: what is to get the name is
    /// there and whole, and what has it is what it had then. The item itself that is moved is looked at
    /// anew by whoever moves it.
    fn can_be_named(&self, dst: &dyn Provider) -> bool {
        let is_whole = |found: &Entry| {
            found.kind == self.entry.kind
                && (found.kind != EntryKind::File || found.size == self.entry.size)
        };
        let is_free = match dst.stat(&self.target) {
            Ok(found) => self.is_undone(&found),
            Err(error) => error.kind() == ErrorKind::NotFound,
        };
        is_free && !self.is_the_source() && dst.stat(&self.temp).is_ok_and(|found| is_whole(&found))
    }

    /// Whether the item itself was renamed, and not a copy of it.
    pub(super) fn is_the_source(&self) -> bool {
        self.temp == self.source
    }
}

/// Whether `dst` says that nothing is at `path`.
fn is_missing(dst: &dyn Provider, path: &VPath) -> bool {
    let gone = |error: Error| error.kind() == ErrorKind::NotFound;
    dst.stat(path).is_err_and(gone)
}

#[derive(Debug, Default)]
pub(super) struct Lately {
    /// In the order they were made, so that a folder comes before what is in it.
    puts: VecDeque<(Instant, Put)>,
    /// The folders in which something was made again: their times are to be set again.
    remade: HashSet<VPath>,
    /// Temporary files the job could not remove, since their drive was gone.
    litter: Vec<VPath>,
    /// The item whose rename to its final name answered with an error, which may have done it.
    unsure: Option<Committed>,
    /// Another one, which a server has given its name after a wait.
    named: Option<Committed>,
}

impl Lately {
    fn note(&mut self, put: Put) {
        let now = Instant::now();
        let old = |(at, _): &(Instant, Put)| now.duration_since(*at) > LATELY;
        while self.puts.len() >= MOST || self.puts.front().is_some_and(old) {
            self.puts.pop_front();
        }
        self.puts.push_back((now, put));
    }

    pub(super) fn file(&mut self, file: Committed) {
        self.note(Put::File(Box::new(file)));
    }

    pub(super) fn link(&mut self, file: &CreatedItem, path: &VPath, temp: &VPath) {
        self.note(Put::Link {
            file: file.clone(),
            path: path.clone(),
            temp: temp.clone(),
        });
    }

    pub(super) fn dir(&mut self, path: &VPath) {
        self.note(Put::Dir(path.clone()));
    }

    pub(super) fn dir_done(&mut self, source: &VPath, entry: &Entry, path: &VPath) {
        self.note(Put::DirDone {
            source: source.clone(),
            entry: Box::new(entry.clone()),
            path: path.clone(),
        });
    }

    pub(super) fn litter(&mut self, temp: &VPath) {
        self.litter.push(temp.clone());
    }

    pub(super) fn unsure(&mut self, file: Committed) {
        self.unsure = Some(file);
    }

    /// The drive has written out the names in `folder`.
    pub(super) fn is_kept(&mut self, folder: &VPath) {
        self.puts.retain(|(_, put)| {
            let path = match put {
                Put::File(file) => &file.target,
                Put::Dir(path) | Put::Link { path, .. } | Put::DirDone { path, .. } => path,
            };
            path.parent().as_ref() != Some(folder)
        });
    }
}

impl Ctx<'_> {
    /// After a wait for a drive: makes again what the job put there lately and what is not there any
    /// more. What cannot be made again is a failure of its own. Fails only when the job is cancelled or
    /// the drive went again; the rest is then looked at the next time.
    pub(super) fn make_good(&mut self) -> Result<(), Failed> {
        self.name_again()?;
        self.sweep()?;
        let mut puts = std::mem::take(&mut self.lately.puts);
        while let Some((at, put)) = puts.pop_front() {
            let counted = self.counted();
            let made = self.put_again(&put);
            self.take_back_to(counted);
            let Err(mut failed) = made else {
                continue;
            };
            if failed.cause.kind() == ErrorKind::Cancelled || self.judge(&mut failed) {
                puts.push_front((at, put));
                puts.append(&mut self.lately.puts);
                self.lately.puts = puts;
                return Err(failed);
            }
            let failure = match &put {
                Put::File(file) => {
                    // It was counted when it was made.
                    self.report.done.files = self.report.done.files.saturating_sub(1);
                    failed.record(Some(&file.source), Some(&file.target))
                }
                Put::Link { path, .. } => {
                    self.report.done.files = self.report.done.files.saturating_sub(1);
                    failed.record(Some(path), None)
                }
                Put::Dir(path) | Put::DirDone { path, .. } => failed.record(None, Some(path)),
            };
            self.report.failures.push(failure);
        }
        self.lately.remade.clear();
        Ok(())
    }

    /// Asks a server once more to give the item its name that it may have been giving one when the line
    /// broke. Fails only when the server went again.
    fn name_again(&mut self) -> Result<(), Failed> {
        let is_remote = |file: &mut Committed| file.target.scheme() == Scheme::Remote;
        let Some(file) = self.lately.unsure.take_if(is_remote) else {
            return Ok(());
        };
        let dst = self.provider(&file.target).at(Stage::Commit)?;
        let is_gone = dst.stat(&file.temp).map(|_| false).or_else(|error| {
            let is_gone = error.kind() == ErrorKind::NotFound;
            if is_gone { Ok(true) } else { Err(error) }
        });
        let named = match is_gone {
            Ok(is_gone) if is_gone || file.can_be_named(&*dst) => {
                dst.rename(&file.temp, &file.target, file.commit)
            }
            // It is made again, or looked at by whoever moves it.
            Ok(_) => {
                self.lately.unsure = Some(file);
                return Ok(());
            }
            Err(error) => Err(error),
        };
        match named {
            Ok(()) => self.lately.named = Some(file),
            Err(error) => {
                let mut failed = Failed::new(Stage::Commit, error);
                self.lately.unsure = Some(file);
                if self.judge(&mut failed) {
                    return Err(failed);
                }
            }
        }
        Ok(())
    }

    /// Removes the temporary files that could not be removed while their drive was gone.
    fn sweep(&mut self) -> Result<(), Failed> {
        while let Some(temp) = self.lately.litter.pop() {
            let removed = self.provider(&temp).and_then(|dst| dst.delete_leaf(&temp));
            match removed {
                // It had not got its final name, then.
                Ok(()) => self.lately.unsure = self.lately.unsure.take().filter(|f| f.temp != temp),
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => {
                    let mut failed = Failed::new(Stage::Write, error);
                    if self.judge(&mut failed) {
                        self.lately.litter.push(temp);
                        return Err(failed);
                    }
                    let failure = failed.because(crate::report::FailureReason::TempLeftBehind);
                    self.warn(failure, None, Some(&temp));
                }
            }
        }
        Ok(())
    }

    /// At the end of the job: tells of the temporary files that are still on a drive that is gone.
    pub(super) fn tell_of_litter(&mut self) {
        for temp in std::mem::take(&mut self.lately.litter) {
            let removed = self.provider(&temp).and_then(|dst| dst.delete_leaf(&temp));
            if let Err(error) = removed {
                self.leftovers.note(error, None, &temp);
            }
        }
    }

    fn put_again(&mut self, put: &Put) -> Result<(), Failed> {
        self.check().at(Stage::Write)?;
        match put {
            Put::File(file) => self.commit_again(file),
            Put::Link { file, path, temp } => self.link_again(file, path, temp),
            Put::Dir(path) => {
                let dst = self.provider(path).at(Stage::Write)?;
                match dst.stat(path) {
                    Ok(_) => return Ok(()),
                    Err(error) if error.kind() == ErrorKind::NotFound => {}
                    Err(error) => return Err(Failed::new(Stage::Write, error)),
                }
                dst.create_dir(path).at(Stage::Write)?;
                self.lately.dir(path);
                self.lately.remade.extend(path.parent());
                Ok(())
            }
            Put::DirDone {
                source,
                entry,
                path,
            } => {
                if self.lately.remade.contains(path) {
                    transfer::finish_dir(self, source, entry, path);
                    self.lately.dir_done(source, entry, path);
                }
                Ok(())
            }
        }
    }

    fn commit_again(&mut self, file: &Committed) -> Result<(), Failed> {
        let dst = self.provider(&file.target).at(Stage::Write)?;
        let commit = match dst.stat(&file.target) {
            Ok(found) if !file.is_undone(&found) => return Ok(()),
            Ok(_) => RenameMode::Replace,
            Err(error) if error.kind() == ErrorKind::NotFound => RenameMode::NoReplace,
            Err(error) => return Err(Failed::new(Stage::Write, error)),
        };
        // The drive may have kept the file under the name it had first.
        let _ = dst.delete_leaf(&file.temp);
        let src = self.provider(&file.source).at(Stage::Read)?;
        let mut entry = src.stat(&file.source).at(Stage::Read)?;
        entry.name.clone_from(&file.entry.name);
        let from = Source {
            provider: &*src,
            path: &file.source,
            entry: &entry,
        };
        copy_file(self, from, &*dst, &file.target, commit, None)?;
        self.lately.remade.extend(file.target.parent());
        Ok(())
    }

    /// Makes `path` another name of `file` again, unless anything is there: a drive that kept nothing of
    /// what was done has the file there that gave way.
    fn link_again(&mut self, file: &CreatedItem, path: &VPath, temp: &VPath) -> Result<(), Failed> {
        let provider = self.provider(path).at(Stage::Write)?;
        match provider.stat(path) {
            Ok(_) => {
                // The drive may have kept the link under the name it had first.
                let _ = provider.delete_leaf(temp);
                return Ok(());
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(Failed::new(Stage::Write, error)),
        }
        if provider.rename(temp, path, RenameMode::NoReplace).is_err() {
            dedupe::look_at_kept(self, file, path)?;
            provider.hard_link(&file.path, path).at(Stage::Write)?;
        }
        self.lately.link(file, path, temp);
        Ok(())
    }

    /// What the last try at `source` did, when it ended with an error and had given the copy, or the
    /// item itself, its name all the same.
    pub(super) fn went_through(&mut self, source: &VPath, dst: &dyn Provider) -> Option<Committed> {
        let is_it = |file: &mut Committed| file.source == *source;
        let file = if let Some(named) = self.lately.named.take_if(is_it) {
            named
        } else {
            let file = self.lately.unsure.take_if(is_it)?;
            file.has_its_name(dst).then_some(file)?
        };
        if file.is_the_source() {
            return Some(file);
        }
        let attributes = MetadataPatch::attributes_of(&file.entry);
        if file.entry.kind == EntryKind::File
            && let Err(error) = dst.set_metadata(&file.target, &attributes)
        {
            self.warn_metadata(error, Some(&file.source), Some(&file.target));
        }
        self.lately.file(file.clone());
        Some(file)
    }
}
