//! What a job is asked to do: the data the UI hands to the engine, before any file is touched.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::PathBuf;
use std::time::SystemTime;

use rf_core::{Error, Result, VPath};
use rf_platform::{LinkKind, TrashItem};
use rf_sync::Work;
use rf_vfs::convert::What;
use rf_vfs::{Lock, NameFolding, PackHow, fold_name};
use serde::{Deserialize, Serialize};

use crate::id::JobId;
use crate::undo::{CreatedItem, UndoRecord};

/// Whether a transfer keeps the source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TransferMode {
    Copy,
    Move,
}

/// What to do when the target name already exists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ConflictPolicy {
    /// Stop on the first conflict and ask.
    #[default]
    Ask,
    Overwrite,
    Skip,
    /// Overwrite only when the source is newer than the target (with a tolerance for
    /// coarse file system clocks).
    OverwriteIfNewer,
    OverwriteIfSizeDiffers,
    /// Keep both: the new item gets a numbered name.
    AutoRename,
}

impl ConflictPolicy {
    /// Whether it may replace the item at the target.
    pub fn overwrites(self) -> bool {
        match self {
            ConflictPolicy::Overwrite
            | ConflictPolicy::OverwriteIfNewer
            | ConflictPolicy::OverwriteIfSizeDiffers => true,
            ConflictPolicy::Ask | ConflictPolicy::Skip | ConflictPolicy::AutoRename => false,
        }
    }
}

/// What to do when one item fails.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ErrorPolicy {
    /// Report the failure and carry on with the other items.
    #[default]
    Continue,
    /// Stop at the failure and ask.
    Ask,
    Abort,
}

/// How a copy treats symbolic links.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SymlinkMode {
    /// Recreate the link itself.
    #[default]
    CopyLink,
    /// Copy what the link points at.
    Follow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DeleteMethod {
    Trash,
    Permanent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CreateKind {
    Dir,
    File,
}

/// Whether, and by what hash, each file a transfer copies is read back and compared with what was
/// read of its source before it gets its name (XFER-08). A move within a volume copies nothing and
/// checks nothing, and neither does what goes into an archive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Verify {
    #[default]
    No,
    /// The fastest: tells any accident, but not a forgery.
    Xxh3,
    Blake3,
    Sha256,
}

impl Verify {
    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "the shape serde asks for"
    )]
    fn is_no(&self) -> bool {
        *self == Verify::No
    }
}

/// The policies a transfer runs under. The default asks about conflicts, carries on after
/// errors and copies links as links.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TransferOptions {
    pub conflict: ConflictPolicy,
    pub errors: ErrorPolicy,
    pub symlinks: SymlinkMode,
    /// `Verify::No` is not written, so a spec from before this was kept reads as one.
    #[serde(default, skip_serializing_if = "Verify::is_no")]
    pub verify: Verify,
    /// Whether the split letters of a name ([`rf_vfs::composed`]) are joined in the name its copy
    /// gets on a file system that Windows uses, where most programs show them one by one. A move
    /// within one volume renames, and keeps every name as it is; so does a copy put next to the
    /// item it is made of. `false` is not written, so a spec from before this was kept reads as
    /// one.
    #[serde(default, skip_serializing_if = "is_false")]
    pub compose: bool,
}

