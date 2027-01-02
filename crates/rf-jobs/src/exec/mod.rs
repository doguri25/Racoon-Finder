//! Running one job to its end on the calling thread: plan, run, report.

mod ahead;
mod away;
mod check;
mod compose;
mod convert;
mod dedupe;
mod delete;
mod desk;
mod file;
mod folders;
mod hands;
mod lately;
mod link;
mod pack;
mod partial;
mod rename;
mod repack;
mod scan;
mod shortcuts;
mod simple;
#[cfg(all(test, unix))]
mod swapping;
mod sync;
mod transfer;
mod trash;
mod undo;

use std::any::Any;
use std::cell::RefCell;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::fmt;
use std::panic::{self, AssertUnwindSafe};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use rf_core::{
    Entry, EntryKind, Error, ErrorKind, FileId, Os, PathError, RemoteProblem, Scheme, VPath,
    VolumeId,
};
use rf_vfs::convert::Converter;
use rf_vfs::{MetadataPatch, Provider, Vfs, working};

use crate::conflict::{Conflict, ConflictAction};
use crate::control::Control;
use crate::id::JobId;
use crate::journal::{JournalHandle, Record};
use crate::naming::temp_name;
use crate::preflight::{FsKind, IssueKind, fold_name};
use crate::progress::{PROGRESS_INTERVAL, Progress, SPEED_WINDOW, SpeedMeter};
use crate::report::{FailureReason, ItemFailure, JobReport, Outcome, Stage, Totals};
use crate::resolver::{ErrorAction, PasswordAsk, Resolver};
use crate::spec::{
    ConflictPolicy, ErrorPolicy, FolderNames, JobKind, JobSpec, Partial, TransferSpec, Unswept,
    Verify,
};

use self::away::Places;

use self::file::Source;
use self::hands::Piece;
use self::lately::Lately;
use self::shortcuts::Shortcuts;

pub use self::ahead::LargeFiles;
pub use self::away::{Missing, Patience};
pub(crate) use self::convert::{ROOM_DEPTH, clear_room};
pub use self::partial::Checkpoints;
pub(crate) use self::partial::remove_left;
pub(crate) use self::rename::{let_go, settle_all, taken_back};

/// The size of the buffer a file is copied through, and so of one progress step.
pub(crate) const COPY_CHUNK: usize = 1 << 20;

/// How deep a transfer or a permanent delete goes into folders: the items it was given are at
/// depth 0, their children at 1. An item deeper than this is not counted in the plan and fails
/// as [`Stage::Plan`] when the job reaches it; a folder there is not entered, and a delete
/// removes neither it nor the folders above it.
///
/// A loop of links that a copy in Follow mode would walk forever is caught by identity where
/// identities are known: a followed folder that is one of the folders above it is not entered.
/// Only where they are unknown (a file system without file IDs) does this depth end such a
/// loop, well inside the 1,023-byte path limit of macOS.
pub const MAX_DEPTH: usize = 128;

/// What a running job tells the one who started it, on the job's own thread.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum ExecEvent {
    /// The plan is made: what the job expects to process, and how many problems the
    /// pre-flight check found on the target.
    Planned { totals: Totals, issues: usize },
    /// How far the job has got. Sent at most every [`PROGRESS_INTERVAL`], except right after
    /// the first chunk of a big file, and once more when the job ends.
    Progress(Progress),
    /// `true` while the job waits for an answer from its [`Resolver`], `false` once it has one.
    Waiting(bool),
    /// The drives or network folders the job waits for, which are not there; `None` once they are back
    /// or the job is cancelled.
    Away(Option<Missing>),
    /// Where the runs of the job before it may still have left temporary files, once it has looked. Somebody
    /// else has to see to them: the job does not look again.
    Unswept(Vec<Unswept>),
}

/// What a job runs with: where it finds the providers, who answers its questions, which
/// naming rule it follows, its remote control, who hears about its progress and the journal
/// it notes its temporary folders in.
pub struct ExecEnv<'a> {
    vfs: &'a Vfs,
    resolver: &'a dyn Resolver,
    naming_os: Os,
    control: Control,
    on_event: Option<&'a dyn Fn(ExecEvent)>,
    journal: Option<&'a JournalHandle>,
    checkpoints: Checkpoints,
    large_files: LargeFiles,
    patience: Patience,
    converter: Option<&'a dyn Converter>,
}

impl<'a> ExecEnv<'a> {
    /// The environment that finds providers in `vfs` and asks `resolver`, with the naming rule
    /// of this OS, a new [`Control`] and nobody listening for events.
    pub fn new(vfs: &'a Vfs, resolver: &'a dyn Resolver) -> ExecEnv<'a> {
        ExecEnv {
            vfs,
            resolver,
            naming_os: Os::CURRENT,
            control: Control::new(),
            on_event: None,
            journal: None,
            checkpoints: Checkpoints::default(),
            large_files: LargeFiles::default(),
            patience: Patience::default(),
            converter: None,
        }
    }

    /// Has `converter` make files of another kind. Without one, a job that is to make some fails.
    #[must_use]
    pub fn converter(mut self, converter: Option<&'a dyn Converter>) -> Self {
        self.converter = converter;
        self
    }

    /// Looks for a drive that went away as `patience` says.
    #[must_use]
    pub fn patience(mut self, patience: Patience) -> Self {
        self.patience = patience;
        self
    }

    /// Copies large files as `rule` says.
    #[must_use]
    pub fn large_files(mut self, rule: LargeFiles) -> Self {
        self.large_files = rule;
        self
    }

    /// Names new items by the rule of `os` (`a (2).txt` or `a 2.txt`).
    #[must_use]
    pub fn naming_os(mut self, os: Os) -> Self {
        self.naming_os = os;
        self
    }

    /// Pauses, resumes and cancels the job through `control`.
    #[must_use]
    pub fn control(mut self, control: Control) -> Self {
        self.control = control;
        self
    }

    /// Calls `f` with every [`ExecEvent`], on the job's thread. The job holds none of its own
    /// locks while it calls `f`, so `f` may pause or cancel the job.
    #[must_use]
    pub fn on_event(mut self, f: &'a dyn Fn(ExecEvent)) -> Self {
        self.on_event = Some(f);
        self
    }

    /// Notes in `journal`, durably, each folder the job makes temporary files in, before the
    /// first one there, so that crash recovery finds what the job left if it never ends.
    #[must_use]
    pub(crate) fn journal(mut self, journal: &'a JournalHandle) -> Self {
        self.journal = Some(journal);
        self
    }

    /// Notes how far a large file is as `rule` says, where the job keeps a journal.
    #[must_use]
    pub(crate) fn checkpoints(mut self, rule: Checkpoints) -> Self {
        self.checkpoints = rule;
        self
    }
}

impl fmt::Debug for ExecEnv<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExecEnv")
            .field("vfs", self.vfs)
            .field("naming_os", &self.naming_os)
            .field("control", &self.control)
            .field("on_event", &self.on_event.is_some())
            .field("journal", &self.journal)
            .field("checkpoints", &self.checkpoints)
            .field("large_files", &self.large_files)
            .field("patience", &self.patience)
            .field("converter", &self.converter)
            .finish_non_exhaustive()
    }
}

/// Runs the job `spec` as job `id` to its end and reports what happened. It blocks: call it
/// on a worker thread, never on the UI thread. All it asks of a provider meanwhile ends with its
/// control ([`CancelToken::current`](rf_vfs::CancelToken::current)), on the threads it starts as well.
///
/// The job plans first (it counts what it will do and sends [`ExecEvent::Planned`]), then
/// runs, then sends a last [`ExecEvent::Progress`]. A panic anywhere in the job, the event
/// listener's and the resolver's included, is caught and reported as a [`Stage::Internal`]
/// failure of an aborted job; the temporary file the job was writing is removed as the panic
/// unwinds. A panic of the listener on the last event is ignored. No panic leaves `execute`.
///
/// The outcome is [`Outcome::Cancelled`] if the job was cancelled, [`Outcome::Aborted`] if
/// it stopped on an error, [`Outcome::CompletedWithErrors`] if some items failed, and
/// [`Outcome::Completed`] otherwise.
pub fn execute(id: JobId, spec: &JobSpec, env: &ExecEnv<'_>) -> JobReport {
    let started = Instant::now();
    let _working = working(&env.control.cancel_token());
    let mut ctx = Ctx::new(id, env, JobReport::new(id, spec));
    let run = panic::catch_unwind(AssertUnwindSafe(|| run(&mut ctx, spec)));
    if let Err(payload) = run {
        ctx.report.failures.push(ItemFailure {
            source: None,
            target: None,
            stage: Stage::Internal,
            kind: ErrorKind::Other,
            message: format!("internal error: {}", panic_text(payload.as_ref())),
            reason: None,
        });
        ctx.stop(Stopped::Aborted);
    }
    ctx.leave_or_forget();
    ctx.current = None;
    // The job is over and its report is what counts; a listener that panics here loses only
    // this event.
    let _ = panic::catch_unwind(AssertUnwindSafe(|| ctx.send_progress()));
    ctx.finish(started)
}

