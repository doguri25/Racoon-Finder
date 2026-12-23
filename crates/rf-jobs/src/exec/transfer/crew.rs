//! The small files of a copy, or of a move that has to copy, a group of them at a time (XFER-04).
//!
//! A small file is copied in no time, and then the disk is waited for: until it has the file for sure,
//! which takes it about as long for one file as for many that are asked for at once. So the walk only
//! settles where such a file goes, and [`takes`] it into the group. All the files of a group are
//! written, then all are made durable and read back when the job checks its copies (both by several
//! [`Hands`] where the disks are good at it), then the cache of the drive is flushed, once. Only then
//! does each file get its name, one after the other in the order the walk came by them ([`close`]).
//!
//! The user is asked nothing while files wait in the group: they are given their names first, so what the
//! user sees behind the question is what the job has done ([`ahead`]).
//!
//! What a file goes through is what `file::copy_file` does with one, and it is done in the same order:
//! no file has its name before the disk has all of it. What the walk does with a folder once all is in
//! it waits for the files before it. A file that goes wrong is reported when its turn comes, as the
//! failure of the first try at it, and every other try is one of `copy_file`. One that was written well
//! and could not be made durable is copied by itself before anybody hears of it, and so is one that found
//! the disk full: the others of the group may have had its room.
//!
//! What a move has copied goes from its source once the names of the group are on the disk, which are
//! written out once for each folder ([`take_held`]). Nothing waits between a name and that, not even for
//! a pause: only then is a file in one place again. So a file that is copied by itself comes after what
//! is before it has gone.
//!
//! A drive that goes away takes the group with it: once the job has waited for it, what is left of the
//! group is copied file by file. It may be back before anybody has missed it, without what it was not
//! given for sure, and then its files are as good as any for whoever opens them. So the group takes note
//! of the drive before the first file is written ([`Presence`]), and believes none of them unless that has
//! been there all the while.
//!
//! Between what is settled of a file and its name there is time for others, all the more when the user is
//! asked something or the job is paused. A file that is to take the place of another one does so only
//! while that is what it was, and one whose name is taken by then is settled anew.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::ControlFlow;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use rf_core::{Entry, EntryKind, VPath};
use rf_vfs::{Medium, Presence, RenameMode};

use super::mover::{self, Going, Placed, Synced};
use super::{
    Ended, Fate, First, Flow, Folder, Leaf, Log, Place, Ready, Walk, copy_leaf, kind_taken,
    leave_dir, place, was_put,
};
use crate::exec::desk::Desk;
use crate::exec::file::Source;
use crate::exec::hands::{self, Hands, Kept, Piece, Said, Task, Written};
use crate::exec::scan::{Plan, Planned};
use crate::exec::shortcuts::Shortcuts;
use crate::exec::{At, Attempt, Ctx, Failed, Stopped, Temp, coming_key};
use crate::preflight::check_path_len;
use crate::report::{FailureReason, Stage};
use crate::spec::{Partial, TransferSpec, Verify};

/// The files a group has at first: the next one has more when it was quick, up to what its [`Pace`]
/// says.
const FIRST: usize = 32;

/// The fewest files a group is cut down to when it was slow.
const FEWEST: usize = 8;

/// A group that took no longer than this was quick.
const QUICK: Duration = Duration::from_millis(250);

/// One that took longer than this was slow: the job's counts stand still meanwhile, and a cancel takes
/// all of it back.
const SLOW: Duration = Duration::from_secs(1);

/// How long the first file of a group waits for others at the most.
const GATHERS: Duration = Duration::from_millis(500);

/// The most folders whose disks are asked for: what is in another one is taken for being on a disk
/// nothing is known of.
const MOST_FOLDERS: usize = 64;

/// How much is done at the same time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pace {
    /// How many files are written at the same time. A single one is written by the job's own thread.
    writers: usize,
    /// How many are made durable, and read back, at the same time.
    keepers: usize,
    /// The most files of a group, and the most bytes.
    files: usize,
    bytes: u64,
}

impl Pace {
    /// The pace of a copy from one kind of disk to another. What it is copied to counts most: what is
    /// read there is read back from it.
    fn between(source: Medium, target: Medium) -> Pace {
        let hands = |medium| match medium {
            Medium::Solid => 8,
            Medium::Network => 4,
            Medium::Spinning | Medium::Unknown => 1,
        };
        let (files, bytes) = match target {
            Medium::Solid => (256, 64 << 20),
            Medium::Network => (128, 32 << 20),
            Medium::Spinning | Medium::Unknown => (256, 16 << 20),
        };
        Pace {
            writers: hands(source).min(hands(target)),
            // The system puts what it is asked for at the same time in the best order for the head.
            keepers: match target {
                Medium::Spinning => 4,
                other => hands(other),
            },
            files,
            bytes,
        }
    }
}