/// One source and the final path it ends up at.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TransferItem {
    pub source: VPath,
    /// The final path, name included, so a retry or an undo can give each item its own
    /// target.
    pub target: VPath,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferSpec {
    pub mode: TransferMode,
    pub items: Vec<TransferItem>,
    pub options: TransferOptions,
    /// Whether this transfer is the retry of the failures of another (`retry_spec` sets it). An
    /// item of a retry may be one that lay below a source of that job: a folder there that is
    /// the mount point of another volume may have failed before its volume was looked at (it
    /// could not be examined, say, while its volume had dropped). Asked for by itself, nothing
    /// would compare it with the folder it is in, and a move would take that whole volume to
    /// the target. So a retried move first looks at the folder each source is in, and checks
    /// the source against it as its walk checks an item below a source: a folder on another
    /// volume fails as `OtherVolume` again and is not moved, and a source whose folder cannot
    /// be examined fails and stays. A source whose folder is a link to a folder (a folder opened
    /// through a link or a junction) is checked against nothing, as in any other move: a walk
    /// never enters a link, so the user picked that source. A copy takes nothing away and copies
    /// as any other. `false`, and not written, for every other transfer, so a spec written before
    /// this was kept reads as one.
    #[serde(default, skip_serializing_if = "is_false")]
    pub retried: bool,
    /// Whether the copy is made for an app to open ([`TransferSpec::copy_to_open`]): what is
    /// copied is no result the user asked for, and goes into a folder that whoever submits this
    /// deletes. Such a copy leaves no record to undo, is not journaled, so a crash leaves no job
    /// to run again, and runs in a lane of its own ([`LaneId::OPENING`](crate::LaneId::OPENING)):
    /// a file opens while a long copy goes on. `false`, and not written, for every other
    /// transfer.
    #[serde(default, skip_serializing_if = "is_false")]
    pub to_open: bool,
    /// What is known of the runs of this transfer that were cut off before it
    /// (`JobEngine::resubmit_recovered` sets it): it passes over what they did and goes on with the
    /// file they were in the middle of (XFER-10). `None`, and not written, for every other transfer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumes: Option<Box<Resumes>>,
}

/// What the runs of a transfer left that were cut off, by the app's end or a crash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resumes {
    /// When the first of them was asked for: what is older they did not make.
    pub since: SystemTime,
    /// The numbered names they chose, each with the source it was for. What is at one is not
    /// always there: the run may have ended before it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub named: Vec<TransferItem>,
    /// The large files they were in the middle of.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub partials: Vec<Partial>,
    /// The volumes they worked on. The transfer waits until all of them are there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub places: Vec<KnownVolume>,
    /// The folders they made temporary files in that could not be looked through since: what is left
    /// of those files goes first, or after the job where nobody can look until then.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unswept: Vec<Unswept>,
}

/// Items of one folder whose letters are joined, by the names they had.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderNames {
    /// Where the folder was then.
    pub folder: VPath,
    pub names: Vec<String>,
}

/// A new name for an item, in the folder it is in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewName {
    pub path: VPath,
    pub name: String,
}

/// Items of one folder whose new names go round: each gets the name of the next, and the last gets that of
/// the first. While they get them the first is under a name of the app's, and the journal says where.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ring {
    /// The folder, as the job calls it.
    pub folder: VPath,
    /// Where the folder was then.
    pub at: VPath,
    /// The old and the new name of each.
    pub names: Vec<(String, String)>,
    /// What the first is called meanwhile.
    pub aside: String,
    /// Whether they are to get their new names, all of the job having stepped aside that were to; else
    /// they are to have their old ones.
    pub forth: bool,
}

/// A volume a job works on, as the journal notes it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct KnownVolume {
    /// Its top folder.
    pub root: VPath,
    /// What tells it from any other volume that may come to be there ([`Mount::id`](rf_vfs::Mount)).
    pub id: String,
}

/// Folders in which a job that was cut off may have left temporary files.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unswept {
    /// The job, whose number the names of its temporary files have.
    pub job: JobId,
    pub folders: Vec<VPath>,
}

/// How far the copy of a large file got, as the journal notes it: a later run goes on from there
/// when the source is still what it was and the temporary file still holds what is noted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Partial {
    /// The file that is copied, and the size and the time it had.
    pub source: VPath,
    pub size: u64,
    pub modified: SystemTime,
    /// The temporary file it is copied into.
    pub temp: VPath,
    /// How many bytes of it are noted, and their XXH3-64.
    pub end: u64,
    pub xxh3: u64,
}

/// Whether `value` is `false`: a flag that is not written then, so that a spec without it is
/// written as before the flag was kept.
#[allow(
    clippy::trivially_copy_pass_by_ref,
    reason = "the signature serde's `skip_serializing_if` calls"
)]
fn is_false(value: &bool) -> bool {
    !*value
}

impl TransferSpec {
    /// Whether it unpacks: it copies nothing but items of archives, and none of them into an archive.
    pub fn unpacks(&self) -> bool {
        self.mode == TransferMode::Copy
            && !self.items.is_empty()
            && self
                .items
                .iter()
                .all(|item| item.source.holder().is_some() && item.target.holder().is_none())
    }