/// Sends `spec` to the executor of its kind.
fn run(ctx: &mut Ctx<'_>, spec: &JobSpec) {
    if let JobSpec::Transfer(transfer) = spec {
        ctx.go_on(transfer);
        if ctx.find_places(transfer).is_err() {
            ctx.stop(Stopped::Cancelled);
            return;
        }
    }
    ctx.learn_places(spec);
    match spec {
        JobSpec::Transfer(transfer) => transfer::run_transfer(ctx, transfer),
        JobSpec::Delete(delete) => delete::run_delete(ctx, delete),
        JobSpec::DeleteCopies(copies) => delete::run_delete_copies(ctx, copies),
        JobSpec::Rename { from, to } => simple::run_rename(ctx, from, to),
        JobSpec::ComposeNames {
            items,
            inside,
            given,
        } => compose::run_compose(ctx, items, *inside, given),
        JobSpec::RenameMany { items, before } => {
            rename::run_rename_many(ctx, items, before.as_deref());
        }
        JobSpec::Create { parent, name, kind } => simple::run_create(ctx, parent, name, *kind),
        JobSpec::MakeFolders { parent, names } => folders::run(ctx, parent, names),
        JobSpec::MakeLink { links } => link::run_make_links(ctx, links),
        JobSpec::Pack(pack) => pack::run_pack(ctx, pack),
        JobSpec::Convert(convert) => convert::run_convert(ctx, convert),
        JobSpec::Sync(sync) => sync::run_sync(ctx, sync),
        JobSpec::Dedupe(dedupe) => dedupe::run_dedupe(ctx, dedupe),
        JobSpec::Undo(record) => undo::run_undo(ctx, record),
        JobSpec::RestoreFromTrash { items } => trash::run_restore(ctx, items),
        JobSpec::DeleteFromTrash { items } => trash::run_delete(ctx, items),
    }
    if trash::takes_out(spec) {
        trash::tell_changed(ctx);
    }
}

/// The text of a panic payload: the message of `panic!` with a `&str` or a `String`.
fn panic_text(payload: &(dyn Any + Send)) -> &str {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("unknown panic")
}

/// Why a step failed.
#[derive(Debug)]
pub(crate) enum Cause {
    /// An error of a provider, of a path or of the job.
    Error(Error),
    /// Something the target file system cannot hold.
    Issue(IssueKind),
}

impl Cause {
    /// The kind a failure of this cause has: the error's, or for an issue
    /// [`ErrorKind::FileTooLarge`] when the file is too large and [`ErrorKind::InvalidPath`]
    /// for anything else.
    pub(crate) fn kind(&self) -> ErrorKind {
        match self {
            Cause::Error(error) => error.kind(),
            Cause::Issue(IssueKind::FileTooLarge { .. }) => ErrorKind::FileTooLarge,
            Cause::Issue(_) => ErrorKind::InvalidPath,
        }
    }
}

/// The log text: the error's, or the issue's own text with nothing in front.
impl fmt::Display for Cause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Cause::Error(error) => error.fmt(f),
            Cause::Issue(issue) => issue.fmt(f),
        }
    }
}

impl From<Error> for Cause {
    fn from(error: Error) -> Cause {
        Cause::Error(error)
    }
}

impl From<PathError> for Cause {
    fn from(error: PathError) -> Cause {
        Cause::Error(error.into())
    }
}

/// Why a step failed, and the step of the job it happened in.
#[derive(Debug)]
pub(crate) struct Failed {
    pub stage: Stage,
    pub cause: Cause,
    /// The item it is about, when that is not the source the step was run for. Boxed, as `target` is.
    pub source: Option<Box<VPath>>,
    /// The path that was being written, when it is not the target the step was run for (a
    /// numbered name). The failure names it as its target. Boxed, so that every `Result` that
    /// fails with a `Failed` stays small.
    pub target: Option<Box<VPath>>,
    /// Why the job refused the item itself, when it did (see [`FailureReason`]). A failure of
    /// an issue has the issue as its reason without this. Boxed, as `target` is.
    pub reason: Option<Box<FailureReason>>,
    /// Whether it came of a drive that is not there, once that was looked at ([`Ctx::judge`]).
    pub lost: Option<bool>,
}

impl Failed {
    pub(crate) fn new(stage: Stage, error: Error) -> Failed {
        Failed {
            stage,
            cause: Cause::Error(error),
            source: None,
            target: None,
            reason: None,
            lost: None,
        }
    }

    /// The failure of an item the target cannot hold because of `issue`; its reason is the
    /// issue.
    pub(crate) fn issue(stage: Stage, issue: IssueKind) -> Failed {
        Failed {
            stage,
            cause: Cause::Issue(issue),
            source: None,
            target: None,
            reason: None,
            lost: None,
        }
    }

    /// The failure of an item the job refuses itself, by the rule `reason`, at `stage`;
    /// `error` gives its kind and its log text.
    pub(crate) fn refused(stage: Stage, error: Error, reason: FailureReason) -> Failed {
        Failed::new(stage, error).because(reason)
    }

    /// Gives the failure the reason `reason`.
    #[must_use]
    pub(crate) fn because(mut self, reason: FailureReason) -> Failed {
        self.reason = Some(Box::new(reason));
        self
    }

    /// Whether the job refused the item for `reason`.
    fn is(&self, reason: &FailureReason) -> bool {
        self.reason.as_deref() == Some(reason)
    }

    /// What is locked, and the archive or the server it is in, when the step failed for want of a
    /// password.
    fn locked(&self) -> Option<Locked> {
        let Cause::Error(Error::Io { path, .. }) = &self.cause else {
            return None;
        };
        let kind = self.cause.kind();
        if ![ErrorKind::PasswordNeeded, ErrorKind::PasswordWrong].contains(&kind) {
            return None;
        }
        let server = root_of_server(path);
        Some(Locked {
            item: path.clone(),
            // An archive does not say which password it was that did not fit: nobody has given one yet.
            was_refused: server.is_some() && kind == ErrorKind::PasswordWrong,
            holder: server.or_else(|| path.holder())?,
        })
    }

    /// Names `path` as the path that was being written, unless a path is named already.
    #[must_use]
    pub(crate) fn writing(mut self, path: &VPath) -> Failed {
        self.target.get_or_insert_with(|| Box::new(path.clone()));
        self
    }

    /// Names `path` as the item it is about, whatever the step was run for.
    #[must_use]
    fn of(mut self, path: &VPath) -> Failed {
        self.source = Some(Box::new(path.clone()));
        self
    }

    /// The record of this failure for a step on `source` and `target`; the item it is about, if one is
    /// named, is the source instead, and the path that was being written the target. The reason is the
    /// one given, else the issue of a failure of an issue, else what was wrong with a server, else none.
    pub(crate) fn record(self, source: Option<&VPath>, target: Option<&VPath>) -> ItemFailure {
        let reason = self
            .reason
            .map(|reason| *reason)
            .or_else(|| match &self.cause {
                Cause::Issue(issue) => Some(FailureReason::Issue(issue.clone())),
                Cause::Error(error) => error.remote_problem().map(FailureReason::Server),
            });
        ItemFailure {
            source: self.source.map(|path| *path).or_else(|| source.cloned()),
            target: self.target.map(|path| *path).or_else(|| target.cloned()),
            stage: self.stage,
            kind: self.cause.kind(),
            message: self.cause.to_string(),
            reason,
        }
    }
}

/// What a step failed on that needs a password.
#[derive(Debug)]
struct Locked {
    item: VPath,
    /// The file of the archive, or the root of the server.
    holder: VPath,
    /// Whether there was a password already, which the server did not take.
    was_refused: bool,
}

/// The root of the server `path` is on, if it is on one.
fn root_of_server(path: &VPath) -> Option<VPath> {
    if path.scheme() != Scheme::Remote {
        return None;
    }
    VPath::new(Scheme::Remote, path.authority()?, &[]).ok()
}

/// What a step that is done again was done again for.
#[derive(Debug, Default)]
struct Tries {
    /// Whether somebody gave a password.
    password: bool,
    /// See [`Ctx::waits_for_place`].
    blips: u32,
    /// The most bytes it got done.
    furthest: u64,
}

/// What becomes of a step that failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Next {
    /// It is done again.
    Again,
    /// It has failed.
    Failed,
    /// It has failed, for want of a password that nobody knows.
    Locked,
}

/// Tags the error of a result with the step it happened in.
pub(crate) trait At<T> {
    fn at(self, stage: Stage) -> Result<T, Failed>;
}

impl<T> At<T> for rf_core::Result<T> {
    fn at(self, stage: Stage) -> Result<T, Failed> {
        self.map_err(|error| Failed::new(stage, error))
    }
}

