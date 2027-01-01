//! Renames, and putting a new file in the place of an old one.
//!
//! A server that replaces a file in one go is asked to. Where none does, the old file goes aside first
//! (`a.txt.rf-old`), then the new one gets its name, and then the old one is deleted: at each moment one of
//! the two is there under one of two names. What this has begun is kept in mind, so that a job that calls
//! again after the connection broke goes on where it was. Only what this has put aside itself is deleted.

use std::ffi::{OsStr, OsString};
use std::io;
use std::time::SystemTime;

use rf_core::{Entry, EntryKind, RemoteProblem, VPath};

use crate::answers::Fault;
use crate::pool::Way;
use crate::session::At;
use crate::work::Work;

/// What a file that went aside is called after its own name, and then with a number from 2 on.
const ASIDE: &str = ".rf-old";

/// How many strangers' files of that kind are looked past.
const MOST_ASIDE: usize = 99;

/// A rename, as far as it has come. A connection that broke has left it nobody knows where.
#[derive(Clone, Debug)]
pub(crate) struct Unfinished {
    from: Way,
    to: Way,
    /// Whether the server was told to give the file its name. It may have done so.
    was_sent: bool,
    /// What was put aside for it.
    aside: Vec<Aside>,
}

#[derive(Clone, Debug)]
struct Aside {
    at: Way,
    size: u64,
    modified: Option<SystemTime>,
    /// Whether the server said that it is there.
    is_sure: bool,
}

/// The files that went aside and whose own names are free in the folder that has `entries`: what each is
/// called now, and what it was. A program that ended in between left them, and the newest has the highest
/// number.
pub fn left_aside(entries: &[Entry]) -> Vec<(OsString, OsString)> {
    let is_there = |name: &OsStr| entries.iter().any(|entry| entry.name == name);
    let was = |entry: &Entry| {
        let name = entry.name.to_str()?;
        let (was, number) = name.rsplit_once(ASIDE)?;
        let is_number = number.is_empty()
            || !number.starts_with('0') && number.bytes().all(|byte| byte.is_ascii_digit());
        let is_ours = entry.kind == EntryKind::File && !was.is_empty() && is_number;
        (is_ours && !is_there(OsStr::new(was))).then(|| (entry.name.clone(), OsString::from(was)))
    };
    entries.iter().filter_map(was).collect()
}

impl Work {
    /// Renames `from` to `to`, where nothing may be. With `replaces` a file may be there, and `from` is one
    /// that takes its place; with a `tag`, only the file that has it.
    pub(crate) fn rename(
        &self,
        from: &Way,
        to: &Way,
        replaces: bool,
        tag: Option<&str>,
    ) -> Result<(), Fault> {
        let mut step = self.begun(from, to);
        let done = if replaces {
            self.replace(&mut step, tag)
        } else {
            self.give_free_name(&mut step)
        };
        if matches!(done, Err(fault) if fault.ends_connection()) {
            self.keep_in_mind(step);
        }
        done
    }

    /// What is known of this rename, or a new one.
    fn begun(&self, from: &Way, to: &Way) -> Unfinished {
        let known = self.pool.change(&self.call.id, |server| {
            let renames = &mut server.renames;
            let is_it = |one: &Unfinished| one.from == *from && one.to == *to;
            let at = renames.iter().position(is_it)?;
            Some(renames.swap_remove(at))
        });
        known.flatten().unwrap_or_else(|| Unfinished {
            from: from.clone(),
            to: to.clone(),
            was_sent: false,
            aside: Vec::new(),
        })
    }

    fn keep_in_mind(&self, step: Unfinished) {
        if step.was_sent || !step.aside.is_empty() {
            self.pool
                .change(&self.call.id, |server| server.renames.push(step));
        }
    }