/// How far a file of the group is.
#[derive(Debug)]
enum State {
    /// A hand is at it.
    Open,
    Written(Written),
    Kept(Kept),
    Failed(Failed),
    /// It is to be copied by itself.
    Alone,
}

/// A file of the group.
#[derive(Debug)]
struct Filed {
    piece: Arc<Piece>,
    /// Its temporary file, until that is removed or has its name.
    temp: Option<Temp>,
    state: State,
    /// Whether all of it was written.
    was_written: bool,
    /// What was counted of it.
    counted: u64,
    /// The path it gets, by `commit`.
    path: VPath,
    commit: RenameMode,
    /// What it takes the place of.
    over: Option<Entry>,
    leaf: Waiting,
}

impl Filed {
    /// Whether what it takes the place of is still what was settled about. When nothing was there, giving
    /// it its name tells.
    fn is_as_settled(&self) -> bool {
        if self.commit == RenameMode::NoReplace {
            return true;
        }
        let look = |entry: &Entry| (entry.kind, entry.size, entry.modified, entry.identity());
        let now = self.piece.dst.stat(&self.path).ok();
        now.is_some_and(|now| {
            self.over
                .as_ref()
                .is_some_and(|over| look(over) == look(&now))
        })
    }
}

/// A [`Leaf`] that waits for its turn.
#[derive(Debug)]
struct Waiting {
    walk: Walk,
    source: VPath,
    entry: Entry,
    target: VPath,
    folder: Folder,
    depth: usize,
    fate: Fate,
}

impl Waiting {
    fn new(leaf: Leaf<'_>) -> Waiting {
        Waiting {
            walk: leaf.walk.clone(),
            source: leaf.source.clone(),
            entry: leaf.entry.clone(),
            target: leaf.target.clone(),
            folder: leaf.folder,
            depth: leaf.depth,
            fate: leaf.fate.clone(),
        }
    }

    fn leaf(&self) -> Leaf<'_> {
        Leaf {
            walk: &self.walk,
            source: &self.source,
            entry: &self.entry,
            target: &self.target,
            folder: self.folder,
            depth: self.depth,
            fate: &self.fate,
        }
    }
}

/// What is to be done once everything before it is, in the order of the walk.
#[derive(Debug)]
enum Step {
    File(Box<Filed>),
    /// A link, or what is no file at all: there is nothing to do for it before its turn comes.
    Later(Box<Waiting>),
    /// All that goes into a folder has come.
    Dir(Box<Ended>),
    /// An item of the job is at this path: a folder that was made.
    Output(VPath),
}

/// What a move does once the files before it have their names.
#[derive(Debug)]
enum Held {
    /// The source of a file that is there goes.
    File(Box<(Waiting, Placed)>),
    /// All that goes into a folder is there.
    Dir(Box<Ended>),
}

/// The group, and the hands that work on it.
#[derive(Debug)]
pub(super) struct Crew {
    /// They go before the files they may be at.
    hands: Hands,
    steps: Vec<Step>,
    /// How many files a hand is at, or is to be.
    open: usize,
    /// The folders the files are to be in.
    folders: HashSet<VPath>,
    /// The drives those are on, one of each, as they were before the first file there was written.
    drives: Vec<Box<dyn Presence>>,
    /// What a move takes away once the group is done: files, links and folders.
    leaving: HashSet<VPath>,
    pace: Pace,
    /// The disks of the folders of the items, as far as they were asked for.
    media: HashMap<VPath, Medium>,
    /// How many files the group is to have, and how many it has.
    most: usize,
    files: usize,
    bytes: u64,
    /// Whether one failed as the next ones would: the disk is full, or the archive locked.
    stuck: bool,
    since: Instant,
    /// How often the job had waited for a drive when the group was begun.
    waits: u32,
    verify: Verify,
}

/// The job's own thread, at a file of the group.
struct Own<'a, 'e> {
    ctx: &'a mut Ctx<'e>,
    counted: &'a mut u64,
}

impl Desk for Own<'_, '_> {
    fn check(&self) -> rf_core::Result<()> {
        self.ctx.check()
    }

    fn count(&mut self, n: u64, source: &VPath, first_of_large: bool) {
        *self.counted += n;
        self.ctx.add_apart(n, source, first_of_large);
    }

    /// A file that takes notes is none for a group.
    fn note_partial(&mut self, _partial: &Partial) {}

    fn is_cut_off(&self) -> bool {
        self.ctx.env.control.is_cut_off()
    }