impl<T> At<T> for Result<T, Cause> {
    fn at(self, stage: Stage) -> Result<T, Failed> {
        self.map_err(|cause| Failed {
            stage,
            cause,
            source: None,
            target: None,
            reason: None,
            lost: None,
        })
    }
}

/// The names of `path` from its root, each as its [`fold_name`] key on `fs`, after its scheme
/// and authority as they are. Two paths of one provider that `fs` takes for one path have the
/// same keys, and the keys of a path inside another start with the other's. Only meaningful on
/// a file system with [`FsKind::case_insensitive`].
pub(crate) fn fold_path(path: &VPath, fs: FsKind) -> Vec<String> {
    let mut keys = vec![
        path.scheme().name().to_owned(),
        path.authority().unwrap_or_default().to_owned(),
    ];
    match path.as_local() {
        Some(local) => keys.extend(local.components().map(|c| fold_name(c.as_os_str(), fs))),
        None => keys.extend(
            path.segments()
                .unwrap_or_default()
                .iter()
                .map(|segment| fold_name(OsStr::new(segment), fs)),
        ),
    }
    keys
}

/// `path` as [`Ctx::is_coming`] knows it. Not every file system says that it takes `A` and `a` for one name.
/// Where they are two, one waits for the other for nothing, and that is all.
fn coming_key(path: &VPath) -> Vec<String> {
    fold_path(path, FsKind::Apfs)
}

/// The volume and file ID of an item.
pub(crate) type Identity = (VolumeId, FileId);

/// One folder a transfer's walk has entered, and through `up` the folders above it.
#[derive(Debug)]
pub(crate) struct Above<'a> {
    /// How deep the folder is: an item of the job is at 0.
    depth: usize,
    /// The identity of the folder, when the walk follows links and the provider knows it.
    identity: Option<Identity>,
    up: Option<&'a Above<'a>>,
}

impl Above<'_> {
    /// The level of the items in this folder.
    pub(crate) fn below(&self) -> Level<'_> {
        Level(Some(self))
    }
}

/// Where an item is in a transfer's walk: how deep, and which folders are above it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Level<'a>(Option<&'a Above<'a>>);

impl<'a> Level<'a> {
    /// The level of an item of the job itself.
    pub(crate) const TOP: Level<'static> = Level(None);

    /// How far below an item of the job this is: 0 for the item itself.
    pub(crate) fn depth(self) -> usize {
        self.0.map_or(0, |above| above.depth + 1)
    }

    /// Whether a folder with `identity` is one of the folders above, so that entering it
    /// would lead back up (a loop of links). An unknown identity never matches.
    pub(crate) fn leads_back(self, identity: Option<Identity>) -> bool {
        let Some(identity) = identity else {
            return false;
        };
        let mut above = self.0;
        while let Some(folder) = above {
            if folder.identity == Some(identity) {
                return true;
            }
            above = folder.up;
        }
        false
    }

    /// The folder at this level, with `identity`, as the walk enters it.
    pub(crate) fn enter(self, identity: Option<Identity>) -> Above<'a> {
        Above {
            depth: self.depth(),
            identity,
            up: self.0,
        }
    }
}

/// The identity the folder `path` of `provider`, which `entry` describes, is entered with:
/// none unless links are followed (only a followed link can lead back to a folder above),
/// else the entry's, or the one `stat` gives for a listed folder that has none (a Windows
/// listing).
pub(crate) fn folder_identity(
    follow: bool,
    provider: &dyn Provider,
    path: &VPath,
    entry: &Entry,
) -> Option<Identity> {
    if !follow {
        return None;
    }
    entry
        .identity()
        .or_else(|| provider.stat(path).ok()?.identity())
}

/// The failure of a followed folder that is one of the folders above it.
pub(crate) fn link_loop(source: &VPath) -> Failed {
    let error = Error::Unsupported(format!(
        "folder link loop: {source} leads back to a folder above it"
    ));
    Failed::refused(Stage::Plan, error, FailureReason::LinkLoop)
}

/// Whether the item a fresh `stat` finds, `now`, is no longer the one `was` described: of
/// another kind (a file turned into a folder, a folder into a link to one) or, when both
/// identities are known, another item. A walk about to delete or enter an item it found
/// earlier leaves it in place then.
pub(crate) fn replaced(was: &Entry, now: &Entry) -> bool {
    now.kind != was.kind || matches!((now.identity(), was.identity()), (Some(a), Some(b)) if a != b)
}

/// What a walk that takes items away was doing to an item it found changed: the words of the
/// failure that leaves it in place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Walking {
    /// A move, which takes each item away once its copy is committed.
    Moving,
    /// A permanent delete.
    Deleting,
}

impl Walking {
    /// The failure, at `stage`, of `path`, which changed under the walk (see [`replaced`]):
    /// `Unsupported` with "{path} changed while it was moved (or deleted); left in place".
    pub(crate) fn changed(self, stage: Stage, path: &VPath) -> Failed {
        let (done, reason) = match self {
            Walking::Moving => ("moved", FailureReason::ChangedWhileMoved),
            Walking::Deleting => ("deleted", FailureReason::ChangedWhileDeleted),
        };
        let error =
            Error::Unsupported(format!("{path} changed while it was {done}; left in place"));
        Failed::refused(stage, error, reason)
    }
}

/// The folder an item of a walk is in, as the walk found it when it listed it: its path, and
/// what `stat` gave for it then (its kind, and its identity where the file system has one,
/// also on Windows, where a listing carries none).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Parent<'a> {
    pub path: &'a VPath,
    pub entry: &'a Entry,
}

/// `stat`s `path` of `provider` again and gives what it finds. Fails at `stage`, leaving the
/// item in place, when it is no longer the item `entry` described (see [`replaced`]): of
/// another kind (a file turned into a folder, a folder into a link to one) or, when both
/// identities are known, another item. A `stat` that fails fails at `stage` too.
pub(crate) fn restat(
    provider: &dyn Provider,
    path: &VPath,
    entry: &Entry,
    stage: Stage,
    walking: Walking,
) -> Result<Entry, Failed> {
    let now = provider.stat(path).at(stage)?;
    if replaced(entry, &now) {
        return Err(walking.changed(stage, path));
    }
    Ok(now)
}

/// Checks that the folder an item is in, `parent` (`None` for an item of the job), is still the
/// folder the walk listed (see [`restat`]). A swap of that folder for a link makes it a link
/// (another kind) on every system; a swap of a folder further above makes its path lead to
/// another folder, which has another identity where the file system has identities.
pub(crate) fn check_parent(
    provider: &dyn Provider,
    parent: Option<Parent<'_>>,
    stage: Stage,
    walking: Walking,
) -> Result<(), Failed> {
    match parent {
        Some(parent) => restat(provider, parent.path, parent.entry, stage, walking).map(drop),
        None => Ok(()),
    }
}

/// The volume of the folder `path` of `provider`, which `entry` describes: the entry's, or the
/// one `stat` gives for a listed folder that has none (a Windows listing). `None` when neither
/// tells.
pub(crate) fn volume_of(provider: &dyn Provider, path: &VPath, entry: &Entry) -> Option<VolumeId> {
    entry
        .volume_id
        .or_else(|| provider.stat(path).ok()?.volume_id)
}

/// Whether a folder on `volume` in a folder on `above` is on another volume (a mount point):
/// only when both are known and differ.
pub(crate) fn on_another_volume(above: Option<VolumeId>, volume: Option<VolumeId>) -> bool {
    matches!((above, volume), (Some(a), Some(b)) if a != b)
}

/// The folder the item `path` of a retry is in, and what `stat` finds for it, for the retry to
/// check the item against as a walk checks an item below an item of its job (see
/// `DeleteSpec::retried`). A folder that cannot be examined fails at `stage`.
///
/// `None` for an item without a folder (a volume root), and for one whose folder is no real
/// folder but a link to one (a symbolic link, a Windows junction): a folder the user opened
/// through a link keeps the link's path. A walk never enters a link, so such an item was never
/// found below an item of a job, but picked by the user, and the job itself checked it against
/// nothing. Nor can the link tell: `stat` does not follow it and gives its own volume, not that
/// of the folder it leads to, where the item is.
pub(crate) fn folder_to_check(
    provider: &dyn Provider,
    path: &VPath,
    stage: Stage,
) -> Result<Option<(VPath, Entry)>, Failed> {
    let Some(folder) = path.parent() else {
        return Ok(None);
    };
    let entry = provider.stat(&folder).at(stage)?;
    Ok((entry.kind == EntryKind::Dir).then_some((folder, entry)))
}

/// The failure, at `stage`, of the folder `path`, which is on another volume than the folder it
/// is in and is not entered: `Unsupported` with "{path} is on another volume".
pub(crate) fn other_volume(stage: Stage, path: &VPath) -> Failed {
    let error = Error::Unsupported(format!("{path} is on another volume"));
    Failed::refused(stage, error, FailureReason::OtherVolume)
}

