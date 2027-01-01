//! Files put in the place of the app's own as it starts, and those that were there kept: a restore, a
//! reset, and the way back from either.
//!
//! A swap is staged while the app runs, and done at the next start, before anything reads the files. All
//! of it is in the folder `restore` of the app's data:
//!
//! | name | what |
//! |---|---|
//! | `next/` | the new files, and `plan.json`, which is written last: without it the rest is nothing |
//! | `next/saved` | the number under which the old files are kept, once they are |
//! | `before.new/` | the old files while they are copied; its `before.json` is written last |
//! | `before-<n>/` | the old files of an earlier swap, whole, to go back to |
//! | `trial` | the number to go back to when no window comes with the new files |
//!
//! The order is what makes it safe, whenever the app is killed or the power goes:
//!
//! - No file is changed before all that are to be are in `before-<n>` and on the disk. So the old state
//!   and the new one are both there until the plan goes, and as long as the plan is there, a start goes
//!   on with it.
//! - Once the files may be half the old and half the new, they are never copied as the old ones:
//!   `saved` with its `before-<n>` says so.
//! - A file is taken for none only when the list of its folder was had and does not have it. The settings
//!   can be on a server, and while that is away it may look as if they were not there.
//! - Where a file cannot be put in, those that were are put back. A file that already is what it should
//!   be is not written again, so that a full disk does not stop the way back.
//! - Of every folder the file that says what it is goes first. What is left without it is rubbish.
//! - The plan goes only when its work is done, one way or the other. Where it cannot be removed the swap is
//!   [`Applied::Half`]: the next start would put the files in again, over what the user has changed.
//! - No earlier state goes before the plan does, also not the one that it brings back.
//! - Files that never showed a window are not left without a `trial`, also where the way back from them
//!   is given up.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

mod disk;
#[cfg(test)]
mod tests;

use disk::{Disk, Is, Real, is_missing};

/// The most earlier states that are kept.
pub const MOST_BEFORE: usize = 3;

const RESTORE: &str = "restore";
const NEXT: &str = "next";
const PLAN: &str = "plan.json";
const SAVED: &str = "saved";
const MAKING: &str = "before.new";
const BEFORE: &str = "before-";
const LIST: &str = "before.json";
const TRIAL: &str = "trial";

/// Why files are put in the place of others.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Why {
    Restore,
    /// The user goes back to an earlier state.
    Undo,
    Reset,
    /// The app goes back by itself, since no window came with the new files.
    Back,
}

/// A file of the app's that a swap can change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kept {
    Settings,
    Collections,
    Theme,
    Labels,
    /// The labels as they were before they were last written, which the app reads when those are not
    /// there. So it goes wherever [`Kept::Labels`] goes: [`stage`] takes care of it.
    LabelsOld,
}

impl Kept {
    /// Every file.
    pub const ALL: [Kept; 5] = [
        Kept::Settings,
        Kept::Collections,
        Kept::Theme,
        Kept::Labels,
        Kept::LabelsOld,
    ];

    /// Its name in its folder.
    pub fn file_name(self) -> &'static str {
        match self {
            Kept::Settings => "settings.toml",
            Kept::Collections => "collections.toml",
            Kept::Theme => "theme.toml",
            Kept::Labels => "labels.jsonl",
            Kept::LabelsOld => "labels.old.jsonl",
        }
    }
}

/// The folders of the app: the labels are in `data`, as is all that a swap keeps, and the other files
/// in `config`. Both are there when a swap is done: one that is not is taken for one that is away.
#[derive(Clone, Copy)]
pub struct Dirs<'a> {
    pub config: &'a Path,
    pub data: &'a Path,
}

/// Files and what is to be in them: with `None` there is to be none. One that is not named stays as it
/// is.
pub type Files = Vec<(Kept, Option<Vec<u8>>)>;

/// A swap to be done at the next start.
#[derive(Clone, PartialEq, Eq)]
pub struct Next {
    pub why: Why,
    pub files: Files,
    /// The earlier state that this brings back, which then is no earlier one any more.
    pub took: Option<u32>,
}

/// A state that there was before a swap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Before {
    pub n: u32,
    /// Why it was swapped for another.
    pub why: Why,
    /// When, in seconds from the start of 1970.
    pub at: i64,
    /// The files it has, and those that were not there then.
    pub files: Vec<Kept>,
}

