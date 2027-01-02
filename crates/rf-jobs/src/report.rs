//! What a finished job hands back: how it ended, what it did and what it could not do.

use std::borrow::Cow;
use std::collections::HashSet;
use std::ffi::OsString;
use std::io::{self, BufWriter, Write};
use std::time::{Duration, SystemTime};

use rf_core::{ErrorKind, RemoteProblem, VPath};
use rf_platform::LinkKind;
use rf_sync::Delete;
use rf_vfs::convert::NotMade;
use serde::{Deserialize, Serialize};

use crate::copies::CopyFound;
use crate::id::JobId;
use crate::preflight::{Issue, IssueKind};
use crate::spec::{
    Alike, ConflictPolicy, ConvertSpec, DedupeSpec, DeleteCopiesSpec, DeleteSpec, JobKind, JobSpec,
    NewName, SymlinkMode, SyncSpec, TransferItem, TransferMode, TransferSpec,
};
use crate::undo::{MovedItem, UndoRecord};

/// The step of a job an item failed in, for the UI to pick the wording.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Stage {
    /// Walking the sources to count and list what the job will touch.
    Plan,
    /// Checking the target file system's limits before anything is written.
    Preflight,
    /// Looking for an existing item at the target and applying the conflict policy.
    Conflict,
    /// Opening or reading a source file or link.
    Read,
    /// Creating a target folder or writing a temporary file.
    Write,
    /// Reading the finished temporary file back, to compare it with what was read of its source.
    Verify,
    /// Renaming the finished temporary file to its final name.
    Commit,
    /// Copying times, attributes and the other metadata onto the target.
    Metadata,
    /// Removing a source after a move has committed its copy.
    DeleteSource,
    /// Deleting or trashing an item: in a delete job, or the trash an undo sends an item to
    /// (an undo of a copy, or the redo of a restore from the trash).
    Delete,
    /// Renaming an item.
    Rename,
    /// Creating a new empty file or folder.
    Create,
    /// Reversing an earlier job.
    Undo,
    /// Putting an item back from the trash (`JobSpec::RestoreFromTrash`).
    Restore,
    /// A fault in the engine itself, such as a panic in a worker.
    Internal,
}

impl Stage {
    /// The word the log writes for this step: `plan`, `preflight`, `conflict`, `read`,
    /// `write`, `verify`, `commit`, `metadata`, `delete_source`, `delete`, `rename`, `create`, `undo`,
    /// `restore` or `internal`. It is English whatever language the UI shows.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Plan => "plan",
            Self::Preflight => "preflight",
            Self::Conflict => "conflict",
            Self::Read => "read",
            Self::Write => "write",
            Self::Verify => "verify",
            Self::Commit => "commit",
            Self::Metadata => "metadata",
            Self::DeleteSource => "delete_source",
            Self::Delete => "delete",
            Self::Rename => "rename",
            Self::Create => "create",
            Self::Undo => "undo",
            Self::Restore => "restore",
            Self::Internal => "internal",
        }
    }
}

/// An item a job could not process, or processed only in part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemFailure {
    /// The item that was read. Below a link that a copy in Follow mode followed, it is the real
    /// path of the item with every link resolved (`…/outside/sub/x`), not the path through the
    /// link (`…/dir/dlink/x`).
    pub source: Option<VPath>,
    pub target: Option<VPath>,
    pub stage: Stage,
    pub kind: ErrorKind,
    /// The error's log text, in English. The UI words its own message from `stage`, `kind` and
    /// `reason`.
    pub message: String,
    /// Why the job refused the item itself, when it did, or what was wrong with the server (see
    /// [`FailureReason`]); `None` for any other error of the system or of a provider, which `stage` and
    /// `kind` word.
    pub reason: Option<FailureReason>,
}

impl ItemFailure {
    /// The failure of `stage` on `source` and `target`, described by `error`, with no
    /// [`FailureReason`].
    pub fn new(
        stage: Stage,
        source: Option<&VPath>,
        target: Option<&VPath>,
        error: &rf_core::Error,
    ) -> ItemFailure {
        ItemFailure {
            source: source.cloned(),
            target: target.cloned(),
            stage,
            kind: error.kind(),
            message: error.to_string(),
            reason: None,
        }
    }
}