    fn shortcuts(&self) -> &Shortcuts {
        &self.ctx.shortcuts
    }
}

impl Crew {
    /// The crew of the transfer `spec`, planned as `plan`; `None` when it is of no use to it. One that puts
    /// two items at one name looks at what it did with the first before it comes to the second.
    pub(super) fn of(ctx: &Ctx<'_>, spec: &TransferSpec, plan: &Plan) -> Option<Crew> {
        // What is in a folder that is expected to be renamed is not planned.
        let surprises = |planned: &Planned| planned.rename && planned.entry.kind == EntryKind::Dir;
        let few = ctx.report.planned.files < 2 && !plan.items.iter().any(surprises);
        if spec.repeats_a_name() || few || plan.items.is_empty() {
            return None;
        }
        Some(Crew {
            hands: Hands::new(ctx.env.control.clone(), ctx.check.by, ctx.shortcuts.clone()),
            steps: Vec::new(),
            open: 0,
            folders: HashSet::new(),
            drives: Vec::new(),
            leaving: HashSet::new(),
            pace: Pace::between(Medium::Unknown, Medium::Unknown),
            media: HashMap::new(),
            most: FIRST,
            files: 0,
            bytes: 0,
            stuck: false,
            since: Instant::now(),
            waits: 0,
            verify: ctx.check.by,
        })
    }

    /// The disk the item `path` is on, or is to be.
    fn medium(&mut self, ctx: &Ctx<'_>, path: &VPath) -> Medium {
        // What is in an archive is read as it comes, by the thread that said it would.
        if path.holder().is_some() {
            return Medium::Unknown;
        }
        let folder = path.parent().unwrap_or_else(|| path.clone());
        if let Some(known) = self.media.get(&folder) {
            return *known;
        }
        if self.media.len() >= MOST_FOLDERS {
            return Medium::Unknown;
        }
        let medium = ctx
            .provider(&folder)
            .map_or(Medium::Unknown, |provider| provider.medium(&folder));
        self.media.insert(folder, medium);
        medium
    }

    /// Whether the file `leaf` is one for a group. A large one is not, nor is one that an earlier run
    /// was cut off in, or that notes how far it is.
    fn suits(&self, ctx: &Ctx<'_>, leaf: Leaf<'_>) -> bool {
        let entry = leaf.entry;
        let notes = ctx.runs.goes_on && entry.size >= ctx.env.checkpoints.from;
        entry.size < self.pace.bytes
            && !notes
            && ctx.runs.left.iter().all(|left| left.source != *leaf.source)
    }

    fn is_full(&self) -> bool {
        self.stuck
            || self.files >= self.most
            || self.bytes >= self.pace.bytes
            || self.steps.len() >= 4 * self.pace.files
            || self.since.elapsed() >= GATHERS
    }

    /// Notes that what is to be done next is the first of a group.
    fn begin(&mut self, ctx: &Ctx<'_>) {
        if self.steps.is_empty() {
            self.since = Instant::now();
            self.waits = ctx.places.waits();
        }
    }

    /// Puts `leaf`, which is no file, off until what is before it is done; `false` when nothing is.
    fn puts_off(&mut self, ctx: &mut Ctx<'_>, leaf: Leaf<'_>) -> bool {
        if self.steps.is_empty() {
            return false;
        }
        ctx.coming.insert(coming_key(leaf.target));
        self.takes_away(leaf);
        self.steps.push(Step::Later(Box::new(Waiting::new(leaf))));
        true
    }

    /// Notes that `leaf` goes from its source once the group is done, if it is moved.
    fn takes_away(&mut self, leaf: Leaf<'_>) {
        if matches!(leaf.fate, Fate::Goes(_)) {
            self.leaving.insert(leaf.source.clone());
        }
    }

    /// Whether an item of the job is, or is in, or has in it, what a move takes away once the group is
    /// done.
    fn waits_for(&self, planned: &Planned) -> bool {
        if self.leaving.is_empty() {
            return false;
        }
        let source = &planned.item.source;
        let mut above = Some(source.clone());
        while let Some(path) = above {
            if self.leaving.contains(&path) {
                return true;
            }
            above = path.parent();
        }
        planned.entry.kind == EntryKind::Dir
            && self.leaving.iter().any(|gone| gone.starts_with(source))
    }

    /// Takes note of the drive `settled` goes to. Fails when that cannot be, and then the file is none for
    /// a group.
    fn note_drive(&mut self, settled: &Settled) -> rf_core::Result<()> {
        let Some(folder) = settled.path.parent() else {
            return Ok(());
        };
        if self.folders.contains(&folder) {
            return Ok(());
        }
        if let Some(drive) = settled.piece.dst.presence(&folder)? {
            let volume = drive.volume();
            if self.drives.iter().all(|known| known.volume() != volume) {
                self.drives.push(drive);
            }
        }
        self.folders.insert(folder);
        Ok(())
    }