    /// A transfer of `sources` into the folder `dest_dir`, each keeping its own name.
    ///
    /// Fails with `Unsupported` for a source without a name (a volume root), and with the
    /// join error when a name cannot be appended to `dest_dir` (a name that is not UTF-8, from
    /// a Unix disk, into a remote folder).
    pub fn into_dir(
        mode: TransferMode,
        sources: &[VPath],
        dest_dir: &VPath,
        options: TransferOptions,
    ) -> Result<Self> {
        let mut items = Vec::with_capacity(sources.len());
        for source in sources {
            let name = source.file_name().ok_or_else(|| {
                Error::Unsupported(format!("cannot transfer a volume root: {source}"))
            })?;
            items.push(TransferItem {
                source: source.clone(),
                target: dest_dir.join(name)?,
            });
        }
        Ok(Self {
            mode,
            items,
            options,
            retried: false,
            to_open: false,
            resumes: None,
        })
    }

    /// The copies `items`, each under the name its target has. A source may be the inside of an
    /// archive (`VPath::archive`), which has no name: all of it goes into a folder.
    pub fn copies(items: Vec<TransferItem>, options: TransferOptions) -> Self {
        Self {
            mode: TransferMode::Copy,
            items,
            options,
            retried: false,
            to_open: false,
            resumes: None,
        }
    }

    /// The copy of `file` into the folder `folder`, which holds nothing, for an app to open: an app
    /// opens files of the disk alone, and `file` may be in an archive. A link gives the file it
    /// leads to.
    ///
    /// Fails as [`TransferSpec::into_dir`] does.
    pub fn copy_to_open(file: &VPath, folder: &VPath) -> Result<Self> {
        let options = TransferOptions {
            symlinks: SymlinkMode::Follow,
            ..TransferOptions::default()
        };
        let sources = std::slice::from_ref(file);
        Ok(Self {
            to_open: true,
            ..Self::into_dir(TransferMode::Copy, sources, folder, options)?
        })
    }

    /// Whether two of the items go to one name, as items of several folders can
    /// (`a/report.txt` and `b/report.txt`, chosen in a list of what is below a folder). Names
    /// that some file system takes for one are one here, whatever the target is on.
    pub(crate) fn repeats_a_name(&self) -> bool {
        let mut seen = HashSet::with_capacity(self.items.len());
        self.items.iter().any(|item| {
            let name = item
                .target
                .file_name()
                .map(|name| fold_name(name, NameFolding::CaseAndForm));
            !seen.insert((item.target.parent(), name))
        })
    }

    /// The options of a job that does part of this one again. This one may have put one item at
    /// a name that another goes to, and the new job cannot tell it from an item that was there
    /// before: where the policy would overwrite it, the new job asks.
    pub(crate) fn options_again(&self) -> TransferOptions {
        let mut options = self.options;
        if options.conflict.overwrites() && self.repeats_a_name() {
            options.conflict = ConflictPolicy::Ask;
        }
        options
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteSpec {
    pub paths: Vec<VPath>,
    pub method: DeleteMethod,
    pub errors: ErrorPolicy,
    /// Whether this delete is the retry of the failures of another (`retry_spec` sets it). A
    /// path of a retry may be one that lay below a path of that job: a folder there that is the
    /// mount point of another volume may have failed before its volume was looked at (it could
    /// not be examined, say, while its volume had dropped). Asked for by itself, nothing would
    /// compare it with the folder it is in, and a delete for good would empty that volume. So a
    /// retried delete first looks at the folder each path is in, and checks the path against
    /// it as its walk checks an item below a path: a folder on another volume fails as
    /// `OtherVolume` again and is neither entered nor sent to the trash, and a path whose folder
    /// cannot be examined fails and stays. A path whose folder is a link to a folder (a folder
    /// opened through a link or a junction) is checked against nothing, as in any other delete:
    /// a walk never enters a link, so the user picked that path. `false`, and not written, for
    /// every other delete, so a spec written before this was kept reads as one.
    #[serde(default, skip_serializing_if = "is_false")]
    pub retried: bool,
}

/// One copy a [`DeleteCopiesSpec`] deletes: the item as its copy job left it (an item of the
/// job's `UndoRecord::Copied`), and the item it was copied from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CopyOf {
    pub made: CreatedItem,
    pub original: VPath,
}

/// A delete for good of copies that one copy job made: how the user has the copies that the
/// undo of that copy could not send to the trash deleted (OPS-12), since an undo never deletes
/// for good itself. Right before it deletes a copy, the job looks at it and at its original
/// (`copies::check_copy`): a copy goes only while it is as its copy job left it and its
/// original still holds everything it holds. Any other copy stays, and fails as `Stage::Delete`
/// with the reason `CopyKept`; one that is gone is skipped. While the copy is deleted, each
/// item is held to that look again as its step comes: the copy's items by their times, and,
/// once the job has been paused since the look, each item's original by comparing them anew.
/// An item found changed stays with the folders above it. It runs under
/// `ErrorPolicy::Continue` and keeps no undo record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteCopiesSpec {
    pub copies: Vec<CopyOf>,
    /// When the copy job ended (the `at` of its `UndoRecord::Copied`): a copied folder is as
    /// that job left it only while nothing in it is newer. Without it, no copied folder goes.
    pub at: Option<SystemTime>,
    /// Whether a run of this delete may have gone before and deleted part of the copies: a retry
    /// of one (`JobReport::retry_spec`), or a recovered one that a crash cut off after it had
    /// started (`JobEngine::resubmit_recovered`). A copied folder it finds changed is then said
    /// to be partly deleted already (the reason `CopyPartlyDeleted`) rather than changed by
    /// someone else; it stays either way. `false` in a spec written before this was kept.
    #[serde(default)]
    pub resumed: bool,
}