/// Why a job refused an item, or part of one, itself: a rule of the job, not an error of the
/// system. Many of these share one [`Stage`] and one [`ErrorKind`] (most are `Unsupported`), so
/// the UI picks its wording by the reason (I18N-02); the English `message` is for the log only.
/// An ordinary error of the system or of a provider has none, but for one of a server
/// ([`Server`](Self::Server)). Each variant says the stage and the kind it comes with; a warning
/// (`JobReport::warnings`) says so.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FailureReason {
    /// `Plan`, `Unsupported`: a folder copied or moved into itself or into one of its
    /// subfolders (DND-09).
    IntoItself,
    /// `Plan` (or `Write` for a temporary file), `Unsupported`: the target has no folder to go
    /// into (a volume root as the target).
    NoTargetFolder,
    /// `Plan`, `NotFound`: what should be the folder of the target is no folder.
    TargetNotAFolder,
    /// `Plan`, `Unsupported`: the item is deeper than `MAX_DEPTH` folders below an item of the
    /// job, and is neither entered nor touched.
    TooDeep,
    /// `Plan`, `Unsupported`: a link a copy in Follow mode followed leads back to a folder above
    /// it (a loop of links), and is not entered.
    LinkLoop,
    /// `Read`, `Other`: a link leads through more links than are followed for one path (40).
    TooManyLinks,
    /// `Read`, `Other`: a link changed while it was followed.
    LinkChanged,
    /// `Read`, `Unsupported`: a link to an absolute path in a location that is not local, which
    /// cannot be followed.
    AbsoluteLink,
    /// `Read`, `Unsupported`: a link in an archive leads out of the folder the archive is unpacked
    /// to, or says so in a way that cannot be told, and is not made.
    UnsafeLink,
    /// `Plan` (by its kind when it was found) or `Read` (when it is opened), `Unsupported`: the
    /// item is no regular file (a FIFO, a socket, a device) and is never opened for data.
    NotARegularFile,
    /// `Read`, `Other`: the source ended before the data it was found with (another program cut
    /// it short), so no copy of it is committed.
    SourceCutShort,
    /// `Verify`, `Other`: the copy did not read back as it was written, each of the times it was
    /// made; it never got its name, and the source of a move stays.
    NotTheSame,
    /// `Verify` warning, `Other`: a copy did not read back as it was written and was made again, and
    /// then it did. The copy is good; the disk may not be.
    CopiedAgain,
    /// `Plan`, `Unsupported`: the archive that a transfer changes was to go into itself.
    ArchiveInItself,
    /// `Plan`, `Unsupported`: a move was to put into an archive what no listing of it shows, for it
    /// is what only macOS has of another item. It stays where it is.
    UnseenThere,
    /// `Plan`, or the stage of a job on one item (`Rename`, `Create`, `Delete`, `DeleteSource`,
    /// `Undo`), `ReadOnly`: what is in the archive cannot be changed, for its format is only read,
    /// it is in pieces or in another archive, or nobody may write to its file or its folder.
    ArchiveReadOnly,
    /// `Conflict`, `AlreadyExists`: the name is taken by an item of the other kind; a file and a
    /// folder never replace each other.
    KindMismatch,
    /// `Conflict` (or `Create`), `AlreadyExists`: every numbered name is taken too.
    NoFreeName,
    /// `Commit`, `Unsupported`: the target folder of a move is the source's own folder under
    /// another path, so the copy would replace the source itself.
    OntoItself,
    /// `Read` (before the copy) or `DeleteSource` (before the delete), `Unsupported`, and as a
    /// `DeleteSource` warning for a folder: the item or a folder above it changed while it was
    /// moved (replaced, or swapped for a link), and is left in place.
    ChangedWhileMoved,
    /// `DeleteSource`, `NotFound`: the copy a move made is not at the target any more, or not as it
    /// was made (a drive that went away came back without it), so the source stays.
    CopyGone,
    /// `DeleteSource` warning, `Unsupported`: a source folder that was merged into the target is
    /// kept, because it is the target folder itself under another path.
    KeptAsTargetFolder,
    /// `DeleteSource` warning, `Unsupported`: a source folder that was merged into the target is
    /// kept, because it cannot be told whether it is the target folder under another path.
    CannotTellOwnFolder,
    /// `Read` (a move) or `Delete`, `Unsupported`: a folder inside the walk is on another volume
    /// (a mount point) and is never entered. `Write`: a file cannot become a hard link of one on another
    /// volume.
    OtherVolume,
    /// `Delete`, `Unsupported`: the trash refused the item, or there is none here; the item
    /// stays, and is never deleted for good instead.
    TrashRefused,
    /// `Delete` warning, `Unsupported`: the provider deleted the item for good when it was asked
    /// to trash it, so nothing can bring it back.
    DeletedNotTrashed,
    /// `Delete`, `Unsupported`: the item or a folder above it changed while it was deleted, and
    /// is left in place.
    ChangedWhileDeleted,
    /// `Undo` warning, `Unsupported`: a file the job replaced (a copy or a move under an
    /// overwrite policy); its old content cannot be brought back.
    Overwritten,
    /// `Undo`, `Unsupported`: an item a copy made changed after the copy, and is left in place.
    ChangedSinceCopy,
    /// The same of an item that came in the place of another one, of a sync or as a hard link. The other one
    /// stays in the trash.
    ChangedSinceReplaced,
    /// `Delete`, `Unsupported`: a copy that a delete of copies (`JobSpec::DeleteCopies`) was to
    /// delete for good is not as its copy job left it, its original no longer holds everything
    /// it holds, or either cannot be told; how each was found is given. It is left in place.
    CopyKept(CopyFound),
    /// `Delete`, `Unsupported`: a copied folder that a resumed delete of copies (a retry, or a
    /// job a crash cut off) finds no longer as its copy job left it, as it is after that job
    /// deleted part of it: the rest cannot be compared safely, so it is left in place.
    CopyPartlyDeleted,
    /// `Conflict` or `Delete`, `Unsupported`: what a sync was to replace or to delete is not what the
    /// comparison of the folders saw, or something has come to a place that was free. It is left as it
    /// is; the folders are to be compared again.
    ChangedSinceCompared,
    /// A sync would have deleted the item for good, and not everything that it was to copy came: what did
    /// not may be nowhere else.
    KeptForWhatDidNotCome,
    /// `Delete`, `Unsupported`: a file that was to give way to one alike is not what was found any more,
    /// and is left as it is.
    ChangedSinceFound,
    /// `Delete`, `Unsupported`: the file that was to stay of some alike is gone, is not what was found any
    /// more, or is the very file that was to give way, by another path. The other is left as it is.
    NoneWouldBeLeft,
    /// A file that was to give way to one alike is in the trash, no link has come to its name, and it could
    /// not go back there.
    OnlyInTrash,
    /// `Write`: the file has as many names as its disk lets one have.
    NoMoreNames,
    /// `Read`, `Unsupported`: no file of another kind was made of it, and why.
    NotConverted(NotMade),
    /// `Undo`, `Unsupported`: an item a create job made is no longer of the kind it made, and is
    /// left in place.
    ChangedSinceCreated,
    /// `Undo`, `Unsupported`: a file a create job made has content now, and is left in place.
    NotEmpty,
    /// `Undo`, `Unsupported`: the trash did not say where it put the item, so it cannot be put
    /// back.
    TrashLocationUnknown,
    /// `Rename`, `Unsupported`: the two paths are in different locations, which no rename joins.
    AcrossLocations,
    /// `Create`, `Unsupported`: a link is made on the local disk only (the target or the place
    /// of the link is somewhere else).
    LinkNotLocal,
    /// `Create`, `Unsupported`: a symbolic link needs rights this process lacks (Windows with
    /// Developer Mode off, not elevated); none is tried.
    LinkNeedsPrivilege,
    /// `Create` warning, `NotFound`: the link was made, and what it points to is not there.
    LinkTargetMissing,
    /// `Read` warning, `Unsupported`: a file of another kind was made, and something of its source is not
    /// in it, or not as it was there (`rf_vfs::convert::Made::is_partial`).
    PartlyConverted,
    /// `Undo`, `Unsupported`: what is at the path of a link a job made is no longer a link of that
    /// kind to that target (another item replaced it, or the link was pointed elsewhere), and is
    /// left in place; the target is never touched.
    ChangedSinceLinked,
    /// `Conflict`, `AlreadyExists`: the place an item of the trash was to go back to is taken, and
    /// the answer was to overwrite; a restore never replaces anything, so the item stays in the
    /// trash and the other one where it is.
    RestoreNeverReplaces,
    /// `Restore` or `Delete`, `Other`: the place of an item of the trash now holds another item,
    /// or the item or its record changed, since the trash was listed; nothing was done, and the
    /// trash should be listed again. A retry cannot help.
    TrashItemChanged,
    /// `Restore`, `NotFound`: the folder an item of the trash was to go back to is gone; the item
    /// stays in the trash, and can be put back to a place the user picks. Nothing is made.
    OriginalFolderGone,
    /// `Restore`, `NotFound`: the item is no longer in the trash (another app put it back or
    /// deleted it since the trash was listed), whether or not the folder it was to go to is
    /// there; nothing was done, and no other place can help. A retry cannot help.
    LeftTheTrash,
    /// `Write` warning: a temporary file of the job could not be removed and stays under its
    /// temporary name (`.rf-….rfpart`), which the warning's target names. The next starts of the
    /// app try it again.
    TempLeftBehind,
    /// `Rename`: an item that stepped aside for the names of others could get neither its new name nor its
    /// old one, and stays under the name of the app that the failure's source has (`.rf-….rfname`). The
    /// undo gives it its old name, and so does the next start of the app.
    LeftAside,
    /// `Preflight`, or the stage that checked the name (`Rename`, `Create`, `Conflict`,
    /// `Write`), `InvalidPath` or `FileTooLarge`: the target file system or the OS cannot hold
    /// the item as it is.
    Issue(IssueKind),
    /// At any stage, with the kind the problem has: what went wrong with a server. Some of these kinds are
    /// an archive's too, and the kind alone would not tell a wrong login from a wrong password of one.
    Server(RemoteProblem),
}

impl FailureReason {
    /// The word the log writes for this reason (`reason=into_itself`, ...): the variant's name
    /// in `snake_case`, and for an [`FailureReason::Issue`] the issue's own
    /// ([`IssueKind::name`]). It is English whatever language the UI shows.
    pub const fn name(&self) -> &'static str {
        match self {
            Self::IntoItself => "into_itself",
            Self::NoTargetFolder => "no_target_folder",
            Self::TargetNotAFolder => "target_not_a_folder",
            Self::TooDeep => "too_deep",
            Self::LinkLoop => "link_loop",
            Self::TooManyLinks => "too_many_links",
            Self::LinkChanged => "link_changed",
            Self::AbsoluteLink => "absolute_link",
            Self::UnsafeLink => "unsafe_link",
            Self::ArchiveInItself => "archive_in_itself",
            Self::UnseenThere => "unseen_there",
            Self::ArchiveReadOnly => "archive_read_only",
            Self::NotARegularFile => "not_a_regular_file",
            Self::SourceCutShort => "source_cut_short",
            Self::NotTheSame => "not_the_same",
            Self::CopiedAgain => "copied_again",
            Self::KindMismatch => "kind_mismatch",
            Self::NoFreeName => "no_free_name",
            Self::OntoItself => "onto_itself",
            Self::ChangedWhileMoved => "changed_while_moved",
            Self::CopyGone => "copy_gone",
            Self::KeptAsTargetFolder => "kept_as_target_folder",
            Self::CannotTellOwnFolder => "cannot_tell_own_folder",
            Self::OtherVolume => "other_volume",
            Self::TrashRefused => "trash_refused",
            Self::DeletedNotTrashed => "deleted_not_trashed",
            Self::ChangedWhileDeleted => "changed_while_deleted",
            Self::Overwritten => "overwritten",
            Self::ChangedSinceCopy => "changed_since_copy",
            Self::ChangedSinceReplaced => "changed_since_replaced",
            Self::CopyKept(_) => "copy_kept",
            Self::CopyPartlyDeleted => "copy_partly_deleted",
            Self::ChangedSinceCompared => "changed_since_compared",
            Self::KeptForWhatDidNotCome => "kept_for_what_did_not_come",
            Self::ChangedSinceFound => "changed_since_found",
            Self::NoneWouldBeLeft => "none_would_be_left",
            Self::OnlyInTrash => "only_in_trash",
            Self::NoMoreNames => "no_more_names",
            Self::ChangedSinceCreated => "changed_since_created",
            Self::NotEmpty => "not_empty",
            Self::TrashLocationUnknown => "trash_location_unknown",
            Self::AcrossLocations => "across_locations",
            Self::LinkNotLocal => "link_not_local",
            Self::LinkNeedsPrivilege => "link_needs_privilege",
            Self::LinkTargetMissing => "link_target_missing",
            Self::PartlyConverted => "partly_converted",
            Self::ChangedSinceLinked => "changed_since_linked",
            Self::RestoreNeverReplaces => "restore_never_replaces",
            Self::TrashItemChanged => "trash_item_changed",
            Self::OriginalFolderGone => "original_folder_gone",
            Self::LeftTheTrash => "left_the_trash",
            Self::LeftAside => "left_aside",
            Self::TempLeftBehind => "temp_left_behind",
            Self::NotConverted(why) => why.name(),
            Self::Issue(issue) => issue.name(),
            Self::Server(problem) => problem_name(*problem),
        }
    }
}