    /// Takes the file `leaf` into the group, which goes where `settled` says, and has it written.
    fn add(&mut self, ctx: &mut Ctx<'_>, leaf: Leaf<'_>, settled: Settled) {
        let Settled {
            piece,
            path,
            commit,
            over,
        } = settled;
        self.begin(ctx);
        self.files += 1;
        self.bytes += piece.entry.size;
        ctx.coming.insert(coming_key(&path));
        self.takes_away(leaf);
        ctx.working_on(&piece.source);
        let mut waiting = Waiting::new(leaf);
        waiting.entry.clone_from(&piece.entry);
        let piece = Arc::new(piece);
        self.steps.push(Step::File(Box::new(Filed {
            temp: Some(Temp::new(ctx, &piece)),
            piece,
            state: State::Open,
            was_written: false,
            counted: 0,
            path,
            commit,
            over,
            leaf: waiting,
        })));
        self.work_on(ctx, self.steps.len() - 1, None, self.pace.writers);
        while let Some(said) = self.hands.heard() {
            self.hear(ctx, said);
        }
    }

    /// Has the file number `at` written, or kept once it is `written`, by one of `most` hands, or by
    /// this thread when that is one or there is no other.
    fn work_on(&mut self, ctx: &mut Ctx<'_>, at: usize, written: Option<Written>, most: usize) {
        let Some(Step::File(filed)) = self.steps.get_mut(at) else {
            return;
        };
        let task = Task {
            at,
            piece: Arc::clone(&filed.piece),
            written,
        };
        self.open += 1;
        let task = if most > 1 {
            match self.hands.ask(task, most) {
                Ok(()) => return,
                Err(task) => task,
            }
        } else {
            task
        };
        let mut desk = Own {
            ctx,
            counted: &mut filed.counted,
        };
        let said = match &task.written {
            None => Said::Written {
                at,
                done: hands::write(&mut desk, &task.piece, self.verify),
            },
            Some(written) => Said::Kept {
                at,
                done: hands::keep(&mut desk, &task.piece, written, self.verify),
            },
        };
        self.hear(ctx, said);
    }

    fn hear(&mut self, ctx: &mut Ctx<'_>, said: Said) {
        let (at, state) = match said {
            Said::Counted {
                at,
                bytes,
                first_of_large,
            } => {
                if let Some(Step::File(filed)) = self.steps.get_mut(at) {
                    filed.counted += bytes;
                    ctx.add_apart(bytes, &filed.piece.source, first_of_large);
                }
                return;
            }
            Said::Written { at, done } => (at, done.map_or_else(State::Failed, State::Written)),
            Said::Kept { at, done } => (at, done.map_or_else(State::Failed, State::Kept)),
            Said::Panicked(payload) => std::panic::resume_unwind(payload),
        };
        self.open -= 1;
        if let State::Failed(failed) = &state {
            self.stuck |= is_no_exception(failed);
        }
        if let Some(Step::File(filed)) = self.steps.get_mut(at) {
            filed.was_written |= matches!(state, State::Written(_));
            filed.state = state;
        }
    }

    /// Waits until no hand is at a file.
    fn wait(&mut self, ctx: &mut Ctx<'_>) {
        while self.open > 0
            && let Some(said) = self.hands.listen()
        {
            self.hear(ctx, said);
        }
    }

    fn filed(&mut self) -> impl Iterator<Item = &mut Filed> {
        self.steps.iter_mut().filter_map(|step| match step {
            Step::File(filed) => Some(&mut **filed),
            Step::Later(_) | Step::Dir(_) | Step::Output(_) => None,
        })
    }

    /// What failed as the next ones would is copied by itself: the others of the group may have been what
    /// was in its way. When it was the room on the disk, so is what comes after it, which has some of that.
    fn make_way(&mut self) {
        if self.files < 2 {
            return;
        }
        let mut is_full = false;
        for filed in self.filed() {
            match &filed.state {
                State::Failed(failed) if is_no_exception(failed) => {
                    is_full |= found_it_full(failed);
                }
                State::Written(_) | State::Kept(_) if is_full => {}
                _ => continue,
            }
            filed.state = State::Alone;
        }
    }