/// Making an archive of `sources` in the file `target`. The items keep their names, at the root of
/// the archive. The report's undo record is that of a copy, whose copy the archive is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackSpec {
    pub sources: Vec<VPath>,
    /// The archive, its ending included.
    pub target: VPath,
    pub how: PackHow,
    /// How large each file is at most, for an archive in several: `a.zip.001` and on. One that
    /// fits into a single file is called as `target` says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub piece: Option<u64>,
    pub conflict: ConflictPolicy,
    pub errors: ErrorPolicy,
}

/// Making files of another kind out of `sources` (CONV). What is made of one goes beside it, under the
/// name the converter gives it or, where that is taken, the first free numbered one. The sources stay as
/// they are, and nothing is ever replaced. The report's undo record is that of a copy, whose copies are
/// what was made.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConvertSpec {
    pub sources: Vec<VPath>,
    pub what: What,
    /// Whether one file is made of all of them. It goes beside the first, and is not made when one of
    /// them cannot be read.
    pub together: bool,
    /// What the name of a new file has after that of its source (the first, when it is made of all of
    /// them): `_locked` makes `a_locked.pdf` of `a.pdf`. Empty: it is called as its maker says.
    pub tail: String,
    /// What the new files are locked with ([`What::Locked`]): a source that is locked already stays as
    /// it is then, and fails. For anything else a locked source is asked about
    /// ([`Resolver::password`](crate::Resolver::password)).
    pub lock: Lock,
    pub errors: ErrorPolicy,
}

/// Making the folders `left` and `right` alike (SYNC-03, SYNC-04) as a plan of their comparison says.
/// Nobody is asked about what is at the place of a copy: it gives way only while it is what the
/// comparison saw, and only that is deleted. What has changed since stays as it is and fails with
/// `ChangedSinceCompared`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncSpec {
    pub left: VPath,
    pub right: VPath,
    pub work: Work,
    /// Of the left folder and of the right one: whether what gives way there and what is deleted goes to
    /// the trash, and stays where that refuses it. Otherwise it is gone for good.
    pub trash: [bool; 2],
    pub errors: ErrorPolicy,
    pub verify: Verify,
}

impl SyncSpec {
    /// Whether what gives way or is deleted at `path`, which is in one of the two folders, goes to the
    /// trash.
    pub fn trashes(&self, path: &VPath) -> bool {
        self.trash[usize::from(!path.starts_with(&self.left))]
    }
}

/// What becomes of a file that gives way to one alike.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DedupeAct {
    /// It goes to the trash.
    Trash,
    /// It goes to the trash, and its name becomes another one of the file that stays (a hard link).
    Link,
}

/// Files alike: `keep` stays, and `go` give way to it. Each is as it was found.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Alike {
    pub keep: CreatedItem,
    pub go: Vec<CreatedItem>,
}

