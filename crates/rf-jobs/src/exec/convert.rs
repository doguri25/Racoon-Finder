//! Making files of another kind (CONV): the one who makes them ([`Converter`]) does it in a folder of
//! the job's own beside the sources, and the job takes what is whole out of there under names that are
//! free. Nothing is ever replaced, and what is not finished goes with that folder.

use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Component, Path};
use std::slice;
use std::sync::Arc;
use std::time::SystemTime;

use rf_core::{Entry, EntryKind, Error, ErrorKind, VPath};
use rf_vfs::convert::{Converter, Made, NotMade, Order, Results, What};
use rf_vfs::{CancelToken, Mount, Password, Presence, Provider, RenameMode};

use super::lately::Committed;
use super::simple::name_issue;
use super::transfer::{announce, free_name};
use super::{At, Attempt, Cause, Ctx, Failed, Leftovers};
use crate::journal::Record;
use crate::preflight::{FsKind, IssueKind, check_name};
use crate::report::{FailureReason, Stage, Totals};
use crate::resolver::PasswordAsk;
use crate::spec::ConvertSpec;
use crate::undo::{CopiedBy, CreatedItem, UndoRecord};

/// The most sources that are given out at once, and the most bytes of them, where each becomes a file of
/// its own. To start the program that does it takes a moment, so small ones share it; a pause waits for
/// those that were given out, and so do their results.
const BATCH: usize = 16;
const BATCH_BYTES: u64 = 64 << 20;

/// How deep the folder of the job is looked into when it goes. The deepest that is made in it is a folder
/// of pages.
pub(crate) const ROOM_DEPTH: usize = 8;

/// Makes the files that `spec` asks for.
///
/// A source of which nothing can be made is told, and the others are made. The progress is counted in the
/// bytes of the sources, and never goes back: what is made anew is made at the same place of the bar.
pub(crate) fn run_convert(ctx: &mut Ctx<'_>, spec: &ConvertSpec) {
    let Some(sources) = find(ctx, spec) else {
        return;
    };
    if sources.is_empty() || (spec.together && sources.len() < spec.sources.len()) {
        return;
    }
    ctx.furthest = Some(0);
    ctx.planned(Totals {
        files: sources.len() as u64,
        bytes: sources.iter().map(|source| source.size).sum(),
        ..Totals::default()
    });
    let _reading = announce(ctx, sources.iter().map(|source| &source.path), true);
    let mut work = Work {
        spec,
        keys: Vec::new(),
        created: Vec::new(),
    };
    for batch in batches(spec, &sources) {
        if !work.batch(ctx, batch) {
            break;
        }
    }
    if !work.created.is_empty() {
        ctx.report.undo = Some(UndoRecord::Copied {
            created: work.created,
            overwritten: 0,
            at: Some(SystemTime::now()).filter(|now| *now >= SystemTime::UNIX_EPOCH),
            by: CopiedBy::Convert,
        });
    }
}

struct Source {
    provider: Arc<dyn Provider>,
    path: VPath,
    /// Where what is made of it goes.
    folder: VPath,
    size: u64,
}

/// The sources of the job that are there. `None` when the job stops.
fn find(ctx: &mut Ctx<'_>, spec: &ConvertSpec) -> Option<Vec<Source>> {
    let mut found = Vec::with_capacity(spec.sources.len());
    for path in &spec.sources {
        let source = ctx.attempt(spec.errors, Some(path), None, |ctx| {
            ctx.check().at(Stage::Plan)?;
            let (Some(_), Some(folder)) = (path.as_local(), path.parent()) else {
                let error = Error::Unsupported(format!("not a file on a disk: {path}"));
                return Err(Failed::new(Stage::Plan, error));
            };
            let provider = ctx.provider(path).at(Stage::Plan)?;
            let entry = provider.stat_target(path).at(Stage::Plan)?;
            if entry.kind != EntryKind::File {
                let error = Error::Unsupported(format!("no regular file: {path}"));
                let reason = FailureReason::NotARegularFile;
                return Err(Failed::refused(Stage::Plan, error, reason));
            }
            Ok(Source {
                provider,
                path: path.clone(),
                folder,
                size: entry.size,
            })
        });
        match source {
            Attempt::Done(source) => found.push(source),
            Attempt::Skipped => {}
            Attempt::Stop => return None,
        }
    }
    Some(found)
}