    /// Makes the files of the group durable, all that can be, and removes the others. Of a job that was
    /// cancelled nothing is kept.
    fn finish(&mut self, ctx: &mut Ctx<'_>) {
        self.wait(ctx);
        self.make_way();
        let mut gone = false;
        if ctx.check_cancelled().is_ok() {
            ctx.check.now = self.verify != Verify::No;
            for at in 0..self.steps.len() {
                if let Some(Step::File(filed)) = self.steps.get_mut(at)
                    && let State::Written(_) = &filed.state
                    && let State::Written(written) =
                        std::mem::replace(&mut filed.state, State::Open)
                {
                    self.work_on(ctx, at, Some(written), self.pace.keepers);
                }
            }
            self.wait(ctx);
            ctx.check.now = false;
            self.make_way();
            gone = self.flush(ctx);
        }
        self.drives.clear();
        self.sort_out(ctx, gone);
    }

    /// Flushes the cache of each drive that may still have something of the group in it, and says
    /// whether one has gone away. Of what is on one that was away in the meantime nothing is sure, and
    /// which files those are is not looked into.
    fn flush(&mut self, ctx: &mut Ctx<'_>) -> bool {
        let mut volumes: BTreeMap<u64, Vec<&mut Filed>> = BTreeMap::new();
        for filed in self.filed() {
            if let State::Kept(Kept {
                volume: Some(volume),
                ..
            }) = &filed.state
            {
                volumes.entry(*volume).or_default().push(filed);
            }
        }
        let mut gone = false;
        for filed in volumes.into_values() {
            let Some(piece) = filed.first().map(|first| &first.piece) else {
                continue;
            };
            if let Err(failed) = piece.dst.flush_drive(&piece.temp).at(Stage::Write) {
                gone = gone || ctx.judge(&mut { failed });
                for filed in filed {
                    filed.state = State::Alone;
                }
            }
        }
        if self.drives.iter().any(|drive| drive.confirm().is_err()) {
            gone = gone || !ctx.all_there();
            for filed in self.filed() {
                if let State::Kept(_) = &filed.state {
                    filed.state = State::Alone;
                }
            }
        }
        gone
    }

    /// Removes the temporary files of what failed, or leaves them for when a drive that is `gone` is
    /// back, and takes back what was counted of it. What failed once it was written is copied by
    /// itself.
    fn sort_out(&mut self, ctx: &mut Ctx<'_>, mut gone: bool) {
        for filed in self.filed() {
            match &mut filed.state {
                State::Failed(failed) => {
                    gone = gone || ctx.judge(failed);
                    let known = failed.is(&FailureReason::NotTheSame)
                        || failed.cause.kind() == rf_core::ErrorKind::Cancelled;
                    if filed.was_written && !known {
                        filed.state = State::Alone;
                    }
                }
                State::Alone => {}
                State::Open | State::Written(_) | State::Kept(_) => continue,
            }
            if let Some(mut temp) = filed.temp.take()
                && gone
            {
                ctx.lately.litter(temp.path());
                temp.disarm();
            }
            ctx.uncount(std::mem::take(&mut filed.counted));
        }
    }

    /// The steps of the group, which is empty then.
    fn hand_over(&mut self) -> Vec<Step> {
        self.folders.clear();
        self.drives.clear();
        self.leaving.clear();
        (self.files, self.bytes, self.stuck) = (0, 0, false);
        std::mem::take(&mut self.steps)
    }

    /// Makes the next group larger or smaller, now that one of `files` took so long.
    fn pace_itself(&mut self, files: usize, took: Duration) {
        if took > SLOW {
            self.most = (files / 2).max(FEWEST);
        } else if took <= QUICK && files >= self.most {
            self.most *= 2;
        }
        self.most = self.most.min(self.pace.files);
    }
}

/// Whether the next files will fail as one that `failed` did: the disk is full, or the archive they are in
/// wants a password.
fn is_no_exception(failed: &Failed) -> bool {
    found_it_full(failed) || failed.locked().is_some()
}

/// Whether there was no room on the disk.
fn found_it_full(failed: &Failed) -> bool {
    failed.cause.kind() == rf_core::ErrorKind::StorageFull
}

/// Where a file goes, and all a hand needs to copy it.
struct Settled {
    piece: Piece,
    path: VPath,
    commit: RenameMode,
    /// What it takes the place of.
    over: Option<Entry>,
}

/// What came of settling where a file goes.
enum Where {
    /// An earlier run of a copy has put it there.
    There(VPath),
    /// A move has renamed it, or an earlier run of it has copied it.
    Moved(Box<Placed>),
    To(Box<Settled>),
}