/// Leaving one of the files alike (DUP-03). A file gives way only while it is what was found, and only
/// while the one that stays is too: whatever changed since stays as it is and fails with
/// `ChangedSinceFound` or `NoneWouldBeLeft`. Nothing goes for good.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DedupeSpec {
    pub alike: Vec<Alike>,
    pub act: DedupeAct,
    pub errors: ErrorPolicy,
    /// Whether a run before this one was cut off (`JobSpec::resumed`) or failed at these files: it may
    /// have sent one to the trash and not given its name the link yet. A name without a file gets the
    /// link then, and is passed over otherwise.
    #[serde(default, skip_serializing_if = "is_false")]
    pub resumed: bool,
}

/// A request to the engine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum JobSpec {
    Transfer(TransferSpec),
    Delete(DeleteSpec),
    /// Deletes for good the copies of a copy job that are still as it left them (see
    /// [`DeleteCopiesSpec`]). Its kind is [`JobKind::Delete`].
    DeleteCopies(DeleteCopiesSpec),
    Rename {
        from: VPath,
        to: VPath,
    },
    /// Joins the split letters of the names of `items` (I18N-04, [`composed`](rf_vfs::composed)) and,
    /// with `inside`, of everything in the folders among them. Nothing is ever replaced: an item whose
    /// joined name is taken keeps its own and fails with `AlreadyExists`. Its kind is
    /// [`JobKind::Rename`], and the report's undo record is [`UndoRecord::RenamedMany`].
    ComposeNames {
        items: Vec<VPath>,
        inside: bool,
        /// The names that runs of this job were giving when they were cut off
        /// (`JobEngine::resubmit_recovered` sets it): the undo of this one is of those they gave too.
        /// Empty, and not written, for every other job.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        given: Vec<FolderNames>,
    },
    /// Gives each of `items` its new name (REN-05), one that another of them has too. Nothing is ever
    /// replaced: an item whose name is taken by one that keeps it fails with `AlreadyExists`. Items may be
    /// in folders among the others. Its kind is [`JobKind::Rename`], and the report's undo record is
    /// [`UndoRecord::RenamedMany`].
    RenameMany {
        items: Vec<NewName>,
        /// The rings of the runs of this job that were cut off (`JobEngine::resubmit_recovered` sets it):
        /// the job does what they left, and its undo is of what they did too. `None`, and not written, for
        /// every other job.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<Vec<Ring>>,
    },
    Create {
        parent: VPath,
        name: OsString,
        kind: CreateKind,
    },
    /// Makes an empty folder in `parent` for each of `names` (EDU-02). A name that is taken, by a folder
    /// or by anything else, is passed over: what is there stays as it is, and no numbered name comes
    /// beside it. So a run after one that was cut off makes what is missing. A name that cannot be one
    /// fails alone. Its kind is [`JobKind::Create`], and the report's undo record is
    /// [`UndoRecord::FoldersMade`], of those this run made.
    MakeFolders {
        parent: VPath,
        names: Vec<OsString>,
    },
    /// Makes links (OPS-08): for each `(target, at, kind)` a link of `kind` to `target`, called
    /// as `at` says, and under the first free numbered name when that is taken (`a - 바로 가기
    /// (2).lnk`). The targets are never touched, and a target that is not there still gets its
    /// link, with a warning. The report's undo record is [`UndoRecord::LinksMade`].
    MakeLink {
        links: Vec<(VPath, VPath, LinkKind)>,
    },
    /// Makes an archive (ARC-03).
    Pack(PackSpec),
    /// Makes files of another kind (CONV).
    Convert(ConvertSpec),
    /// Makes two folders alike (see [`SyncSpec`]). The report's undo record is [`UndoRecord::Synced`].
    Sync(Box<SyncSpec>),
    /// Leaves one of the files alike (see [`DedupeSpec`]). The report's undo record is
    /// [`UndoRecord::Trashed`], and [`UndoRecord::Synced`] for a job that makes hard links.
    Dedupe(Box<DedupeSpec>),
    /// Reverses an earlier job as its record says (OPS-12). The report's undo record reverses
    /// this job in turn, which is how a redo is done.
    Undo(UndoRecord),
    /// Puts items back from the trash (NAV-16): each `(item, to)` from its place in the trash to
    /// `to`, its original place or one the user chose, through the provider of `shell://trash`.
    /// Nothing is ever replaced: a taken `to` is a conflict, which the job's resolver answers
    /// (skip, a numbered name, or cancel; an overwrite is refused with `RestoreNeverReplaces`).
    /// Its kind is [`JobKind::Restore`]. The report's undo record sends what came back to the
    /// trash again ([`UndoRecord::Restored`]).
    RestoreFromTrash {
        #[serde(with = "restore_targets")]
        items: Vec<(TrashItem, PathBuf)>,
    },
    /// Deletes items of the trash for good, each with the trash's record of it. Its kind is
    /// [`JobKind::Delete`], and it leaves no undo record: it cannot be undone, which the window
    /// says in the question it asks first.
    ///
    /// Emptying the trash is this job too, of the items the question before it counted: there is
    /// no job that deletes whatever the trash holds when it runs, which would take what came in
    /// after the question.
    DeleteFromTrash {
        items: Vec<TrashItem>,
    },
}