/// The word the log writes for a `problem` with a server.
const fn problem_name(problem: RemoteProblem) -> &'static str {
    match problem {
        RemoteProblem::LoginNeeded => "login_needed",
        RemoteProblem::LoginRefused => "login_refused",
        RemoteProblem::NotTrusted => "not_trusted",
        RemoteProblem::NoHost => "no_host",
        RemoteProblem::NotThatService => "not_that_service",
        RemoteProblem::TooOld => "too_old",
        RemoteProblem::BadKeyFile => "bad_key_file",
        RemoteProblem::Lost => "server_lost",
        RemoteProblem::Slow => "server_slow",
        RemoteProblem::Refused => "server_refused",
        RemoteProblem::Odd => "server_odd",
        // A later kind has no word of its own yet.
        _ => "server",
    }
}

/// How a job ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Outcome {
    /// Every item was processed (skips the user chose count as processed).
    Completed,
    /// The job ran to the end but some items failed; see `JobReport::failures`.
    CompletedWithErrors,
    /// The user cancelled the job.
    Cancelled,
    /// The job stopped early on an error or a refused precondition.
    Aborted,
}

impl Outcome {
    /// The word the log writes for this outcome: `completed`, `completed_with_errors`,
    /// `cancelled` or `aborted`. It is English whatever language the UI shows.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::CompletedWithErrors => "completed_with_errors",
            Self::Cancelled => "cancelled",
            Self::Aborted => "aborted",
        }
    }
}

/// A count of files, folders and bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Totals {
    pub files: u64,
    pub dirs: u64,
    pub bytes: u64,
}

impl Totals {
    /// These and `others` together.
    #[must_use]
    pub(crate) fn and(self, others: Totals) -> Totals {
        Totals {
            files: self.files.saturating_add(others.files),
            dirs: self.dirs.saturating_add(others.dirs),
            bytes: self.bytes.saturating_add(others.bytes),
        }
    }
}

/// The record of one job: what it was asked, how it ended and what it left behind.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct JobReport {
    pub id: JobId,
    pub kind: JobKind,
    pub spec: JobSpec,
    pub outcome: Outcome,
    /// What the plan expected to process.
    pub planned: Totals,
    /// What was processed.
    pub done: Totals,
    /// Items left alone by the conflict policy or because they were the same item.
    pub skipped: u64,
    /// Items that could not be processed.
    pub failures: Vec<ItemFailure>,
    /// Items that were processed except for some part of them, such as their metadata.
    pub warnings: Vec<ItemFailure>,
    /// What the target file system cannot hold, found before the job wrote anything.
    pub issues: Vec<Issue>,
    /// The top-level paths the job made, or moved its items to, with any automatic rename
    /// applied. The UI selects them and starts a rename on a new item.
    pub outputs: Vec<VPath>,
    /// The items of a move that goes on after it was cut off ([`TransferSpec::resumes`]) that it has
    /// not moved itself: an earlier run had. They are among the `outputs`, and `undo` has none of them.
    ///
    /// [`TransferSpec::resumes`]: crate::TransferSpec::resumes
    pub moved_before: Vec<MovedItem>,
    /// The items of `undo` that were where they are before this run of the job began: an earlier run, or
    /// somebody else, had brought them there. Each is named as the record names where it comes from or
    /// belongs: by [`MovedItem::from`], or by `TrashedItem::original`.
    pub done_before: Vec<VPath>,
    /// A move that copied instead and left every source in place, because the folder of one
    /// of its sources cannot be written to (DND-06). A move to another volume copies and then
    /// deletes, and is still a move.
    pub copied_instead_of_moved: bool,
    /// Whether two items of the transfer have one name at their target: items of two folders, or two
    /// whose names differ only in what the disk there does not tell apart. A retry then cannot tell
    /// what is there from what this job has put there, and asks before it overwrites it.
    pub one_name: bool,
    /// What a sync has left of the folders it was to delete for good, where all of it is what it looked
    /// at: a retry knows them again by that.
    pub left: Vec<Delete>,
    pub started: SystemTime,
    pub elapsed: Duration,
    /// How to reverse the job, when it can be reversed.
    pub undo: Option<UndoRecord>,
}

impl JobReport {
    /// The report of job `id` running `spec` before it has done anything: `Completed`, nothing
    /// planned, done, skipped or failed, no issue, output or undo record, `started` now and
    /// `elapsed` zero. The executor starts every job's report from this and fills it in as the
    /// job runs. It is public so that code which shows reports (the UI and its tests) can build
    /// one and set the fields it needs; the struct is `non_exhaustive`, so it cannot be written
    /// as a literal outside this crate.
    pub fn new(id: JobId, spec: &JobSpec) -> JobReport {
        JobReport {
            id,
            kind: spec.kind(),
            spec: spec.clone(),
            outcome: Outcome::Completed,
            planned: Totals::default(),
            done: Totals::default(),
            skipped: 0,
            failures: Vec::new(),
            warnings: Vec::new(),
            issues: Vec::new(),
            outputs: Vec::new(),
            moved_before: Vec::new(),
            done_before: Vec::new(),
            copied_instead_of_moved: false,
            one_name: false,
            left: Vec::new(),
            started: SystemTime::now(),
            elapsed: Duration::ZERO,
            undo: None,
        }
    }

    /// The bytes processed per second over the whole job: `done.bytes` over `elapsed`, in
    /// whole milliseconds and at least one, so a job that took no time at all has no division
    /// by zero. The product saturates, so huge counts give `u64::MAX` and no panic.
    pub fn average_speed(&self) -> u64 {
        let millis = u64::try_from(self.elapsed.as_millis())
            .unwrap_or(u64::MAX)
            .max(1);
        self.done.bytes.saturating_mul(1_000) / millis
    }

    /// The job to submit to try again what went wrong in this job: [`retry_of`](Self::retry_of) all
    /// its failures. `None` when there is nothing to retry.
    pub fn retry_spec(&self) -> Option<JobSpec> {
        self.retry_of(&self.failures)
    }

    /// The job that tries `failed`, failures of this job, again: [`retry_spec`] of its spec, which asks
    /// before it overwrites what this job may have put there ([`one_name`](Self::one_name)).
    pub fn retry_of(&self, failed: &[ItemFailure]) -> Option<JobSpec> {
        let mut retry = retry_spec(&self.spec, failed)?;
        if let JobSpec::Transfer(spec) = &mut retry
            && self.one_name
            && spec.options.conflict.overwrites()
        {
            spec.options.conflict = ConflictPolicy::Ask;
        }
        if let JobSpec::Sync(spec) = &mut retry {
            self.mind_what_is_left(spec, failed);
            if spec.work.is_empty() {
                return None;
            }
        }
        Some(retry)
    }

    /// Makes `retry`, which tries `failed` of this sync again, know what this one has left of what it was
    /// to delete, and keep what it kept back ([`FailureReason::KeptForWhatDidNotCome`]) unless all that
    /// did not come comes with it.
    fn mind_what_is_left(&self, retry: &mut SyncSpec, failed: &[ItemFailure]) {
        let comes = |failure: &ItemFailure| {
            retry_helps(failure, SymlinkMode::CopyLink, false) && failed.contains(failure)
        };
        let mut copies = self.failures.iter().filter(|it| it.target.is_some());
        if !copies.all(comes) {
            let kept = Some(FailureReason::KeptForWhatDidNotCome);
            let kept = self.failures.iter().filter(|it| it.reason == kept);
            let kept: HashSet<_> = kept.filter_map(|it| it.source.as_ref()).collect();
            retry.work.deletes.retain(|it| !kept.contains(&it.path));
        }
        for delete in &mut retry.work.deletes {
            if let Some(left) = self.left.iter().find(|left| left.path == delete.path) {
                delete.seen = left.seen;
            }
        }
    }