/// Before an item of the job is begun: sets the pace for it. What it reads may be what the group is
/// about to name.
pub(super) fn turn_to(ctx: &mut Ctx<'_>, planned: &Planned, log: &mut Log) -> Flow {
    let Some(crew) = &mut log.crew else {
        return ControlFlow::Continue(());
    };
    let (source, target) = (&planned.item.source, &planned.item.target);
    let pace = Pace::between(crew.medium(ctx, source), crew.medium(ctx, target));
    let reads_ours = ctx.is_coming(source)
        || crew.waits_for(planned)
        || crew.folders.iter().any(|folder| folder.starts_with(source));
    if pace != crew.pace || reads_ours {
        close(ctx, log)?;
    }
    if let Some(crew) = &mut log.crew {
        crew.pace = pace;
    }
    ControlFlow::Continue(())
}

/// Before anything is looked for at `path`: what the group is about to put there must be there.
pub(super) fn clear(ctx: &mut Ctx<'_>, path: &VPath, log: &mut Log) -> Flow {
    if ctx.is_coming(path) {
        close(ctx, log)
    } else {
        ControlFlow::Continue(())
    }
}

/// [`Ctx::attempt`] at `op`, a step that settles what becomes of the first of `paths`, which goes to the
/// second, under the job's error policy. When it fails, or has something to ask, what waits in the group
/// is finished before anybody hears of it.
pub(super) fn ahead<'e, T>(
    ctx: &mut Ctx<'e>,
    walk: &Walk,
    paths: (&VPath, &VPath),
    log: &mut Log,
    mut op: impl FnMut(&mut Ctx<'e>) -> Result<T, Failed>,
) -> ControlFlow<(), Attempt<T>> {
    let mut first = None;
    if log.crew.as_ref().is_some_and(|crew| !crew.steps.is_empty()) {
        match ctx.without_asking(&mut op) {
            Ok(done) => return ControlFlow::Continue(Attempt::Done(done)),
            Err(failed) => first = failed,
        }
        close(ctx, log)?;
    }
    let done = ctx.attempt(walk.errors, Some(paths.0), Some(paths.1), |ctx| {
        first.take().map_or_else(|| op(ctx), Err)
    });
    ControlFlow::Continue(done)
}

/// Whether a file or link was taken into the group, or is done with already.
#[derive(Debug)]
pub(super) enum Taken {
    Yes,
    /// It is to be copied or moved by itself, and nothing is before it any more: it is no file for a
    /// group, there is something to ask about it, or it failed so.
    No(Option<Failed>),
}

/// Takes the file or link `leaf` into the group, if it is one for it. One that is skipped is done with at
/// once.
pub(super) fn takes(ctx: &mut Ctx<'_>, leaf: Leaf<'_>, log: &mut Log) -> ControlFlow<(), Taken> {
    // The one before this may have been skipped, or put off.
    if log.crew.as_ref().is_some_and(Crew::is_full) {
        close(ctx, log)?;
    }
    let Some(crew) = &mut log.crew else {
        return ControlFlow::Continue(Taken::No(None));
    };
    if leaf.entry.kind != EntryKind::File {
        // What is in an archive is read in the order it is in there.
        if leaf.source.holder().is_none() && crew.puts_off(ctx, leaf) {
            return ControlFlow::Continue(Taken::Yes);
        }
        close(ctx, log)?;
        return ControlFlow::Continue(Taken::No(None));
    }
    if !crew.suits(ctx, leaf) {
        close(ctx, log)?;
        return ControlFlow::Continue(Taken::No(None));
    }
    let settled = match ctx.without_asking(|ctx| settle(ctx, leaf)) {
        Ok(Some(Where::To(settled))) => *settled,
        Ok(Some(Where::There(path))) => {
            close(ctx, log)?;
            was_put(ctx, leaf, path, None, log);
            return ControlFlow::Continue(Taken::Yes);
        }
        Ok(Some(Where::Moved(placed))) => {
            // One that was renamed is not where it was, whatever comes of what is before it.
            let before = close(ctx, log);
            if placed.copied {
                before?;
            }
            mover::is_there(ctx, leaf, &placed, log);
            let synced = &mut Synced::default();
            let taken = mover::take_away(ctx, leaf, *placed, synced, false, log);
            before?;
            taken?;
            return ControlFlow::Continue(Taken::Yes);
        }
        Ok(None) => {
            ctx.report.skipped += 1;
            leaf.stays();
            return ControlFlow::Continue(Taken::Yes);
        }
        Err(first) => {
            close(ctx, log)?;
            return ControlFlow::Continue(Taken::No(first));
        }
    };
    let is_none = ctx.is_coming(&settled.path)
        || settled.piece.entry.kind != EntryKind::File
        || crew.note_drive(&settled).is_err();
    if is_none {
        close(ctx, log)?;
        return ControlFlow::Continue(Taken::No(None));
    }
    if let Some(crew) = &mut log.crew {
        crew.add(ctx, leaf, settled);
        if crew.is_full() {
            close(ctx, log)?;
        }
    }
    ControlFlow::Continue(Taken::Yes)
}