/// The targets of a [`JobSpec::RestoreFromTrash`], kept as the OS's own strings so that no name
/// is lost (a path that is not UTF-8 cannot be stored as text).
mod restore_targets {
    use std::ffi::OsString;
    use std::path::PathBuf;

    use rf_platform::TrashItem;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[allow(
        clippy::ptr_arg,
        reason = "the signature serde's `with` attribute calls"
    )]
    pub fn serialize<S: Serializer>(
        items: &Vec<(TrashItem, PathBuf)>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let items: Vec<(&TrashItem, &std::ffi::OsStr)> = items
            .iter()
            .map(|(item, to)| (item, to.as_os_str()))
            .collect();
        items.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<(TrashItem, PathBuf)>, D::Error> {
        let items = Vec::<(TrashItem, OsString)>::deserialize(deserializer)?;
        Ok(items
            .into_iter()
            .map(|(item, to)| (item, PathBuf::from(to)))
            .collect())
    }
}

/// The sort of job, for lanes, progress text and undo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum JobKind {
    Copy,
    Move,
    Delete,
    Rename,
    Create,
    /// Making links (`JobSpec::MakeLink`).
    Link,
    /// Making an archive (`JobSpec::Pack`).
    Pack,
    /// Making files of another kind (`JobSpec::Convert`).
    Convert,
    /// Making two folders alike (`JobSpec::Sync`).
    Sync,
    /// Leaving one of the files alike (`JobSpec::Dedupe`).
    Dedupe,
    Undo,
    /// Putting items back from the trash (`JobSpec::RestoreFromTrash`).
    Restore,
}

impl JobKind {
    /// The word the log writes for this kind: `copy`, `move`, `delete`, `rename`, `create`,
    /// `link`, `pack`, `convert`, `sync`, `dedupe`, `undo` or `restore`. It is English whatever language the UI
    /// shows, so logs can be compared.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Copy => "copy",
            Self::Move => "move",
            Self::Delete => "delete",
            Self::Rename => "rename",
            Self::Create => "create",
            Self::Link => "link",
            Self::Pack => "pack",
            Self::Convert => "convert",
            Self::Sync => "sync",
            Self::Dedupe => "dedupe",
            Self::Undo => "undo",
            Self::Restore => "restore",
        }
    }
}

impl JobSpec {
    pub fn kind(&self) -> JobKind {
        match self {
            Self::Transfer(spec) => match spec.mode {
                TransferMode::Copy => JobKind::Copy,
                TransferMode::Move => JobKind::Move,
            },
            Self::Delete(_) | Self::DeleteCopies(_) | Self::DeleteFromTrash { .. } => {
                JobKind::Delete
            }
            Self::Rename { .. } | Self::ComposeNames { .. } | Self::RenameMany { .. } => {
                JobKind::Rename
            }
            Self::Create { .. } | Self::MakeFolders { .. } => JobKind::Create,
            Self::MakeLink { .. } => JobKind::Link,
            Self::Pack(_) => JobKind::Pack,
            Self::Convert(_) => JobKind::Convert,
            Self::Sync(_) => JobKind::Sync,
            Self::Dedupe(_) => JobKind::Dedupe,
            Self::Undo(_) => JobKind::Undo,
            Self::RestoreFromTrash { .. } => JobKind::Restore,
        }
    }