    /// Writes the log of the job (XFER-14, "save the log") to `out`, one record per line, in
    /// English, whatever language the UI shows. The UI picks the file and writes it off the
    /// UI thread; the records are buffered here, so `out` need not be.
    ///
    /// The lines, in this order:
    ///
    /// 1. `job {id} {kind} {outcome}`
    /// 2. `planned files={} dirs={} bytes={}`
    /// 3. `done files={} dirs={} bytes={} skipped={} failed={} warnings={}`
    /// 4. `elapsed_ms={} average_bps={}`
    /// 5. for each issue, `issue target={target} {text}` (see [`Issue::log_line`])
    /// 6. for each failure, `failure stage={stage} kind={kind:?} source={source} target={target}
    ///    message={message} reason={reason}`, where a missing path is `-` and `reason` is the
    ///    [`FailureReason::name`], or `-` for an ordinary error; then the same for each warning,
    ///    as `warning …`
    ///
    /// Every path, name and text in a line goes through [`one_line`]: control characters and the
    /// Unicode line separators and bidirectional controls are written as escapes (`\n`, `\t`,
    /// `\u{7f}`, `\u{2028}`), so a file name with a line break in it cannot end a record early
    /// or forge another one, and a name cannot change how the line reads.
    pub fn write_log(&self, out: &mut dyn Write) -> io::Result<()> {
        let mut out = BufWriter::new(out);
        writeln!(
            out,
            "job {} {} {}",
            self.id,
            self.kind.name(),
            self.outcome.name()
        )?;
        writeln!(
            out,
            "planned files={} dirs={} bytes={}",
            self.planned.files, self.planned.dirs, self.planned.bytes
        )?;
        writeln!(
            out,
            "done files={} dirs={} bytes={} skipped={} failed={} warnings={}",
            self.done.files,
            self.done.dirs,
            self.done.bytes,
            self.skipped,
            self.failures.len(),
            self.warnings.len()
        )?;
        writeln!(
            out,
            "elapsed_ms={} average_bps={}",
            self.elapsed.as_millis(),
            self.average_speed()
        )?;
        for issue in &self.issues {
            writeln!(out, "{}", issue.log_line())?;
        }
        for failure in &self.failures {
            write_item(&mut out, "failure", failure)?;
        }
        for warning in &self.warnings {
            write_item(&mut out, "warning", warning)?;
        }
        out.flush()
    }
}

/// The job to submit to try again what went wrong in a job that was asked `original` and
/// could not process `failed` (XFER-09: review the errors at the end, then retry); `None` when
/// there is nothing to retry. Only failures count, never warnings, and the retry keeps the
/// original's mode, method and policies. It holds the failed items alone: what the job did
/// is not asked for again, so a retry neither copies a file a second time nor meets its own
/// copy as a conflict.
///
/// `failed` is the job's failures (`JobReport::failures`), or the part of them to retry.
///
/// - A transfer retries the items that failed before their content was in place, in the
///   step `Plan`, `Preflight`, `Conflict`, `Read`, `Write` or `Commit`, and only when the
///   failure names both a source and a target. A failure of `DeleteSource` is left out:
///   its copy is in place already, and a retry would meet that copy as a conflict. The
///   failure's own paths are used, so an item below a folder is retried by itself, to the
///   path it was being written to (a numbered name included), and a move leaves the
///   source folder it came from where it is. A failure no retry can help is left out too
///   ([`retry_helps`]): asked for by itself, such an item would either fail again as it did,
///   or not be refused any more and have done to it what the job refused to do (what the job
///   copied copied once more below a link loop, a mounted volume emptied). The retry is
///   [`TransferSpec::retried`]: a move checks each item against the folder it is in, so a
///   mount point that failed before its volume was looked at is still not moved whole.
/// - A delete retries the paths that failed, with the same method and error policy, but not
///   a failure no retry can help, nor an item too deep, nor one that was not there
///   ([`retry_delete`]): a mount point in a deleted folder (`OtherVolume`) stays out of the
///   retry, and so does whatever was made since at the name of a path that was gone. A
///   trash is never turned into a permanent delete here. The UI may offer one, and only for
///   a failure of kind [`ErrorKind::Unsupported`] (the trash refused the item) and only
///   after the user has said yes: it then sets `DeleteSpec::method` itself on the spec this
///   gives. A folder a permanent delete kept because of a failure below it is not in the
///   retry. The retry is [`DeleteSpec::retried`]: it checks each path against the folder it
///   is in, so a mount point that failed before its volume was looked at is still neither
///   deleted nor trashed.
/// - A delete of copies retries each copy that failed, or that something below it failed
///   in, with what its copy job left: it is looked at again before it goes. The retry is
///   `DeleteCopiesSpec::resumed`, since this run may have deleted part of a copied folder.
/// - Links retry each link that failed, as asked.
/// - Folders are made again of each name that failed, but not of one that gives no folder; and the undo
///   of that, and the redo, are done again for each folder that failed, and for no other: what has come
///   to the places of the others since is not the job's.
/// - A sync does again what failed of it, a folder that goes whole with all that is below it: what is
///   there already is passed over. What was not as the comparison saw it is not tried again.
/// - A job that leaves one of the files alike tries again each other one that failed, but not one that
///   is not what was found any more, or whose file that stays is not. The retry is
///   `DedupeSpec::resumed`: where a link could not be put in the place of a file, that may not have come
///   back from the trash.
/// - Files of another kind are made again of each source that failed, but not of one that would give the
///   same answer (a damaged file); of all of them where one file was to be made of them.
/// - Many names, and the undo of them, retry each name that was not given or given back, but not of an
///   item that was not there.
/// - A rename, a create, an archive or any other undo is retried as it was asked, when it has any failure.
///   An archive that was made without some of its items is there then, and the retry asks about it.
/// - A restore from the trash and a delete from it retry each item that failed, with the stamp
///   it was listed with, but not one that failed for being no longer the item listed
///   (`TrashItemChanged`). An emptying of the trash is such a delete, of the items its question
///   counted, so its retry never takes what was trashed since.
///
/// Items that a cancelled or aborted job never reached are not failures and are not in the
/// retry. An item that fails again (its source is gone, say) is a failure of the retry, which
/// can be retried in turn.
pub fn retry_spec(original: &JobSpec, failed: &[ItemFailure]) -> Option<JobSpec> {
    match original {
        JobSpec::Transfer(spec) => retry_transfer(spec, failed),
        JobSpec::Delete(spec) => retry_delete(spec, failed),
        JobSpec::DeleteCopies(spec) => retry_delete_copies(spec, failed),
        JobSpec::MakeLink { links } => retry_links(links, failed),
        JobSpec::Sync(spec) => retry_sync(spec, failed),
        JobSpec::Dedupe(spec) => retry_dedupe(spec, failed),
        JobSpec::Convert(spec) => retry_convert(spec, failed),
        JobSpec::RestoreFromTrash { items } => {
            let items: Vec<_> = items
                .iter()
                .filter(|(item, _)| failed_in_trash(&item.location, failed))
                .cloned()
                .collect();
            (!items.is_empty()).then_some(JobSpec::RestoreFromTrash { items })
        }
        JobSpec::DeleteFromTrash { items } => {
            let items: Vec<_> = items
                .iter()
                .filter(|item| failed_in_trash(&item.location, failed))
                .cloned()
                .collect();
            (!items.is_empty()).then_some(JobSpec::DeleteFromTrash { items })
        }
        JobSpec::ComposeNames { inside, .. } => {
            let mut seen = HashSet::new();
            let items: Vec<_> = failed
                .iter()
                .filter_map(|failure| failure.source.clone())
                .filter(|item| seen.insert(item.clone()))
                .collect();
            (!items.is_empty()).then_some(JobSpec::ComposeNames {
                items,
                inside: *inside,
                given: Vec::new(),
            })
        }
        JobSpec::RenameMany { .. } | JobSpec::Undo(UndoRecord::RenamedMany { .. }) => {
            // What has the name now of an item that was not there is another.
            let there = |failure: &&ItemFailure| failure.kind != ErrorKind::NotFound;
            let items: Vec<_> = failed.iter().filter(there).filter_map(new_name).collect();
            (!items.is_empty()).then_some(JobSpec::RenameMany {
                items,
                before: None,
            })
        }
        JobSpec::MakeFolders { parent, names } => {
            let is_failed =
                |name: &&OsString| parent.join(name).is_ok_and(|path| failed_at(&path, failed));
            let names: Vec<_> = names.iter().filter(is_failed).cloned().collect();
            (!names.is_empty()).then(|| JobSpec::MakeFolders {
                parent: parent.clone(),
                names,
            })
        }
        JobSpec::Undo(
            record @ (UndoRecord::FoldersMade { at } | UndoRecord::FoldersRemoved { at }),
        ) => {
            let at = at.iter().filter(|path| failed_at(path, failed));
            let at: Vec<_> = at.cloned().collect();
            let is_undo = matches!(record, UndoRecord::FoldersMade { .. });
            (!at.is_empty()).then_some(JobSpec::Undo(if is_undo {
                UndoRecord::FoldersMade { at }
            } else {
                UndoRecord::FoldersRemoved { at }
            }))
        }
        JobSpec::Rename { .. } | JobSpec::Create { .. } | JobSpec::Pack(_) | JobSpec::Undo(_) => {
            (!failed.is_empty()).then(|| original.clone())
        }
    }
}