/// Writes a file whole or not at all, over one that may be there, and makes it durable.
pub type Put<'a> = &'a dyn Fn(&Path, &[u8]) -> io::Result<()>;

/// What [`apply`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applied {
    Done(Why),
    /// The files are as they were before.
    Failed(io::ErrorKind),
    /// Neither, or it could not be brought to its end, or not even be looked at. The next start goes on,
    /// so that nothing that the app writes to these files until then would stay.
    Half(io::ErrorKind),
}

/// Has the next start put the files of `next` in the place of those that are there then. Blocks on the
/// disk.
///
/// `go` is asked last, when all but the plan is written: with `false` nothing is staged, which
/// `Ok(false)` says. A swap that is [half done](Applied::Half) is not put aside for another
/// (`ResourceBusy`).
pub fn stage(
    dirs: &Dirs<'_>,
    next: &Next,
    go: &dyn Fn() -> bool,
    put: Put<'_>,
) -> io::Result<bool> {
    Swap::new(&Real { put }, dirs).stage(next, go)
}

/// The earlier states there are, the newest first. Reads no more of them than what they say they are.
pub fn befores(dirs: &Dirs<'_>) -> Vec<Before> {
    Swap::new(&READER, dirs).befores()
}

/// The files of the earlier state `n`.
pub fn read_before(dirs: &Dirs<'_>, n: u32) -> io::Result<Files> {
    let files = Swap::new(&READER, dirs).read_before(n)?;
    files.ok_or_else(|| io::ErrorKind::NotFound.into())
}

/// Does what is staged, at the start of the app and before it reads the files. `None` when there is
/// nothing to do. `now` is the time in seconds from the start of 1970. One program alone may do this at a
/// time, and [`stage`].
///
/// When the files of the last swap never showed a window ([`shown`]), the ones before them are brought
/// back ([`Why::Back`]).
pub fn apply(dirs: &Dirs<'_>, now: i64, put: Put<'_>) -> Option<Applied> {
    Swap::new(&Real { put }, dirs).apply(now)
}

/// Says that a window came with the files there are: no start goes back from them by itself. Blocks on
/// the disk.
pub fn shown(dirs: &Dirs<'_>) -> io::Result<()> {
    Swap::new(&READER, dirs).shown()
}

/// The disk for what writes no file.
const READER: Real<'static> = Real {
    put: &|_, _| Err(io::Error::new(io::ErrorKind::Unsupported, "only read")),
};

/// A file in a plan, or among the old ones.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Listed {
    file: Kept,
    /// Whether it is among them, or there is none.
    there: bool,
}

/// `plan.json`.
#[derive(Debug, Serialize, Deserialize)]
struct Plan {
    why: Why,
    files: Vec<Listed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    took: Option<u32>,
}

/// `before.json`.
#[derive(Debug, Serialize, Deserialize)]
struct List {
    why: Why,
    at: i64,
    files: Vec<Listed>,
}

/// A file that says what the others are.
enum Found<T> {
    Some(T),
    None,
    /// It is not what this version writes.
    Broken,
}

struct Swap<'a> {
    disk: &'a dyn Disk,
    dirs: &'a Dirs<'a>,
    restore: PathBuf,
    next: PathBuf,
    /// Where the old files are copied to first.
    making: PathBuf,
    trial: PathBuf,
}

impl<'a> Swap<'a> {
    fn new(disk: &'a dyn Disk, dirs: &'a Dirs<'a>) -> Swap<'a> {
        let restore = dirs.data.join(RESTORE);
        Swap {
            disk,
            dirs,
            next: restore.join(NEXT),
            making: restore.join(MAKING),
            trial: restore.join(TRIAL),
            restore,
        }
    }

    /// The folder in which the app has `file`.
    fn folder(&self, file: Kept) -> &'a Path {
        match file {
            Kept::Settings | Kept::Collections | Kept::Theme => self.dirs.config,
            Kept::Labels | Kept::LabelsOld => self.dirs.data,
        }
    }

    /// Where the app has `file`.
    fn place(&self, file: Kept) -> PathBuf {
        self.folder(file).join(file.file_name())
    }

    fn before(&self, n: u32) -> PathBuf {
        self.restore.join(format!("{BEFORE}{n}"))
    }