/// Settles where the file `leaf` goes, and the name of its temporary file; `None` when it goes nowhere.
fn settle(ctx: &mut Ctx<'_>, leaf: Leaf<'_>) -> Result<Option<Where>, Failed> {
    let (source, target) = (leaf.source, leaf.target);
    // A cancel between items creates nothing more.
    ctx.check().at(Stage::Write)?;
    let src = ctx.provider(source).at(Stage::Read)?;
    let dst = ctx.provider(target).at(Stage::Write)?;
    let (path, commit, entry) = if let Fate::Goes(_) = leaf.fate {
        match mover::settle_file(ctx, leaf)? {
            Going::Nowhere => return Ok(None),
            Going::There(placed) => return Ok(Some(Where::Moved(placed))),
            Going::Copied {
                path,
                commit,
                fresh,
            } => (path, commit, *fresh),
        }
    } else {
        let from = Source {
            provider: &*src,
            path: source,
            entry: leaf.entry,
        };
        match place(ctx, leaf.walk, from, &*dst, target)? {
            Place::Skip => return Ok(None),
            Place::There(path) => return Ok(Some(Where::There(path))),
            Place::At { path, commit } => (path, commit, leaf.entry.clone()),
            // Only two folders merge; a file is never written into one.
            Place::Merge(_) => return Err(kind_taken(target, EntryKind::Dir)),
        }
    };
    let temp = ctx.temp_for(&path)?;
    if let Some(issue) = check_path_len(&temp, ctx.env.naming_os) {
        return Err(Failed::issue(Stage::Preflight, issue));
    }
    let over = match commit {
        RenameMode::Replace => dst.stat(&path).ok(),
        RenameMode::NoReplace => None,
    };
    let piece = Piece {
        source: source.clone(),
        entry,
        src,
        dst,
        temp,
        made: AtomicBool::new(false),
    };
    Ok(Some(Where::To(Box::new(Settled {
        piece,
        path,
        commit,
        over,
    }))))
}

/// Does what is to be done with a folder once all that goes into it has come: now, or when what is
/// before it is done.
pub(super) fn after_all_in_it(ctx: &mut Ctx<'_>, ended: Ended, log: &mut Log) -> Flow {
    match &mut log.crew {
        Some(crew) if !crew.steps.is_empty() => {
            if ended.origin.is_some() {
                crew.leaving.insert(ended.source.clone());
            }
            crew.steps.push(Step::Dir(Box::new(ended)));
            if crew.is_full() {
                return close(ctx, log);
            }
        }
        _ => leave_dir(ctx, &ended, log),
    }
    ControlFlow::Continue(())
}

/// Puts `path`, a folder the job has made for one of its items, among the outputs, after those of the
/// files before it.
pub(super) fn put_out(ctx: &mut Ctx<'_>, path: &VPath, log: &mut Log) {
    match &mut log.crew {
        Some(crew) if !crew.steps.is_empty() => crew.steps.push(Step::Output(path.clone())),
        _ => ctx.report.outputs.push(path.clone()),
    }
}

/// Finishes the group: each file of it gets its name, and what waited for that is done. What a move has
/// given its name goes from its source, also when the job stops at what comes after it.
pub(super) fn close(ctx: &mut Ctx<'_>, log: &mut Log) -> Flow {
    let Some(crew) = &mut log.crew else {
        return ControlFlow::Continue(());
    };
    if crew.steps.is_empty() {
        return ControlFlow::Continue(());
    }
    let (began, pauses) = (Instant::now(), ctx.env.control.pauses());
    crew.finish(ctx);
    let (files, waits) = (crew.files, crew.waits);
    let mut is_smooth = crew
        .filed()
        .all(|filed| matches!(filed.state, State::Kept(_)));
    let mut steps = crew.hand_over().into_iter();
    let mut held = Vec::new();
    while let Some(step) = steps.next() {
        let flow = match step {
            Step::File(filed) => name(ctx, *filed, waits, &mut held, log),
            Step::Later(waiting) => {
                ctx.coming.remove(&coming_key(&waiting.target));
                by_itself(ctx, &waiting, None, &mut held, log)
            }
            Step::Dir(ended) => {
                if held.is_empty() {
                    leave_dir(ctx, &ended, log);
                } else {
                    held.push(Held::Dir(ended));
                }
                ControlFlow::Continue(())
            }
            Step::Output(path) => {
                ctx.report.outputs.push(path);
                ControlFlow::Continue(())
            }
        };
        if flow.is_break() {
            forget(ctx, steps);
            // Nobody is asked any more: the job has stopped.
            let _ = take_held(ctx, &mut held, true, log);
            return flow;
        }
    }
    take_held(ctx, &mut held, false, log)?;
    is_smooth &= ctx.places.waits() == waits && ctx.env.control.pauses() == pauses;
    // Else it says nothing of how fast the disks are.
    if let Some(crew) = &mut log.crew
        && is_smooth
    {
        crew.pace_itself(files, began.elapsed());
    }
    ControlFlow::Continue(())
}