/// The sources in the parts they are given out in: those of one part are in one folder, but for a job
/// that makes one file of all of them.
fn batches<'a>(spec: &ConvertSpec, sources: &'a [Source]) -> Vec<&'a [Source]> {
    if spec.together {
        return vec![sources];
    }
    let mut batches = Vec::new();
    let (mut from, mut bytes) = (0, 0_u64);
    for (at, source) in sources.iter().enumerate() {
        let first = &sources[from];
        let full = at - from == BATCH || bytes.saturating_add(source.size) > BATCH_BYTES;
        if at > from && (full || source.folder != first.folder) {
            batches.push(&sources[from..at]);
            (from, bytes) = (at, 0);
        }
        bytes = bytes.saturating_add(source.size);
    }
    batches.push(&sources[from..]);
    batches
}

/// A folder of the job's own, with a temporary name of it, and what is known of the time it was filled. It
/// goes with what is in it.
struct Room {
    provider: Arc<dyn Provider>,
    path: VPath,
    /// The folder it is in, and the volume that is on.
    beside: VPath,
    volume: Option<Mount>,
    leftovers: Leftovers,
    /// The drive it is on, to be asked whether that has been there ever since.
    drive: Option<Box<dyn Presence>>,
    /// How often the job had waited for a drive before.
    waits: u32,
    /// How many passwords were known then.
    keys: usize,
}

impl Room {
    /// Makes one beside `source`, where `keys` passwords are known.
    fn beside(ctx: &mut Ctx<'_>, source: &Source, keys: usize) -> Result<Room, Failed> {
        let waits = ctx.places.waits();
        // A folder that does not let itself be opened is written to all the same.
        let drive = source.provider.presence(&source.folder).ok().flatten();
        let path = ctx.temp_in(&source.folder).at(Stage::Write)?;
        let made = source.provider.create_dir(&path).at(Stage::Write);
        made.map_err(|failed| failed.writing(&source.folder))?;
        Ok(Room {
            provider: Arc::clone(&source.provider),
            path,
            beside: source.folder.clone(),
            volume: source.provider.mount(&source.folder),
            leftovers: ctx.leftovers.clone(),
            drive,
            waits,
            keys,
        })
    }

    /// Where `made` is. Whatever it says, it is taken from this folder alone, or from a folder in it that
    /// is no link.
    fn place_of(&self, made: &Made) -> Result<VPath, Failed> {
        let room = self.path.as_local().unwrap_or(Path::new(""));
        let within = made.path.strip_prefix(room).unwrap_or(&made.path);
        let mut place = self.path.clone();
        let mut parts = within.components().peekable();
        while let Some(part) = parts.next() {
            let Component::Normal(name) = part else {
                let error = Error::Unsupported(format!(
                    "not in {}: {}",
                    room.display(),
                    made.path.display()
                ));
                return Err(Failed::new(Stage::Commit, error));
            };
            place = join(&place, name)?;
            if parts.peek().is_some() {
                let kind = self.provider.stat(&place).at(Stage::Commit)?.kind;
                if kind != EntryKind::Dir {
                    let error = Error::Unsupported(format!("no folder: {place}"));
                    return Err(Failed::new(Stage::Commit, error));
                }
            }
        }
        Ok(place)
    }

    /// The failure of what was made in it, when its drive has not been there ever since: that may have lost
    /// some of it.
    fn lost(&self) -> Option<Failed> {
        let error = self.drive.as_ref()?.confirm().err()?;
        let mut failed = Failed::new(Stage::Write, error);
        failed.lost = Some(true);
        Some(failed)
    }

    /// `failed`, for which its drive is to blame if that was away: once it is back, it only says that
    /// something is not there.
    fn judged(&self, mut failed: Failed) -> Failed {
        if matches!(failed.cause, Cause::Error(Error::Io { .. })) && self.lost().is_some() {
            failed.lost = Some(true);
        }
        failed
    }