/// Fails the item `source`, which goes to `target` if anything is written, as deeper than
/// [`MAX_DEPTH`] when `level` is that deep: a [`Stage::Plan`] failure under `policy`, and the
/// item is neither entered, copied, moved nor deleted. `None` when it is not that deep.
pub(crate) fn too_deep(
    ctx: &mut Ctx<'_>,
    level: Level<'_>,
    policy: ErrorPolicy,
    source: &VPath,
    target: Option<&VPath>,
) -> Option<Attempt<()>> {
    if level.depth() <= MAX_DEPTH {
        return None;
    }
    Some(ctx.attempt(policy, Some(source), target, |_| {
        let error = Error::Unsupported(format!("folder nesting deeper than {MAX_DEPTH} levels"));
        Err(Failed::refused(Stage::Plan, error, FailureReason::TooDeep))
    }))
}

/// How [`Ctx::attempt`] ended.
#[derive(Debug)]
pub(crate) enum Attempt<T> {
    /// The step worked.
    Done(T),
    /// The step failed and the job goes on without it; the failure is in the report.
    Skipped,
    /// The job stops: it was cancelled or aborted.
    Stop,
}

/// Why a job stopped before its end, if it did. A later variant outranks an earlier one, as
/// in the outcome: a job both cancelled and aborted ends as cancelled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Stopped {
    #[default]
    No,
    /// On an error: a policy or an answer said so, or a panic.
    Aborted,
    /// A step ended with `Error::Cancelled`, whatever cancelled it.
    Cancelled,
}

/// How a job checks the files it copies.
#[derive(Clone, Copy, Debug, Default)]
struct Checking {
    /// By what (`TransferOptions::verify`).
    by: Verify,
    /// Whether a copy is being read back, for the progress events.
    now: bool,
}

/// What becomes of a question to the user (see [`Ctx::without_asking`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Questions {
    /// It is asked.
    Asked,
    /// It has to wait: the step that has it fails.
    Wait,
    /// One waits.
    Waiting,
}

/// The state of one running job, handed to every step.
pub(crate) struct Ctx<'e> {
    pub id: JobId,
    pub env: &'e ExecEnv<'e>,
    pub report: JobReport,
    /// Whether the job may ask its resolver. When it may not, an `Ask` error policy skips the
    /// failed item, as `Continue` does. Every job but an undo is interactive.
    pub interactive: bool,
    questions: Questions,
    /// The source being worked on, for the progress events.
    current: Option<VPath>,
    /// When the last progress event was sent; `None` before the first.
    last_progress: Option<Instant>,
    /// The most bytes a progress event told as done, for a job whose progress is not to go back when it
    /// does something again.
    furthest: Option<u64>,
    meter: SpeedMeter,
    /// Every later failure is skipped without asking ("skip all").
    skip_failures: bool,
    /// The answer to every later conflict, once the user chose "apply to all".
    conflict_for_all: Option<ConflictAction>,
    /// Whether, and why, the job stopped early.
    stopped: Stopped,
    /// The bytes [`add_bytes`](Self::add_bytes) counted for the step in progress. They stay
    /// in `report.done` only if the step works; a failed or cancelled step takes them back.
    step_bytes: u64,
    /// How the job checks the files it copies, and whether it is at it.
    check: Checking,
    /// The number the next temporary file gets.
    temp_seq: u64,
    /// The folders of temporary files noted in the journal so far.
    temp_dirs: HashSet<VPath>,
    /// The temporary files and markers the job could not remove (see [`Leftovers`]).
    leftovers: Leftovers,
    /// Whether a metadata step has failed with `Unsupported` before, which is warned about
    /// once per job (see [`warn_metadata`](Self::warn_metadata)).
    metadata_unsupported: bool,
    /// The archives and servers nobody gave the password of: what is locked in them fails without a
    /// question.
    locked: HashSet<VPath>,
    /// What a transfer put at its targets, by [`fold_path`], when two of its items go to one name
    /// (see [`watch_own_items`](Self::watch_own_items)); `None` when no two do.
    own_items: Option<HashSet<Vec<String>>>,
    /// The paths of the files that are made and about to get their names, by [`fold_path`] (see
    /// `transfer::crew`).
    coming: HashSet<Vec<String>>,
    runs: Runs,
    places: Places,
    shortcuts: Shortcuts,
    lately: Lately,
    /// The sync whose copies are being made.
    sync: Option<sync::Syncing>,
    /// What the job does besides what the step at hand plans.
    beside: Totals,
}

/// What a transfer has of the runs of it that were cut off before, and leaves for a later one
/// (XFER-10).
#[derive(Debug, Default)]
struct Runs {
    /// Whether the job can go on another time with what it is cut off in: what it notes for that in
    /// the journal is of use. A transfer can, one that an undo runs cannot.
    goes_on: bool,
    /// What is known of the runs before.
    again: Option<transfer::Again>,
    /// The large files those were in the middle of, which this run has not got to yet.
    left: Vec<Partial>,
    /// What the journal knows of the temporary file it knows how far it is of, the last one that did.
    noted: Option<Partial>,
    /// The last two folders that were found to be two, and not one by two paths.
    apart: Option<(VPath, VPath)>,
}

/// The temporary files and markers of a job that their guards could not remove, as warnings
/// for the job's report. A guard notes one as it is dropped, also while a panic unwinds, when
/// nothing else can reach the report; the job hands them over to the report as it ends. A
/// leftover keeps its temporary name, and crash recovery looks only at the folders of jobs
/// that never ended, so without this nobody would hear of it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Leftovers(Rc<RefCell<Vec<ItemFailure>>>);

impl Leftovers {
    /// Notes that `path`, a temporary file or marker of the job made for `source`, could not be
    /// removed because of `error`: a `Stage::Write` warning that names it as its target, with
    /// the reason `TempLeftBehind`. A `NotFound` is nothing to note: the file is gone.
    pub(crate) fn note(&self, error: Error, source: Option<&VPath>, path: &VPath) {
        if error.kind() != ErrorKind::NotFound {
            self.tell(error, source, path);
        }
    }

    /// [`note`](Self::note), whatever `error` says.
    fn tell(&self, error: Error, source: Option<&VPath>, path: &VPath) {
        let failed = Failed::refused(Stage::Write, error, FailureReason::TempLeftBehind);
        self.0.borrow_mut().push(failed.record(source, Some(path)));
    }

    fn take(&self) -> Vec<ItemFailure> {
        std::mem::take(&mut *self.0.borrow_mut())
    }
}

/// A temporary file or marker that a job made at `path` of `provider`, removed when the guard
/// goes out of scope still armed: after an error, a cancel, or while a panic unwinds. It goes
/// with `Provider::delete_leaf`, so a folder that took its name meanwhile is never removed with
/// it. A file it cannot remove keeps its temporary name and is noted in the job's
/// [`Leftovers`], so the report names it.
pub(crate) struct TempGuard<'a> {
    provider: &'a dyn Provider,
    path: &'a VPath,
    source: Option<&'a VPath>,
    leftovers: Leftovers,
    armed: bool,
}

impl<'a> TempGuard<'a> {
    /// The guard of the item this job made at `path`, for the item `source`.
    pub(crate) fn new(
        ctx: &Ctx<'_>,
        provider: &'a dyn Provider,
        path: &'a VPath,
        source: Option<&'a VPath>,
    ) -> TempGuard<'a> {
        TempGuard {
            provider,
            path,
            source,
            leftovers: ctx.leftovers.clone(),
            armed: true,
        }
    }

    /// Leaves the item where it is: it was committed.
    pub(crate) fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TempGuard<'_> {
    fn drop(&mut self) {
        if self.armed
            && let Err(error) = self.provider.delete_leaf(self.path)
        {
            self.leftovers.note(error, self.source, self.path);
        }
    }
}

/// The temporary file of a [`Piece`], which the hands of the job make: removed as one with a
/// [`TempGuard`] is when this is dropped still armed. No hand may be at it any more by then.
#[derive(Debug)]
pub(crate) struct Temp {
    piece: Arc<Piece>,
    leftovers: Leftovers,
    armed: bool,
}

impl Temp {
    fn new(ctx: &Ctx<'_>, piece: &Arc<Piece>) -> Temp {
        Temp {
            piece: Arc::clone(piece),
            leftovers: ctx.leftovers.clone(),
            armed: true,
        }
    }

    fn path(&self) -> &VPath {
        &self.piece.temp
    }

    /// Leaves the file where it is.
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let piece = &self.piece;
        if self.armed
            && piece.made.load(Ordering::Acquire)
            && let Err(error) = piece.dst.delete_leaf(&piece.temp)
        {
            self.leftovers.note(error, Some(&piece.source), &piece.temp);
        }
    }
}