/// Whether one of the `failed` ones is the item at `path`, or was to be.
fn failed_at(path: &VPath, failed: &[ItemFailure]) -> bool {
    failed.iter().any(|failure| {
        let ends = [&failure.source, &failure.target];
        ends.into_iter().flatten().any(|end| end == path)
    })
}

/// Making files of another kind again of what `failed`: of all of them where they were to be one. A source
/// that would give the same answer is left out.
fn retry_convert(spec: &ConvertSpec, failed: &[ItemFailure]) -> Option<JobSpec> {
    let in_vain = |failure: &&ItemFailure| {
        let Some(FailureReason::NotConverted(why)) = &failure.reason else {
            return false;
        };
        matches!(
            why,
            NotMade::Broken
                | NotMade::TooLarge
                | NotMade::Nothing
                | NotMade::NotSmaller
                | NotMade::NoCodec
                | NotMade::NoFont
                | NotMade::NoValues
        )
    };
    let again: HashSet<&VPath> = failed
        .iter()
        .filter(|failure| !in_vain(failure))
        .filter_map(|failure| failure.source.as_ref())
        .collect();
    let mut spec = spec.clone();
    if !spec.together {
        spec.sources.retain(|source| again.contains(source));
    }
    (!again.is_empty() && !spec.sources.is_empty()).then_some(JobSpec::Convert(spec))
}

/// The name that the item of `failure` did not get, where it is now.
fn new_name(failure: &ItemFailure) -> Option<NewName> {
    Some(NewName {
        path: failure.source.clone()?,
        name: failure.target.as_ref()?.file_name()?.to_str()?.to_owned(),
    })
}

/// Whether one of `failed` names the item at `location` in the trash as its source, for a reason
/// a retry can get past: not for an item that is no longer the one listed (`TrashItemChanged`),
/// which a retry is refused again, or no longer in the trash at all (`LeftTheTrash`), nor for a
/// restore to another volume (`CrossesDevices`: an item
/// comes out of the trash by a rename), which would fail the same way.
fn failed_in_trash(location: &std::path::Path, failed: &[ItemFailure]) -> bool {
    let Ok(location) = VPath::local(location) else {
        return false;
    };
    failed.iter().any(|failure| {
        failure.source.as_ref() == Some(&location)
            && !matches!(
                failure.reason,
                Some(FailureReason::TrashItemChanged | FailureReason::LeftTheTrash)
            )
            && failure.kind != ErrorKind::CrossesDevices
    })
}

/// What failed of `spec` and can be tried again.
fn retry_sync(spec: &SyncSpec, failed: &[ItemFailure]) -> Option<JobSpec> {
    // Where something failed, and the folders above it.
    let (mut copied, mut deleted) = (HashSet::new(), HashSet::new());
    for failure in failed {
        if !retry_helps(failure, SymlinkMode::CopyLink, false) {
            continue;
        }
        let (path, places) = match (&failure.target, &failure.source) {
            (Some(target), _) => (target, &mut copied),
            (None, Some(source)) => (source, &mut deleted),
            (None, None) => continue,
        };
        let mut next = Some(path.clone());
        while let Some(path) = next {
            next = path.parent();
            if !places.insert(path) {
                break;
            }
        }
    }
    let mut work = spec.work.clone();
    // Those above what failed are passed over when they are there.
    work.folders.retain(|it| copied.contains(&it.to));
    work.copies.retain(|it| copied.contains(&it.to));
    work.deletes.retain(|it| deleted.contains(&it.path));
    let is_empty = work.is_empty();
    let left = spec.left.clone();
    let right = spec.right.clone();
    (!is_empty).then_some(JobSpec::Sync(Box::new(SyncSpec {
        left,
        right,
        work,
        ..*spec
    })))
}

/// The files of `spec` that did not give way and can be tried again, each group with the one that stays.
fn retry_dedupe(spec: &DedupeSpec, failed: &[ItemFailure]) -> Option<JobSpec> {
    let failed: HashSet<_> = failed
        .iter()
        .filter(|failure| retry_helps(failure, SymlinkMode::CopyLink, false))
        .filter_map(|failure| failure.source.as_ref())
        .collect();
    let left = |alike: &Alike| {
        let go = alike.go.iter().filter(|go| failed.contains(&go.path));
        let go: Vec<_> = go.cloned().collect();
        (!go.is_empty()).then(|| Alike {
            keep: alike.keep.clone(),
            go,
        })
    };
    let alike: Vec<_> = spec.alike.iter().filter_map(left).collect();
    (!alike.is_empty()).then(|| {
        JobSpec::Dedupe(Box::new(DedupeSpec {
            alike,
            resumed: true,
            ..*spec
        }))
    })
}

/// The links that failed: each one a failure names by its target (the source) and its place
/// (the target).
fn retry_links(links: &[(VPath, VPath, LinkKind)], failed: &[ItemFailure]) -> Option<JobSpec> {
    let is_failed = |target: &VPath, at: &VPath| {
        failed.iter().any(|failure| {
            failure.source.as_ref() == Some(target) && failure.target.as_ref() == Some(at)
        })
    };
    let links: Vec<_> = links
        .iter()
        .filter(|(target, at, _)| is_failed(target, at))
        .cloned()
        .collect();
    (!links.is_empty()).then_some(JobSpec::MakeLink { links })
}

/// Whether trying the item of `failure` again, by itself, can come to anything in a job that
/// treats links as `symlinks` says and that takes away what it walks (`takes_away`: a move or a
/// delete) or does not (a copy). It cannot for an item the job refused because of where it lies
/// among the others, which a retry no longer sees, so that the retry would do what the job
/// refused to:
///
/// - `LinkLoop`: a link that leads back to a folder above it. Asked for as an item of its own
///   it has no folder above it, so it would be followed, and everything the job copied from
///   that folder would be copied again below the link's name, down to the next turn of the
///   loop.
/// - `TooDeep` while links are followed: without file identities a loop of links ends as an
///   item too deep, and the same holds.
/// - `TooDeep` in a move or a delete: the depth is checked before the volume, so the folder may
///   be a mount point, which a move asked for it by itself would take to the target whole, and
///   a delete would empty. Only a copy that copies links as links retries it: there an item too
///   deep is a real folder, which a retry copies from its own depth, taking nothing away.
/// - `OtherVolume`: a folder on another volume than the folder it is in (a mount point), which
///   a move and a delete never enter. Asked for as an item of its own it has no folder above it
///   to differ from, so the move would copy everything on that volume to the target and delete
///   it there, and the delete would empty it.
///
/// Nor can it for an item that fails the same way whenever it is asked:
///
/// - `IntoItself`: a folder that goes into itself.
/// - `NotARegularFile`: a pipe, a socket or a device, which is never opened for its data.
/// - `ArchiveInItself`: the archive that is to go into itself.
/// - `UnseenThere`: what would not show in the archive.
/// - `ArchiveReadOnly`: an item of an archive that cannot be changed.
/// - `ChangedSinceCompared`: what is not as the comparison saw it.
/// - `ChangedSinceFound` and `NoneWouldBeLeft`: a file alike that is not what was found, or whose file that
///   stays is not.
/// - `NoMoreNames`: a file that can have no other hard link.
fn retry_helps(failure: &ItemFailure, symlinks: SymlinkMode, takes_away: bool) -> bool {
    match failure.reason {
        Some(
            FailureReason::LinkLoop
            | FailureReason::OtherVolume
            | FailureReason::IntoItself
            | FailureReason::UnsafeLink
            | FailureReason::ArchiveInItself
            | FailureReason::UnseenThere
            | FailureReason::ArchiveReadOnly
            | FailureReason::ChangedSinceCompared
            | FailureReason::ChangedSinceFound
            | FailureReason::NoneWouldBeLeft
            | FailureReason::NoMoreNames
            | FailureReason::NotARegularFile,
        ) => false,
        Some(FailureReason::TooDeep) => !takes_away && symlinks != SymlinkMode::Follow,
        // Unless it is there since the file that stays is not what was found.
        Some(FailureReason::OnlyInTrash) => failure.kind != ErrorKind::Unsupported,
        _ => true,
    }
}