    /// Whether its drive is away, and the room with it. The folder it was in may be there without it, where
    /// a disk always gets the same one.
    fn is_away(&self) -> bool {
        let volume = self.volume.as_ref();
        self.provider.stat(&self.beside).is_err()
            || volume.is_some_and(|volume| !self.provider.is_mounted(volume))
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        let Err(error) = clear_room(&*self.provider, &self.path, ROOM_DEPTH) else {
            return;
        };
        // It is gone, unless its drive is: with that it comes back.
        if error.kind() != ErrorKind::NotFound || self.is_away() {
            self.leftovers.tell(error, None, &self.path);
        }
    }
}

fn entries(provider: &dyn Provider, folder: &VPath) -> rf_core::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    provider.list(folder, &CancelToken::new(), &mut |batch| {
        entries.extend(batch);
    })?;
    Ok(entries)
}

/// Removes the folder `room` with what is in it, down to `depth` folders. A link in it goes itself, never
/// what it leads to. What cannot be removed stays alone, and the first of them tells why.
pub(crate) fn clear_room(
    provider: &dyn Provider,
    room: &VPath,
    depth: usize,
) -> rf_core::Result<()> {
    let mut stays = None;
    for entry in entries(provider, room)? {
        let path = room.join(&entry.name)?;
        let gone = if entry.kind != EntryKind::Dir {
            provider.delete_leaf(&path)
        } else if depth > 0 {
            clear_room(provider, &path, depth - 1)
        } else {
            Ok(())
        };
        if let Err(error) = gone
            && error.kind() != ErrorKind::NotFound
        {
            stays.get_or_insert(error);
        }
    }
    match stays {
        Some(error) => Err(error),
        None => provider.remove_dir(room),
    }
}

/// What came of `results`, those of one file each or of one file of all: what was made, or why it was not
/// and which source is to blame.
fn settled(results: Results) -> (usize, Result<Vec<Made>, NotMade>) {
    let mut all = Vec::new();
    // Of a source nobody told of, nothing was made.
    if results.is_empty() {
        return (0, Err(NotMade::TooMuch));
    }
    for (at, result) in results.into_iter().enumerate() {
        match result {
            Ok(made) => all.extend(made),
            Err(why) => return (at, Err(why)),
        }
    }
    (0, Ok(all))
}

/// Whether the bytes of what `result` came of are none that are done with: it is made again, or was not
/// looked at to its end.
fn is_undone<T>(result: &Result<T, NotMade>) -> bool {
    matches!(
        result,
        Err(NotMade::Password | NotMade::Io { .. } | NotMade::Cancelled)
    )
}

/// What `made`, which was made of `source`, is to be called on `fs`: the name of the source is cut where
/// it is too long with `tail` after it.
fn called(made: &Made, source: &VPath, tail: &str, fs: FsKind) -> OsString {
    let own = source.as_local().and_then(Path::file_stem);
    let (Some(own), false) = (own, tail.is_empty()) else {
        return made.name.clone();
    };
    let with = |own: &OsStr| {
        let mut name = own.to_owned();
        name.push(tail);
        if let Some(ending) = Path::new(&made.name).extension() {
            name.push(".");
            name.push(ending);
        }
        name
    };
    let is_too_long = |name: &OsStr| {
        let issues = check_name(name, fs);
        let of_length = |issue: &IssueKind| matches!(issue, IssueKind::NameTooLong { .. });
        issues.iter().any(of_length)
    };
    let mut name = with(own);
    let mut own = own.to_string_lossy().into_owned();
    while is_too_long(&name) && own.pop().is_some() {
        name = with(own.trim_end().as_ref());
    }
    name
}