impl<'e> Ctx<'e> {
    fn new(id: JobId, env: &'e ExecEnv<'e>, report: JobReport) -> Ctx<'e> {
        Ctx {
            id,
            env,
            interactive: report.kind != JobKind::Undo,
            questions: Questions::Asked,
            report,
            current: None,
            last_progress: None,
            furthest: None,
            meter: SpeedMeter::new(SPEED_WINDOW),
            skip_failures: false,
            conflict_for_all: None,
            stopped: Stopped::No,
            step_bytes: 0,
            check: Checking::default(),
            temp_seq: 0,
            temp_dirs: HashSet::new(),
            leftovers: Leftovers::default(),
            metadata_unsupported: false,
            locked: HashSet::new(),
            own_items: None,
            coming: HashSet::new(),
            runs: Runs::default(),
            places: Places::default(),
            shortcuts: Shortcuts::default(),
            lately: Lately::default(),
            sync: None,
            beside: Totals::default(),
        }
    }

    /// Makes ready to go on with what the runs of `spec` before this one left, and to leave what a
    /// later one can go on with.
    fn go_on(&mut self, spec: &TransferSpec) {
        self.runs.goes_on = self.env.journal.is_some();
        if let Some(before) = &spec.resumes {
            self.runs.again = Some(transfer::Again::new(before));
            self.runs.left.clone_from(&before.partials);
        }
    }

    /// At the end of the job: the files of earlier runs that this one did not get to are of no more
    /// use and go, unless the app's end cut it off, and the next start goes on.
    fn leave_or_forget(&mut self) {
        self.tell_of_litter();
        if self.env.control.is_cut_off() && self.stopped == Stopped::Cancelled {
            return;
        }
        for left in std::mem::take(&mut self.runs.left) {
            partial::forget(self, &left);
        }
    }

    /// Notes in the journal how far a large file is.
    fn note_partial(&mut self, partial: &Partial) {
        if let Some(journal) = self.env.journal {
            journal.append(Record::Partial {
                job: self.id,
                partial: partial.clone(),
            });
            self.runs.noted = Some(partial.clone());
        }
    }

    /// Notes in the journal that `source` goes to `target`, a numbered name: a later run looks for
    /// it there. The note is not waited for. A power cut can take it, and then that run may make
    /// another copy under the next number.
    fn note_named(&self, source: &VPath, target: &VPath) {
        if self.runs.goes_on
            && let Some(journal) = self.env.journal
        {
            journal.append(Record::Named {
                job: self.id,
                source: source.clone(),
                target: target.clone(),
            });
        }
    }

    /// Notes in the journal that the job is about to join the letters of `names`, and waits until that is
    /// written: a later run that goes on with the job knows from it what this one did.
    fn note_names(&self, names: Vec<FolderNames>) {
        if let Some(journal) = self.env.journal {
            // The journal's own error handler has the failure.
            let _ = journal.append_durable(Record::Names {
                job: self.id,
                names,
            });
        }
    }

    /// Whether the temporary file `temp` of `source` stays though its copy `failed`, to be gone on
    /// with: the app's end cut the copy off, and the journal knows how far it is, or a drive went away,
    /// and the job copies the file again when that is back.
    fn leaves(&mut self, failed: &mut Failed, source: Source<'_>, temp: &VPath) -> bool {
        let noted = self.runs.noted.clone();
        let noted = noted.filter(|noted| noted.temp == *temp);
        if failed.cause.kind() == ErrorKind::Cancelled {
            return self.runs.goes_on && self.env.control.is_cut_off() && noted.is_some();
        }
        if !self.judge(failed) {
            return false;
        }
        // Only what the disk said it has is sure to be there.
        match noted.or_else(|| partial::begun(source, temp)) {
            Some(left) => self.runs.left.push(left),
            None => self.lately.litter(temp),
        }
        true
    }

    /// Whether the temporary item `temp` stays though its copy `failed`, since its drive went away: it
    /// is removed once that is back.
    fn sweeps(&mut self, failed: &mut Failed, temp: &VPath) -> bool {
        let lost = self.judge(failed);
        if lost {
            self.lately.litter(temp);
        }
        lost
    }

    /// Whether the job is about to put a file it has made at `path`: nothing is there yet.
    fn is_coming(&self, path: &VPath) -> bool {
        !self.coming.is_empty() && self.coming.contains(&coming_key(path))
    }

    /// Waits while the job is paused; fails with `Error::Cancelled` once it is cancelled.
    pub(crate) fn check(&self) -> rf_core::Result<()> {
        self.env.control.checkpoint()
    }

    /// Fails with `Error::Cancelled` once the job is cancelled, as [`check`](Self::check) does,
    /// but never waits while it is paused: for a step between its last look at an item and what
    /// it does to the item, where a wait for a pause would let the item change unseen.
    pub(crate) fn check_cancelled(&self) -> rf_core::Result<()> {
        if self.env.control.is_cancelled() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }

    /// The provider that serves `path`.
    pub(crate) fn provider(&self, path: &VPath) -> rf_core::Result<Arc<dyn Provider>> {
        self.env.vfs.provider(path)
    }

    /// Runs one step of the job and applies the error policy when it fails.
    ///
    /// A cancelled step stops the job. Any other failure is recorded and skipped under
    /// `Continue` (or after the user chose "skip all"), recorded and stops the job under
    /// `Abort`, and under `Ask` is put to the resolver (if the job is interactive; otherwise
    /// it is skipped): `Retry` runs `op` again without recording the failure, `Skip` records
    /// and skips it (for every later failure too with `apply_to_all`), `Abort` records it and
    /// stops the job.
    ///
    /// A step that needs the password of an archive or a server is no failure while somebody may know
    /// it: the resolver is asked for it whatever the policy says (see [`unlock`](Self::unlock)), and with
    /// the right one `op` runs again. Without one the step fails, and nobody is asked what to do
    /// about it.
    ///
    /// A step that failed because a drive, a network folder or a server is not there any more is no failure
    /// either: the job waits until that is back, whatever the policy says, and `op` runs again.
    ///
    /// `report.done.bytes` keeps only the bytes of steps that worked: a step that fails or is
    /// cancelled takes back what it counted, so a file tried again is counted once. The
    /// progress shown can step back by that much. What a step run inside this one counted
    /// stays once that inner step has worked.
    pub(crate) fn attempt<T>(
        &mut self,
        policy: ErrorPolicy,
        source: Option<&VPath>,
        target: Option<&VPath>,
        op: impl FnMut(&mut Ctx<'e>) -> Result<T, Failed>,
    ) -> Attempt<T> {
        // An outer step's own count is set aside while this one runs.
        let outer = std::mem::take(&mut self.step_bytes);
        let attempt = self.attempt_step(policy, source, target, op);
        self.step_bytes = outer;
        attempt
    }

    /// [`attempt`](Self::attempt), with the outer step's byte count set aside.
    fn attempt_step<T>(
        &mut self,
        policy: ErrorPolicy,
        source: Option<&VPath>,
        target: Option<&VPath>,
        mut op: impl FnMut(&mut Ctx<'e>) -> Result<T, Failed>,
    ) -> Attempt<T> {
        let mut tries = Tries::default();
        loop {
            let result = op(self);
            let counted = std::mem::take(&mut self.step_bytes);
            let mut failed = match result {
                Ok(value) => return Attempt::Done(value),
                Err(failed) => failed,
            };
            self.report.done.bytes = self.report.done.bytes.saturating_sub(counted);
            let stays_locked = match self.goes_again(&mut failed, counted, &mut tries) {
                Ok(Next::Again) => continue,
                Ok(next) => next == Next::Locked,
                Err(_) => {
                    self.stop(Stopped::Cancelled);
                    return Attempt::Stop;
                }
            };
            let failure = failed.record(source, target);
            let action = match policy {
                _ if self.skip_failures => ErrorAction::Skip,
                ErrorPolicy::Continue => ErrorAction::Skip,
                ErrorPolicy::Abort => ErrorAction::Abort,
                ErrorPolicy::Ask if stays_locked || !self.interactive => ErrorAction::Skip,
                ErrorPolicy::Ask => {
                    let answer = self.waiting(|| self.env.resolver.error(self.id, &failure));
                    if answer.action == ErrorAction::Skip && answer.apply_to_all {
                        self.skip_failures = true;
                    }
                    answer.action
                }
            };
            match action {
                ErrorAction::Retry => {}
                ErrorAction::Skip => {
                    self.report.failures.push(failure);
                    return Attempt::Skipped;
                }
                ErrorAction::Abort => {
                    self.report.failures.push(failure);
                    self.stop(Stopped::Aborted);
                    return Attempt::Stop;
                }
            }
        }
    }

    /// Runs `op`, a step of the job, before what is to be done first is done. When it fails nobody hears
    /// of it: the failure is that of the first [`attempt`](Self::attempt) at it, in its turn. It is `None`
    /// when `op` has something to ask, and then it is to be run then.
    fn without_asking<T>(
        &mut self,
        op: impl FnOnce(&mut Ctx<'e>) -> Result<T, Failed>,
    ) -> Result<T, Option<Failed>> {
        let outer = std::mem::take(&mut self.step_bytes);
        self.questions = Questions::Wait;
        let done = op(self);
        let asks = std::mem::replace(&mut self.questions, Questions::Asked) == Questions::Waiting;
        let counted = std::mem::replace(&mut self.step_bytes, outer);
        done.map_err(|mut failed| {
            self.uncount(counted);
            if asks {
                return None;
            }
            // By its turn the drive may be back.
            self.judge(&mut failed);
            Some(failed)
        })
    }

    /// What becomes of a step that `failed` after it had got `counted` bytes done: it runs again once what
    /// it lacked is there, a drive or a password. Fails once the job is cancelled.
    fn goes_again(
        &mut self,
        failed: &mut Failed,
        counted: u64,
        tries: &mut Tries,
    ) -> rf_core::Result<Next> {
        // A line that breaks time and again still gets a large file there, as long as each time it gets
        // further than before.
        if counted >= tries.furthest.saturating_add(self.env.checkpoints.bytes) {
            tries.furthest = counted;
            tries.blips = 0;
        }
        loop {
            if self.is_worth_another_try(failed, &mut tries.blips)? {
                return Ok(Next::Again);
            }
            let locked = failed.locked().filter(|_| self.interactive);
            let Some(locked) = locked else {
                return Ok(Next::Failed);
            };
            match self.unlock(&locked, &mut tries.password) {
                Ok(true) => return Ok(Next::Again),
                Ok(false) => return Ok(Next::Locked),
                // That may be a server that went away meanwhile.
                Err(error) => {
                    failed.cause = error.into();
                    failed.lost = None;
                }
            }
        }
    }

    /// Whether a step that `failed` is to run again, since a drive was not there and is now, with what
    /// the job had put on it. Fails once the job is cancelled. See
    /// [`waits_for_place`](Self::waits_for_place) for `blips`.
    fn is_worth_another_try(
        &mut self,
        failed: &mut Failed,
        blips: &mut u32,
    ) -> rf_core::Result<bool> {
        loop {
            if failed.cause.kind() == ErrorKind::Cancelled {
                return Err(Error::Cancelled);
            }
            if !self.waits_for_place(failed, blips)? {
                return Ok(false);
            }
            match self.make_good() {
                Ok(()) => return Ok(true),
                Err(again) => *failed = again,
            }
        }
    }

    /// Asks for the password of what is `locked` until that opens: `true` once it does, `false` when
    /// none comes, and then the job asks no more for this archive or server. `tried` says whether one
    /// was given for this step before. An error is what else is wrong with the archive or the server.
    fn unlock(&mut self, locked: &Locked, tried: &mut bool) -> rf_core::Result<bool> {
        let Locked {
            item,
            holder: archive,
            was_refused,
        } = locked;
        if self.locked.contains(archive) {
            return Ok(false);
        }
        *tried |= was_refused;
        loop {
            let ask = PasswordAsk {
                archive: archive.clone(),
                wrong: *tried,
            };
            let answer = self.waiting(|| self.env.resolver.password(self.id, &ask));
            let Some(password) = answer else {
                self.locked.insert(archive.clone());
                return Ok(false);
            };
            *tried = true;
            match self.provider(item)?.unlock(item, &password) {
                Ok(()) => return Ok(true),
                Err(error)
                    if [ErrorKind::PasswordNeeded, ErrorKind::PasswordWrong]
                        .contains(&error.kind()) => {}
                Err(error) => return Err(error),
            }
        }
    }

    /// From now on the transfer keeps track of what it puts at its targets: two of its items go
    /// to one name (`a/report.txt` and `b/report.txt`, chosen in a list of what is below a
    /// folder), so an item can find there what the job itself has just put there.
    pub(crate) fn watch_own_items(&mut self) {
        self.own_items = Some(HashSet::new());
    }

    /// As [`watch_own_items`](Self::watch_own_items), when that is found out in the middle of the job;
    /// a retry of it has to know too.
    pub(crate) fn found_one_name(&mut self) {
        self.report.one_name = true;
        if self.own_items.is_none() {
            self.watch_own_items();
        }
    }

    /// Notes that the job has put an item at `path`, on a file system `fs`: a file, or a folder
    /// it made or renamed there, with everything in it.
    pub(crate) fn note_own_item(&mut self, path: &VPath, fs: FsKind) {
        if let Some(own) = &mut self.own_items {
            own.insert(fold_path(path, fs));
        }
    }

    /// The policy for an item whose target `path` is taken, `policy` being the job's. To
    /// overwrite is about what was there before the job: said in the policy, or for all the
    /// conflicts in an earlier answer, it never goes for an item the job has put there itself,
    /// which was as much chosen as the one that comes now, and which a move has taken away from
    /// where it was. Both are kept then. An answer to a question about these two is another
    /// matter, and does what it says.
    pub(crate) fn policy_at(
        &self,
        path: &VPath,
        fs: FsKind,
        policy: ConflictPolicy,
    ) -> ConflictPolicy {
        let overwrites = match policy {
            ConflictPolicy::Ask => matches!(
                self.conflict_for_all,
                Some(
                    ConflictAction::Overwrite
                        | ConflictAction::OverwriteIfNewer
                        | ConflictAction::OverwriteIfSizeDiffers
                )
            ),
            _ => policy.overwrites(),
        };
        if overwrites && self.is_own_item(path, fs) {
            ConflictPolicy::AutoRename
        } else {
            policy
        }
    }

    /// Whether this run has put what is at `path`, on a file system `fs`, there, or a folder it is
    /// in. Always `false` while the job does not keep track of it (see
    /// [`watch_own_items`](Self::watch_own_items)).
    fn is_own_item(&self, path: &VPath, fs: FsKind) -> bool {
        self.own_items.as_ref().is_some_and(|own| {
            let keys = fold_path(path, fs);
            (1..=keys.len()).any(|end| own.contains(&keys[..end]))
        })
    }

    /// What to do about `conflict`, an item whose target name is taken and whose policy is to
    /// ask.
    ///
    /// The answer the user gave with "apply to all" comes back for every later conflict of the
    /// job without a question. Otherwise an interactive job asks its resolver (between
    /// `Waiting(true)` and `Waiting(false)`), and a job that may not ask (an undo) answers
    /// [`ConflictAction::Skip`]. The answer is only what the user wants: the caller still
    /// refuses an `Overwrite` that would replace a folder or put a file over one.
    ///
    /// A `Cancel` answer cancels the job's control and fails with `Error::Cancelled`, so the
    /// step that asked stops the job. A step that may not ask yet fails.
    pub(crate) fn resolve_conflict(
        &mut self,
        conflict: &Conflict,
    ) -> rf_core::Result<ConflictAction> {
        let action = if let Some(action) = self.conflict_for_all {
            action
        } else if self.questions != Questions::Asked {
            self.questions = Questions::Waiting;
            let error = "a question that waits for its turn";
            return Err(Error::Unsupported(error.to_owned()));
        } else if self.interactive {
            let answer = self.waiting(|| self.env.resolver.conflict(self.id, conflict));
            if answer.apply_to_all {
                self.conflict_for_all = Some(answer.action);
            }
            answer.action
        } else {
            ConflictAction::Skip
        };
        if action == ConflictAction::Cancel {
            self.env.control.cancel();
            return Err(Error::Cancelled);
        }
        Ok(action)
    }

    /// Records that a step went wrong without failing its item, such as copying metadata.
    pub(crate) fn warn(&mut self, failed: Failed, source: Option<&VPath>, target: Option<&VPath>) {
        let warning = failed.record(source, target);
        self.report.warnings.push(warning);
    }

    /// Records that copying metadata (`Provider::set_metadata`, `Provider::copy_extras`) onto
    /// `target` failed with `error`, as a `Stage::Metadata` warning; the item itself is done.
    ///
    /// An `Unsupported` error means that the target cannot keep that metadata at all: a
    /// provider without `set_metadata` (its default implementation), or a file system that has
    /// no place for it. That is nothing to do for each item, so it is warned about once per
    /// job, for the first item it happens to, and every later one is passed over. Any other
    /// error is warned about for each item.
    pub(crate) fn warn_metadata(
        &mut self,
        error: Error,
        source: Option<&VPath>,
        target: Option<&VPath>,
    ) {
        self.warn_undressed(Failed::new(Stage::Metadata, error), source, target);
    }

    /// [`warn_metadata`](Self::warn_metadata) of what `failed`.
    fn warn_undressed(&mut self, failed: Failed, source: Option<&VPath>, target: Option<&VPath>) {
        if failed.cause.kind() == ErrorKind::Unsupported {
            if self.metadata_unsupported {
                return;
            }
            self.metadata_unsupported = true;
        }
        self.warn(failed, source, target);
    }

    /// Sees to it that the item at `path` of `dst`, a copy of `source` that is to be at `target`, has what
    /// `patch` says, once that `came` of giving it that. A failure is a warning
    /// ([`warn_metadata`](Self::warn_metadata)); but where the line to a server broke, the server is waited
    /// for and told again: a file there without its time is taken for another one than its source. Fails
    /// once the job is cancelled.
    pub(crate) fn see_to_metadata(
        &mut self,
        (dst, path): (&dyn Provider, &VPath),
        patch: &MetadataPatch,
        mut came: rf_core::Result<()>,
        source: &VPath,
        target: &VPath,
    ) -> rf_core::Result<()> {
        let mut blips = 0;
        while let Err(error) = came {
            if error.kind() == ErrorKind::Cancelled {
                return Err(error);
            }
            let is_cut = error.remote_problem().is_some_and(|problem| {
                use RemoteProblem::{Lost, NoHost, Slow};
                matches!(problem, Lost | NoHost | Slow)
            });
            let mut failed = Failed::new(Stage::Metadata, error);
            if !is_cut || !self.waits_for_place(&mut failed, &mut blips)? {
                self.warn_undressed(failed, Some(source), Some(target));
                break;
            }
            came = dst.set_metadata(path, patch);
        }
        Ok(())
    }

    /// Every child of the folder `dir` of `provider`. All the batches are gathered before the
    /// caller uses any of them, so that a change to the folder while the job works through it
    /// cannot shake the list. A cancel of the job stops the listing with `Error::Cancelled`.
    pub(crate) fn list(&self, provider: &dyn Provider, dir: &VPath) -> rf_core::Result<Vec<Entry>> {
        let mut children = Vec::new();
        let cancel = self.env.control.cancel_token();
        provider.list(dir, &cancel, &mut |batch| children.extend(batch))?;
        Ok(children)
    }

    /// A new temporary file next to `target`: `.rf-{job}-{seq}.rfpart` in its folder, with
    /// `seq` counting from 0 in each job. A target in no folder (a volume root) fails as
    /// `Stage::Write` with the reason `NoTargetFolder`.
    pub(crate) fn temp_for(&mut self, target: &VPath) -> Result<VPath, Failed> {
        let Some(parent) = target.parent() else {
            let error =
                Error::Unsupported(format!("no folder to write a temporary file in: {target}"));
            return Err(Failed::refused(
                Stage::Write,
                error,
                FailureReason::NoTargetFolder,
            ));
        };
        self.temp_in(&parent).at(Stage::Write)
    }

    /// A new temporary name in the folder `folder`, numbered on from the job's other ones (see
    /// [`temp_for`](Self::temp_for)).
    ///
    /// With a journal, the job's first name in a folder first notes the folder in the journal
    /// and waits until the note is on the disk, so that crash recovery knows where to look for
    /// what the job leaves.
    /// A note that cannot be written does not stop the job: the journal reports it itself, and
    /// a leftover temporary file is never mistaken for a user's file.
    pub(crate) fn temp_in(&mut self, folder: &VPath) -> rf_core::Result<VPath> {
        let seq = self.temp_seq;
        self.temp_seq += 1;
        let temp = folder.join(temp_name(self.id, seq))?;
        if let Some(journal) = self.env.journal
            && self.temp_dirs.insert(folder.clone())
        {
            let note = Record::TempDir {
                job: self.id,
                dir: folder.clone(),
            };
            // The journal's own error handler has the failure.
            let _ = journal.append_durable(note);
        }
        Ok(temp)
    }

    /// Records what the plan expects to process, with what the job does [`beside`](Self::beside) it, and
    /// announces it.
    pub(crate) fn planned(&mut self, totals: Totals) {
        let totals = totals.and(self.beside);
        self.report.planned = totals;
        self.emit(ExecEvent::Planned {
            totals,
            issues: self.report.issues.len(),
        });
    }

    /// Counts all the items of `totals` as done, which one step was done with.
    pub(crate) fn all_done(&mut self, totals: Totals) {
        for _ in 0..totals.files {
            self.item_done(true, false);
        }
        for _ in 0..totals.dirs {
            self.item_done(false, true);
        }
    }

    /// Counts `n` more bytes written from `current`. Sends a progress event right away for the
    /// first chunk of a file larger than one chunk, and otherwise when one is due.
    pub(crate) fn add_bytes(&mut self, n: u64, current: &VPath, first_chunk_of_large: bool) {
        self.report.done.bytes += n;
        self.step_bytes += n;
        self.working_on(current);
        if first_chunk_of_large || self.progress_due() {
            self.send_progress();
        }
    }

    /// Counts the `bytes` of `current` as done, which were found done: an earlier run of the job did
    /// them. The speed stays what it is.
    fn pass_over(&mut self, bytes: u64, current: &VPath) {
        self.meter.pass_over(bytes);
        self.add_bytes(bytes, current, false);
    }

    /// Counts `n` more bytes of `current`, of which no step is in progress, as
    /// [`add_bytes`](Self::add_bytes) does: a step takes them over later ([`take_in`](Self::take_in)),
    /// or they are taken back ([`uncount`](Self::uncount)).
    fn add_apart(&mut self, n: u64, current: &VPath, first_chunk_of_large: bool) {
        let step = self.step_bytes;
        self.add_bytes(n, current, first_chunk_of_large);
        self.step_bytes = step;
    }

    /// `counted` bytes that were counted apart are those of the step in progress.
    fn take_in(&mut self, counted: u64) {
        self.step_bytes += counted;
    }

    /// Takes back `counted` bytes that were counted apart.
    fn uncount(&mut self, counted: u64) {
        self.report.done.bytes = self.report.done.bytes.saturating_sub(counted);
    }

    /// What [`add_bytes`](Self::add_bytes) has counted for the step in progress so far.
    fn counted(&self) -> u64 {
        self.step_bytes
    }

    /// Takes back what was counted since the step had `counted` bytes: that work is done again.
    fn take_back_to(&mut self, counted: u64) {
        let again = self.step_bytes.saturating_sub(counted);
        self.step_bytes -= again;
        self.report.done.bytes = self.report.done.bytes.saturating_sub(again);
    }

    /// Counts a finished file (a file or a link) or folder, and sends a progress event when
    /// one is due.
    pub(crate) fn item_done(&mut self, file: bool, dir: bool) {
        self.report.done.files += u64::from(file);
        self.report.done.dirs += u64::from(dir);
        if self.progress_due() {
            self.send_progress();
        }
    }

    /// Runs `f`, a question to the resolver, between `Waiting(true)` and `Waiting(false)`.
    /// `Waiting(false)` is sent even when `f` panics; the panic then goes on.
    pub(crate) fn waiting<T>(&self, f: impl FnOnce() -> T) -> T {
        self.emit(ExecEvent::Waiting(true));
        // Caught and resumed rather than sent from a drop guard: the event is sent outside
        // any unwinding, so a listener that panics too is one plain panic, not a nested one.
        let answer = panic::catch_unwind(AssertUnwindSafe(f));
        self.emit(ExecEvent::Waiting(false));
        answer.unwrap_or_else(|payload| panic::resume_unwind(payload))
    }

    /// Names `source` in the progress events from now on.
    fn working_on(&mut self, source: &VPath) {
        if self.current.as_ref() != Some(source) {
            self.current = Some(source.clone());
        }
    }

    /// Whether [`PROGRESS_INTERVAL`] has passed since the last progress event.
    fn progress_due(&self) -> bool {
        self.last_progress
            .is_none_or(|sent| sent.elapsed() >= PROGRESS_INTERVAL)
    }

    /// Sends the progress as it is now. The total never falls below what is done, so a
    /// source that grew after the plan does not show more than 100 %.
    fn send_progress(&mut self) {
        let now = Instant::now();
        self.last_progress = Some(now);
        let (mut done, planned) = (self.report.done, self.report.planned);
        if let Some(furthest) = &mut self.furthest {
            *furthest = done.bytes.max(*furthest);
            done.bytes = *furthest;
        }
        let total = Totals {
            files: planned.files.max(done.files),
            dirs: planned.dirs.max(done.dirs),
            bytes: planned.bytes.max(done.bytes),
        };
        self.meter.record(now, done.bytes);
        let progress = Progress {
            done,
            total,
            current: self.current.clone(),
            bytes_per_sec: self.meter.bytes_per_sec(),
            eta: self.meter.eta(total.bytes - done.bytes),
            checking: self.check.now,
        };
        self.emit(ExecEvent::Progress(progress));
    }

    fn emit(&self, event: ExecEvent) {
        if let Some(on_event) = self.env.on_event {
            on_event(event);
        }
    }

    /// The report of the finished job, with its outcome and the time since `started`. The
    /// temporary files the job could not remove go to its warnings.
    fn finish(mut self, started: Instant) -> JobReport {
        let leftovers = self.leftovers.take();
        self.report.warnings.extend(leftovers);
        if self.env.control.is_cancelled() {
            self.stop(Stopped::Cancelled);
        }
        self.report.outcome = match self.stopped {
            Stopped::Cancelled => Outcome::Cancelled,
            Stopped::Aborted => Outcome::Aborted,
            Stopped::No if self.report.failures.is_empty() => Outcome::Completed,
            Stopped::No => Outcome::CompletedWithErrors,
        };
        self.report.elapsed = started.elapsed();
        self.report
    }

    /// Notes that the job stopped early, and why; a cancel outranks an abort.
    fn stop(&mut self, why: Stopped) {
        self.stopped = self.stopped.max(why);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use rf_core::{Entry, EntryKind};

    use super::*;
    use crate::conflict::ConflictAnswer;
    use crate::resolver::NonInteractive;
    use crate::spec::{TransferMode, TransferOptions, TransferSpec};
    use crate::testkit::ScriptedResolver;

    /// A copy of `missing.txt`, which does not exist, under `errors`.
    fn copy_of_a_missing_file(errors: ErrorPolicy) -> (tempfile::TempDir, JobSpec) {
        let dir = tempfile::tempdir().unwrap();
        let root = VPath::local(dir.path()).unwrap();
        let options = TransferOptions {
            errors,
            ..TransferOptions::default()
        };
        let sources = [root.join("missing.txt").unwrap()];
        let spec = TransferSpec::into_dir(TransferMode::Copy, &sources, &root, options).unwrap();
        (dir, JobSpec::Transfer(spec))
    }

    fn empty_copy() -> JobSpec {
        JobSpec::Transfer(TransferSpec {
            mode: TransferMode::Copy,
            items: Vec::new(),
            options: TransferOptions::default(),
            retried: false,
            to_open: false,
            resumes: None,
        })
    }

    fn unsupported(what: &str) -> Failed {
        Failed::new(Stage::Write, Error::Unsupported(what.to_owned()))
    }

    #[test]
    fn a_failure_on_an_issue_has_the_issue_text_and_its_own_kind() {
        let dir = VPath::local(std::env::temp_dir()).unwrap();
        let (taken, numbered) = (dir.join("a.txt").unwrap(), dir.join("a (2).txt").unwrap());
        let too_large = IssueKind::FileTooLarge { size: 5, max: 4 };
        let failure = Failed::issue(Stage::Preflight, too_large.clone()).record(None, Some(&taken));
        assert_eq!(
            (failure.kind, failure.message, failure.target),
            (
                ErrorKind::FileTooLarge,
                too_large.to_string(),
                Some(taken.clone())
            )
        );
        let bad = IssueKind::InvalidCharacter('?');
        let failure = Failed::issue(Stage::Preflight, bad.clone())
            .writing(&numbered)
            .writing(&taken)
            .record(None, Some(&taken));
        // The first path named is the one that was being written.
        assert_eq!(
            (failure.kind, failure.message, failure.target),
            (ErrorKind::InvalidPath, bad.to_string(), Some(numbered))
        );
    }

    #[test]
    fn a_panicking_listener_never_escapes_execute() {
        let (_dir, job) = copy_of_a_missing_file(ErrorPolicy::Continue);
        let vfs = Vfs::with_local();
        let on = |_: ExecEvent| panic!("listener");
        let env = ExecEnv::new(&vfs, &NonInteractive).on_event(&on);
        let report = execute(JobId(1), &job, &env);
        assert_eq!(report.outcome, Outcome::Aborted);
        let last = report.failures.last().unwrap();
        assert_eq!(
            (last.stage, last.message.as_str()),
            (Stage::Internal, "internal error: listener")
        );
    }

    #[test]
    fn a_panicking_resolver_still_ends_the_wait() {
        let (_dir, job) = copy_of_a_missing_file(ErrorPolicy::Ask);
        let vfs = Vfs::with_local();
        // It has no answer, so the question panics.
        let resolver = ScriptedResolver::new();
        let waits = Mutex::new(Vec::new());
        let on = |event: ExecEvent| {
            if let ExecEvent::Waiting(waiting) = event {
                waits.lock().unwrap().push(waiting);
            }
        };
        let report = execute(JobId(1), &job, &ExecEnv::new(&vfs, &resolver).on_event(&on));
        assert_eq!(waits.into_inner().unwrap(), [true, false]);
        assert_eq!(
            (report.outcome, report.failures[0].stage),
            (Outcome::Aborted, Stage::Internal)
        );
    }

    #[test]
    fn a_cancelled_step_cancels_the_job_whatever_cancelled_it() {
        let (vfs, spec) = (Vfs::with_local(), empty_copy());
        let env = ExecEnv::new(&vfs, &NonInteractive);
        let mut ctx = Ctx::new(JobId(1), &env, JobReport::new(JobId(1), &spec));
        let attempt = ctx.attempt(ErrorPolicy::Continue, None, None, |_| {
            Err::<(), _>(Failed::new(Stage::Write, Error::Cancelled))
        });
        assert!(matches!(attempt, Attempt::Stop));
        assert!(!env.control.is_cancelled());
        assert_eq!(ctx.finish(Instant::now()).outcome, Outcome::Cancelled);
    }

    #[test]
    fn a_failed_step_takes_back_only_its_own_bytes() {
        let (vfs, spec) = (Vfs::with_local(), empty_copy());
        let env = ExecEnv::new(&vfs, &NonInteractive);
        let mut ctx = Ctx::new(JobId(1), &env, JobReport::new(JobId(1), &spec));
        let path = VPath::local(std::env::temp_dir()).unwrap();
        let outer = ctx.attempt(ErrorPolicy::Continue, None, None, |ctx| {
            ctx.add_bytes(5, &path, false);
            let worked = ctx.attempt(ErrorPolicy::Continue, None, None, |ctx| {
                ctx.add_bytes(3, &path, false);
                Ok(())
            });
            assert!(matches!(worked, Attempt::Done(())));
            let failed = ctx.attempt(ErrorPolicy::Continue, None, None, |ctx| {
                ctx.add_bytes(7, &path, false);
                Err::<(), _>(unsupported("inner"))
            });
            assert!(matches!(failed, Attempt::Skipped));
            assert_eq!(ctx.report.done.bytes, 5 + 3);
            Err::<(), _>(unsupported("outer"))
        });
        assert!(matches!(outer, Attempt::Skipped));
        assert_eq!(ctx.report.done.bytes, 3);
    }

    /// A conflict over one name, as a file meeting a file.
    fn clash() -> Conflict {
        let path = VPath::local(std::env::temp_dir())
            .unwrap()
            .join("a.txt")
            .unwrap();
        Conflict {
            source: path.clone(),
            target: path,
            incoming: Entry::new("a.txt", EntryKind::File),
            existing: Entry::new("a.txt", EntryKind::File),
        }
    }

    #[test]
    fn a_job_that_may_not_ask_skips_every_conflict() {
        let (vfs, spec) = (Vfs::with_local(), empty_copy());
        // It has no answer, so it would panic if it were asked.
        let resolver = ScriptedResolver::new();
        let env = ExecEnv::new(&vfs, &resolver);
        let mut ctx = Ctx::new(JobId(1), &env, JobReport::new(JobId(1), &spec));
        ctx.interactive = false;
        for _ in 0..2 {
            assert_eq!(
                ctx.resolve_conflict(&clash()).unwrap(),
                ConflictAction::Skip
            );
        }
        assert_eq!(resolver.calls(), Vec::new());
    }

    #[test]
    fn an_answer_for_all_settles_the_later_conflicts_unasked() {
        let (vfs, spec) = (Vfs::with_local(), empty_copy());
        let resolver = ScriptedResolver::new()
            .on_conflict(ConflictAnswer::once(ConflictAction::Overwrite))
            .on_conflict(ConflictAnswer::all(ConflictAction::Rename));
        let env = ExecEnv::new(&vfs, &resolver);
        let mut ctx = Ctx::new(JobId(1), &env, JobReport::new(JobId(1), &spec));
        let answers: Vec<_> = (0..4)
            .map(|_| ctx.resolve_conflict(&clash()).unwrap())
            .collect();
        // An answer for one conflict is asked again; the one for all is not.
        assert_eq!(
            answers,
            [
                ConflictAction::Overwrite,
                ConflictAction::Rename,
                ConflictAction::Rename,
                ConflictAction::Rename
            ]
        );
        assert_eq!(resolver.calls().len(), 2);
    }

    #[test]
    fn a_cancel_answer_cancels_the_control_and_the_step() {
        let (vfs, spec) = (Vfs::with_local(), empty_copy());
        let resolver =
            ScriptedResolver::new().on_conflict(ConflictAnswer::once(ConflictAction::Cancel));
        let env = ExecEnv::new(&vfs, &resolver);
        let mut ctx = Ctx::new(JobId(1), &env, JobReport::new(JobId(1), &spec));
        let error = ctx.resolve_conflict(&clash()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Cancelled);
        assert!(env.control.is_cancelled());
    }
}