    fn stage(&self, next: &Next, go: &dyn Fn() -> bool) -> io::Result<bool> {
        if !matches!(self.disk.what(&self.restore)?, None | Some(Is::Folder)) {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        // The files may be half of each then, and only that plan makes them whole again.
        let is_there = |name| Ok::<_, io::Error>(self.disk.what(&self.next.join(name))?.is_some());
        if is_there(PLAN)? && is_there(SAVED)? {
            return Err(io::ErrorKind::ResourceBusy.into());
        }
        let files = all_named(&next.files)?;
        self.clear(&self.next, &[PLAN, SAVED])?;
        let staged = self.put_next(next, &files, go);
        if !matches!(staged, Ok(true)) {
            // Without a plan it is nothing: what stays of it goes at the next start.
            let _ = self.clear(&self.next, &[PLAN, SAVED]);
        }
        staged
    }

    fn put_next(
        &self,
        next: &Next,
        files: &[Named<'_>],
        go: &dyn Fn() -> bool,
    ) -> io::Result<bool> {
        self.disk.make(&self.next)?;
        let mut listed = Vec::new();
        for &(file, bytes) in files {
            if let Some(bytes) = bytes {
                self.disk.put(&self.next.join(file.file_name()), bytes)?;
            }
            listed.push(Listed {
                file,
                there: bytes.is_some(),
            });
        }
        self.disk.sync(&self.next);
        if !go() {
            return Ok(false);
        }
        let plan = Plan {
            why: next.why,
            files: listed,
            took: next.took,
        };
        self.put_json(&self.next.join(PLAN), &plan)?;
        for folder in [&self.next, &self.restore] {
            self.disk.sync(folder);
        }
        self.disk.sync(self.dirs.data);
        Ok(true)
    }

    fn apply(&self, now: i64) -> Option<Applied> {
        match self.disk.what(&self.restore) {
            Ok(Some(Is::Folder)) => {}
            // Nothing was ever staged, or a link stands there, which is not followed.
            Ok(None | Some(Is::File | Is::Other)) => return None,
            // An earlier start may have left the files half done: what the app saves now would be lost.
            Err(error) => return Some(Applied::Half(error.kind())),
        }
        let found = match self.plan() {
            Ok(Found::Some(plan)) => return Some(self.swap(&plan, now)),
            Ok(found) => found,
            // There is one, and how far it is done is not known.
            Err(error) => return Some(Applied::Half(error.kind())),
        };
        let _ = self.clear(&self.next, &[PLAN, SAVED]);
        let _ = self.clear(&self.making, &[LIST]);
        match self.never_shown() {
            Ok(Some(plan)) => Some(self.swap(&plan, now)),
            // No file is changed before the trial is written, so that none was for this plan.
            Ok(None) => matches!(found, Found::Broken)
                .then_some(Applied::Failed(io::ErrorKind::InvalidData)),
            Err(error) => Some(Applied::Half(error.kind())),
        }
    }

    fn plan(&self) -> io::Result<Found<Plan>> {
        if self.disk.what(&self.next)? == Some(Is::Folder) {
            self.json(&self.next.join(PLAN))
        } else {
            Ok(Found::None)
        }
    }

    /// Stages the way back to the files before the last swap, when no window came with it.
    fn never_shown(&self) -> io::Result<Option<Plan>> {
        // While it cannot be read, the files there are have to do.
        let Ok(Some(trial)) = self.read_if_there(&self.trial) else {
            return Ok(None);
        };
        let n = number(&trial);
        let files = n.map(|n| self.read_before(n)).transpose()?.flatten();
        let (Some(n), Some(files)) = (n, files) else {
            let _ = self.disk.remove(&self.trial);
            return Ok(None);
        };
        let next = Next {
            why: Why::Back,
            files,
            took: Some(n),
        };
        self.stage(&next, &|| true)?;
        match self.plan()? {
            Found::Some(plan) => Ok(Some(plan)),
            Found::None | Found::Broken => Err(io::ErrorKind::InvalidData.into()),
        }
    }

    fn swap(&self, plan: &Plan, now: i64) -> Applied {
        let kept = match self.kept() {
            Ok(Some(n)) => Ok(n),
            Ok(None) => self.keep(plan, now),
            Err(error) => return Applied::Half(error.kind()),
        };
        let n = match kept {
            Ok(n) => n,
            Err(error) => return self.give_up(plan, None, error.kind()),
        };
        match self.put_in(plan, n) {
            Ok(()) => self.finish(plan, n),
            Err(error) => self.give_up(plan, Some(n), error.kind()),
        }
    }

    /// The number under which an earlier start has kept the old files for this plan. Those that are in
    /// their places may be changed since.
    fn kept(&self) -> io::Result<Option<u32>> {
        let saved = self.read_if_there(&self.next.join(SAVED))?;
        let Some(n) = saved.as_deref().and_then(number) else {
            return Ok(None);
        };
        Ok(matches!(self.list(n)?, Found::Some(_)).then_some(n))
    }

    /// Keeps the files that `plan` changes, under the number this gives.
    fn keep(&self, plan: &Plan, now: i64) -> io::Result<u32> {
        self.clear(&self.making, &[LIST])?;
        self.disk.make(&self.making)?;
        let mut files = Vec::new();
        for &Listed { file, .. } in &plan.files {
            let bytes = self.read_if_there(&self.place(file))?;
            if bytes.is_none() {
                self.surely_none(file)?;
            }
            if let Some(bytes) = &bytes {
                self.disk.put(&self.making.join(file.file_name()), bytes)?;
            }
            files.push(Listed {
                file,
                there: bytes.is_some(),
            });
        }
        self.disk.sync(&self.making);
        let list = List {
            why: plan.why,
            at: now,
            files,
        };
        self.put_json(&self.making.join(LIST), &list)?;
        self.disk.sync(&self.making);

        let last = self.numbers()?.into_iter().max().unwrap_or_default();
        let n = last.checked_add(1).ok_or(io::ErrorKind::InvalidData)?;
        // First the number and then the folder: the other way round, a start in between would keep the
        // files once more, and push out an older state for it.
        self.disk
            .put(&self.next.join(SAVED), n.to_string().as_bytes())?;
        self.disk.sync(&self.next);
        self.disk.rename(&self.making, &self.before(n))?;
        self.disk.sync(&self.restore);
        Ok(n)
    }

    /// Puts the files of `plan` in their places.
    fn put_in(&self, plan: &Plan, n: u32) -> io::Result<()> {
        // All of them are read before one is changed.
        let files = self.files_in(&self.next, &plan.files)?;
        if plan.why != Why::Back {
            self.try_out(n)?;
        }
        for (file, bytes) in &files {
            self.set(*file, bytes.as_deref())?;
        }
        self.sync_places();
        Ok(())
    }

    /// Has the next start go back to the state `n`, unless a window comes before.
    fn try_out(&self, n: u32) -> io::Result<()> {
        let n = n.to_string();
        if !self.holds(&self.trial, n.as_bytes()) {
            self.disk.put(&self.trial, n.as_bytes())?;
        }
        self.disk.sync(&self.restore);
        Ok(())
    }

    /// Whether `bytes` are in the file at `path`, so that it need not be written: a full disk has room for
    /// what is there.
    fn holds(&self, path: &Path, bytes: &[u8]) -> bool {
        self.disk.read(path).is_ok_and(|there| there == bytes)
    }

    /// An error unless it is sure that the app has no `file`: a folder that is away says so of every file
    /// that is asked for, and only its list shows that it is there.
    fn surely_none(&self, file: Kept) -> io::Result<()> {
        let names = self.disk.names(self.folder(file))?;
        if names.iter().any(|name| name == file.file_name()) {
            // It was away and is there again, or it is a link to what is away.
            return Err(io::ErrorKind::NotConnected.into());
        }
        Ok(())
    }

    /// Has `bytes` in `file`, or no such file.
    fn set(&self, file: Kept, bytes: Option<&[u8]>) -> io::Result<()> {
        let path = self.place(file);
        let Some(bytes) = bytes else {
            self.disk.remove(&path)?;
            return self.surely_none(file);
        };
        if self.holds(&path, bytes) {
            return Ok(());
        }
        if let Some(folder) = path.parent() {
            self.disk.make(folder)?;
        }
        self.disk.put(&path, bytes)
    }

    fn sync_places(&self) {
        self.disk.sync(self.dirs.config);
        self.disk.sync(self.dirs.data);
    }

    /// The end of a swap whose files are in: the plan goes, and what is not needed any more.
    fn finish(&self, plan: &Plan, n: u32) -> Applied {
        if let Err(error) = self.drop_plan(plan.why == Why::Back) {
            return Applied::Half(error.kind());
        }
        // Not before: a start that goes on with the plan may still have to give it up, and then the
        // state that was to come back would be nowhere.
        if let Some(took) = plan.took.filter(|&took| took != n) {
            let _ = self.clear(&self.before(took), &[LIST]);
        }
        self.trim();
        let _ = self.clear(&self.next, &[PLAN, SAVED]);
        Applied::Done(plan.why)
    }

    /// The end of a swap that failed, as `why` says: the old files are put back from `n`, when they are
    /// kept already, and the plan goes.
    fn give_up(&self, plan: &Plan, n: Option<u32>, why: io::ErrorKind) -> Applied {
        let back = n.map_or(Ok(()), |n| self.put_back(plan, n));
        let ended = back.and_then(|()| match (plan.why, plan.took) {
            // No window has come with these files yet: their trial goes on, or begins anew where an earlier
            // start was that far that it had ended it.
            (Why::Back, Some(took)) => self.try_out(took).and_then(|()| self.drop_plan(false)),
            (why, _) => self.drop_plan(why != Why::Back),
        });
        if let Err(error) = ended {
            return Applied::Half(error.kind());
        }
        if let Some(n) = n {
            let _ = self.clear(&self.before(n), &[LIST]);
        }
        let _ = self.clear(&self.making, &[LIST]);
        let _ = self.clear(&self.next, &[PLAN, SAVED]);
        Applied::Failed(why)
    }

    /// Puts the files of `n` back where `plan` changed them, as many as can be.
    fn put_back(&self, plan: &Plan, n: u32) -> io::Result<()> {
        let files = self.read_before(n)?.ok_or(io::ErrorKind::NotFound)?;
        let mut back = Ok(());
        for (file, bytes) in &files {
            if bytes.is_some() || !self.is_of_another(plan, *file) {
                back = back.and(self.set(*file, bytes.as_deref()));
            }
        }
        self.sync_places();
        back
    }

    /// Whether `file`, of which there was none, is one now that `plan` did not put in: nothing else has a
    /// copy of it.
    fn is_of_another(&self, plan: &Plan, file: Kept) -> bool {
        let Ok(there) = self.disk.read(&self.place(file)) else {
            return false;
        };
        let puts_none = |listed: &Listed| listed.file == file && !listed.there;
        // Where the plan's own cannot be read any more, this is taken for it.
        let new = self.disk.read(&self.next.join(file.file_name()));
        plan.files.iter().any(puts_none) || new.is_ok_and(|new| new != there)
    }

    /// Removes the plan, and the trial before it.
    fn drop_plan(&self, with_trial: bool) -> io::Result<()> {
        if with_trial {
            self.disk.remove(&self.trial)?;
            self.disk.sync(&self.restore);
        }
        self.disk.remove(&self.next.join(PLAN))?;
        self.disk.sync(&self.next);
        Ok(())
    }

    /// Removes the oldest states until [`MOST_BEFORE`] are left, and what is left of removed ones.
    fn trim(&self) {
        let mut room = MOST_BEFORE;
        for n in self.newest_first() {
            match self.list(n) {
                Ok(Found::Some(_)) if room > 0 => room -= 1,
                Ok(Found::Some(_) | Found::None) => {
                    let _ = self.clear(&self.before(n), &[LIST]);
                }
                // A later version may know what it is.
                Ok(Found::Broken) | Err(_) => {}
            }
        }
    }

    fn befores(&self) -> Vec<Before> {
        if !matches!(self.disk.what(&self.restore), Ok(Some(Is::Folder))) {
            return Vec::new();
        }
        let before = |n| match self.list(n) {
            Ok(Found::Some(list)) => Some(Before {
                n,
                why: list.why,
                at: list.at,
                files: list.files.iter().map(|listed| listed.file).collect(),
            }),
            _ => None,
        };
        self.newest_first().into_iter().filter_map(before).collect()
    }

    /// The files of the state `n`, or `None` when there is no such state or it is not whole.
    fn read_before(&self, n: u32) -> io::Result<Option<Files>> {
        let Found::Some(list) = self.list(n)? else {
            return Ok(None);
        };
        match self.files_in(&self.before(n), &list.files) {
            Err(error) if is_missing(&error) => Ok(None),
            files => files.map(Some),
        }
    }

    /// What the state `n` says it is.
    fn list(&self, n: u32) -> io::Result<Found<List>> {
        let folder = self.before(n);
        if self.disk.what(&folder)? == Some(Is::Folder) {
            self.json(&folder.join(LIST))
        } else {
            Ok(Found::None)
        }
    }

    /// The numbers of the states there are, also of those that are not whole.
    fn numbers(&self) -> io::Result<Vec<u32>> {
        let names = self.disk.names(&self.restore)?.into_iter();
        let numbers =
            names.filter_map(|name| number(name.to_str()?.strip_prefix(BEFORE)?.as_bytes()));
        Ok(numbers.collect())
    }

    fn newest_first(&self) -> Vec<u32> {
        let mut numbers = self.numbers().unwrap_or_default();
        numbers.sort_unstable_by(|one, other| other.cmp(one));
        numbers
    }

    fn files_in(&self, folder: &Path, listed: &[Listed]) -> io::Result<Files> {
        let bytes = |listed: &Listed| {
            let read = || self.disk.read(&folder.join(listed.file.file_name()));
            Ok((listed.file, listed.there.then(read).transpose()?))
        };
        listed.iter().map(bytes).collect()
    }

    fn shown(&self) -> io::Result<()> {
        if self.disk.what(&self.restore)? == Some(Is::Folder) {
            self.disk.remove(&self.trial)?;
            self.disk.sync(&self.restore);
        }
        Ok(())
    }

    /// Removes `folder` with the files in it, those of `first` before the others: an error is one of
    /// these. What is left else is nothing without them.
    fn clear(&self, folder: &Path, first: &[&str]) -> io::Result<()> {
        match self.disk.what(folder)? {
            None => return Ok(()),
            Some(Is::Folder) => {}
            Some(Is::File | Is::Other) => return self.disk.remove(folder),
        }
        for name in first {
            self.disk.remove(&folder.join(name))?;
            self.disk.sync(folder);
        }
        for name in self.disk.names(folder).unwrap_or_default() {
            let _ = self.disk.remove(&folder.join(name));
        }
        let _ = self.disk.remove(folder);
        Ok(())
    }

    fn read_if_there(&self, path: &Path) -> io::Result<Option<Vec<u8>>> {
        match self.disk.read(path) {
            Err(error) if is_missing(&error) => Ok(None),
            read => read.map(Some),
        }
    }

    fn json<T: DeserializeOwned>(&self, path: &Path) -> io::Result<Found<T>> {
        Ok(match self.read_if_there(path)? {
            None => Found::None,
            Some(bytes) => serde_json::from_slice(&bytes).map_or(Found::Broken, Found::Some),
        })
    }

    fn put_json(&self, path: &Path, value: &impl Serialize) -> io::Result<()> {
        self.disk.put(path, &serde_json::to_vec(value)?)
    }
}

/// A file and what is to be in it.
type Named<'a> = (Kept, Option<&'a [u8]>);

/// The files to change, with the old labels beside the labels. An error when one is there twice.
fn all_named(files: &Files) -> io::Result<Vec<Named<'_>>> {
    let mut named: Vec<Named<'_>> = Vec::new();
    for (file, bytes) in files {
        if named.iter().any(|(there, _)| there == file) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        named.push((*file, bytes.as_deref()));
    }
    let has = |file| named.iter().any(|(there, _)| *there == file);
    if has(Kept::Labels) && !has(Kept::LabelsOld) {
        named.push((Kept::LabelsOld, None));
    }
    Ok(named)
}

/// The number that `text` is, as this writes it.
fn number(text: &[u8]) -> Option<u32> {
    let text = std::str::from_utf8(text).ok()?;
    let number: u32 = text.parse().ok()?;
    (number.to_string() == text).then_some(number)
}

/// What is in the files is the user's, and so are the paths: neither is shown.
impl fmt::Debug for Next {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let files: Vec<Kept> = self.files.iter().map(|(file, _)| *file).collect();
        f.debug_struct("Next")
            .field("why", &self.why)
            .field("files", &files)
            .field("took", &self.took)
            .finish()
    }
}

impl fmt::Debug for Dirs<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Dirs")
    }
}