/// The failure of `source` for `why`.
fn not_made(why: NotMade, source: &VPath) -> Failed {
    let failed = match why {
        NotMade::Cancelled => Failed::new(Stage::Read, Error::Cancelled),
        NotMade::Io { os, text } => {
            let error = os.map_or_else(|| io::Error::other(text), io::Error::from_raw_os_error);
            Failed::new(Stage::Write, Error::io("convert", source.clone(), error))
        }
        why => Failed::refused(
            Stage::Read,
            Error::Unsupported(format!("not converted ({why:?}): {source}")),
            FailureReason::NotConverted(why),
        ),
    };
    failed.of(source)
}

fn join(folder: &VPath, name: &OsStr) -> Result<VPath, Failed> {
    folder.join(name).map_err(Cause::from).at(Stage::Commit)
}

/// Has the disk write out the file at `path`, or those in the folder there: with its name it is to have
/// its content too, whatever happens then. Gives one of them when the drive has to be told as well.
fn write_out(
    provider: &dyn Provider,
    path: &VPath,
    is_dir: bool,
) -> rf_core::Result<Option<VPath>> {
    if !is_dir {
        return Ok(provider.write_out(path)?.map(|_| path.clone()));
    }
    let mut cached = None;
    for entry in entries(provider, path)? {
        let is_dir = entry.kind == EntryKind::Dir;
        cached = write_out(provider, &path.join(&entry.name)?, is_dir)?.or(cached);
    }
    Ok(cached)
}

/// What was made of `sources`, one file of each or of all of them, until all of it has its place.
struct Turn<'b> {
    sources: &'b [Source],
    /// Their bytes, and whether those count as done.
    size: u64,
    counted: bool,
    /// What came of them that nobody has looked at yet.
    result: Option<Result<Vec<Made>, NotMade>>,
    /// Which source is to blame when nothing was made.
    blame: usize,
    /// Where what was made is, once that is not where the others of the batch are.
    again: Option<Room>,
    /// What has no place yet, and how many have one.
    left: VecDeque<Made>,
    placed: usize,
    /// Whether something of the sources is not in what was made.
    is_partial: bool,
    /// The first of `left` when it was about to get its place as the drive went: it may have it.
    given: Option<Committed>,
}

impl<'b> Turn<'b> {
    fn new(sources: &'b [Source], results: Results) -> Turn<'b> {
        let (blame, result) = settled(results);
        Turn {
            sources,
            size: sources.iter().map(|source| source.size).sum(),
            counted: !is_undone(&result),
            result: Some(result),
            blame,
            again: None,
            left: VecDeque::new(),
            placed: 0,
            is_partial: false,
            given: None,
        }
    }

    fn blamed(&self) -> &VPath {
        &self.sources[self.blame].path
    }
}

struct Work<'a> {
    spec: &'a ConvertSpec,
    /// The passwords that opened sources that were locked: others may have the same.
    keys: Vec<Password>,
    created: Vec<CreatedItem>,
}