fn retry_transfer(spec: &TransferSpec, failed: &[ItemFailure]) -> Option<JobSpec> {
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    for failure in failed {
        let before_the_copy_was_in_place = matches!(
            failure.stage,
            Stage::Plan
                | Stage::Preflight
                | Stage::Conflict
                | Stage::Read
                | Stage::Write
                | Stage::Verify
                | Stage::Commit
        );
        let moving = spec.mode == TransferMode::Move;
        if !before_the_copy_was_in_place || !retry_helps(failure, spec.options.symlinks, moving) {
            continue;
        }
        if spec
            .items
            .iter()
            .any(|item| is_of_archive(failure, &item.target))
        {
            // The archive that the items were to go into could not be written: none is in it.
            return Some(JobSpec::Transfer(spec.clone()));
        }
        let (Some(source), Some(target)) = (&failure.source, &failure.target) else {
            continue;
        };
        let item = TransferItem {
            source: source.clone(),
            target: target.clone(),
        };
        if seen.insert(item.clone()) {
            items.push(item);
        }
    }
    // An item may have been below a source of this job: the move checks it against its folder.
    (!items.is_empty()).then_some(JobSpec::Transfer(TransferSpec {
        mode: spec.mode,
        items,
        options: spec.options_again(),
        retried: true,
        to_open: spec.to_open,
        resumes: None,
    }))
}

/// The delete of the paths of `failed` that a retry can help, each once. A delete never
/// follows a link and takes away what it walks, so the rule is that of a move
/// ([`retry_helps`]): a folder on another volume (`OtherVolume`), above all, is never asked
/// for, since by itself it would have no folder above it to be on another volume than, and the
/// retry would empty the volume mounted there; nor is a folder too deep (`TooDeep`), which is
/// refused before its volume is looked at, so it may be such a mount point. Nor is a path that
/// was not there (`NotFound`): an item made at that name since is not one the user chose, and
/// the retry would delete it.
///
/// A failure that names no path is one of an archive (see [`is_of_archive`]): it is for all the paths
/// in that.
fn retry_delete(spec: &DeleteSpec, failed: &[ItemFailure]) -> Option<JobSpec> {
    let mut seen = HashSet::new();
    let paths: Vec<VPath> = failed
        .iter()
        .filter(|failure| {
            failure.kind != ErrorKind::NotFound && retry_helps(failure, SymlinkMode::CopyLink, true)
        })
        .flat_map(|failure| {
            let packed = spec
                .paths
                .iter()
                .filter(|path| is_of_archive(failure, path));
            failure.source.iter().chain(packed)
        })
        .filter(|path| seen.insert(*path))
        .cloned()
        .collect();
    // A path may have been below a path of this job: the delete checks it against its folder.
    (!paths.is_empty()).then_some(JobSpec::Delete(DeleteSpec {
        paths,
        method: spec.method,
        errors: spec.errors,
        retried: true,
    }))
}

/// Whether `failure` is one of a whole archive, which could not be changed, and `path` is in that.
/// Such a failure names no item, and the file of the archive as the target.
fn is_of_archive(failure: &ItemFailure, path: &VPath) -> bool {
    failure.source.is_none() && failure.target.is_some() && path.holder() == failure.target
}

fn retry_delete_copies(spec: &DeleteCopiesSpec, failed: &[ItemFailure]) -> Option<JobSpec> {
    let copies: Vec<_> = spec
        .copies
        .iter()
        .filter(|copy| {
            failed.iter().any(|failure| {
                is_of_archive(failure, &copy.made.path)
                    || failure
                        .source
                        .as_ref()
                        .is_some_and(|source| source.starts_with(&copy.made.path))
            })
        })
        .cloned()
        .collect();
    // This run deleted what it could of them.
    (!copies.is_empty()).then_some(JobSpec::DeleteCopies(DeleteCopiesSpec {
        copies,
        at: spec.at,
        resumed: true,
    }))
}

impl Issue {
    /// The line the log (see [`JobReport::write_log`]) and a command-line question write for
    /// this issue: `issue target={target} {text}`, with `text` the English log text of the
    /// issue (the `Display` of [`IssueKind`]). Both go through [`one_line`],
    /// so the line is one line whatever the names in it.
    pub fn log_line(&self) -> String {
        format!(
            "issue target={} {}",
            one_line(&self.target.to_string()),
            one_line(&self.kind.to_string())
        )
    }
}

/// `text` for one line of a log or a terminal: the characters that could end the line, start
/// another one or change what the text looks like are written as escapes, every other character
/// as it is.
///
/// - A control character (`char::is_control`: U+0000 to U+001F, U+007F to U+009F) becomes its
///   `char::escape_debug` form: `\n`, `\r`, `\t`, `\0`, or `\u{7f}`.
/// - U+2028 and U+2029 (line and paragraph separators, which Unicode-aware splitters take for
///   line breaks), U+061C, U+200E and U+200F (the Arabic letter, left-to-right and
///   right-to-left marks), U+202A to U+202E and U+2066 to U+2069 (bidirectional embeddings,
///   overrides and isolates, which reorder the text shown) become `\u{..}` with lower-case hex
///   digits.
///
/// A backslash stays a backslash, so a name with a backslash and an `n` in it and a name with a
/// line break read alike. The text is borrowed when there is nothing to escape. Everything the
/// log (see [`JobReport::write_log`]) and a command-line tool print of a name, a path or a
/// message goes through it.
pub fn one_line(text: &str) -> Cow<'_, str> {
    if !text.chars().any(needs_escape) {
        return Cow::Borrowed(text);
    }
    let mut line = String::with_capacity(text.len() + 8);
    for c in text.chars() {
        if c.is_control() {
            line.extend(c.escape_debug());
        } else if needs_escape(c) {
            line.extend(c.escape_unicode());
        } else {
            line.push(c);
        }
    }
    Cow::Owned(line)
}

/// Whether [`one_line`] writes `c` as an escape.
fn needs_escape(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{2028}'
                | '\u{2029}'
                | '\u{061c}'
                | '\u{200e}'
                | '\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}'
        )
}

/// The path of a failure for a log line: `-` when there is none.
fn path_field(path: Option<&VPath>) -> String {
    path.map_or_else(
        || "-".to_owned(),
        |path| one_line(&path.to_string()).into_owned(),
    )
}

/// The record of a failure or a warning, as its `label`.
fn write_item(out: &mut dyn Write, label: &str, item: &ItemFailure) -> io::Result<()> {
    writeln!(
        out,
        "{label} stage={} kind={:?} source={} target={} message={} reason={}",
        item.stage.name(),
        item.kind,
        path_field(item.source.as_ref()),
        path_field(item.target.as_ref()),
        one_line(&item.message),
        item.reason.as_ref().map_or("-", FailureReason::name)
    )
}

#[cfg(test)]
mod tests {
    use rf_core::{Error, VPath};

    use super::*;
    use crate::preflight::IssueKind;
    use crate::spec::{
        ConflictPolicy, CreateKind, DeleteMethod, ErrorPolicy, SymlinkMode, TransferMode,
        TransferOptions, Verify,
    };

    #[test]
    fn a_new_report_is_complete_and_empty() {
        let before = SystemTime::now();
        let dir = VPath::local(std::env::temp_dir()).unwrap();
        let spec = JobSpec::Create {
            parent: dir,
            name: "x".into(),
            kind: CreateKind::Dir,
        };
        let id = JobId(7);
        let report = JobReport::new(id, &spec);
        assert_eq!(
            (report.id, report.kind, report.outcome),
            (id, JobKind::Create, Outcome::Completed)
        );
        assert_eq!(report.spec, spec);
        assert_eq!(
            (report.planned, report.done, report.skipped),
            (Totals::default(), Totals::default(), 0)
        );
        assert_eq!(report.failures, Vec::new());
        assert_eq!(report.warnings, Vec::new());
        assert_eq!(report.issues, Vec::new());
        assert_eq!(report.outputs, Vec::<VPath>::new());
        assert!(!report.copied_instead_of_moved);
        assert_eq!(report.undo, None);
        assert_eq!(report.elapsed, Duration::ZERO);
        assert!(report.started >= before);
    }

    fn path(name: &str) -> VPath {
        VPath::local(std::env::temp_dir())
            .unwrap()
            .join(name)
            .unwrap()
    }

    fn failed(stage: Stage, source: Option<&str>, target: Option<&str>) -> ItemFailure {
        ItemFailure::new(
            stage,
            source.map(path).as_ref(),
            target.map(path).as_ref(),
            &Error::Unsupported("no".into()),
        )
    }