    fn give_free_name(&self, step: &mut Unfinished) -> Result<(), Fault> {
        if self.find(&step.to)?.is_some() {
            let called = self.called_now(&step.from, &step.to)?;
            if step.was_sent && (called == Some(true) || self.find(&step.from)?.is_none()) {
                // It had worked, and only the answer was lost.
                return self.clear(step);
            }
            if called != Some(false) {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
        }
        self.give_name(step)
    }

    /// Of two names of one folder that differ only in the case of their letters, whether the item has the
    /// `new` one: some servers take both for one name. None where they are not so, or where both are there.
    fn called_now(&self, old: &Way, new: &Way) -> Result<Option<bool>, Fault> {
        let (Some((old, above)), Some((new, above_new))) = (old.split_last(), new.split_last())
        else {
            return Ok(None);
        };
        let lower = |name: &[u8]| String::from_utf8_lossy(name).to_lowercase();
        if above != above_new || old == new || lower(old) != lower(new) {
            return Ok(None);
        }
        let items = self.items(&above.to_vec())?;
        let has = |name: &[u8]| items.iter().any(|item| item.name == name);
        Ok((has(old) != has(new)).then(|| has(new)))
    }

    /// Gives the item its name, where nothing is or only itself.
    fn give_name(&self, step: &mut Unfinished) -> Result<(), Fault> {
        step.was_sent = true;
        let (from, to) = (At(&step.from), At(&step.to));
        let fault = match self.change(|session| session.rename(from, to, false)) {
            Ok(()) => return self.clear(step),
            Err(fault) if fault.ends_connection() => return Err(fault),
            Err(fault) => fault,
        };
        step.was_sent = false;
        let has_aside = !step.aside.is_empty();
        self.put_back(step)?;
        if matches!(self.find(&step.from), Ok(None)) {
            return Err(io::ErrorKind::NotFound.into());
        }
        Err(if has_aside {
            // What is there now was there before, and was no hindrance.
            self.why_no_place(&step.to, fault)
        } else {
            self.why_not_made(&step.to, fault)
        })
    }

    /// Puts the file in the place of another, or where nothing is.
    fn replace(&self, step: &mut Unfinished, tag: Option<&str>) -> Result<(), Fault> {
        if step.was_sent && self.find(&step.from)?.is_none() {
            if self.find(&step.to)?.is_some() {
                return self.clear(step);
            }
            // Somebody else took it away.
            self.put_back(step)?;
            return Err(io::ErrorKind::NotFound.into());
        }
        let Some(there) = self.find(&step.to)? else {
            return self.give_name(step);
        };
        if there.kind == EntryKind::Dir {
            return Err(io::ErrorKind::IsADirectory.into());
        }
        if step.from == step.to {
            return Ok(());
        }
        step.was_sent = true;
        let (from, to) = (At(&step.from), At(&step.to));
        let replaced = self.change(|session| match tag {
            Some(tag) => session.replace_tagged(from, to, tag),
            None => session.rename(from, to, true),
        });
        match replaced {
            Ok(()) => return self.clear(step),
            Err(fault) if fault.ends_connection() => return Err(fault),
            // It may be another one now, which nobody wants out of the way.
            Err(fault) if tag.is_some() => {
                step.was_sent = false;
                return Err(self.why_not(&step.from, fault));
            }
            // The server does not do it, and nothing has changed.
            Err(_) => step.was_sent = false,
        }
        match self.find(&step.from)? {
            None => return Err(io::ErrorKind::NotFound.into()),
            Some(new) if new.kind == EntryKind::Dir => {
                return Err(io::ErrorKind::NotADirectory.into());
            }
            Some(_) => {}
        }
        self.put_aside(step, &there)?;
        self.give_name(step)
    }

    /// Gives what has the name now, which is `there`, another one for a while.
    fn put_aside(&self, step: &mut Unfinished, there: &Entry) -> Result<(), Fault> {
        let at = self.free_name(&step.to)?;
        let moved = self.change(|session| session.rename(At(&step.to), At(&at), false));
        if moved.is_ok() || matches!(moved, Err(fault) if fault.ends_connection()) {
            step.aside.push(Aside {
                at,
                size: there.size,
                modified: there.modified,
                is_sure: moved.is_ok(),
            });
        }
        moved
    }

    fn free_name(&self, to: &Way) -> Result<Way, Fault> {
        for number in 1..=MOST_ASIDE {
            let mut at = to.clone();
            if let Some(name) = at.last_mut() {
                name.extend_from_slice(ASIDE.as_bytes());
                if number > 1 {
                    name.extend_from_slice(number.to_string().as_bytes());
                }
            }
            if self.find(&at)?.is_none() {
                return Ok(at);
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }

    /// The new one did not get its name: what had it gets it back.
    fn put_back(&self, step: &mut Unfinished) -> Result<(), Fault> {
        let Some(last) = step.aside.last() else {
            return Ok(());
        };
        let back = self.change(|session| session.rename(At(&last.at), At(&step.to), false));
        match back {
            Err(fault) if fault.ends_connection() => Err(fault),
            // Where that does not work either, it stays where it is, and whoever looks at the folder is
            // told what it is.
            _ => Ok(()),
        }
    }

    /// The new one has its name. What had it goes.
    fn clear(&self, step: &mut Unfinished) -> Result<(), Fault> {
        while let Some(one) = step.aside.last() {
            if self.is_ours(one)?
                && let Err(fault) = self.remove(&one.at, false)
                && fault.ends_connection()
            {
                return Err(fault);
            }
            step.aside.pop();
        }
        Ok(())
    }

    /// Whether what is at `aside` is what was put there: where the answer to that was lost, somebody else
    /// may have put something there.
    fn is_ours(&self, aside: &Aside) -> Result<bool, Fault> {
        if aside.is_sure {
            return Ok(true);
        }
        let there = self.find(&aside.at)?;
        Ok(there.is_some_and(|there| there.size == aside.size && there.modified == aside.modified))
    }
}

/// Whether `from` can get the name `to` at all: a folder does not go into itself, and a server is no item.
pub(crate) fn can_be_renamed(from: &VPath, to: &VPath) -> bool {
    let is_root = |path: &VPath| path.file_name().is_none();
    !(is_root(from) || is_root(to) || from != to && to.starts_with(from))
}

/// The path that `fault` of a rename is about: what is there already, and a name that cannot be written or is
/// not taken, are of the new one.
pub(crate) fn blamed<'a>(work: &Work, fault: Fault, from: &'a VPath, to: &'a VPath) -> &'a VPath {
    let is_of_target = matches!(
        fault,
        Fault::Item(io::ErrorKind::AlreadyExists | io::ErrorKind::IsADirectory)
            | Fault::Server(RemoteProblem::Refused)
            | Fault::Unclear(_)
    );
    let is_target = is_of_target || fault == Fault::Name && work.way(from).is_ok();
    if is_target { to } else { from }
}