    /// Whether a job of this spec can be undone once it has changed something: every job but
    /// those that delete for good (a permanent delete, a delete of copies, a delete from the
    /// trash), which leave no undo record, and a sync that replaces or deletes for good, whose undo
    /// takes back only the rest. A window asks before it submits one of
    /// those, and its question says that it cannot be undone.
    pub fn undoable(&self) -> bool {
        match self {
            Self::Delete(delete) => delete.method != DeleteMethod::Permanent,
            Self::DeleteCopies(_) | Self::DeleteFromTrash { .. } => false,
            Self::Sync(sync) => {
                let work = &sync.work;
                let mut copies = work.copies.iter();
                copies.all(|copy| copy.over.is_none() || sync.trashes(&copy.to))
                    && work.deletes.iter().all(|it| sync.trashes(&it.path))
            }
            _ => true,
        }
    }

    /// This spec for a run after one that a crash cut off once it had started: a delete of
    /// copies is [`DeleteCopiesSpec::resumed`], one of files alike [`DedupeSpec::resumed`], and a
    /// transfer asks where it would overwrite what
    /// that run may have put there (`TransferSpec::options_again`); any other spec is as it is.
    #[must_use]
    pub fn resumed(self) -> JobSpec {
        match self {
            Self::DeleteCopies(spec) => Self::DeleteCopies(DeleteCopiesSpec {
                resumed: true,
                ..spec
            }),
            Self::Dedupe(spec) => Self::Dedupe(Box::new(DedupeSpec {
                resumed: true,
                ..*spec
            })),
            Self::Transfer(spec) => Self::Transfer(TransferSpec {
                options: spec.options_again(),
                ..spec
            }),
            other => other,
        }
    }

    /// The large files that runs of this job before it were in the middle of ([`Resumes`]).
    pub(crate) fn left(&self) -> Vec<Partial> {
        match self {
            Self::Transfer(spec) => {
                let before = spec.resumes.as_ref();
                before.map_or_else(Vec::new, |before| before.partials.clone())
            }
            _ => Vec::new(),
        }
    }

    /// The folders in which runs of this job before it may have left temporary files ([`Resumes`]).
    pub(crate) fn unswept_left(&self) -> Vec<Unswept> {
        match self {
            Self::Transfer(spec) => {
                let before = spec.resumes.as_ref();
                before.map_or_else(Vec::new, |before| before.unswept.clone())
            }
            _ => Vec::new(),
        }
    }

    /// The rings that runs of this job before it left ([`Ring`]).
    pub(crate) fn rings_left(&self) -> Vec<Ring> {
        match self {
            Self::RenameMany { before, .. } => before.clone().unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    /// Whether the job can run again as this spec says, after a crash cut it off. It cannot when it
    /// was to lock an archive or a file: the journal has no password, and it would be an open one.
    pub fn can_run_again(&self) -> bool {
        match self {
            Self::Pack(spec) => spec.how.lock != Lock::Forgotten,
            Self::Convert(spec) => spec.lock != Lock::Forgotten,
            _ => true,
        }
    }

    /// Whether the job writes a journal. A rename or a create is one atomic step and needs
    /// none; a transfer or a delete works through many items one by one and keeps one, and so
    /// does an undo, which may move, copy or trash as many, and a job that makes several
    /// links or folders, gives many names or joins the letters of many. A link job leaves no temporary
    /// file for recovery to remove; its journal lines let the next start say that it was cut off. Run
    /// again, it numbers the links that were made already, as a copy under `ConflictPolicy::AutoRename`
    /// does; a job that makes folders passes those over that are there. The jobs on the trash keep
    /// none: each item is one rename or one delete, and what a crash cut off is seen in the trash
    /// itself. Nor does a copy made to be opened ([`TransferSpec::to_open`]).
    pub fn journaled(&self) -> bool {
        match self {
            Self::Transfer(spec) => !spec.to_open,
            Self::Delete(_)
            | Self::DeleteCopies(_)
            | Self::MakeLink { .. }
            | Self::MakeFolders { .. }
            | Self::ComposeNames { .. }
            | Self::RenameMany { .. }
            | Self::Pack(_)
            | Self::Convert(_)
            | Self::Sync(_)
            | Self::Dedupe(_)
            | Self::Undo(_) => true,
            _ => false,
        }
    }
}