    fn transfer_options() -> TransferOptions {
        TransferOptions {
            conflict: ConflictPolicy::AutoRename,
            errors: ErrorPolicy::Abort,
            symlinks: SymlinkMode::Follow,
            verify: Verify::Sha256,
            compose: true,
        }
    }

    fn report_of(spec: &JobSpec) -> JobReport {
        JobReport::new(JobId(0x2a), spec)
    }

    fn move_report() -> JobReport {
        report_of(&JobSpec::Transfer(TransferSpec {
            mode: TransferMode::Move,
            items: Vec::new(),
            options: transfer_options(),
            retried: false,
            to_open: false,
            resumes: None,
        }))
    }

    fn delete_report(method: DeleteMethod, errors: ErrorPolicy) -> JobReport {
        report_of(&JobSpec::Delete(DeleteSpec {
            paths: vec![path("p1"), path("p2"), path("p3")],
            method,
            errors,
            retried: false,
        }))
    }

    fn log_of(report: &JobReport) -> String {
        let mut out = Vec::new();
        report.write_log(&mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn names_are_the_words_of_the_log() {
        let kinds = [
            (JobKind::Copy, "copy"),
            (JobKind::Move, "move"),
            (JobKind::Delete, "delete"),
            (JobKind::Rename, "rename"),
            (JobKind::Create, "create"),
            (JobKind::Link, "link"),
            (JobKind::Undo, "undo"),
        ];
        for (kind, name) in kinds {
            assert_eq!(kind.name(), name);
        }
        let outcomes = [
            (Outcome::Completed, "completed"),
            (Outcome::CompletedWithErrors, "completed_with_errors"),
            (Outcome::Cancelled, "cancelled"),
            (Outcome::Aborted, "aborted"),
        ];
        for (outcome, name) in outcomes {
            assert_eq!(outcome.name(), name);
        }
        let stages = [
            (Stage::Plan, "plan"),
            (Stage::Preflight, "preflight"),
            (Stage::Conflict, "conflict"),
            (Stage::Read, "read"),
            (Stage::Write, "write"),
            (Stage::Verify, "verify"),
            (Stage::Commit, "commit"),
            (Stage::Metadata, "metadata"),
            (Stage::DeleteSource, "delete_source"),
            (Stage::Delete, "delete"),
            (Stage::Rename, "rename"),
            (Stage::Create, "create"),
            (Stage::Undo, "undo"),
            (Stage::Internal, "internal"),
        ];
        for (stage, name) in stages {
            assert_eq!(stage.name(), name);
        }
    }

    #[test]
    fn reasons_have_the_words_of_the_log() {
        let reasons = [
            (FailureReason::IntoItself, "into_itself"),
            (FailureReason::ChangedWhileMoved, "changed_while_moved"),
            (FailureReason::OtherVolume, "other_volume"),
            (FailureReason::ArchiveInItself, "archive_in_itself"),
            (FailureReason::UnseenThere, "unseen_there"),
            (FailureReason::ArchiveReadOnly, "archive_read_only"),
            (FailureReason::TrashRefused, "trash_refused"),
            (FailureReason::LeftAside, "left_aside"),
            (FailureReason::TempLeftBehind, "temp_left_behind"),
            (FailureReason::CopyKept(CopyFound::SAME), "copy_kept"),
            (FailureReason::CopyPartlyDeleted, "copy_partly_deleted"),
            (
                FailureReason::ChangedSinceReplaced,
                "changed_since_replaced",
            ),
            (FailureReason::OnlyInTrash, "only_in_trash"),
            (FailureReason::NoMoreNames, "no_more_names"),
            (
                FailureReason::Issue(IssueKind::ReservedName),
                "reserved_name",
            ),
            (
                FailureReason::Issue(IssueKind::CaseCollision { other: "A".into() }),
                "case_collision",
            ),
        ];
        for (reason, name) in reasons {
            assert_eq!(reason.name(), name, "{reason:?}");
        }
    }

    #[test]
    fn the_average_speed_neither_divides_by_zero_nor_overflows() {
        let mut report = move_report();
        report.done.bytes = 5;
        // No time at all counts as one millisecond.
        assert_eq!(report.average_speed(), 5_000);
        report.elapsed = Duration::from_millis(2_500);
        assert_eq!(report.average_speed(), 2);
        // Less than a millisecond is no time at all.
        report.elapsed = Duration::from_micros(900);
        assert_eq!(report.average_speed(), 5_000);
        report.done.bytes = u64::MAX;
        report.elapsed = Duration::from_millis(1);
        assert_eq!(report.average_speed(), u64::MAX);
        // A span that does not fit 64 bits of milliseconds.
        report.done.bytes = 5;
        report.elapsed = Duration::MAX;
        assert_eq!(report.average_speed(), 0);
    }

    #[test]
    fn a_transfer_retry_holds_the_items_that_failed_before_they_were_in_place() {
        let mut report = move_report();
        report.failures = vec![
            failed(Stage::Plan, Some("a"), Some("A")),
            // The copy is in place already.
            failed(Stage::DeleteSource, Some("b"), Some("B")),
            failed(Stage::Metadata, Some("c"), Some("C")),
            // Without both a source and a target there is nothing to retry.
            failed(Stage::Read, Some("d"), None),
            failed(Stage::Commit, None, Some("E")),
            failed(Stage::Internal, None, None),
            // The same item again.
            failed(Stage::Write, Some("a"), Some("A")),
            failed(Stage::Conflict, Some("f"), Some("F")),
            failed(Stage::Preflight, Some("g"), Some("G")),
            failed(Stage::Commit, Some("h"), Some("H")),
            failed(Stage::Read, Some("i"), Some("I")),
            failed(Stage::Write, Some("j"), Some("J")),
            failed(Stage::Undo, Some("k"), Some("K")),
        ];
        report.warnings = vec![failed(Stage::Write, Some("w"), Some("W"))];
        let Some(JobSpec::Transfer(retry)) = report.retry_spec() else {
            panic!("{:?}", report.retry_spec())
        };
        assert_eq!(
            (retry.mode, retry.options, retry.retried),
            (TransferMode::Move, transfer_options(), true)
        );
        let pairs: Vec<(VPath, VPath)> = retry
            .items
            .into_iter()
            .map(|item| (item.source, item.target))
            .collect();
        let expected: Vec<(VPath, VPath)> = [
            ("a", "A"),
            ("f", "F"),
            ("g", "G"),
            ("h", "H"),
            ("i", "I"),
            ("j", "J"),
        ]
        .map(|(source, target)| (path(source), path(target)))
        .into();
        assert_eq!(pairs, expected);
    }

    #[test]
    fn a_transfer_whose_failures_cannot_be_retried_has_nothing_to_retry() {
        let mut report = move_report();
        assert_eq!(report.retry_spec(), None);
        report.failures = vec![
            failed(Stage::DeleteSource, Some("b"), Some("B")),
            failed(Stage::Internal, None, None),
        ];
        report.warnings = vec![failed(Stage::Write, Some("w"), Some("W"))];
        assert_eq!(report.retry_spec(), None);
    }

    #[test]
    fn a_delete_retry_keeps_the_method_and_the_policy() {
        for (method, errors) in [
            (DeleteMethod::Trash, ErrorPolicy::Ask),
            (DeleteMethod::Permanent, ErrorPolicy::Abort),
        ] {
            let mut report = delete_report(method, errors);
            assert_eq!(report.retry_spec(), None);
            report.failures = vec![
                failed(Stage::Delete, Some("p3"), None),
                failed(Stage::Internal, None, None),
                failed(Stage::Plan, Some("p1"), None),
                failed(Stage::Delete, Some("p3"), None),
            ];
            report.warnings = vec![failed(Stage::Delete, Some("p2"), None)];
            assert_eq!(
                report.retry_spec(),
                Some(JobSpec::Delete(DeleteSpec {
                    paths: vec![path("p3"), path("p1")],
                    method,
                    errors,
                    retried: true,
                }))
            );
        }
    }

    #[test]
    fn a_rename_a_create_and_an_undo_are_retried_as_they_were_asked() {
        let specs = [
            JobSpec::Rename {
                from: path("a"),
                to: path("b"),
            },
            JobSpec::Create {
                parent: path("a"),
                name: "x".into(),
                kind: CreateKind::File,
            },
            JobSpec::Undo(UndoRecord::Renamed {
                from: path("a"),
                to: path("b"),
            }),
        ];
        for spec in specs {
            let mut report = report_of(&spec);
            assert_eq!(report.retry_spec(), None);
            report.warnings = vec![failed(Stage::Rename, Some("a"), Some("b"))];
            assert_eq!(report.retry_spec(), None);
            report.failures = vec![failed(Stage::Rename, None, None)];
            assert_eq!(report.retry_spec(), Some(spec));
        }
    }

    #[test]
    fn the_log_has_a_record_for_everything_the_report_holds() {
        let mut report = move_report();
        report.outcome = Outcome::CompletedWithErrors;
        report.planned = Totals {
            files: 4,
            dirs: 2,
            bytes: 9_000,
        };
        report.done = Totals {
            files: 3,
            dirs: 1,
            bytes: 3_000,
        };
        report.skipped = 5;
        report.elapsed = Duration::from_millis(1_500);
        report.issues = vec![
            Issue {
                target: path("t1"),
                kind: IssueKind::InvalidCharacter('?'),
            },
            Issue {
                target: path("t2"),
                kind: IssueKind::NotEnoughSpace {
                    needed: 9,
                    available: 4,
                },
            },
        ];
        let mut refused = failed(Stage::Commit, Some("a"), Some("b"));
        refused.reason = Some(FailureReason::OntoItself);
        let mut too_long = failed(Stage::Preflight, Some("d"), Some("e"));
        too_long.reason = Some(FailureReason::Issue(IssueKind::NameTooLong {
            len: 9,
            max: 8,
        }));
        report.failures = vec![refused, failed(Stage::Internal, None, None), too_long];
        report.warnings = vec![failed(Stage::Metadata, Some("c"), None)];
        let shown = |name: &str| path(name).to_string();
        let expected = format!(
            "job 000000000000002a move completed_with_errors\n\
             planned files=4 dirs=2 bytes=9000\n\
             done files=3 dirs=1 bytes=3000 skipped=5 failed=3 warnings=1\n\
             elapsed_ms=1500 average_bps=2000\n\
             issue target={t1} name contains '?', which the target file system does not allow\n\
             issue target={t2} needs 9 bytes; 4 available\n\
             failure stage=commit kind=Unsupported source={a} target={b} message=not supported: no \
             reason=onto_itself\n\
             failure stage=internal kind=Unsupported source=- target=- message=not supported: no \
             reason=-\n\
             failure stage=preflight kind=Unsupported source={d} target={e} \
             message=not supported: no reason=name_too_long\n\
             warning stage=metadata kind=Unsupported source={c} target=- message=not supported: no \
             reason=-\n",
            t1 = shown("t1"),
            t2 = shown("t2"),
            a = shown("a"),
            b = shown("b"),
            c = shown("c"),
            d = shown("d"),
            e = shown("e"),
        );
        assert_eq!(log_of(&report), expected);
        assert_eq!(
            report.issues[0].log_line(),
            expected.lines().nth(4).unwrap()
        );
    }

    #[test]
    fn control_characters_are_escaped_in_every_field_of_a_record() {
        let (raw, escaped) = unicode_escapes();
        let mut report = move_report();
        report.issues = vec![
            Issue {
                target: path("t"),
                kind: IssueKind::InvalidCharacter('\n'),
            },
            Issue {
                target: path("u"),
                kind: IssueKind::CaseCollision {
                    other: format!("a\tb\r\nc{raw}").into(),
                },
            },
            Issue {
                target: path("v"),
                kind: IssueKind::InvalidCharacter('\u{202e}'),
            },
        ];
        let error = Error::Unsupported(format!("first\nfailure: x\r\nforged line\u{7f}{raw}"));
        report.failures = vec![ItemFailure::new(Stage::Write, None, None, &error)];
        report.warnings = vec![ItemFailure::new(Stage::Metadata, None, None, &error)];
        let log = log_of(&report);
        assert_eq!(log.matches('\n').count(), 9, "{log:?}");
        assert!(
            log.chars()
                .all(|c| c == '\n' || !(c.is_control() || raw.contains(c))),
            "{log:?}"
        );
        let lines: Vec<&str> = log.lines().collect();
        assert!(
            lines[4].ends_with("name contains '\\n', which the target file system does not allow"),
            "{}",
            lines[4]
        );
        let collision = format!("name differs only in case from a\\tb\\r\\nc{escaped}");
        assert!(lines[5].ends_with(&collision), "{}", lines[5]);
        assert!(
            lines[6].ends_with(
                "name contains '\\u{202e}', which the target file system does not allow"
            ),
            "{}",
            lines[6]
        );
        let message = format!(
            "message=not supported: first\\nfailure: x\\r\\nforged line\\u{{7f}}{escaped} reason=-"
        );
        let message = message.as_str();
        assert!(
            lines[7].starts_with("failure stage=write ") && lines[7].ends_with(message),
            "{}",
            lines[7]
        );
        assert!(
            lines[8].starts_with("warning stage=metadata ") && lines[8].ends_with(message),
            "{}",
            lines[8]
        );
    }

    #[cfg(unix)]
    #[test]
    fn control_characters_in_a_path_are_escaped_too() {
        use std::os::unix::ffi::OsStrExt;

        let (raw, escaped) = unicode_escapes();
        let mut bytes = b"a\nb\tc".to_vec();
        bytes.extend_from_slice(raw.as_bytes());
        let name = std::ffi::OsStr::from_bytes(&bytes);
        let odd = VPath::local(std::env::temp_dir().join(name)).unwrap();
        let mut report = move_report();
        report.issues = vec![Issue {
            target: odd.clone(),
            kind: IssueKind::ReservedName,
        }];
        let error = Error::Unsupported("x".into());
        report.failures = vec![ItemFailure::new(
            Stage::Read,
            Some(&odd),
            Some(&odd),
            &error,
        )];
        let log = log_of(&report);
        assert_eq!(log.matches('\n').count(), 6, "{log:?}");
        let base = VPath::local(std::env::temp_dir()).unwrap();
        let shown = format!("{base}/a\\nb\\tc{escaped}");
        let lines: Vec<&str> = log.lines().collect();
        assert_eq!(
            lines[4],
            format!("issue target={shown} name is reserved on Windows")
        );
        assert!(
            lines[5].contains(&format!("source={shown} target={shown} ")),
            "{}",
            lines[5]
        );
    }

    #[test]
    fn one_line_escapes_what_could_split_or_spoof_a_line_and_nothing_else() {
        // Characters next to the escaped ones stay as they are, an emoji's joiner included.
        let plain = "tab\u{2003}and 한글 'quoted' back\\slash \u{2027}\u{202f}\u{2065}\u{206a}\
                     \u{200b}\u{200d}\u{2030} 👨\u{200d}👩\u{200d}👧 \u{a0}\u{ad}é \
                     \u{61b}\u{61d} عربي";
        assert!(matches!(one_line(plain), Cow::Borrowed(_)));
        assert_eq!(one_line(plain), plain);
        assert_eq!(
            one_line("a\nb\tc\rd\0e\u{7f}f\u{85}g\u{9f}h\u{1b}"),
            "a\\nb\\tc\\rd\\0e\\u{7f}f\\u{85}g\\u{9f}h\\u{1b}"
        );
        let (raw, escaped) = unicode_escapes();
        assert_eq!(one_line(&raw), escaped);
        assert_eq!(one_line(&format!("x{raw}y")), format!("x{escaped}y"));
        assert!(matches!(one_line(&raw), Cow::Owned(_)));
    }

    /// The characters beyond the controls that `one_line` escapes, as text, and the text it
    /// writes for them.
    fn unicode_escapes() -> (String, String) {
        const TABLE: [(char, &str); 14] = [
            ('\u{2028}', "\\u{2028}"),
            ('\u{2029}', "\\u{2029}"),
            ('\u{061c}', "\\u{61c}"),
            ('\u{200e}', "\\u{200e}"),
            ('\u{200f}', "\\u{200f}"),
            ('\u{202a}', "\\u{202a}"),
            ('\u{202b}', "\\u{202b}"),
            ('\u{202c}', "\\u{202c}"),
            ('\u{202d}', "\\u{202d}"),
            ('\u{202e}', "\\u{202e}"),
            ('\u{2066}', "\\u{2066}"),
            ('\u{2067}', "\\u{2067}"),
            ('\u{2068}', "\\u{2068}"),
            ('\u{2069}', "\\u{2069}"),
        ];
        let raw = TABLE.iter().map(|&(c, _)| c).collect();
        let escaped = TABLE.iter().map(|&(_, escape)| escape).collect();
        (raw, escaped)
    }

    #[test]
    fn a_log_that_cannot_be_written_is_an_error() {
        struct Full;
        impl Write for Full {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::Error::from(io::ErrorKind::StorageFull))
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let error = move_report().write_log(&mut Full).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::StorageFull);
    }
}