impl Work<'_> {
    /// Makes the files of `sources` in a new folder. The bytes of those that are done with count as done
    /// then.
    fn converted(&self, ctx: &mut Ctx<'_>, sources: &[Source]) -> Result<(Room, Results), Failed> {
        let converter: &dyn Converter = ctx.env.converter.ok_or_else(|| {
            let error = Error::Unsupported("nobody makes files of another kind here".to_owned());
            Failed::new(Stage::Plan, error)
        })?;
        let room = Room::beside(ctx, &sources[0], self.keys.len())?;
        let paths: Vec<_> = sources
            .iter()
            .filter_map(|source| Some(source.path.as_local()?.to_path_buf()))
            .collect();
        let order = Order {
            what: &self.spec.what,
            sources: &paths,
            together: self.spec.together,
            passwords: match self.spec.lock.password() {
                Some(lock) => slice::from_ref(lock),
                None => &self.keys,
            },
        };
        let into = room.path.as_local().unwrap_or(Path::new("")).to_path_buf();
        let cancel = ctx.env.control.cancel_token();
        let total: u64 = sources.iter().map(|source| source.size).sum();
        let mut counted = 0;
        let mut tell = |at: rf_vfs::convert::Progress| {
            let source = &sources[at.source.min(sources.len() - 1)];
            #[allow(
                clippy::cast_precision_loss,
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a share of the bytes, for the bar alone"
            )]
            let now = (total as f64 * f64::from(at.done.clamp(0.0, 1.0))) as u64;
            let more = now.min(total).saturating_sub(counted);
            counted += more;
            ctx.add_bytes(more, &source.path, false);
        };
        let results = converter.convert(&order, &into, &mut tell, &cancel);
        let undone = if self.spec.together {
            total * u64::from(results.iter().any(is_undone))
        } else {
            let each = sources.iter().zip(&results);
            each.map(|(source, result)| source.size * u64::from(is_undone(result)))
                .sum()
        };
        let done = total - undone;
        ctx.take_back_to(ctx.counted() - counted.saturating_sub(done));
        let more = done.saturating_sub(counted);
        ctx.add_bytes(more, &sources[sources.len() - 1].path, false);
        Ok((room, results))
    }

    /// Makes the files of `batch` and gives them their places. `false` when the job stops.
    fn batch(&mut self, ctx: &mut Ctx<'_>, batch: &[Source]) -> bool {
        let errors = self.spec.errors;
        let made = ctx.attempt(errors, Some(&batch[0].path), None, |ctx| {
            ctx.check().at(Stage::Plan)?;
            self.converted(ctx, batch)
        });
        let (room, results) = match made {
            Attempt::Done(made) => made,
            Attempt::Skipped => {
                // Their folder takes nothing: that is so for all of them.
                if let Some(failure) = ctx.report.failures.last().cloned() {
                    let others = batch[1..].iter().map(|source| {
                        let mut failure = failure.clone();
                        failure.source = Some(source.path.clone());
                        failure
                    });
                    ctx.report.failures.extend(others);
                }
                return true;
            }
            Attempt::Stop => return false,
        };
        let mut results = results.into_iter();
        let each = if self.spec.together { batch.len() } else { 1 };
        for sources in batch.chunks(each) {
            let results = results.by_ref().take(sources.len()).collect();
            if !self.one(ctx, &room, Turn::new(sources, results)) {
                return false;
            }
        }
        true
    }

    /// Gives what was made for `turn` its place, or tells why there is nothing. `false` when the job
    /// stops.
    fn one(&mut self, ctx: &mut Ctx<'_>, room: &Room, mut turn: Turn<'_>) -> bool {
        let sources = turn.sources;
        let first = turn.blamed().clone();
        let put = ctx.attempt(self.spec.errors, Some(&first), None, |ctx| {
            self.put(ctx, room, &mut turn)
        });
        let is_done = match put {
            Attempt::Done(None) => true,
            Attempt::Done(Some(locked)) => {
                ctx.report.failures.push(locked.record(None, None));
                false
            }
            Attempt::Skipped => false,
            Attempt::Stop => return false,
        };
        if !turn.counted {
            ctx.add_bytes(turn.size, turn.blamed(), false);
        }
        if is_done {
            ctx.all_done(Totals {
                files: sources.len() as u64,
                ..Totals::default()
            });
            if turn.is_partial {
                let error = Error::Unsupported(format!("not all of it was converted: {first}"));
                let partly = Failed::refused(Stage::Read, error, FailureReason::PartlyConverted);
                ctx.warn(
                    partly,
                    Some(&sources[0].path),
                    ctx.report.outputs.last().cloned().as_ref(),
                );
            }
            if let (Some(journal), Some(target)) = (ctx.env.journal, ctx.report.outputs.last())
                && turn.placed > 0
            {
                // Run again after a crash, the job leaves this one out.
                journal.append(Record::Named {
                    job: ctx.id,
                    source: sources[0].path.clone(),
                    target: target.clone(),
                });
            }
        }
        true
    }

    /// Gives what was made for `turn`, which is in `room`, its place. It is made anew when it is not there
    /// any more, or when its drive was not: that may have lost of it what it was not given for sure, and it
    /// says nothing of that. Gives the failure back when it is that nobody knows the password: there is
    /// nothing to be asked about it.
    fn put(
        &mut self,
        ctx: &mut Ctx<'_>,
        room: &Room,
        turn: &mut Turn<'_>,
    ) -> Result<Option<Failed>, Failed> {
        ctx.check().at(Stage::Commit)?;
        let first = &turn.sources[0];
        let given = turn.given.take();
        if let Some(given) = given.filter(|given| given.has_its_name(&*first.provider)) {
            // It has it for sure once the drive has written that out; what fails now is told by the next.
            let _ = first.provider.sync_dir(&first.folder);
            self.keep(ctx, &*first.provider, given.target);
            turn.left.pop_front();
            turn.placed += 1;
            if turn.left.is_empty() {
                return Ok(None);
            }
        }
        if turn.again.as_ref().unwrap_or(room).waits != ctx.places.waits() {
            turn.result = None;
            turn.left.clear();
        }
        if turn.left.is_empty() {
            let mut result = match turn.result.take() {
                Some(result) => result,
                None => self.again(ctx, turn)?,
            };
            if ctx.interactive && self.spec.what != What::Locked {
                result = self.opened(ctx, room, turn, result)?;
                if result == Err(NotMade::Password) {
                    return Ok(Some(not_made(NotMade::Password, turn.blamed())));
                }
            }
            let made = result.map_err(|why| {
                let room = turn.again.as_ref().unwrap_or(room);
                room.judged(not_made(why, turn.blamed()))
            })?;
            turn.is_partial = made.iter().any(|made| made.is_partial);
            turn.left = made.into_iter().skip(turn.placed).collect();
        }
        let room = turn.again.as_ref().unwrap_or(room);
        while let Some(made) = turn.left.front() {
            let given = &mut turn.given;
            if let Err(failed) = self.take_out(ctx, room, first, made, given) {
                if failed.cause.kind() == ErrorKind::NotFound && given.is_none() {
                    turn.left.clear();
                }
                return Err(room.judged(failed));
            }
            turn.left.pop_front();
            turn.placed += 1;
        }
        // What this step counted stays with it.
        turn.counted |= ctx.counted() == turn.size;
        Ok(None)
    }

    /// Makes what `turn` is about once more, in a folder of its own.
    fn again(
        &self,
        ctx: &mut Ctx<'_>,
        turn: &mut Turn<'_>,
    ) -> Result<Result<Vec<Made>, NotMade>, Failed> {
        if std::mem::take(&mut turn.counted) {
            ctx.uncount(turn.size);
        }
        // The one before goes first: there may be no room for both.
        turn.again = None;
        let (room, results) = self.converted(ctx, turn.sources)?;
        turn.again = Some(room);
        let (blame, result) = settled(results);
        turn.blame = blame;
        Ok(result)
    }

    /// `result`, or what comes once somebody has told the passwords it wants. Those that opened other files
    /// since `room` was filled are tried first.
    fn opened(
        &mut self,
        ctx: &mut Ctx<'_>,
        room: &Room,
        turn: &mut Turn<'_>,
        mut result: Result<Vec<Made>, NotMade>,
    ) -> Result<Result<Vec<Made>, NotMade>, Failed> {
        let known = turn.again.as_ref().unwrap_or(room).keys;
        if result == Err(NotMade::Password) && known < self.keys.len() {
            result = self.again(ctx, turn)?;
        }
        let mut asked = None;
        while result == Err(NotMade::Password) {
            let wrong = asked == Some(turn.blame);
            if wrong {
                self.keys.pop();
            }
            let ask = PasswordAsk {
                archive: turn.blamed().clone(),
                wrong,
            };
            let answer = ctx.waiting(|| ctx.env.resolver.password(ctx.id, &ask));
            let Some(key) = answer else {
                break;
            };
            self.keys.push(key);
            asked = Some(turn.blame);
            ctx.check().at(Stage::Read)?;
            result = self.again(ctx, turn)?;
        }
        Ok(result)
    }

    /// Gives `made`, which is in `room`, its place beside `source` under its name ([`called`]) or that with
    /// a number. When it may have it though this fails, `given` says which.
    fn take_out(
        &mut self,
        ctx: &mut Ctx<'_>,
        room: &Room,
        source: &Source,
        made: &Made,
        given: &mut Option<Committed>,
    ) -> Result<(), Failed> {
        let provider = &*room.provider;
        let from = room.place_of(made)?;
        let entry = provider.stat(&from).at(Stage::Commit)?;
        let is_dir = match entry.kind {
            EntryKind::Dir => true,
            EntryKind::File => false,
            EntryKind::Symlink | EntryKind::Other => {
                let error = Error::Unsupported(format!("no regular file: {from}"));
                let reason = FailureReason::NotARegularFile;
                return Err(Failed::refused(Stage::Commit, error, reason));
            }
        };
        let folder = &source.folder;
        let fs = FsKind::from_fs_name(provider.fs_name(folder).as_deref());
        let called = called(made, &source.path, &self.spec.tail, fs);
        let wanted = join(folder, &called)?;
        if let Some(issue) = name_issue(&called, &wanted, fs, ctx.env.naming_os) {
            return Err(Failed::issue(Stage::Preflight, issue).writing(&wanted));
        }
        if let Some(file) = write_out(provider, &from, is_dir).at(Stage::Write)? {
            provider.flush_drive(&file).at(Stage::Write)?;
        }
        if let Some(lost) = room.lost() {
            return Err(lost);
        }
        let mut named = Committed {
            source: from.clone(),
            entry,
            target: wanted.clone(),
            temp: from,
            commit: RenameMode::NoReplace,
            over: None,
        };
        while let Err(error) = provider.rename(&named.temp, &named.target, named.commit) {
            if error.kind() == ErrorKind::AlreadyExists {
                named.target = free_name(provider, &wanted, is_dir, ctx.env.naming_os, |_| false)?;
                continue;
            }
            // A server may have done it, and its answer be lost.
            if named.has_its_name(provider) {
                break;
            }
            let failed = Failed::new(Stage::Commit, error).writing(&named.target);
            *given = Some(named);
            return Err(failed);
        }
        // The name is to last as well: the job says of it that it is done. A folder that does not let
        // itself be opened for that is as good.
        let synced = provider.sync_dir(folder).at(Stage::Commit);
        let lost = match synced {
            Ok(()) => room.lost(),
            Err(mut failed) => ctx.judge(&mut failed).then_some(failed),
        };
        if let Some(lost) = lost {
            *given = Some(named);
            return Err(lost);
        }
        self.keep(ctx, provider, named.target);
        Ok(())
    }

    /// Counts what is at `to` as made.
    fn keep(&mut self, ctx: &mut Ctx<'_>, provider: &dyn Provider, to: VPath) {
        if let Ok(entry) = provider.stat(&to) {
            self.created
                .push(CreatedItem::from_entry(to.clone(), &entry));
        }
        ctx.report.outputs.push(to);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_name_is_cut_for_what_comes_after_it() {
        let folder = if cfg!(windows) { "C:\\f" } else { "/f" };
        let name = |stem: &str, tail: &str, fs: FsKind| {
            let source = Path::new(folder).join(format!("{stem}.png"));
            let made = Made::new("0/made".into(), "made.jpg".into());
            let name = called(&made, &VPath::local(source).unwrap(), tail, fs);
            name.into_string().unwrap()
        };
        assert_eq!(name("a", "_1", FsKind::Ntfs), "a_1.jpg");
        assert_eq!(name("a", "", FsKind::Ntfs), "made.jpg");
        let long = "가".repeat(251);
        let units = name(&long, "_줄임", FsKind::Ntfs);
        assert_eq!(units, format!("{}_줄임.jpg", "가".repeat(248)));
        // Three bytes each, where bytes count.
        let bytes = name(&long, "_줄임", FsKind::Apfs);
        assert_eq!(bytes, format!("{}_줄임.jpg", "가".repeat(81)));
        let end = format!("{} b", "a".repeat(249));
        let cut = name(&end, "_1", FsKind::Ntfs);
        assert_eq!(cut, format!("{}_1.jpg", "a".repeat(249)));
    }
}