/// At the end of the job. One that stopped on an error has the files before that; of one that was
/// cancelled, what is left of the group is not copied.
pub(super) fn dismiss(ctx: &mut Ctx<'_>, log: &mut Log) {
    if ctx.stopped != Stopped::Cancelled {
        // It says whether the job goes on, and it is over.
        let _ = close(ctx, log);
    }
    if let Some(mut crew) = log.crew.take() {
        let steps = crew.hand_over();
        // The hands let go of the files first.
        drop(crew);
        forget(ctx, steps.into_iter());
    }
}

/// Takes away what a move has given its name, all that is `held`, and finishes the folders that waited
/// for that. When one stays and that stops the job, the others go all the same. `quietly`: see
/// [`mover::take_away`].
fn take_held(ctx: &mut Ctx<'_>, held: &mut Vec<Held>, mut quietly: bool, log: &mut Log) -> Flow {
    let mut flow = ControlFlow::Continue(());
    let mut synced = Synced::default();
    for held in held.drain(..) {
        match held {
            Held::File(file) => {
                let (waiting, placed) = *file;
                let leaf = waiting.leaf();
                if mover::take_away(ctx, leaf, placed, &mut synced, quietly, log).is_break() {
                    flow = ControlFlow::Break(());
                    quietly = true;
                }
            }
            Held::Dir(ended) => leave_dir(ctx, &ended, log),
        }
    }
    flow
}

/// Copies or moves `waiting`, once what is before it is done with. `first` is what came of the first try
/// at it, if there was one.
fn by_itself(
    ctx: &mut Ctx<'_>,
    waiting: &Waiting,
    first: Option<First>,
    held: &mut Vec<Held>,
    log: &mut Log,
) -> Flow {
    take_held(ctx, held, false, log)?;
    let leaf = waiting.leaf();
    if matches!(leaf.fate, Fate::Stays) {
        return copy_leaf(ctx, leaf, first, log);
    }
    match mover::put_there(ctx, leaf, first, log)? {
        Some(placed) => mover::take_away(ctx, leaf, placed, &mut Synced::default(), false, log),
        None => ControlFlow::Continue(()),
    }
}

/// Gives a file of the group its name, or reports what went wrong with it. After a wait for a drive
/// nothing is sure of what the group had there, and the file is copied by itself. So is one that would take
/// the place of something else than was settled.
fn name(ctx: &mut Ctx<'_>, filed: Filed, waits: u32, held: &mut Vec<Held>, log: &mut Log) -> Flow {
    let is_as_settled = filed.is_as_settled();
    let Filed {
        temp,
        state,
        counted,
        path,
        commit,
        leaf: waiting,
        ..
    } = filed;
    // What comes after it still has its name to come: it takes none of those.
    ctx.coming.remove(&coming_key(&path));
    let made = match (state, temp) {
        _ if ctx.places.waits() != waits => None,
        (State::Kept(kept), Some(temp)) if is_as_settled => Some(Ok((temp, kept.dressed))),
        (State::Failed(failed), _) => Some(Err(failed)),
        _ => None,
    };
    let ready = made.map(|made| Ready {
        path,
        commit,
        counted,
        made,
    });
    if ready.is_none() {
        ctx.uncount(counted);
    }
    let has_its_file = ready.as_ref().is_some_and(|ready| ready.made.is_ok());
    let first = ready.map(Ok);
    let leaf = waiting.leaf();
    if !has_its_file {
        return by_itself(ctx, &waiting, first, held, log);
    }
    if matches!(leaf.fate, Fate::Stays) {
        return copy_leaf(ctx, leaf, first, log);
    }
    if let Some(placed) = mover::put_there(ctx, leaf, first, log)? {
        held.push(Held::File(Box::new((waiting, placed))));
    }
    ControlFlow::Continue(())
}

/// Lets go of `steps`, whose temporary files go with them. A folder of an item stays where it was made.
fn forget(ctx: &mut Ctx<'_>, steps: impl Iterator<Item = Step>) {
    ctx.coming.clear();
    for step in steps {
        match step {
            Step::File(filed) => ctx.uncount(filed.counted),
            Step::Later(_) | Step::Dir(_) => {}
            Step::Output(path) => ctx.report.outputs.push(path),
        }
    }
}
