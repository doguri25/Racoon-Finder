//! The words the app shows for errors, refusals, jobs, the status bar and the sidebar
//! (I18N-02), in the language of the run: each function asks [`crate::i18n`] for its message
//! (`crates/rf-ui/i18n/<language>/*.ftl`), and the tests, which never choose a language, read
//! them in Korean.
//!
//! The `Display` text of `rf_core::Error` and of the job types is English and for the log; the
//! screens show these words instead. They say what happened to the user's item, not how the
//! engine works.

use std::ffi::OsStr;
use std::fmt::Write as _;
use std::time::{Duration, SystemTime};

use fluent_bundle::FluentValue;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use rf_core::{Cloud, EntryKind, ErrorKind, Missing, Os, RemoteProblem, Tag, VPath};
use rf_jobs::{
    Compared, ConflictPolicy, CopiedBy, CopyFound, CreateKind, DedupeAct, DeleteMethod,
    FailureReason, IssueKind, ItemFailure, JobKind, JobSpec, JobState, MovedItem, Outcome,
    Severity, SyncedBy, TransferMode, UndoRecord,
};
use rf_platform::desktop::AppMenuWords;
use rf_platform::dnd::DropEffect;
use rf_platform::eject::{EjectError, Ejected};
use rf_platform::player::NoPlay;
use rf_platform::shell::App;
use rf_platform::{KnownFolder, LinkKind};
use rf_preview::media::{Media, MediaKind};
use rf_preview::pdf::{NoPage, NoPdf};
use rf_update::{UpdateError, Version};
use rf_vfs::convert::NotMade;
use rf_vfs::{PackFormat, ShellPlace};

mod ai;
mod batch;
mod compare;
mod dups;
mod sizes;
mod stickers;
mod usage;
mod wearing;

pub use ai::*;
pub use batch::*;
pub use compare::*;
pub use dups::*;
pub use sizes::*;
pub use stickers::*;
pub use usage::*;
pub use wearing::*;

use crate::collections::{Added, BadName, LONGEST_NAME, MOST_COLLECTIONS, MOST_IN_ALL, MOST_ITEMS};
use crate::convert::ConvertProblem;
use crate::format::{
    Rounding, format_moment, format_play_time, format_size, format_size_rounded, grouped,
    short_path, style,
};
use crate::hashing::HashFailure;
use crate::i18n::{self, Arg, Lang, OS_ARG, count, number, os_arg, t, t_static};
use crate::jobs::JobRow;
use crate::own_theme::Refused;
use crate::pack::PackProblem;
use crate::pane::{Asked, Deep, Flat, TrashSum, Walk};
use crate::pick::Validity;
use crate::preview::{ArchivePreview, FolderSize, FontPreview, ItemCount, Withheld};
use crate::search::{Search, SearchError, SearchField, SearchKind, SearchLabel};
use crate::state::NoConvert;
use crate::state::drop_rule::{DropChoice, Refusal};
use crate::state::finding::Tally;
use crate::state::pdf_viewer::{self, NoDocument};
use crate::state::photo::{Loaded, NoPhoto};
use crate::state::text_viewer::{FileFacts, NoText, Note};
use crate::state::{ClipboardFailure, Column, TagProblem};
use crate::stickers::Label;
use crate::stickers::file::News;
use crate::stickers::past::Said;
use crate::theme::ThemeError;
use crate::update::NoInstall;
use rf_search::{MAX_FOUND, MAX_PATTERN_CHARS, PatternError};

/// How many characters a path takes at most in a row of a recovered job, beside its buttons:
/// the middle of a longer one is left out ([`short_path`]), so that the end of the path stays
/// in view, and the words after it. The window of failed items shows whole paths instead
/// ([`failure_line`]).
const ROW_PLACE_CHARS: usize = 24;

/// How many characters a path takes at most in a notice, which is one line.
const NOTICE_PLACE_CHARS: usize = 60;

/// What a job does, as the user sees it: a [`JobKind`] with a delete told apart by where the
/// items go.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum JobWork {
    Copy,
    Move,
    /// A copy of items out of archives.
    Unpack,
    /// Making an archive (`JobSpec::Pack`).
    Pack,
    /// Making files of another kind (`JobSpec::Convert`).
    Convert,
    /// A copy of a file of an archive made for its app to open (`TransferSpec::to_open`).
    Open,
    /// A delete that sends the items to the trash.
    Trash,
    /// A delete for good.
    Delete,
    Rename,
    /// Joining the split letters of names (`JobSpec::ComposeNames`).
    Compose,
    Create,
    /// Making links (`JobSpec::MakeLink`).
    Link,
    /// Making two folders alike (`JobSpec::Sync`).
    Sync,
    /// Sending files alike to the trash, but one of each (`JobSpec::Dedupe`).
    Dupes,
    /// Making files alike hard links of one of them (`JobSpec::Dedupe`).
    HardLink,
    /// Putting items back from the trash (`JobSpec::RestoreFromTrash`, NAV-16).
    Restore,
    /// An undo (`JobEngine::undo`).
    Undo,
    /// A redo (`JobEngine::redo`), which is an undo of the undo. Its spec is an undo spec too,
    /// so only the caller that asked for the redo can say so.
    Redo,
    /// A kind of job this version has no words for.
    Other,
}

impl JobWork {
    /// The work `spec` asks for. An undo spec gives [`JobWork::Undo`], also for a redo: the
    /// caller that called `JobEngine::redo` keeps the job's id and sets [`JobWork::Redo`] for
    /// it itself.
    pub fn of(spec: &JobSpec) -> JobWork {
        if let JobSpec::Transfer(transfer) = spec {
            if transfer.to_open {
                return JobWork::Open;
            }
            if transfer.unpacks() {
                return JobWork::Unpack;
            }
        }
        if let JobSpec::Delete(delete) = spec {
            return match delete.method {
                DeleteMethod::Trash => JobWork::Trash,
                DeleteMethod::Permanent => JobWork::Delete,
            };
        }
        if let JobSpec::Dedupe(dedupe) = spec {
            return match dedupe.act {
                DedupeAct::Trash => JobWork::Dupes,
                DedupeAct::Link => JobWork::HardLink,
            };
        }
        if matches!(spec, JobSpec::ComposeNames { .. }) {
            return JobWork::Compose;
        }
        match spec.kind() {
            JobKind::Copy => JobWork::Copy,
            JobKind::Move => JobWork::Move,
            JobKind::Delete => JobWork::Delete,
            JobKind::Rename => JobWork::Rename,
            JobKind::Create => JobWork::Create,
            JobKind::Link => JobWork::Link,
            JobKind::Pack => JobWork::Pack,
            JobKind::Convert => JobWork::Convert,
            JobKind::Sync => JobWork::Sync,
            JobKind::Undo => JobWork::Undo,
            JobKind::Restore => JobWork::Restore,
            _ => JobWork::Other,
        }
    }

    /// The work as the messages' `$work` selects it: `copy`, `move`, `unpack`, `pack`, `convert`, `open`, `trash`,
    /// `delete`, `rename`, `compose`, `create`, `link`, `sync`, `dupes`, `hardlink`,
    /// `restore`, `undo`, `redo`, `other`.
    fn arg(self) -> FluentValue<'static> {
        FluentValue::from(match self {
            JobWork::Copy => "copy",
            JobWork::Move => "move",
            JobWork::Unpack => "unpack",
            JobWork::Pack => "pack",
            JobWork::Convert => "convert",
            JobWork::Open => "open",
            JobWork::Trash => "trash",
            JobWork::Delete => "delete",
            JobWork::Rename => "rename",
            JobWork::Compose => "compose",
            JobWork::Create => "create",
            JobWork::Link => "link",
            JobWork::Sync => "sync",
            JobWork::Dupes => "dupes",
            JobWork::HardLink => "hardlink",
            JobWork::Restore => "restore",
            JobWork::Undo => "undo",
            JobWork::Redo => "redo",
            JobWork::Other => "other",
        })
    }

    /// The message `key` about this work, with `args`: a sentence the message makes whole in
    /// each language from `$work`.
    fn says(self, key: &str, args: &[Arg<'_>]) -> String {
        let mut all = Vec::with_capacity(args.len() + 1);
        all.push(("work", self.arg()));
        all.extend(args.iter().cloned());
        t(key, &all)
    }

    /// Whether it makes files that are the answer to a command: they are chosen in the list then.
    pub fn makes_files(self) -> bool {
        matches!(self, JobWork::Unpack | JobWork::Pack | JobWork::Convert)
    }

    /// The name of the work on its own, as a recovered job's line starts: `복사`, `이동`.
    pub fn noun(self) -> &'static str {
        t_static(match self {
            JobWork::Copy => "job-noun-copy",
            JobWork::Move => "job-noun-move",
            JobWork::Unpack => "job-noun-unpack",
            JobWork::Pack => "job-noun-pack",
            JobWork::Convert => "job-noun-convert",
            JobWork::Open => "job-noun-open",
            JobWork::Trash => "job-noun-trash",
            JobWork::Delete => "job-noun-delete",
            JobWork::Rename => "job-noun-rename",
            JobWork::Compose => "job-noun-compose",
            JobWork::Create => "job-noun-create",
            JobWork::Link => "job-noun-link",
            JobWork::Sync => "job-noun-sync",
            JobWork::Dupes => "job-noun-dupes",
            JobWork::HardLink => "job-noun-hardlink",
            JobWork::Restore => "job-noun-restore",
            JobWork::Undo => "job-noun-undo",
            JobWork::Redo => "job-noun-redo",
            JobWork::Other => "job-noun-other",
        })
    }
}

/// What went wrong, for an error of the system or of a provider (an item with no
/// [`FailureReason`]).
pub fn error_kind(kind: ErrorKind) -> &'static str {
    t_static(match kind {
        ErrorKind::NotFound => "error-not-found",
        ErrorKind::PermissionDenied => "error-permission-denied",
        ErrorKind::PrivacyDenied => "error-privacy-denied",
        ErrorKind::AlreadyExists => "error-already-exists",
        ErrorKind::InvalidPath => "error-invalid-path",
        ErrorKind::NotADirectory => "error-not-a-directory",
        ErrorKind::IsADirectory => "error-is-a-directory",
        ErrorKind::DirectoryNotEmpty => "error-directory-not-empty",
        ErrorKind::StorageFull => "error-storage-full",
        ErrorKind::ReadOnly => "error-read-only",
        ErrorKind::CrossesDevices => "error-crosses-devices",
        ErrorKind::Busy => "error-busy",
        ErrorKind::TimedOut => "error-timed-out",
        ErrorKind::Disconnected => "error-disconnected",
        ErrorKind::Interrupted => "error-interrupted",
        ErrorKind::FileTooLarge => "error-file-too-large",
        ErrorKind::Unsupported => "error-unsupported",
        ErrorKind::Cancelled => "error-cancelled",
        ErrorKind::PasswordNeeded => "error-password-needed",
        ErrorKind::PasswordWrong => "error-password-wrong",
        ErrorKind::Damaged => "error-damaged",
        ErrorKind::Swells => "error-swells",
        ErrorKind::ArchiveChanged => "error-archive-changed",
        ErrorKind::PartMissing => "error-part-missing",
        ErrorKind::OutOfMemory => "error-out-of-memory",
        // `Other`, and any kind added after this was written.
        _ => "error-other",
    })
}

/// The message `key` with the [`error_kind`] of `kind` as its `$reason`.
fn with_reason(key: &str, kind: ErrorKind) -> String {
    t(key, &[("reason", error_kind(kind).into())])
}

/// The notice for an item that could not be opened or a folder that could not be shown:
/// `열 수 없습니다: 권한이 없습니다`.
pub fn cannot_open(kind: ErrorKind) -> String {
    with_reason("error-cannot-open", kind)
}

/// The notice when a file of an archive did not open, for `failure` of its copy.
pub fn did_not_open(failure: &ItemFailure) -> String {
    t(
        "error-cannot-open",
        &[("reason", item_failure(failure).into())],
    )
}

/// The notice when items of an archive are dragged out of the window.
pub fn archive_items_stay() -> &'static str {
    t_static("archive-items-stay")
}

/// The title of 압축 풀기 ▸'s way into a folder of its own for the one archive whose folder gets
/// `name`.
pub fn unpack_into(name: &str) -> String {
    t("unpack-into", &[("name", name.into())])
}

/// [`unpack_into`] for more than one archive.
pub fn unpack_into_each() -> &'static str {
    t_static("unpack-into-each")
}

/// The notice while a worker looks into the archives to unpack.
pub fn unpack_looking() -> &'static str {
    t_static("unpack-looking")
}

/// The notice when what is chosen is not archives alone.
pub fn no_archive_chosen() -> &'static str {
    t_static("unpack-no-archive")
}

/// The notice when there is nothing in the archive to unpack.
pub fn nothing_to_unpack() -> &'static str {
    t_static("unpack-nothing")
}

/// The title of the menu's item that packs what is chosen into `name`, without its ending, as
/// `format`: `‘문서.zip’으로 압축`.
pub fn pack_into(name: &str, format: PackFormat) -> String {
    let ending = format.ending();
    t(
        "pack-into",
        &[
            ("name", format!("{name}.{ending}").into()),
            ("format", ending.into()),
        ],
    )
}

/// The name of an archive, without its ending, whose items are in a place that has none.
pub fn pack_no_name() -> &'static str {
    t_static("pack-no-name")
}

/// The notice when nothing is chosen to pack.
pub fn nothing_to_pack() -> &'static str {
    t_static("pack-nothing")
}

/// What the window that makes an archive says of its items: the name of the one, or how many.
pub fn pack_items(sources: &[VPath]) -> String {
    items_named(&sources.iter().collect::<Vec<_>>())
}

/// Why that window cannot make its archive yet.
pub fn pack_problem(problem: &PackProblem) -> String {
    let words = match problem {
        PackProblem::BadName(why) => return why.clone(),
        PackProblem::NoName => t_static("pack-wrong-no-name"),
        PackProblem::NoPassword => t_static("pack-wrong-no-password"),
        PackProblem::PasswordOnce => t_static("pack-wrong-password-once"),
        PackProblem::PasswordsDiffer => t_static("pack-wrong-passwords-differ"),
        PackProblem::NoPiece => t_static("pack-wrong-no-piece"),
        PackProblem::BadPiece => {
            let unit = style().thousand().pow(3);
            let size = format_size(unit + unit / 2);
            return t("pack-wrong-piece", &[("size", size.into())]);
        }
    };
    words.to_owned()
}

/// The notice of 바꾸기 for items that it is not for (they changed since its menu opened).
pub fn nothing_to_convert() -> &'static str {
    t_static("convert-nothing")
}

/// What a drop on the button of 바꾸기 does, beside the pointer.
pub fn drop_converts() -> &'static str {
    t_static("drop-converts")
}

/// Why items are not made into others, beside the pointer over the button of 바꾸기 and in a notice.
pub fn not_converted(why: NoConvert) -> &'static str {
    t_static(match why {
        NoConvert::Nothing => "convert-how",
        NoConvert::NotHere => "convert-not-here",
        NoConvert::NotFiles => "convert-not-files",
        NoConvert::InArchive => "convert-in-archive",
        NoConvert::Kind => "convert-not-kind",
        NoConvert::Mixed => "convert-mixed",
    })
}

/// What the name of a file that was made smaller has at its end.
pub fn name_of_smaller() -> &'static str {
    t_static("convert-name-smaller")
}

/// What the name of a table that was written the way Excel reads it right has at its end.
pub fn name_of_table() -> &'static str {
    t_static("convert-name-table")
}

/// What the name of a file made of the pages `pages` of another has at its end.
pub fn name_of_pages(pages: &str) -> String {
    t("convert-name-pages", &[("pages", pages.into())])
}

/// What the name of a file that was locked with a password has at its end, or of one whose password was
/// taken off.
pub fn name_of_locked(locked: bool) -> &'static str {
    if locked {
        t_static("convert-name-locked")
    } else {
        t_static("convert-name-unlocked")
    }
}

/// What comes after the name of the first of several files in the name of the one that is made of it and
/// `others` more.
pub fn name_of_more(others: usize) -> String {
    t("convert-name-more", &[("count", others.into())])
}

/// Why the window that asks for pages or a password cannot start its job yet.
pub fn convert_problem(problem: ConvertProblem) -> String {
    if let Some(problem) = problem.of_pack() {
        return pack_problem(&problem);
    }
    match problem {
        ConvertProblem::NoPages => t_static("convert-wrong-no-pages"),
        ConvertProblem::NoPassword => t_static("convert-wrong-no-password"),
        _ => t_static("convert-wrong-pages"),
    }
    .to_owned()
}

/// Why that window offers no choice of how small for `format`; empty when it does.
pub fn pack_no_strength(format: PackFormat) -> &'static str {
    match format {
        PackFormat::Tar => t_static("pack-only-stores"),
        PackFormat::TarZst => t_static("pack-one-strength"),
        PackFormat::Zip | PackFormat::SevenZ | PackFormat::TarGz | PackFormat::TarXz => "",
    }
}

/// The title of the question before a file of an archive that runs as it opens is opened.
pub fn open_program_title() -> &'static str {
    t_static("open-program-title")
}

/// That question, about `file`.
pub fn open_program(file: &VPath) -> String {
    t("open-program", &[("name", name_of(file).into())])
}

/// What that question warns of.
pub fn open_program_detail() -> &'static str {
    t_static("open-program-detail")
}

/// The label of its button that opens the file.
pub fn open_program_button() -> &'static str {
    t_static("open-program-button")
}

/// The notice for the address of a remote place typed into a path field (`sftp://…`): the app
/// opens local folders alone for now.
pub fn remote_location() -> &'static str {
    t_static("notice-remote-location")
}

/// What the list of a folder's subfolders under a `›` says while a worker lists the folder.
pub fn listing_folders() -> &'static str {
    t_static("tree-loading")
}

/// What the list of a folder's subfolders says when the folder has none (that the panes show).
pub fn no_subfolders() -> &'static str {
    t_static("tree-no-subfolders")
}

/// Under the folders of a `›`'s list when the listing left links unexamined (past the most it
/// follows) that may lead to more folders, and no folder was left out otherwise.
pub fn links_unexamined() -> &'static str {
    t_static("tree-links-unexamined")
}

/// Under the names a list of the address bar shows: how many more folders there are.
pub fn more_folders(n: usize) -> String {
    t("tree-more-folders", &[("count", count(n))])
}

/// The name of the `›` after the piece `name` of a path row, which opens the list of that
/// folder's subfolders (`Crumb.subfolders`).
pub fn crumb_subfolders(name: &str) -> String {
    t("crumb-subfolders", &[("name", name.into())])
}

/// The name of the checkbox at the start of the row `name` (`FileRow.select`, NAV-15).
pub fn row_select(name: &str) -> String {
    t("row-select", &[("name", name.into())])
}

/// The hint under quick look: the arrow keys go to the next file, and `key` closes it.
pub fn quick_look_hint(key: &str) -> String {
    t("quick-look-hint", &[("key", key.into())])
}

/// The hint under quick look of a sound or a video that can play: `play` plays it and pauses it,
/// `back` and `ahead` go `step` back and ahead, and `key` closes it.
pub fn quick_look_player_hint(
    play: &str,
    back: &str,
    ahead: &str,
    step: Duration,
    key: &str,
) -> String {
    let words = [
        ("play", play.into()),
        ("back", back.into()),
        ("ahead", ahead.into()),
        ("seconds", number(step.as_secs())),
        ("key", key.into()),
    ];
    t("quick-look-player-hint", &words)
}

/// The head of the job panel's 최근 완료 (XFER-14), which lists `n` jobs that ended
/// (`MainWindow.recent-title`, `JobWindow.recent-title`).
pub fn recent_head(n: usize) -> String {
    t("job-panel-recent-head", &[("count", count(n))])
}

/// The notice of a drop the window did not make: the rows changed under the pointer (a
/// folder's watch) since it showed where the items would go, so they would go elsewhere.
pub fn drop_moved() -> &'static str {
    t_static("drop-moved")
}

/// The notice of a command chosen in Windows' own menu that the app did not do: the items a
/// command acts on (or the folder of the pane) are no longer the ones the menu was for.
pub fn system_menu_moved() -> &'static str {
    t_static("notice-system-menu-moved")
}

/// Where a pane went when its folder was gone, as the messages' `$to` selects it: `parent` for
/// the nearest folder above it that is left, `home` for the home folder.
fn went_to(to_parent: bool) -> FluentValue<'static> {
    FluentValue::from(if to_parent { "parent" } else { "home" })
}

/// The notice when the folder `name` a pane showed is gone and the pane went to the nearest
/// folder above it that is left (`to_parent`), or home when none is.
pub fn folder_vanished(name: &str, to_parent: bool) -> String {
    t(
        "notice-folder-gone",
        &[("name", name.into()), ("to", went_to(to_parent))],
    )
}

/// [`folder_vanished`] for an archive a pane showed the inside of.
pub fn archive_vanished(name: &str, to_parent: bool) -> String {
    t(
        "notice-archive-gone",
        &[("name", name.into()), ("to", went_to(to_parent))],
    )
}

/// What the window that asks for the password of the archive `name` is about.
pub fn archive_password(name: &str) -> String {
    t("archive-password", &[("name", name.into())])
}

/// The same of a document that 바꾸기 reads.
pub fn document_password(name: &str) -> String {
    t("document-password", &[("name", name.into())])
}

/// The notice when a command would change an archive whose list is still being read: whether it
/// takes changes is not known yet.
pub fn archive_still_read() -> String {
    t_static("archive-still-read").to_owned()
}

/// The notice when the file `name` did not open as a folder, since it is no archive or one the app
/// does not read: `opens` in its own app in place of it, or stays closed.
pub fn archive_not_read(name: &str, opens: bool) -> String {
    let key = if opens {
        "archive-not-read"
    } else {
        "archive-not-one"
    };
    t(key, &[("name", name.into())])
}

/// What the head of `column` of 자세히 says (the 보기 menu's 열 and 정렬 say it too).
pub fn column_title(column: Column) -> &'static str {
    t_static(match column {
        Column::Name => "column-name",
        Column::Size => "column-size",
        Column::Modified => "column-modified",
        Column::Created => "column-created",
        Column::Kind => "column-kind",
        Column::Extension => "column-extension",
        Column::Attributes => "column-attributes",
        Column::Accessed => "column-accessed",
        Column::Path => "column-path",
        Column::Original => "column-original",
        Column::Deleted => "column-deleted",
        Column::Dimensions => "column-dimensions",
        Column::Taken => "column-taken",
        Column::Length => "column-length",
        Column::Artist => "column-artist",
        Column::Album => "column-album",
        Column::Pages => "column-pages",
        Column::Label => "column-label",
        Column::Tags => "column-tags",
    })
}

/// The notice when a view of 내 PC is asked for that it does not have: it shows its drives as
/// tiles only.
pub fn computer_view_fixed() -> &'static str {
    t_static("notice-computer-view-fixed")
}

/// The notice after 하위 폴더에 적용 in the folder `name`.
pub fn view_applied_below(name: &str) -> String {
    t("view-applied-below", &[("name", name.into())])
}

/// The title of the question before 하위 폴더에 적용 makes folders below forget their views.
pub fn view_apply_title() -> &'static str {
    t_static("view-apply-title")
}

/// The question before 하위 폴더에 적용 in the folder `name`, of whose subfolders `n` have
/// views of their own.
pub fn view_apply_below(name: &str, n: usize) -> String {
    t(
        "view-apply-below",
        &[("name", name.into()), ("count", count(n))],
    )
}

/// The label of the button that applies a view below.
pub fn view_apply_button() -> &'static str {
    t_static("view-apply-button")
}

/// The notice after 기본값으로 되돌리기 in the folder `name`.
pub fn view_reset(name: &str) -> String {
    t("view-reset", &[("name", name.into())])
}

/// The notice when a folder's view cannot be remembered (its path is too long to keep).
pub fn view_not_kept() -> &'static str {
    t_static("view-not-kept")
}

/// The notice when the folder `name` a pane showed is gone, the pane went to the nearest folder
/// above it that is left (`to_parent`) or home, and navigation sync, which waited to open
/// folders there, turned off: one notice for both, as the window shows one at a time.
pub fn folder_vanished_sync_off(name: &str, to_parent: bool) -> String {
    t(
        "notice-folder-gone-sync-off",
        &[("name", name.into()), ("to", went_to(to_parent))],
    )
}

/// The notice of 같은 확장자 선택 on a row whose name has no extension (a folder, `README`).
pub fn no_extension(name: &str) -> String {
    t("select-no-extension", &[("name", name.into())])
}

/// The notice when a long folder could not be put in its new order: the rows keep the one they
/// had.
pub fn sort_failed() -> &'static str {
    t_static("notice-sort-failed")
}

/// What the pattern window shows when its worker could not count the rows: 선택 matches them
/// when it is pressed.
pub fn pattern_uncounted() -> &'static str {
    t_static("pattern-uncounted")
}

/// How many rows the pattern window's pattern matches.
pub fn pattern_count(n: usize) -> String {
    t("pattern-count", &[("count", count(n))])
}

/// What the pattern window shows while a worker matches the names, before its first count.
pub fn pattern_counting() -> &'static str {
    t_static("pattern-counting")
}

/// Why the pattern window's text is no pattern.
pub fn pattern_problem(problem: PatternError) -> String {
    match problem {
        PatternError::TooLong => t("pattern-too-long", &[("max", count(MAX_PATTERN_CHARS))]),
        PatternError::Invalid => t_static("pattern-invalid").to_owned(),
        PatternError::TooComplex => t_static("pattern-too-complex").to_owned(),
    }
}

/// The notice when navigation sync is turned on: a move into a folder, up, back or forward in
/// one pane is made in the other one too.
pub fn sync_on() -> &'static str {
    t_static("sync-on")
}

/// The notice when navigation sync is turned off.
pub fn sync_off() -> &'static str {
    t_static("sync-off")
}

/// The notice when one pane went into its folder `name` and the other has no folder of that
/// name: sync is off.
pub fn sync_no_folder(name: &str) -> String {
    t("sync-no-folder", &[("name", name.into())])
}

/// The notice when one pane went up, back or forward and the other cannot (it is at a root,
/// or has nothing to go back or forward to): sync is off.
pub fn sync_cannot_follow() -> &'static str {
    t_static("sync-cannot-follow")
}

/// The notice when the panes were swapped while sync waited for the other pane's listing to
/// follow a move: what it would follow now is the pane with the keys, so sync is off.
pub fn sync_off_by_swap() -> &'static str {
    t_static("sync-off-by-swap")
}

/// The notice when a command for the other pane (the same folder there, navigation sync) is
/// asked for while one pane shows.
pub fn one_pane_only() -> &'static str {
    t_static("pane-one-only")
}

/// The notice when a pane's last tab is to go to the other pane: a pane keeps one tab.
pub fn last_tab_stays() -> &'static str {
    t_static("tab-last-stays")
}

/// The notice when a tab went to the other pane while one pane shows: it is in the hidden
/// pane, which the 보기 menu's 배치 ▸ 듀얼 패널 (F12) shows.
pub fn tab_moved_to_hidden() -> &'static str {
    t_static("tab-moved-to-hidden")
}

/// The notice when the folder the app was asked to open at its start is gone: the tabs of
/// the last run show instead. A long path loses its middle ([`short_path`]).
pub fn start_folder_gone(folder: &VPath) -> String {
    asked_place_gone(&folder.to_string())
}

/// [`start_folder_gone`], for a place another program asked the app to open (WINX-05), as
/// `shown` writes it.
pub fn asked_place_gone(shown: &str) -> String {
    t(
        "notice-start-folder-gone",
        &[("path", short_path(shown, NOTICE_PLACE_CHARS).into())],
    )
}

/// The notice when another program asked the app to open more places at once than it opens
/// (`most`): `left` of them did not open.
pub fn places_left_out(most: usize, left: usize) -> String {
    t(
        "notice-places-left-out",
        &[("most", count(most)), ("left", count(left))],
    )
}

/// The notice when the system could not start the work behind part of the window (it is out
/// of threads or memory): a listing, a preview, a look at the clipboard, a worker of the app's
/// start. Each of them can be asked for again. "일", not "작업": no file job failed.
pub fn background_failed() -> &'static str {
    t_static("notice-background-failed")
}

/// The notice when the settings (tabs, theme, window size) could not be written: the next
/// start may not show them.
pub fn settings_not_saved() -> &'static str {
    t_static("settings-not-saved")
}

/// The notice at the start when the settings file is there but could not be read (or set
/// aside): the app starts with the defaults and leaves the file alone.
pub fn settings_unreadable() -> &'static str {
    t_static("settings-unreadable")
}

/// The space line of a drive in the sidebar: `128 GB 남음 / 512 GB`. The free space is
/// rounded down, so a full drive never reads as having room.
pub fn drive_space(available: u64, total: u64) -> String {
    t(
        "sidebar-drive-space",
        &[
            (
                "free",
                format_size_rounded(available, Rounding::Down).into(),
            ),
            ("total", format_size(total).into()),
        ],
    )
}

/// What a pane's status line has to tell (NAV-12).
#[derive(Clone, Copy, Debug)]
pub struct StatusFacts<'a> {
    /// The rows that show.
    pub items: usize,
    /// The selected rows, of every kind.
    pub selected: usize,
    /// The sizes of the selected files added up; `None` when no file is selected (a folder, a
    /// link has no size to add: nothing looks at what is inside a folder).
    pub selected_bytes: Option<u64>,
    /// The selected rows that are folders.
    pub selected_folders: usize,
    /// The toolbar's filter, while it hides rows.
    pub filter: Option<StatusFilter<'a>>,
    /// The bytes the user can still write on the folder's drive, once known.
    pub free: Option<u64>,
    /// How many of how many files were read, while the order of the rows waits for them.
    pub reading: Option<(usize, usize)>,
}

/// The toolbar's filter, as the status line tells of it.
#[derive(Clone, Copy, Debug)]
pub struct StatusFilter<'a> {
    /// Empty when it goes by labels and tags alone.
    pub text: &'a str,
    /// The labels and tags, of which a row has one ([`FilteredBy::chip`]).
    pub worn: &'a [String],
    /// Why the text is no pattern: it hides no row then, and the line says so in the place of
    /// how many show.
    pub problem: Option<PatternError>,
    /// How many rows show, of `of`.
    pub shown: usize,
    pub of: usize,
}

/// The parts of a pane's status line, the most worth first: how far the files of an order are read
/// (`파일 정보를 읽는 중 1,200/5,000`, once that takes a moment), what is selected (`3개 선택`, `크기
/// 1.4 MB`, `+폴더 1개`), then `항목 9개`, then `거르기: *.jpg · 4/9` while a filter hides rows,
/// then `남은 공간 212 GB`. [`fit_status`] drops them from the right when the pane is narrow.
///
/// The size is the sum of the selected files; a folder is told apart (`+폴더`, or `폴더` when
/// no file is selected) and its size is never looked for. The room is rounded down like the
/// sidebar's [`drive_space`], so the two never show different numbers for the same volume.
pub fn status_parts(facts: &StatusFacts<'_>) -> Vec<String> {
    let mut parts = Vec::new();
    if let Some((read, of)) = facts.reading.filter(|(read, _)| *read > 0) {
        let counts = [("read", count(read)), ("of", count(of))];
        parts.push(t("status-reading", &counts));
    }
    if facts.selected > 0 {
        parts.push(t("status-selected", &[("count", count(facts.selected))]));
        if let Some(bytes) = facts.selected_bytes {
            parts.push(t("status-size", &[("size", format_size(bytes).into())]));
        }
        if facts.selected_folders > 0 {
            let key = if facts.selected_bytes.is_some() {
                "status-plus-folders"
            } else {
                "status-folders"
            };
            parts.push(t(key, &[("count", count(facts.selected_folders))]));
        }
    }
    parts.push(t("status-items", &[("count", count(facts.items))]));
    if let Some(filter) = facts.filter {
        let text = clip_end(filter.text, STATUS_FILTER_CELLS);
        let mut by = Vec::new();
        if let Some(problem) = filter.problem {
            parts.push(t(
                "status-filter-wrong",
                &[
                    ("filter", text.into()),
                    ("why", pattern_problem(problem).into()),
                ],
            ));
        } else if !text.is_empty() {
            by.push(text);
        }
        if !filter.worn.is_empty() {
            by.push(clip_end(&filter.worn.join(", "), STATUS_FILTER_CELLS));
        }
        if !by.is_empty() {
            parts.push(t(
                "status-filter",
                &[
                    ("filter", by.join(", ").into()),
                    ("shown", count(filter.shown)),
                    ("of", count(filter.of)),
                ],
            ));
        }
    }
    if let Some(free) = facts.free {
        parts.push(t(
            "status-free",
            &[("free", format_size_rounded(free, Rounding::Down).into())],
        ));
    }
    parts
}

/// How many cells one character takes on a line: a Hangul syllable or another wide character
/// two, the rest one.
fn char_cells(c: char) -> usize {
    match c {
        '\u{1100}'..='\u{11FF}'
        | '\u{2E80}'..='\u{A4CF}'
        | '\u{AC00}'..='\u{D7A3}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{FE30}'..='\u{FE6F}'
        | '\u{FF00}'..='\u{FF60}'
        | '\u{FFE0}'..='\u{FFE6}' => 2,
        _ => 1,
    }
}

/// How many cells `text` takes on a line: a Hangul syllable or another wide character two, the
/// rest one. The pane turns its width into cells by the size of its font.
pub fn text_cells(text: &str) -> usize {
    text.chars().map(char_cells).sum()
}

/// What stands between the parts of a status line.
const STATUS_SEPARATOR: &str = " · ";

/// `parts` joined with ` · `, fewer of them from the right until the line is at most `cells`
/// wide: a part is left out whole, never cut. The first part stays whatever the width.
pub fn fit_status<S: AsRef<str>>(parts: &[S], cells: usize) -> String {
    let separator = text_cells(STATUS_SEPARATOR);
    let mut line = String::new();
    let mut used = 0;
    for part in parts
        .iter()
        .map(AsRef::as_ref)
        .filter(|part| !part.is_empty())
    {
        let width = text_cells(part);
        if line.is_empty() {
            line.push_str(part);
            used = width;
        } else if used + separator + width <= cells {
            line.push_str(STATUS_SEPARATOR);
            line.push_str(part);
            used += separator + width;
        } else {
            break;
        }
    }
    line
}

/// The sidebar name of one of the user's well-known folders.
pub fn favorite(folder: KnownFolder) -> &'static str {
    t_static(match folder {
        KnownFolder::Home => "place-home",
        KnownFolder::Desktop => "place-desktop",
        KnownFolder::Documents => "place-documents",
        KnownFolder::Downloads => "place-downloads",
        KnownFolder::Pictures => "place-pictures",
        KnownFolder::Music => "place-music",
        KnownFolder::Videos => "place-videos",
    })
}

/// The sidebar name of the Windows drive `letter`: `로컬 디스크 (C:)` for the system's usual
/// drive, `드라이브 (D:)` for the others.
pub fn drive_letter(letter: char) -> String {
    let key = if letter == 'C' {
        "place-local-disk"
    } else {
        "place-drive"
    };
    t(key, &[("letter", letter.to_string().into())])
}

/// The sidebar name of the volume that holds `/` on macOS and Linux.
pub fn system_disk() -> &'static str {
    t_static("place-system-disk")
}

/// The name of a place of the shell, in the sidebar, a tab, the path row and the path field,
/// which takes it typed back: `휴지통`, `내 PC`.
pub fn shell_place(place: ShellPlace) -> &'static str {
    t_static(match place {
        ShellPlace::Trash => "place-trash",
        ShellPlace::Computer => "place-computer",
    })
}

/// What the collections are called together: over them in the sidebar, and before the name of one in
/// the path field (`모음\사진`).
pub fn collections() -> &'static str {
    t_static("place-collections")
}

/// The notice when `what` cannot be done in a collection, which is no folder: `모음에서는 새 폴더를 만들
/// 수 없습니다. 모음은 여러 곳에 있는 항목을 모아 보여 줄 뿐 폴더가 아닙니다.`
pub fn collection_blocked(what: Blocked) -> String {
    blocked("collection", what)
}

/// The notice of a delete for good in a collection.
pub fn collection_deletes_nothing() -> &'static str {
    t_static("collection-deletes-nothing")
}

/// The notice of a paste that would move the items into a collection.
pub fn collection_moves_nothing() -> &'static str {
    t_static("collection-moves-nothing")
}

/// The notice when the collection that something was meant for is no more, and what a tab says that
/// shows it.
pub fn collection_gone() -> &'static str {
    t_static("collection-gone")
}

/// The notice when `n` items were taken out of the collection `name`. It says that the originals stay,
/// unless one of them was `gone` already.
pub fn collection_taken_out(name: &str, n: usize, gone: bool) -> String {
    let key = if gone {
        "collection-taken-out-gone"
    } else {
        "collection-taken-out"
    };
    t(key, &[("name", name.into()), ("count", count(n))])
}

/// The notice when `n` items that were taken out of the collection `name` are in it again.
pub fn collection_put_back(name: &str, n: usize) -> String {
    let args = [("name", name.into()), ("count", count(n))];
    t("collection-put-back", &args)
}

/// The notice when an undo or a redo finds the collection `name` as it would have made it.
pub fn collection_changed_since(name: &str) -> String {
    t("collection-changed-since", &[("name", name.into())])
}

/// The notice of 없는 항목 모두 빼기 when the collection has no such item.
pub fn collection_nothing_gone() -> &'static str {
    t_static("collection-nothing-gone")
}

/// The notice when items were put in the collection `name`: what became of them, and that `left_out`
/// others are none that a collection can have.
pub fn collected(name: &str, done: Added, left_out: usize) -> String {
    let Added {
        added,
        already,
        over,
    } = done;
    let key = if over > 0 {
        "collection-full"
    } else if added == 0 && left_out == 0 && already > 0 {
        "collection-has-them"
    } else if added == 0 && already > 0 {
        "collection-none-new"
    } else if left_out > 0 {
        "collection-left-out"
    } else {
        "collection-kept"
    };
    t(
        key,
        &[
            ("name", name.into()),
            ("count", count(added)),
            ("had", count(already)),
            ("left", count(over + left_out)),
            ("most", count(MOST_ITEMS)),
            ("all", count(MOST_IN_ALL)),
        ],
    )
}

/// What a collection without items says in the place of its list.
pub fn collection_empty() -> &'static str {
    t_static("collection-empty")
}

/// The title of the window that names a new collection.
pub fn collection_new_title() -> &'static str {
    t_static("collection-new-title")
}

/// The name that the window starts with; one that is taken gets a number.
pub fn collection_new_name() -> &'static str {
    t_static("collection-new-name")
}

/// The title of the window that asks for a collection's new name.
pub fn collection_rename_title() -> &'static str {
    t_static("collection-rename-title")
}

/// Why no collection can have the name: `같은 이름의 모음이 이미 있습니다`.
pub fn collection_name_refused(why: BadName) -> String {
    let key = match why {
        BadName::Empty => "collection-name-empty",
        BadName::TooLong => "collection-name-long",
        BadName::Taken => "collection-name-taken",
        BadName::TooMany => "collection-too-many",
    };
    let most = match why {
        BadName::TooMany => MOST_COLLECTIONS,
        BadName::Empty | BadName::TooLong | BadName::Taken => LONGEST_NAME,
    };
    t(key, &[("most", count(most))])
}

/// The title of the question before a collection is removed, what it asks of the collection `name` with
/// `n` items, and its button.
pub fn collection_remove_title() -> &'static str {
    t_static("collection-remove-title")
}

pub fn collection_remove(name: &str, n: usize) -> String {
    t(
        "collection-remove",
        &[("name", name.into()), ("count", count(n))],
    )
}

pub fn collection_remove_button() -> &'static str {
    t_static("collection-remove-button")
}

/// The notice when an item of a collection that is not there is opened, by why it is not.
pub fn original_missing(why: Missing) -> &'static str {
    t_static(match why {
        Missing::Gone => "original-gone",
        Missing::Offline => "original-offline",
    })
}

/// The notice when the collections could not be written.
pub fn collections_not_saved() -> &'static str {
    t_static("collections-not-saved")
}

/// The notice at the start when the file of the collections is there but could not be read (or set
/// aside).
pub fn collections_unreadable() -> &'static str {
    t_static("collections-unreadable")
}

/// The notice at the start when the file of the collections could not be used and was moved to
/// `backup`.
pub fn collections_backed_up(backup: &std::path::Path) -> String {
    t("collections-backed-up", &[("path", shown_path(backup))])
}

/// The notice when the labels and tags could not be written.
pub fn labels_not_saved() -> &'static str {
    t_static("labels-not-saved")
}

/// What the start tells of the file of the labels and tags.
pub fn labels_news(news: &News) -> String {
    match news {
        News::Unreadable => t_static("labels-unreadable").to_owned(),
        News::Newer => t_static("labels-newer").to_owned(),
        News::Damaged(copy) => t("labels-damaged", &[("path", shown_path(copy))]),
        News::Older(Some(copy)) => t("labels-older-copied", &[("path", shown_path(copy))]),
        News::Older(None) => t_static("labels-older").to_owned(),
    }
}

/// The notice when a change of labels or tags of `n` items was undone, or done `again`. With none, all of them
/// have others by now.
pub fn stickers_turned(what: Said, n: usize, again: bool) -> String {
    let args = [("count", count(n))];
    match (what, n, again) {
        (Said::Label, 0, _) => t_static("labels-changed-since").to_owned(),
        (Said::Tags, 0, _) => t_static("tags-changed-since").to_owned(),
        (Said::Label, _, false) => t("labels-undone", &args),
        (Said::Label, _, true) => t("labels-redone", &args),
        (Said::Tags, _, false) => t("tags-undone", &args),
        (Said::Tags, _, true) => t("tags-redone", &args),
    }
}

/// Why a job refused an item, or part of one: one sentence for each rule of the jobs, or for
/// a name or size the target cannot hold, the [`issue_kind`] fact and what it meant for the
/// item (a rename or a create refuses every name with an issue, warnings too).
pub fn failure_reason(reason: &FailureReason) -> String {
    t_static(match reason {
        FailureReason::IntoItself => "failure-into-itself",
        FailureReason::NoTargetFolder => "failure-no-target-folder",
        FailureReason::TargetNotAFolder => "failure-target-not-a-folder",
        FailureReason::TooDeep => "failure-too-deep",
        FailureReason::LinkLoop => "failure-link-loop",
        FailureReason::TooManyLinks => "failure-too-many-links",
        FailureReason::LinkChanged => "failure-link-changed",
        FailureReason::AbsoluteLink => "failure-absolute-link",
        FailureReason::UnsafeLink => "failure-unsafe-link",
        FailureReason::ArchiveInItself => "failure-archive-in-itself",
        FailureReason::UnseenThere => "failure-unseen-there",
        FailureReason::ArchiveReadOnly => "failure-archive-read-only",
        FailureReason::NotARegularFile => "failure-not-a-regular-file",
        FailureReason::SourceCutShort => "failure-source-cut-short",
        FailureReason::NotTheSame => "failure-not-the-same",
        FailureReason::CopiedAgain => "failure-copied-again",
        FailureReason::KindMismatch => "failure-kind-mismatch",
        FailureReason::NoFreeName => "failure-no-free-name",
        FailureReason::OntoItself => "failure-onto-itself",
        FailureReason::ChangedWhileMoved => "failure-changed-while-moved",
        FailureReason::CopyGone => "failure-copy-gone",
        FailureReason::KeptAsTargetFolder => "failure-kept-as-target-folder",
        FailureReason::CannotTellOwnFolder => "failure-cannot-tell-own-folder",
        FailureReason::OtherVolume => "failure-other-volume",
        FailureReason::TrashRefused => "failure-trash-refused",
        FailureReason::DeletedNotTrashed => "failure-deleted-not-trashed",
        FailureReason::ChangedWhileDeleted => "failure-changed-while-deleted",
        FailureReason::Overwritten => "failure-overwritten",
        FailureReason::ChangedSinceCopy => "failure-changed-since-copy",
        // A copy as it was is never kept; the words of one that cannot be told do for it.
        FailureReason::CopyKept(found) => {
            return copy_kept(CopyKept::of(*found).unwrap_or(CopyKept::CopyUnknown)).to_owned();
        }
        // As the engine's message says, it may have been: a change of the folder by anyone looks
        // the same.
        FailureReason::CopyPartlyDeleted => "failure-copy-partly-deleted",
        FailureReason::ChangedSinceCompared => "failure-changed-since-compared",
        FailureReason::KeptForWhatDidNotCome => "failure-kept-for-what-did-not-come",
        FailureReason::ChangedSinceFound => "failure-changed-since-found",
        FailureReason::NoneWouldBeLeft => "failure-none-would-be-left",
        FailureReason::OnlyInTrash => "failure-only-in-trash",
        FailureReason::NoMoreNames => "failure-no-more-names",
        FailureReason::ChangedSinceCreated => "failure-changed-since-created",
        FailureReason::NotEmpty => "failure-not-empty",
        FailureReason::TrashLocationUnknown => "failure-trash-location-unknown",
        FailureReason::AcrossLocations => "failure-across-locations",
        FailureReason::LinkNotLocal => "failure-link-not-local",
        FailureReason::LinkNeedsPrivilege => "failure-link-needs-privilege",
        FailureReason::LinkTargetMissing => "failure-link-target-missing",
        FailureReason::PartlyConverted => "failure-convert-partly",
        FailureReason::ChangedSinceLinked => "failure-changed-since-linked",
        FailureReason::LeftAside => "failure-left-aside",
        FailureReason::TempLeftBehind => "failure-temp-left-behind",
        FailureReason::TrashItemChanged => "failure-trash-item-changed",
        FailureReason::OriginalFolderGone => "failure-original-folder-gone",
        FailureReason::LeftTheTrash => "failure-left-the-trash",
        FailureReason::RestoreNeverReplaces => "failure-restore-never-replaces",
        FailureReason::NotConverted(why) => not_made(why),
        FailureReason::Issue(issue) => {
            return issue_and(issue, refused_because(issue));
        }
        FailureReason::Server(problem) => return server_problem(*problem).to_owned(),
        _ => "failure-unknown",
    })
    .to_owned()
}

/// What went wrong with a server: a login it refused, say, which is another thing than the wrong password
/// of an archive, though both are of one [`ErrorKind`].
pub fn server_problem(problem: RemoteProblem) -> &'static str {
    t_static(match problem {
        RemoteProblem::LoginNeeded => "error-login-needed",
        RemoteProblem::LoginRefused => "error-login-refused",
        RemoteProblem::NotTrusted => "error-not-trusted",
        RemoteProblem::NoHost => "error-no-host",
        RemoteProblem::NotThatService => "error-not-that-service",
        RemoteProblem::TooOld => "error-too-old",
        RemoteProblem::BadKeyFile => "error-bad-key-file",
        RemoteProblem::Lost => "error-server-lost",
        RemoteProblem::Slow => "error-server-slow",
        RemoteProblem::Refused => "error-name-refused",
        RemoteProblem::Odd => "error-server-odd",
        // Any problem added after this was written.
        _ => "error-other",
    })
}

/// Why a file was not made into another kind (CONV): the message's key. A refusal of the disk and a
/// cancel are told as those of any job are, and never come as this.
fn not_made(why: &NotMade) -> &'static str {
    match why {
        NotMade::Broken => "failure-convert-broken",
        NotMade::TooLarge => "failure-convert-too-large",
        NotMade::TooMuch => "failure-convert-too-much",
        NotMade::Password => "failure-convert-password",
        NotMade::Locked => "failure-convert-locked",
        NotMade::Nothing => "failure-convert-nothing",
        NotMade::NotSmaller => "failure-convert-not-smaller",
        NotMade::NoCodec => "failure-convert-no-codec",
        NotMade::NoFont => "failure-convert-no-font",
        NotMade::NoValues => "failure-convert-no-values",
        NotMade::NoProgram => "failure-convert-no-program",
        NotMade::Io { .. } | NotMade::Cancelled => "failure-unknown",
    }
}

/// The [`issue_kind`] fact of `issue`, then what it meant (`consequence`), as one line.
fn issue_and(issue: &IssueKind, consequence: &str) -> String {
    t(
        "issue-and-consequence",
        &[
            ("issue", issue_kind(issue).into()),
            ("consequence", consequence.into()),
        ],
    )
}

/// What keeps an item from fitting its target as it is, as a fact: the character, the
/// sizes or the other name involved. What follows from it depends on the job, so the words
/// the user reads come from [`failure_reason`] (the item was refused) or [`preflight_issue`]
/// (before a transfer).
pub fn issue_kind(issue: &IssueKind) -> String {
    let sized = |key: &str, up: (&str, u64), down: (&str, u64)| {
        t(
            key,
            &[
                (up.0, format_size_rounded(up.1, Rounding::Up).into()),
                (down.0, format_size_rounded(down.1, Rounding::Down).into()),
            ],
        )
    };
    match issue {
        IssueKind::InvalidCharacter(c) => t(
            "issue-invalid-character",
            &[("char", quote_char(*c).into())],
        ),
        IssueKind::ReservedName => t_static("issue-reserved-name").to_owned(),
        IssueKind::TrailingDotOrSpace => t_static("issue-trailing-dot-or-space").to_owned(),
        // `len` and `max` count UTF-8 bytes or UTF-16 units, and a path may be the temporary
        // one: no number would mean much to the user.
        IssueKind::NameTooLong { .. } => t_static("issue-name-too-long").to_owned(),
        IssueKind::PathTooLong { .. } => t_static("issue-path-too-long").to_owned(),
        IssueKind::FileTooLarge { size, max } => {
            sized("issue-file-too-large", ("size", *size), ("max", *max))
        }
        IssueKind::CaseCollision { other } => t(
            "issue-case-collision",
            &[("other", other.to_string_lossy().into())],
        ),
        IssueKind::NotEnoughSpace { needed, available } => sized(
            "issue-not-enough-space",
            ("needed", *needed),
            ("available", *available),
        ),
        IssueKind::Inflates { packed, size } => {
            sized("issue-inflates", ("size", *size), ("packed", *packed))
        }
        _ => t_static("issue-unknown").to_owned(),
    }
}

/// What it meant for an item that a job refused it for `issue`.
fn refused_because(issue: &IssueKind) -> &'static str {
    t_static(match issue {
        IssueKind::NameTooLong { .. } => "refused-name-too-long",
        IssueKind::PathTooLong { .. } => "refused-path-too-long",
        IssueKind::InvalidCharacter(_)
        | IssueKind::ReservedName
        | IssueKind::TrailingDotOrSpace
        | IssueKind::CaseCollision { .. } => "refused-name",
        IssueKind::NotEnoughSpace { .. } => "refused-no-space",
        // `FileTooLarge`, and any issue added after this was written.
        _ => "refused-other",
    })
}

/// One line of the pre-flight review a transfer shows before it writes anything: the
/// [`issue_kind`] fact and what follows from it. An item with a warning can still be written
/// and may then be hard to open; one with a blocking issue cannot be written as it is; too
/// little space lets the job start but may stop it halfway; an archive that inflates may have been
/// made to use all of it.
pub fn preflight_issue(issue: &IssueKind) -> String {
    issue_and(issue, preflight_follows(issue))
}

/// What follows from `issue` for a transfer that has not written anything yet.
fn preflight_follows(issue: &IssueKind) -> &'static str {
    t_static(match issue {
        IssueKind::NotEnoughSpace { .. } => "preflight-no-space",
        IssueKind::Inflates { .. } => "preflight-inflates",
        _ if issue.severity() == Severity::Warning => "preflight-warning",
        _ => "preflight-blocked",
    })
}

/// `c` in quotes, or its code (`U+0001`) when it would not show.
fn quote_char(c: char) -> String {
    if c.is_control() || (c.is_whitespace() && c != ' ') {
        format!("U+{:04X}", u32::from(c))
    } else {
        format!("‘{c}’")
    }
}

/// How a job of `work` ended, as one sentence: `이동했습니다`, `복사했지만 일부 항목을 처리하지
/// 못했습니다`, `이동을 취소했습니다`, `문제가 생겨 삭제를 중단했습니다`.
pub fn outcome(outcome: Outcome, work: JobWork) -> String {
    let key = match outcome {
        Outcome::Completed => "job-done",
        Outcome::CompletedWithErrors => "job-done-with-errors",
        Outcome::Cancelled => "job-cancelled",
        Outcome::Aborted => "job-aborted",
        _ => "job-ended",
    };
    work.says(key, &[])
}

/// The title of a job's row in the job panel: `대기 중` in the queue, `일시정지됨` when paused,
/// what the job does while it plans, runs or waits for an answer (`복사 중`; the panel shows
/// the question itself), and its [`outcome`] once it has ended.
pub fn job_title(work: JobWork, state: JobState) -> String {
    match state {
        JobState::Queued => t_static("job-queued").to_owned(),
        JobState::Paused => t_static("job-paused").to_owned(),
        JobState::Finished(end) => outcome(end, work),
        // `Planning`, `Running`, `Waiting`, `Away`, and any state added after this was written.
        _ => work.says("job-doing", &[]),
    }
}

/// The notice of a second instance of the app: the first one keeps the job journal, so the
/// second one ends.
pub fn already_running() -> &'static str {
    t_static("startup-already-running")
}

/// `path` as a message's argument, as the system writes it.
fn shown_path(path: &std::path::Path) -> FluentValue<'static> {
    FluentValue::from(path.display().to_string())
}

/// The notice, once the window is open, when the settings file could not be used: it was moved
/// to `backup` and the app started with the defaults (INST-08).
pub fn settings_backed_up(backup: &std::path::Path) -> String {
    t("settings-backed-up", &[("path", shown_path(backup))])
}

/// What `--cleanup` says of a portable install, which has no uninstaller.
pub fn cleanup_portable() -> &'static str {
    t_static("cleanup-portable")
}

/// What `--cleanup` says when the app still runs after the wait (exit code 3).
pub fn cleanup_still_running() -> &'static str {
    t_static("cleanup-still-running")
}

/// What `--cleanup` says when the program runs from inside a folder it would delete (exit code
/// 1): nothing was changed.
pub fn cleanup_runs_from_owned(folder: &std::path::Path) -> String {
    t("cleanup-runs-from-owned", &[("folder", shown_path(folder))])
}

/// What `--cleanup-plan` says when there is nothing to delete.
pub fn cleanup_plan_empty() -> &'static str {
    t_static("cleanup-plan-empty")
}

/// A step of the plan: the settings are copied to a file first.
pub fn cleanup_step_backup(from: &std::path::Path, to: &std::path::Path) -> String {
    t(
        "cleanup-step-backup",
        &[("from", shown_path(from)), ("to", shown_path(to))],
    )
}

/// A step of the plan: the keys that the system's store has for the app are deleted.
pub fn cleanup_step_forget_secrets() -> &'static str {
    t_static("cleanup-step-forget-secrets")
}

/// What a removal says when the system's store keeps a key: where it can be deleted by hand.
pub fn cleanup_secrets_stay() -> &'static str {
    t_static("cleanup-secrets-stay")
}

/// A step of the plan: a recorded change of the system is put back.
pub fn cleanup_step_revert(change: &str) -> String {
    t("cleanup-step-revert", &[("change", change.into())])
}

/// A step of the plan: the app's preferences are cleared from the system (macOS).
pub fn cleanup_step_clear_domain(domain: &str) -> String {
    t("cleanup-step-clear-domain", &[("domain", domain.into())])
}

/// A step of the plan: a file or folder is deleted.
pub fn cleanup_step_delete(path: &std::path::Path) -> String {
    t("cleanup-step-delete", &[("path", shown_path(path))])
}

/// A step of the plan: a folder is deleted if it is empty.
pub fn cleanup_step_remove_if_empty(path: &std::path::Path) -> String {
    t(
        "cleanup-step-remove-if-empty",
        &[("path", shown_path(path))],
    )
}

/// A step of the plan: the shared temporary folder is listed for what the app left there.
pub fn cleanup_step_list_temp(path: &std::path::Path) -> String {
    t("cleanup-step-list-temp", &[("path", shown_path(path))])
}

/// A step of a kind this wording does not know.
pub fn cleanup_step_other() -> &'static str {
    t_static("cleanup-step-other")
}

/// 완전 삭제… did not start because the app cannot be moved to the trash from where it is: it
/// would have deleted the data and left the app. Nothing was changed.
pub fn removal_blocked(block: rf_platform::TrashBlock) -> &'static str {
    use rf_platform::TrashBlock;
    t_static(match block {
        TrashBlock::NotInBundle => "removal-blocked-not-in-bundle",
        TrashBlock::Translocated => "removal-blocked-translocated",
        TrashBlock::ReadOnlyVolume => "removal-blocked-read-only-volume",
        TrashBlock::FolderNotWritable => "removal-blocked-folder-not-writable",
    })
}

/// The settings could not be written for good before the removal went on.
pub fn removal_save_pending() -> &'static str {
    t_static("removal-save-pending")
}

/// The settings were copied to `copy`.
pub fn cleanup_backup_done(copy: &std::path::Path) -> String {
    t("cleanup-backup-done", &[("path", shown_path(copy))])
}

/// There was no settings file to back up.
pub fn cleanup_backup_none() -> &'static str {
    t_static("cleanup-backup-none")
}

/// The settings could not be copied to `to`; nothing was deleted (exit code 4).
pub fn cleanup_backup_failed(to: &std::path::Path, reason: &str) -> String {
    t(
        "cleanup-backup-failed",
        &[("path", shown_path(to)), ("reason", reason.into())],
    )
}

/// The clean removal could not run (the ledger file is refused, the lock cannot be taken).
pub fn cleanup_failed(reason: &str) -> String {
    t("cleanup-failed", &[("reason", reason.into())])
}

/// `n` changes of the system were put back.
pub fn cleanup_reverted(n: usize) -> String {
    t("cleanup-reverted", &[("count", count(n))])
}

/// A change of the system that could not be put back.
pub fn cleanup_revert_failed(change: &str, reason: &str) -> String {
    t(
        "cleanup-revert-failed",
        &[("change", change.into()), ("reason", reason.into())],
    )
}

/// Nothing but the saved keys was deleted, because a change of the system could not be put back.
pub fn cleanup_deletes_skipped() -> &'static str {
    t_static("cleanup-deletes-skipped")
}

/// A step that was done.
pub fn cleanup_done_line(step: &str) -> String {
    t("cleanup-done-line", &[("step", step.into())])
}

/// A step that was not done, and why.
pub fn cleanup_remaining_line(step: &str, reason: &str) -> String {
    t(
        "cleanup-remaining-line",
        &[("step", step.into()), ("reason", reason.into())],
    )
}

/// The clean removal is complete.
pub fn cleanup_complete() -> &'static str {
    t_static("cleanup-complete")
}

/// Part of the clean removal remains (exit code 5).
pub fn cleanup_partial() -> &'static str {
    t_static("cleanup-partial")
}

/// The line of the list in the window of 완전 삭제…: the app itself goes to the trash last.
pub fn removal_step_bundle(bundle: &std::path::Path) -> String {
    t("removal-step-bundle", &[("path", shown_path(bundle))])
}

/// The message `key` with the app's name as its `$app`.
fn of_app(key: &str) -> String {
    t(key, &[("app", rf_core::identity::DISPLAY_NAME.into())])
}

/// What the app's menu in the menu bar of macOS says, with the item that looks for a newer version
/// where the app does (`updates`) and the one that removes the app where it can (`removes`).
pub fn app_menu(updates: bool, removes: bool) -> AppMenuWords {
    AppMenuWords {
        about: of_app("app-menu-about"),
        updates: updates.then(|| t("app-menu-updates", &[])),
        services: t("app-menu-services", &[]),
        hide: of_app("app-menu-hide"),
        hide_others: t("app-menu-hide-others", &[]),
        show_all: t("app-menu-show-all", &[]),
        remove: removes.then(remove_app_menu),
        quit: of_app("app-menu-quit"),
    }
}

/// The item at the bottom of 보기 ▸ 설정 that removes the app (macOS).
pub fn remove_app_menu() -> String {
    of_app("removal-menu")
}

/// The title of the window of 완전 삭제….
pub fn removal_title() -> String {
    of_app("removal-title")
}

/// What the window of 완전 삭제… says before the list of what goes.
pub fn removal_message() -> String {
    of_app("removal-message")
}

/// The checkbox of the window of 완전 삭제…: the settings are copied to the documents folder
/// first, and nothing is deleted if that fails.
pub fn removal_backup_label() -> &'static str {
    t_static("removal-backup-label")
}

/// Under the list of the window of 완전 삭제…: what the checkbox does.
pub fn removal_backup_note() -> String {
    t(
        "removal-backup-note",
        &[("file", crate::removal::backup_file_name().into())],
    )
}

/// The button of the window of 완전 삭제… that deletes.
pub fn removal_button() -> &'static str {
    t_static("removal-button")
}

/// The title of the question when jobs run as 완전 삭제… is confirmed.
pub fn removal_jobs_title() -> &'static str {
    t_static("removal-jobs-title")
}

/// The question when `n` jobs run as 완전 삭제… is confirmed: they stop for good, or the
/// removal waits (취소).
pub fn removal_with_jobs(n: usize) -> String {
    t("removal-with-jobs", &[("count", count(n))])
}

/// The button that stops the jobs and goes on with 완전 삭제….
pub fn removal_jobs_button() -> &'static str {
    t_static("removal-jobs-button")
}

/// The list of what 완전 삭제… deletes could not be made; nothing was changed.
pub fn removal_plan_failed(reason: &str) -> String {
    t("removal-plan-failed", &[("reason", reason.into())])
}

/// What the window shows while 완전 삭제… works.
pub fn removing() -> String {
    of_app("removal-removing")
}

/// The title of the window that tells how far 완전 삭제… got when it stopped.
pub fn removal_stopped_title() -> &'static str {
    t_static("removal-stopped-title")
}

/// Said above the report when the app's data is partly or wholly gone and the app stays.
pub fn removal_stopped_note() -> &'static str {
    t_static("removal-stopped-note")
}

/// The app's data is gone, but the app could not be moved to the trash.
pub fn removal_not_trashed(reason: &str) -> String {
    t("removal-not-trashed", &[("reason", reason.into())])
}

/// The settings were copied to `copy` before 완전 삭제… went on.
pub fn removal_backup_done(copy: &std::path::Path) -> String {
    t("removal-backup-done", &[("path", shown_path(copy))])
}

/// The uninstaller of an installed app could not be started.
pub fn uninstaller_failed(reason: &str) -> String {
    t("removal-uninstaller-failed", &[("reason", reason.into())])
}

/// What is said of arguments `--cleanup` does not understand (exit code 2).
pub fn cleanup_usage() -> &'static str {
    t_static("cleanup-usage")
}

/// `--quit` could not find out whether the app runs, or have it end, for the reason given.
pub fn quit_failed(reason: &str) -> String {
    t("quit-failed", &[("reason", reason.into())])
}

/// How `--quit` is used.
pub fn quit_usage() -> &'static str {
    t_static("quit-usage")
}

/// The registration that puts the app in File Explorer's place was made (WINX-01).
pub fn winx_on() -> &'static str {
    t_static("winx-on")
}

/// The registration was put back: folders open in File Explorer again.
pub fn winx_off() -> &'static str {
    t_static("winx-off")
}

/// The app is the default file manager no more, so that the system's own is, unless another one had
/// been; or the app had not been (`changed` false).
pub fn system_explorer(changed: bool) -> &'static str {
    t_static(if changed {
        "system-explorer-back"
    } else {
        "system-explorer-already"
    })
}

/// The registration was made again with other options (Win+E도, the escape key).
pub fn winx_updated() -> &'static str {
    t_static("winx-updated")
}

/// The registration could not be changed, for `reason` (an error's line, in English).
pub fn winx_failed(reason: &str) -> String {
    t("winx-failed", &[("reason", reason.into())])
}

/// Why a portable copy does not offer the replacement (INST-06), and what `--winx` says there.
pub fn winx_portable() -> &'static str {
    t_static("winx-portable")
}

/// Why the replacement is not offered without the launcher beside the app.
pub fn winx_no_launcher() -> &'static str {
    t_static("winx-no-launcher")
}

/// The start put back the registration of a setting that was on, because the launcher is not
/// beside the app: the setting is off now.
pub fn winx_no_launcher_off() -> &'static str {
    t_static("winx-no-launcher-off")
}

/// The resident mode is on: the app starts at sign-in and stays in the tray or the menu bar
/// (WINX-04, MACX-06).
pub fn resident_on() -> &'static str {
    t_static("resident-on")
}

/// The resident mode is off again.
pub fn resident_off() -> &'static str {
    t_static("resident-off")
}

/// The start at sign-in could not be changed, for `reason` (an error's line, in English).
pub fn resident_failed(reason: &str) -> String {
    t("resident-failed", &[("reason", reason.into())])
}

/// The app is the file viewer of macOS now (MACX-01).
pub fn viewer_on() -> &'static str {
    t_static("viewer-on")
}

/// The app is not the file viewer of macOS any more.
pub fn viewer_off() -> &'static str {
    t_static("viewer-off")
}

/// The file viewer of macOS could not be changed, for `reason`, a line in English.
pub fn viewer_failed(reason: &str) -> String {
    t("viewer-failed", &[("reason", reason.into())])
}

/// What a copy of the app that cannot start at sign-in says of the resident mode: a portable one,
/// which never changes the system (INST-06), and one that macOS would not find again.
pub fn resident_blocked() -> &'static str {
    t_static("resident-blocked")
}

/// What `--resident-setting` says on a system that has no resident mode (exit code 2).
pub fn resident_not_here() -> &'static str {
    t_static("resident-not-here")
}

/// What is said of `--resident-setting` with arguments other than `on` or `off` (exit code 2),
/// with its exit codes.
pub fn resident_usage() -> &'static str {
    t_static("resident-usage")
}

/// What `--winx` says on a system other than Windows (exit code 2).
pub fn winx_not_here() -> &'static str {
    t_static("winx-not-here")
}

/// The title of the window of a newer version.
pub fn update_title() -> &'static str {
    t_static("update-title")
}

/// What the window of a newer version says: the app's name with the `new` version, and the
/// `current` one.
pub fn update_message(new: &Version, current: &Version) -> String {
    t(
        "update-message",
        &[
            ("app", rf_core::identity::DISPLAY_NAME.into()),
            ("new", new.to_string().into()),
            ("current", current.to_string().into()),
        ],
    )
}

/// The line of the window of a newer version that says why it is not installed here.
pub fn update_why(why: NoInstall) -> &'static str {
    match why {
        NoInstall::Unsigned => t_static("update-why-unsigned"),
        NoInstall::Invalid => t_static("update-why-invalid"),
        NoInstall::PageOnly => t_static("update-why-page-only"),
    }
}

/// The button of the window of a newer version that downloads and installs it, and starts the
/// app again.
pub fn update_install_button() -> &'static str {
    t_static("update-install-button")
}

/// The button of the window of a newer version that opens its page.
pub fn update_page_button() -> &'static str {
    t_static("update-page-button")
}

/// The button of the window of a newer version that closes it and does nothing.
pub fn update_later_button() -> &'static str {
    t_static("update-later-button")
}

/// What the window that asks again says when the installer is downloaded while a window shows
/// something else.
pub fn update_downloaded() -> &'static str {
    t_static("update-downloaded")
}

/// Why a release's page was not opened: its address is not a release page on GitHub.
pub fn update_not_release_page() -> &'static str {
    t_static("update-not-release-page")
}

/// The notice of 지금 확인 when there is no newer version than `current`.
pub fn update_latest(current: &Version) -> String {
    t("update-latest", &[("current", current.to_string().into())])
}

/// Why a check or a download failed, by the kind of `error`, in the app's words (its own text is
/// for the log).
pub fn update_error(error: &UpdateError) -> &'static str {
    match error {
        UpdateError::NoCurl => t_static("update-error-curl"),
        UpdateError::Network(_) => t_static("update-error-network"),
        UpdateError::Format(_) => t_static("update-error-format"),
        UpdateError::Signature(_) => t_static("update-error-signature"),
        UpdateError::Version(_) => t_static("update-error-version"),
        UpdateError::Mismatch(_) => t_static("update-error-mismatch"),
        UpdateError::Io(_) => t_static("update-error-io"),
        UpdateError::Stopped => t_static("update-error-stopped"),
    }
}

/// The notice of 지금 확인 when the check failed with `error`.
pub fn update_check_failed(error: &UpdateError) -> String {
    t(
        "update-check-failed",
        &[("why", update_error(error).into())],
    )
}

/// What shows while the new version downloads.
pub fn update_downloading() -> &'static str {
    t_static("update-downloading")
}

/// The notice when the new version's download failed with `error`.
pub fn update_download_failed(error: &UpdateError) -> String {
    t(
        "update-download-failed",
        &[("why", update_error(error).into())],
    )
}

/// The notice when the update was not handed over, for `reason`: the downloaded installer did
/// not start (Windows), or the new version could not be readied beside the app or its helper did
/// not start (macOS, Linux). The app goes on.
pub fn update_installer_failed(reason: &str) -> String {
    t("update-installer-failed", &[("reason", reason.into())])
}

/// The notice when the browser did not open the new version's page, for `reason`.
pub fn update_page_failed(reason: &str) -> String {
    t("update-page-failed", &[("reason", reason.into())])
}

/// What the window says while the update is handed over (`update::install`), before the app
/// ends.
pub fn update_starting() -> &'static str {
    t_static("update-starting")
}

/// What `--winx` and `--resident-setting` say while the app runs (exit code 3).
pub fn winx_app_running() -> &'static str {
    t_static("winx-app-running")
}

/// What `--winx` and `--resident-setting` say when the settings file cannot be read (exit code
/// 1).
pub fn winx_settings_unreadable() -> &'static str {
    t_static("winx-settings-unreadable")
}

/// What is said of `--winx` with arguments other than `on` or `off` (exit code 2), with its exit
/// codes.
pub fn winx_usage() -> &'static str {
    t_static("winx-usage")
}

/// What is said of arguments the app does not understand as it starts (exit code 2): its command
/// line, `[--select <path>]… [--place home|this-pc|trash|last] [<path>] | --wine` (WINX-05).
pub fn start_usage() -> &'static str {
    t_static("startup-usage")
}

/// The title of the window that says the app could not start.
pub fn startup_failed() -> &'static str {
    t_static("startup-failed")
}

/// Why the app could not start: the window system or the renderer failed.
pub fn no_window() -> &'static str {
    t_static("startup-no-window")
}

/// Why the app could not start: the folders it keeps its settings and job journal in cannot
/// be found or made.
pub fn no_app_folders(kind: ErrorKind) -> String {
    with_reason("startup-no-app-folders", kind)
}

/// Why the app could not start: the lock of the job journal's folder could not be taken.
pub fn lock_failed(kind: ErrorKind) -> String {
    with_reason("startup-lock-failed", kind)
}

/// The notice when the job journal could not be read or written: the jobs run on, but one
/// that a crash cuts off may not be offered again.
pub fn journal_error() -> &'static str {
    t_static("job-journal-error")
}

/// What the job panel shows under a job's bar: `3 / 12 항목 · 48 MB/s · 남은 시간 약 20초 ·
/// 대기 중인 작업 1개`. Each part shows only when it is known: the items once the plan has
/// counted them, the speed once it is measured (never, of a job whose speed tells nobody
/// anything), the time left, and the queue when jobs wait in it.
pub fn job_progress(
    done_items: u64,
    total_items: u64,
    bytes_per_sec: u64,
    eta: Option<Duration>,
    queued: usize,
) -> String {
    let mut parts = Vec::new();
    if total_items > 0 {
        parts.push(t(
            "job-progress-items",
            &[
                ("done", number(done_items.min(total_items))),
                ("total", number(total_items)),
            ],
        ));
    }
    if bytes_per_sec > 0 {
        parts.push(t(
            "job-speed",
            &[("speed", format_size(bytes_per_sec).into())],
        ));
    }
    if let Some(eta) = eta.filter(|eta| !eta.is_zero()) {
        parts.push(time_left(eta));
    }
    if queued > 0 {
        parts.push(t("job-progress-queued", &[("count", count(queued))]));
    }
    parts.join(" · ")
}

/// `progress` ([`job_progress`]) of a job that is reading a copy back to compare it: `확인하는 중 ·
/// 3 / 12 항목 · 48 MB/s`.
pub fn job_checking(progress: &str) -> String {
    let checking = t_static("job-checking");
    if progress.is_empty() {
        checking.to_owned()
    } else {
        format!("{checking} · {progress}")
    }
}

/// `남은 시간 약 20초`, `약 3분`, `약 1시간 5분`: rounded up, so that the time never reads as
/// shorter than it is.
pub fn time_left(eta: Duration) -> String {
    let secs = eta.as_secs() + u64::from(eta.subsec_nanos() > 0);
    let about = if secs < 60 {
        t("duration-seconds", &[("seconds", number(secs))])
    } else if secs < 3600 {
        t(
            "duration-minutes",
            &[("minutes", number(secs.div_ceil(60)))],
        )
    } else {
        let minutes = secs.div_ceil(60);
        hours_minutes(minutes / 60, minutes % 60)
    };
    t("job-time-left", &[("time", about.into())])
}

/// `hours` hours and `minutes` minutes, without the minutes when there are none: `1시간 5분`,
/// `2시간`.
fn hours_minutes(hours: u64, minutes: u64) -> String {
    match minutes {
        0 => t("duration-hours", &[("hours", number(hours))]),
        minutes => t(
            "duration-hours-minutes",
            &[("hours", number(hours)), ("minutes", number(minutes))],
        ),
    }
}

/// How many cells of a file's name the row of a running job shows at most: a longer name is
/// shortened in the middle. It fits the job panel's window of its own at its narrowest
/// (520px, a line of 480px), at the 8px a cell of the small font takes at most.
pub const JOB_FILE_CELLS: usize = 60;

/// The file a job works on now, as its row names it: the name of `path` (not its folders,
/// which the row's first line tells of), a long one shortened in the middle so that its
/// beginning and its extension both stay in view.
pub fn job_current(path: &VPath) -> String {
    clip_middle(&name_of(path), JOB_FILE_CELLS)
}

/// What the row of a job that waits in the queue says after `대기 중`: what it will do and on
/// what (`detail`, [`job_detail`]), as `복사 · assets → 백업`; the work alone for a job whose
/// items are not known.
pub fn queued_detail(work: JobWork, detail: &str) -> String {
    if detail.is_empty() {
        work.noun().to_owned()
    } else {
        format!("{} · {detail}", work.noun())
    }
}

/// The title of the window the job panel shows in when it is not under the panes (LAY-09).
pub fn job_window_title() -> String {
    of_app("job-window-title")
}

/// The notice when the window of the job panel could not be opened: the panel shows under the
/// panes again.
pub fn job_window_failed() -> &'static str {
    t_static("job-window-failed")
}

/// The progress line of a job that is still counting what it will do.
pub fn job_planning() -> &'static str {
    t_static("job-planning")
}

/// The progress line of a job that waits for the user to answer its question.
pub fn job_waiting() -> &'static str {
    t_static("job-waiting")
}

/// The progress line of a job that waits for a drive or a network folder that went away.
pub fn job_away() -> &'static str {
    t_static("job-away")
}

/// What a job that ended did, in the job panel's 최근 완료 (XFER-14): `복사 12개 · 건너뜀 1개 ·
/// 오류 0개 · 평균 48 MB/s · 걸린 시간 1분 20초`. The speed, the bytes moved over the whole
/// job's time, shows only for a job that moved bytes.
pub fn job_report(
    work: JobWork,
    done: u64,
    skipped: u64,
    failed: usize,
    average_speed: Option<u64>,
    elapsed: Duration,
) -> String {
    let mut parts = vec![
        work.says("job-report-done", &[("count", number(done))]),
        t("job-report-skipped", &[("count", number(skipped))]),
        t("job-report-failed", &[("count", count(failed))]),
    ];
    if let Some(speed) = average_speed {
        parts.push(t(
            "job-report-speed",
            &[("speed", format_size(speed).into())],
        ));
    }
    parts.push(t("job-report-took", &[("time", took(elapsed).into())]));
    parts.join(" · ")
}

/// How long a job took: `1초 미만`, `12초`, `1분 20초`, `2분`, `1시간 5분`, in whole seconds.
pub fn took(elapsed: Duration) -> String {
    let secs = elapsed.as_secs();
    match secs {
        0 => t_static("duration-under-a-second").to_owned(),
        1..60 => t("duration-seconds", &[("seconds", number(secs))]),
        60..3600 => match secs % 60 {
            0 => t("duration-minutes", &[("minutes", number(secs / 60))]),
            rest => t(
                "duration-minutes-seconds",
                &[("minutes", number(secs / 60)), ("seconds", number(rest))],
            ),
        },
        _ => hours_minutes(secs / 3600, secs / 60 % 60),
    }
}

/// The notice of a log saved as `name` (XFER-14's 로그 저장).
pub fn log_saved(name: &str) -> String {
    t("job-log-saved", &[("name", name.into())])
}

/// The notice of a log that could not be saved, for an error of `kind`.
pub fn log_failed(kind: ErrorKind) -> String {
    with_reason("job-log-failed", kind)
}

/// The notice of the file `name` that is the user's own theme from now on (THEME-05).
pub fn theme_file_taken(name: &str) -> String {
    t("theme-file-taken", &[("name", name.into())])
}

/// The notice of the theme that shows, saved as the file `name`.
pub fn theme_file_saved(name: &str) -> String {
    t("theme-file-saved", &[("name", name.into())])
}

/// The notice of a theme that could not be saved as a file.
pub fn theme_file_not_saved(kind: ErrorKind) -> String {
    with_reason("theme-file-not-saved", kind)
}

/// Why a file is not the user's own theme now: a key it is about is named as the file has it.
pub fn theme_file_refused(why: &Refused) -> String {
    // The key may be anything that is in the file.
    let about = |key: &'static str, name: &str| {
        let shown = name.chars().filter(|c| !c.is_control());
        t(key, &[("key", shown.take(60).collect::<String>().into())])
    };
    match why {
        Refused::Io(kind) => with_reason("theme-file-unread", *kind),
        Refused::NotKept(kind) => theme_file_not_saved(*kind),
        Refused::TooLarge => t("theme-file-large", &[]),
        Refused::Tokens(ThemeError::Syntax(_)) => t("theme-file-syntax", &[]),
        Refused::Tokens(ThemeError::Missing(key)) => about("theme-file-missing", key),
        Refused::Tokens(ThemeError::Unknown(key)) => about("theme-file-unknown", key),
        Refused::Tokens(ThemeError::Invalid { key, .. }) => about("theme-file-invalid", key),
        Refused::Faint(key) => about("theme-file-faint", key),
    }
}

/// The notice at the start when the user's own theme is chosen and cannot be read any more.
pub fn theme_file_left() -> &'static str {
    t_static("theme-file-left")
}

/// The title of the destination picker that chooses where a job's log goes (PICK-09).
pub fn pick_log_title() -> &'static str {
    t_static("pick-log-title")
}

/// The head of the quick target of the app's own folder for logs.
pub fn pick_log_folder() -> &'static str {
    t_static("pick-log-folder")
}

/// The picker's confirm button when it chooses where a log goes.
pub fn pick_log_confirm() -> &'static str {
    t_static("pick-log-confirm")
}

/// The picker's line under its title when it chooses where the log of a job goes: how the job
/// ended (`title`) and what it worked on (`detail`).
pub fn pick_log_summary(title: &str, detail: &str) -> String {
    if detail.is_empty() {
        title.to_owned()
    } else {
        format!("{title} · {detail}")
    }
}

/// The title of the system's notification of a job that ended while the window was not in
/// front (XFER-14): `복사를 마쳤습니다 · 항목 12개`, the job having been asked to act on `items`
/// items, `failed` of which it could not process; `None` for a job the user cancelled.
pub fn job_notice(work: JobWork, outcome: Outcome, items: usize, failed: usize) -> Option<String> {
    Some(match outcome {
        Outcome::Completed => work.says("job-notice-done", &[("count", count(items))]),
        Outcome::CompletedWithErrors => {
            work.says("job-notice-done-with-errors", &[("failed", count(failed))])
        }
        Outcome::Cancelled => return None,
        Outcome::Aborted => work.says("job-aborted", &[]),
        _ => work.says("job-ended", &[]),
    })
}

/// What the last notification adds after the window's jobs went on in the tray and all of them
/// have ended: the app has ended too.
pub fn all_jobs_done() -> &'static str {
    t_static("tray-all-done")
}

/// What the last notification adds after the window's jobs went on in the tray and all of them
/// have ended, some of them with items they could not process: the window shows them.
pub fn all_jobs_done_with_failures() -> &'static str {
    t_static("tray-all-done-with-failures")
}

/// The notice of a window that stays shown because it could not make the tray icon.
pub fn tray_unavailable() -> &'static str {
    t_static("tray-unavailable")
}

/// The button of the question before the window closes while jobs run that keeps them going
/// behind the system's tray icon (Windows) or menu bar icon (macOS), on `os`.
pub fn continue_in_tray(os: Os) -> &'static str {
    t_static(match os {
        Os::MacOs => "tray-continue-menu-bar",
        Os::Windows | Os::Other => "tray-continue",
    })
}

/// What the question before the window closes while jobs run asks when the jobs can go on
/// behind the tray icon (XFER-15), on `os`.
pub fn quit_or_tray(os: Os) -> &'static str {
    t_static(match os {
        Os::MacOs => "tray-ask-menu-bar",
        Os::Windows | Os::Other => "tray-ask",
    })
}

/// The tooltip of the tray icon while the jobs go on behind it: `app`, then each job a worker
/// has taken up, three at most, with how far it has got (`복사 중 25%`), and the first one's
/// progress line; `대기 중` before any has started.
pub fn tray_status(app: &str, rows: &[JobRow]) -> String {
    let mut lines = vec![app.to_owned()];
    if rows.is_empty() {
        lines.push(t_static("job-queued").to_owned());
    }
    for row in rows.iter().take(3) {
        lines.push(format!("{} {}", row.title, percent(row.fraction)));
    }
    if let Some(row) = rows.first().filter(|row| !row.progress.is_empty()) {
        lines.push(row.progress.clone());
    }
    lines.join("\n")
}

/// `fraction` (0 to 1) as a whole percent, rounded down: `25%`.
pub fn percent(fraction: f32) -> String {
    let hundredths = fraction.clamp(0.0, 1.0) * 100.0;
    let whole = (0..=100_u8)
        .rev()
        .find(|&step| f32::from(step) <= hundredths)
        .unwrap_or(0);
    format!("{whole}%")
}

/// What a job works on, beside its title in the job panel: `assets → 백업` for a transfer (the
/// item, or `항목 3개`, and the name of the target folder, as the 화면 사양 shows it), the item
/// or the count for a delete, `a.txt → b.txt` for a rename, `새 폴더 → 작업` for a create, and
/// the count for an undo.
pub fn job_detail(spec: &JobSpec) -> String {
    detail(spec, name_of)
}

/// [`job_detail`] with each folder shown by `folder`.
fn detail(spec: &JobSpec, folder: impl Fn(&VPath) -> String) -> String {
    match spec {
        // Where it is copied to is the app's own affair.
        JobSpec::Transfer(transfer) if transfer.to_open => items_named(
            &transfer
                .items
                .iter()
                .map(|item| &item.source)
                .collect::<Vec<_>>(),
        ),
        JobSpec::Transfer(transfer) => {
            let names: Vec<&VPath> = transfer.items.iter().map(|item| &item.source).collect();
            let target = transfer
                .items
                .first()
                .and_then(|item| item.target.parent())
                .map(|target| folder(&target));
            match target {
                Some(target) => format!("{} → {target}", items_named(&names)),
                None => items_named(&names),
            }
        }
        JobSpec::Delete(delete) => items_named(&delete.paths.iter().collect::<Vec<_>>()),
        JobSpec::DeleteCopies(delete) => items_named(
            &delete
                .copies
                .iter()
                .map(|c| &c.made.path)
                .collect::<Vec<_>>(),
        ),
        JobSpec::Rename { from, to } => format!("{} → {}", name_of(from), name_of(to)),
        JobSpec::ComposeNames { items, .. } => items_named(&items.iter().collect::<Vec<_>>()),
        JobSpec::RenameMany { items, .. } => match items.as_slice() {
            [one] => format!("{} → {}", name_of(&one.path), one.name),
            many => item_count(many.len()),
        },
        JobSpec::Create { parent, name, .. } => {
            format!("{} → {}", name.to_string_lossy(), folder(parent))
        }
        JobSpec::MakeFolders { parent, names } => {
            let made = match names.as_slice() {
                [one] => one.to_string_lossy().into_owned(),
                many => t("job-make-folders", &[("count", count(many.len()))]),
            };
            format!("{made} → {}", folder(parent))
        }
        // The archive with its folder, as a target of a copy.
        JobSpec::Pack(pack) => {
            let names: Vec<&VPath> = pack.sources.iter().collect();
            format!("{} → {}", items_named(&names), folder(&pack.target))
        }
        JobSpec::Convert(convert) => items_named(&convert.sources.iter().collect::<Vec<_>>()),
        // The two folders, and which way it goes.
        JobSpec::Sync(sync) => {
            let made = sync.work.copies.iter().map(|copy| &copy.to);
            let made = made.chain(sync.work.folders.iter().map(|made| &made.to));
            let mut changed = made.chain(sync.work.deletes.iter().map(|delete| &delete.path));
            let to_left = |path: &VPath| path.starts_with(&sync.left);
            let first = changed.next().map(to_left);
            let one_way = first.filter(|first| changed.all(|path| to_left(path) == *first));
            let (left, right) = (folder(&sync.left), folder(&sync.right));
            match one_way {
                Some(true) => format!("{right} → {left}"),
                Some(false) => format!("{left} → {right}"),
                None => format!("{left} ↔ {right}"),
            }
        }
        JobSpec::Dedupe(dedupe) => {
            let go = dedupe.alike.iter().flat_map(|alike| &alike.go);
            items_named(&go.map(|item| &item.path).collect::<Vec<_>>())
        }
        JobSpec::Undo(record) => item_count(record.item_count()),
        // The items of the trash by the names they had (NAV-16).
        JobSpec::RestoreFromTrash { items } => {
            trash_items_named(&items.iter().map(|(item, _)| item).collect::<Vec<_>>())
        }
        JobSpec::DeleteFromTrash { items } => trash_items_named(&items.iter().collect::<Vec<_>>()),
        // A kind of job added after this was written.
        _ => String::new(),
    }
}

/// [`items_named`] of items of the trash, by the names they had there.
fn trash_items_named(items: &[&rf_vfs::TrashItem]) -> String {
    match items {
        [one] => one.name.to_string_lossy().into_owned(),
        many => item_count(many.len()),
    }
}

/// The notice when items cannot be copied or moved at all (a volume root, a name the target
/// cannot take): `복사하거나 옮길 수 없습니다: 쓸 수 없는 이름이나 경로입니다`.
pub fn cannot_transfer(kind: ErrorKind) -> String {
    with_reason("error-cannot-transfer", kind)
}

/// Why the clipboard did not take or give what was asked: the system has no clipboard for it
/// (text on Linux), or another app held it or the system refused.
pub fn clipboard_failed(failure: ClipboardFailure) -> &'static str {
    t_static(match failure {
        ClipboardFailure::Unsupported => "clipboard-unsupported",
        ClipboardFailure::Unavailable => "clipboard-unavailable",
    })
}

/// A paste with no files or folders on the clipboard (text, an image, nothing).
pub fn nothing_to_paste() -> &'static str {
    t_static("paste-nothing")
}

/// A paste of a cut the user cancelled with Esc, which the clipboard still holds: nothing
/// moves.
pub fn cut_cancelled() -> &'static str {
    t_static("paste-cut-cancelled")
}

/// A paste whose `n` paths of the clipboard all name no folder or file it can take (a device
/// or a volume of Windows, a file URL of another computer on macOS): nothing is pasted.
pub fn clipboard_skipped(n: usize) -> String {
    t("paste-all-skipped", &[("count", count(n))])
}

/// A paste of a folder into itself or into a folder inside it.
pub fn paste_into_itself() -> &'static str {
    t_static("paste-into-itself")
}

/// A paste of items cut, into the folder they are in already: nothing moves.
pub fn paste_already_here() -> &'static str {
    t_static("paste-already-here")
}

/// The same cut pasted again while its first paste still moves the items.
pub fn paste_moving() -> &'static str {
    t_static("paste-moving")
}

/// A cut cancelled with Esc that the clipboard could not drop (another app held it): a paste
/// in another app could still move the items.
pub fn clipboard_not_emptied() -> &'static str {
    t_static("clipboard-not-emptied")
}

/// A paste that left out `n` paths of the clipboard, which name no folder or file it can take
/// (a device or a volume of Windows, a file URL of another computer on macOS).
pub fn paste_left_out(n: usize) -> String {
    t("paste-left-out", &[("count", count(n))])
}

/// What the app asked of the system ([`ShellWork`](crate::state::ShellWork)), for the notice
/// when it was not done.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShellAction {
    /// 연결 프로그램으로 열기.
    OpenWith,
    /// 관리자 권한으로 실행.
    RunAsAdmin,
    /// 터미널에서 열기.
    Terminal,
    /// 탐색기로 열기 (Finder에서 열기).
    SystemFiles,
    /// OS 속성 창 열기.
    SystemProperties,
    /// The system's own menu of items (Windows': Shift+F10, 더 많은 옵션 표시).
    SystemMenu,
    /// 공유… (macOS).
    Share,
    /// 시스템 설정 열기, where the user lets the app read a folder (macOS).
    PrivacySettings,
}

/// The notice when the system did not do `action` on `os`: it does not do it there
/// (`이 시스템에서는 OS 속성 창을 지원하지 않습니다`; for a terminal, none was found), macOS did
/// not let the app control Finder, or else what went wrong
/// (`터미널을 열지 못했습니다: 찾을 수 없습니다`).
pub fn shell_failed(action: ShellAction, kind: ErrorKind, os: Os) -> String {
    let unsupported = match action {
        ShellAction::OpenWith => "shell-open-with-unsupported",
        ShellAction::RunAsAdmin => "shell-run-as-admin-unsupported",
        ShellAction::Terminal => "shell-terminal-unsupported",
        ShellAction::SystemFiles => "shell-system-files-unsupported",
        ShellAction::SystemProperties => "shell-properties-unsupported",
        ShellAction::SystemMenu => "shell-system-menu-unsupported",
        ShellAction::Share => "shell-share-unsupported",
        ShellAction::PrivacySettings => "shell-settings-unsupported",
    };
    match (action, kind) {
        (_, ErrorKind::Unsupported) => t(unsupported, &[(OS_ARG, os_arg(os))]),
        (ShellAction::SystemProperties, ErrorKind::PermissionDenied) if os == Os::MacOs => {
            t("shell-finder-not-allowed", &[(OS_ARG, os_arg(os))])
        }
        (action, kind) => {
            let failed = match action {
                ShellAction::OpenWith => "shell-open-with-failed",
                ShellAction::RunAsAdmin => "shell-run-as-admin-failed",
                ShellAction::Terminal => "shell-terminal-failed",
                ShellAction::SystemFiles => "shell-system-files-failed",
                ShellAction::SystemProperties => "shell-properties-failed",
                ShellAction::SystemMenu => "shell-system-menu-failed",
                ShellAction::Share => "shell-share-failed",
                ShellAction::PrivacySettings => "shell-settings-failed",
            };
            t(
                failed,
                &[(OS_ARG, os_arg(os)), ("reason", error_kind(kind).into())],
            )
        }
    }
}

/// 꺼내기 of the drive `name` has to wait for a job of the app's.
pub fn eject_after_job(name: &str) -> String {
    t("eject-after-job", &[("name", name.into())])
}

/// A job was not started: the disk it would work on is being ejected.
pub fn eject_under_way() -> &'static str {
    t_static("eject-under-way")
}

/// The drive `name` is being ejected: what waits is written to it, so that it is not to be unplugged.
pub fn eject_going(name: &str) -> String {
    t("eject-going", &[("name", name.into())])
}

/// The drive `name` stays, for this app was started from it.
pub fn eject_runs_here(name: &str) -> String {
    t("eject-runs-here", &[("name", name.into())])
}

/// The drive `name` has been ejected, and what the user can do with it now.
pub fn eject_done(name: &str, ejected: Ejected) -> String {
    let done = match ejected {
        Ejected::Free => "eject-done",
        Ejected::Unmounted => "eject-gone",
    };
    t(done, &[("name", name.into())])
}

/// Nobody knows whether all is written to the drive `name`, whose ejection has no answer.
pub fn eject_unfinished(name: &str) -> String {
    t("eject-unfinished", &[("name", name.into())])
}

/// Why the drive `name` was not ejected.
pub fn eject_failed(name: &str, error: &EjectError) -> String {
    let name = ("name", name.into());
    match error {
        EjectError::InUse { by: Some(program) } => {
            t("eject-in-use-by", &[name, ("program", program.into())])
        }
        EjectError::InUse { by: None } => t("eject-in-use", &[name]),
        EjectError::Stays => t("eject-stays", &[name]),
        EjectError::Unfinished => t("eject-unfinished", &[name]),
        EjectError::Other(error) => {
            let kind = rf_core::error::io_kind(error.kind());
            t("eject-failed", &[name, ("reason", error_kind(kind).into())])
        }
    }
}

/// 관리자 권한으로 실행 refused for a batch file whose path `cmd.exe` would read as a command
/// (`rf_platform::shell::elevation`).
pub fn batch_path_refused() -> &'static str {
    t_static("shell-batch-path-refused")
}

/// The link chosen leads elsewhere than the command wants: to no folder, for a terminal or the
/// system's file manager (`folder`), or to no file, for 연결 프로그램 and 관리자 권한으로 실행. A dangling link leads to
/// neither.
pub fn link_elsewhere(folder: bool) -> &'static str {
    t_static(if folder {
        "shell-link-not-folder"
    } else {
        "shell-link-not-file"
    })
}

/// The system knows no app that opens the file (연결 프로그램, macOS).
pub fn no_apps() -> &'static str {
    t_static("shell-no-apps")
}

/// An app of the menu of 연결 프로그램: its name, and `(기본)` after the system's default one.
pub fn app_title(app: &App) -> String {
    if app.default {
        t("shell-app-default", &[("name", app.name.as_str().into())])
    } else {
        app.name.clone()
    }
}

/// `항목 3개`.
pub fn item_count(n: usize) -> String {
    t("count-items", &[("count", count(n))])
}

/// The name of the one item in `paths`, or the count of them.
fn items_named(paths: &[&VPath]) -> String {
    match paths {
        [one] => name_of(one),
        many => item_count(many.len()),
    }
}

/// The last part of `path` (the name of the file for an archive), or the whole path for another
/// root.
fn name_of(path: &VPath) -> String {
    path.shown_name().map_or_else(
        || path.to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// The notice of a transfer or a trash that ended as asked, `n` items at its top level:
/// `항목 3개를 이동했습니다`. When its conflict policy left items out, the numbers are of every
/// item it went through (`done` made, `skipped` left out): `항목 3개 중 1개를 복사했습니다 ·
/// 2개 건너뜀`, or `항목 3개를 건너뛰었습니다` when it made none.
pub fn items_done(work: JobWork, n: usize, done: u64, skipped: u64) -> String {
    done_with(work.arg(), n, done, skipped)
}

/// The notice of a move that a drag made and that ended without failures (DND-07), as
/// [`items_done`] says the others: `항목 3개를 옮겼습니다`.
pub fn dragged_move_done(n: usize, done: u64, skipped: u64) -> String {
    done_with(FluentValue::from("drag"), n, done, skipped)
}

/// [`items_done`] of the work `work` as the messages' `$work` selects it, which may also be
/// `drag` for a move a drag made (`옮겼습니다`).
fn done_with(work: FluentValue<'static>, n: usize, done: u64, skipped: u64) -> String {
    match (done, skipped) {
        (_, 0) => t("job-items-done", &[("work", work), ("count", count(n))]),
        (0, skipped) => t("job-items-skipped", &[("count", number(skipped))]),
        (done, skipped) => t(
            "job-items-partly-done",
            &[
                ("work", work),
                ("count", number(done.saturating_add(skipped))),
                ("done", number(done)),
                ("skipped", number(skipped)),
            ],
        ),
    }
}

/// The notice of a trash job that ended: what went to the trash (`trashed` items), and what
/// the location deleted for good instead (`gone`), which nothing brings back.
pub fn trash_done(trashed: usize, gone: usize) -> String {
    match (trashed, gone) {
        (trashed, 0) => items_done(JobWork::Trash, trashed, 0, 0),
        (0, gone) => t("job-trash-all-gone", &[("count", count(gone))]),
        (trashed, gone) => t(
            "job-trash-some-gone",
            &[("count", count(trashed)), ("gone", count(gone))],
        ),
    }
}

/// The notice of a job some items of which failed: `항목 2개를 처리하지 못했습니다`.
pub fn items_failed(n: usize) -> String {
    t("job-items-failed", &[("count", count(n))])
}

/// The notice of a job that was stopped at a failed item (중단 in the window that asks about
/// it, XFER-09) or by an error: that it was stopped, how many items failed, and that the
/// `left` items after them were not processed (`None`: how many cannot be told; `Some(0)`: it
/// stopped at its last item). `복사를 중단했습니다 · 실패 1개 · 남은 항목 2개는 처리하지 않았습니다`.
pub fn job_stopped(work: JobWork, failed: usize, left: Option<u64>) -> String {
    let mut parts = vec![
        work.says("job-stopped", &[]),
        t("job-stopped-failed", &[("count", count(failed))]),
    ];
    match left {
        Some(0) => {}
        Some(left) => parts.push(t("job-stopped-left", &[("count", number(left))])),
        None => parts.push(t_static("job-stopped-left-unknown").to_owned()),
    }
    parts.join(" · ")
}

/// The first line of the window of failed items of such a job: the items below are where it
/// stopped, what came after them was not processed, and the window has no 다시 시도, which
/// would try the listed items alone.
pub fn job_stopped_note(work: JobWork, left: Option<u64>) -> String {
    match left {
        Some(0) => work.says("job-stopped-note-last", &[]),
        Some(left) => work.says("job-stopped-note-left", &[("count", number(left))]),
        None => work.says("job-stopped-note", &[]),
    }
}

/// `text`, the notice of a job that ended, and how many of its items (`gone`) the location
/// deleted for good when they were to go to the trash, which nothing brings back: `복사를
/// 되돌렸습니다 · 1개는 휴지통 대신 영구 삭제되었습니다`. `text` as it is for none.
pub fn and_gone(text: String, gone: usize) -> String {
    if gone == 0 {
        text
    } else {
        format!(
            "{text} · {}",
            t("job-gone-instead", &[("count", count(gone))])
        )
    }
}

/// The notice of an undo that ended as asked, naming the work it reversed from its record:
/// `이동을 되돌렸습니다`.
pub fn undone(record: &UndoRecord) -> String {
    let work = match record {
        UndoRecord::Copied { by, .. } => match by {
            CopiedBy::Copy => JobWork::Copy,
            CopiedBy::Unpack => JobWork::Unpack,
            CopiedBy::Pack => JobWork::Pack,
            CopiedBy::Convert => JobWork::Convert,
        },
        UndoRecord::Moved { .. } => JobWork::Move,
        UndoRecord::Trashed { .. } => JobWork::Trash,
        UndoRecord::RenamedMany { items } if joins_letters(items) => JobWork::Compose,
        UndoRecord::Renamed { .. } | UndoRecord::RenamedMany { .. } => JobWork::Rename,
        UndoRecord::FoldersMade { at } if at.len() > 1 => {
            return t("job-undone", &[("work", "folders".into())]);
        }
        UndoRecord::Created { .. } | UndoRecord::FoldersMade { .. } => JobWork::Create,
        UndoRecord::LinksMade { .. } => JobWork::Link,
        UndoRecord::Synced { by, .. } => match by {
            SyncedBy::Sync => JobWork::Sync,
            SyncedBy::Links => JobWork::HardLink,
        },
        // The record of an undo, or one added after this was written.
        _ => JobWork::Other,
    };
    work.says("job-undone", &[])
}

/// The notice of an undo that left `n` of the folders it was to take away, as they are not empty any more:
/// `비어 있지 않은 폴더 2개는 남겨 두었습니다`.
pub fn folders_kept(n: usize) -> String {
    t("undo-folders-kept", &[("count", count(n))])
}

/// Whether the names of `items` had or have split letters, and nothing else about them has changed: the
/// record of a job that joined them, of its undo or of its redo.
fn joins_letters(items: &[MovedItem]) -> bool {
    let is = |split: Option<&OsStr>, joined: Option<&OsStr>| {
        split.and_then(rf_vfs::composed).as_deref() == joined && joined.is_some()
    };
    items.iter().all(|item| {
        let (from, to) = (item.from.file_name(), item.to.file_name());
        is(from, to) || is(to, from)
    })
}

/// What gave the names of `renamed`, and the items by these names: a `redo` gives back those before.
fn names_given(renamed: &[MovedItem], redo: bool) -> (&'static str, Vec<&VPath>) {
    let given = renamed
        .iter()
        .map(|item| if redo { &item.from } else { &item.to })
        .collect();
    let label = if joins_letters(renamed) {
        t_static("history-compose")
    } else {
        t_static("history-rename")
    };
    (label, given)
}

/// The notice of a rename or a create (`spec`) that failed, with why: `이름을 바꾸지 못했습니다:
/// 같은 이름의 항목이 이미 있습니다`; a create names what it made, `새 파일을 만들지 못했습니다:
/// …` or `새 폴더를 …`.
pub fn name_refused(spec: &JobSpec, failure: &ItemFailure) -> String {
    let reason = ("reason", item_failure(failure).into());
    match spec {
        JobSpec::Create { kind, .. } => {
            let kind = match kind {
                CreateKind::File => "file",
                CreateKind::Dir => "folder",
            };
            t("job-create-refused", &[("kind", kind.into()), reason])
        }
        _ => t("job-rename-refused", &[reason]),
    }
}

/// Why one item failed: its [`failure_reason`] when the job refused it, else the
/// [`error_kind`] of the error. What cannot be done with an archive is to read it, or to unpack an
/// item in it.
pub fn item_failure(failure: &ItemFailure) -> String {
    if let Some(reason) = &failure.reason {
        return failure_reason(reason);
    }
    let source = failure.source.as_ref();
    match source.and_then(VPath::holder) {
        Some(archive) if failure.kind == ErrorKind::Unsupported => {
            let whole = source == Some(&VPath::archive(&archive));
            t_static(if whole {
                "failure-no-archive"
            } else {
                "failure-compressed-unknown"
            })
            .to_owned()
        }
        _ => error_kind(failure.kind).to_owned(),
    }
}

/// One line of the window of failed items: the item and why (`/home/me/a.txt: 권한이
/// 없습니다`). The item is the source, or the target when there is no source, with its whole
/// path: two failed items can differ only in the middle of their paths, so nothing is left out
/// (the window wraps a long line).
pub fn failure_line(failure: &ItemFailure) -> String {
    let why = item_failure(failure);
    match failure.source.as_ref().or(failure.target.as_ref()) {
        Some(path) => format!("{path}: {why}"),
        None => why,
    }
}

/// The name of a file that a job made at `path`, or all of the path when no pane shows its folder.
fn named(path: &VPath, shown: bool) -> String {
    if shown {
        name_of(path)
    } else {
        path.to_string()
    }
}

/// The notice of an archive that a job made: its name, with its folder unless that is `shown`, and how
/// many items are not in it.
pub fn packed(outputs: &[VPath], left_out: usize, shown: bool) -> String {
    let first = outputs.first().map(|path| named(path, shown));
    let name = ("name", first.unwrap_or_default().into());
    match outputs.len() {
        _ if left_out > 0 => t("job-packed-without", &[("count", count(left_out)), name]),
        0 | 1 => t("job-packed", &[name]),
        pieces => t("job-packed-pieces", &[("count", count(pieces)), name]),
    }
}

/// The notice of an archive that could not be made, with why: `압축 파일을 만들지 못했습니다:
/// 디스크에 빈 공간이 부족합니다`.
pub fn pack_refused(failure: &ItemFailure) -> String {
    t(
        "job-pack-refused",
        &[("reason", item_failure(failure).into())],
    )
}

/// The notice of the files that a job made of `sources` files (CONV), and how many of these
/// (`failures`) it could not: `만들었습니다: 보고서.pdf`, with its folder unless that is `shown`. When it
/// made none, why, of one; `None` when there are several reasons, which the list tells. Of `partly`
/// sources something is not in what was made.
pub fn converted(
    outputs: &[VPath],
    failures: &[&ItemFailure],
    sources: usize,
    partly: usize,
    shown: bool,
) -> Option<String> {
    let made = ("count", count(outputs.len()));
    Some(match (outputs, failures) {
        ([], [one]) => {
            let why = item_failure(one);
            let why = match &one.source {
                Some(source) if sources > 1 => format!("{}: {why}", name_of(source)),
                _ => why,
            };
            t("job-convert-refused", &[("reason", why.into())])
        }
        ([], _) => return None,
        ([one], []) if partly > 0 => t(
            "job-converted-partly",
            &[("name", named(one, shown).into())],
        ),
        ([one], []) => t("job-converted", &[("name", named(one, shown).into())]),
        (_, []) if partly > 0 => t(
            "job-converted-many-partly",
            &[made, ("partly", count(partly))],
        ),
        (_, []) => t("job-converted-many", &[made]),
        _ => t(
            "job-converted-without",
            &[made, ("failed", count(failures.len()))],
        ),
    })
}

/// The title of the window of items that were made without something of their sources.
pub fn partly_title() -> &'static str {
    t_static("job-partly-title")
}

/// The title of the window of failed items.
pub fn failures_title() -> &'static str {
    t_static("job-failures-title")
}

/// The label of the toast's button that undoes the job it tells of.
pub fn undo_action() -> &'static str {
    t_static("toast-undo")
}

/// The label of the toast's button that shows the failed items.
pub fn details_action() -> &'static str {
    t_static("toast-details")
}

/// The notice when the toast's job is no longer the next one to undo.
pub fn undo_order() -> &'static str {
    t_static("undo-order")
}

/// The notice when an undo or a redo is asked for while one is under way: one runs at a time.
pub fn undo_busy() -> &'static str {
    t_static("undo-busy")
}

// ---- 되돌리기 기록 (OPS-12) ----

/// How many rows of each list the 되돌리기 기록 shows at most; the engine keeps more
/// ([`rf_jobs::UNDO_LIMIT`]).
pub const HISTORY_SHOWN: usize = 50;

/// Why a record of the history can no longer be undone (or done again), as far as the folders
/// on screen tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stale {
    /// An item the undo works on is gone.
    Missing,
    /// A copied item is not as the copy left it.
    Changed,
}

/// The head of the group in the job panel.
pub fn history_head(n: usize) -> String {
    t("history-head", &[("count", count(n))])
}

/// The head of the list of what can be undone.
pub fn history_undo_section(n: usize) -> String {
    t("history-undo-section", &[("count", count(n))])
}

/// The head of the list of what can be done again.
pub fn history_redo_section(n: usize) -> String {
    t("history-redo-section", &[("count", count(n))])
}

/// How many cells the name of an item takes at most in a row of the history.
const HISTORY_NAME_CELLS: usize = 28;

/// The cells the text of a filter takes at most in the status line.
const STATUS_FILTER_CELLS: usize = 20;

/// What the record does, short. With `redo` false it tells what the job did, as the list of
/// what can be undone shows it (`이름 바꾸기: a.txt → b.txt`); with `redo` true it tells what
/// the record's own undo does, which is what a row of the list of what can be done again
/// stands for: its button runs that undo.
pub fn history_action(record: &UndoRecord, redo: bool) -> String {
    fn named(path: &VPath) -> String {
        clip_middle(&name_of(path), HISTORY_NAME_CELLS)
    }
    fn folder_of(path: &VPath) -> String {
        path.parent().map_or_else(String::new, |parent| {
            clip_middle(&name_of(&parent), HISTORY_NAME_CELLS)
        })
    }
    /// The one name among `paths`, or the count of them.
    fn items(paths: &[&VPath]) -> String {
        match paths {
            [one] => named(one),
            many => t("history-items", &[("count", count(many.len()))]),
        }
    }
    /// Items of the trash, by where they were.
    fn originals(trashed: &[rf_jobs::TrashedItem]) -> String {
        items(
            &trashed
                .iter()
                .map(|item| &item.original)
                .collect::<Vec<_>>(),
        )
    }
    // The head of the row, then what it was done to.
    let put = |label: &str, what: String| format!("{label}: {what}");
    let make = |kind: &CreateKind, path: &VPath| {
        let label = t_static(match kind {
            CreateKind::File => "history-new-file",
            CreateKind::Dir => "history-new-folder",
        });
        put(label, named(path))
    };
    match (record, redo) {
        (UndoRecord::Renamed { from, to }, false) => put(
            t_static("history-rename"),
            format!("{} → {}", named(from), named(to)),
        ),
        (UndoRecord::Renamed { from, to }, true) => put(
            t_static("history-rename"),
            format!("{} → {}", named(to), named(from)),
        ),
        (UndoRecord::RenamedMany { items: renamed }, redo) => {
            let (label, given) = names_given(renamed, redo);
            put(label, items(&given))
        }
        (UndoRecord::Moved { moves, .. }, redo) => {
            let moved: Vec<&VPath> = moves
                .iter()
                .map(|item| if redo { &item.from } else { &item.to })
                .collect();
            let into = moved.first().map(|path| folder_of(path));
            put(
                t_static("history-move"),
                format!("{} → {}", items(&moved), into.unwrap_or_default()),
            )
        }
        (UndoRecord::Copied { created, by, .. }, false) => {
            let made: Vec<&VPath> = created.iter().map(|item| &item.path).collect();
            let into = created
                .first()
                .map(|item| folder_of(&item.path))
                .unwrap_or_default();
            put(copied_by(*by), format!("{} → {into}", items(&made)))
        }
        (UndoRecord::Copied { created, .. }, true) => put(
            t_static("history-to-trash"),
            items(&created.iter().map(|item| &item.path).collect::<Vec<_>>()),
        ),
        (UndoRecord::Created { path, kind }, false)
        | (UndoRecord::Removed { path, kind }, true) => make(kind, path),
        (UndoRecord::Created { path, .. }, true) | (UndoRecord::Removed { path, .. }, false) => {
            put(t_static("history-delete"), named(path))
        }
        (UndoRecord::FoldersMade { at }, redo) => folders_row(at, !redo),
        (UndoRecord::FoldersRemoved { at }, redo) => folders_row(at, redo),
        (UndoRecord::Trashed { items: trashed }, false)
        | (UndoRecord::Restored { items: trashed }, true) => {
            put(t_static("history-to-trash"), originals(trashed))
        }
        (UndoRecord::Trashed { items: trashed }, true)
        | (UndoRecord::Restored { items: trashed }, false) => {
            put(t_static("history-from-trash"), originals(trashed))
        }
        (UndoRecord::LinksMade { at: links }, false)
        | (UndoRecord::LinksRemoved { links }, true) => put(
            t_static("history-link"),
            items(&links.iter().map(|(link, _, _)| link).collect::<Vec<_>>()),
        ),
        (UndoRecord::LinksMade { at: links }, true)
        | (UndoRecord::LinksRemoved { links }, false) => put(
            t_static("history-unlink"),
            items(&links.iter().map(|(link, _, _)| link).collect::<Vec<_>>()),
        ),
        // One way as the other, both folders change, and so do the names of files alike.
        (UndoRecord::Synced { items: all, by, .. }, _) => put(
            synced_by(*by),
            t("history-items", &[("count", count(*all))]),
        ),
        // A record added after this was written.
        _ => t_static("history-other").to_owned(),
    }
}

/// The row of a job that `made` the folders `at`, or took them away. One is a new folder as any other.
fn folders_row(at: &[VPath], made: bool) -> String {
    let what = match at {
        [one] => clip_middle(&name_of(one), HISTORY_NAME_CELLS),
        many if made => return t("undo-folders-made", &[("count", count(many.len()))]),
        many => t("history-items", &[("count", count(many.len()))]),
    };
    let label = t_static(if made {
        "history-new-folder"
    } else {
        "history-delete"
    });
    format!("{label}: {what}")
}

/// What the row of a record that `by` left begins with.
fn copied_by(by: CopiedBy) -> &'static str {
    t_static(match by {
        CopiedBy::Copy => "history-copy",
        CopiedBy::Unpack => "history-unpack",
        CopiedBy::Pack => "history-pack",
        CopiedBy::Convert => "history-convert",
    })
}

/// What the row of a record that `by` left begins with.
fn synced_by(by: SyncedBy) -> &'static str {
    t_static(match by {
        SyncedBy::Sync => "history-sync",
        SyncedBy::Links => "history-hardlink",
    })
}

/// `text` shortened in the middle to at most `max` cells with `…`, at whole characters, so that
/// the end of a name (its extension) stays in view.
fn clip_middle(text: &str, max: usize) -> String {
    if text_cells(text) <= max {
        return text.to_owned();
    }
    let room = max.saturating_sub(1);
    let (head_room, tail_room) = (room.div_ceil(2), room / 2);
    let mut head = String::new();
    let mut used = 0;
    for c in text.chars() {
        let width = char_cells(c);
        if used + width > head_room {
            break;
        }
        head.push(c);
        used += width;
    }
    let mut tail: Vec<char> = Vec::new();
    let mut used = 0;
    for c in text.chars().rev() {
        let width = char_cells(c);
        if used + width > tail_room {
            break;
        }
        tail.push(c);
        used += width;
    }
    tail.reverse();
    format!("{head}…{}", tail.into_iter().collect::<String>())
}

/// `text` shortened at the end to at most `max` cells with `…`, at whole characters.
fn clip_end(text: &str, max: usize) -> String {
    if text_cells(text) <= max {
        return text.to_owned();
    }
    let mut kept = String::new();
    let mut used = 0;
    for c in text.chars() {
        let width = char_cells(c);
        if used + width > max.saturating_sub(1) {
            break;
        }
        kept.push(c);
        used += width;
    }
    kept.push('…');
    kept
}

/// The second line of a row of the history: why it may not run (`stale`), else that it is the
/// `next` one of its list, else why it waits. A row that may not run still has its button when it
/// is the next one: the folders on screen can lag behind the disk, and the undo looks again
/// itself.
pub fn history_note(redo: bool, next: bool, stale: Option<Stale>) -> String {
    t_static(match (stale, next, redo) {
        (Some(Stale::Missing), _, false) => "history-missing-undo",
        (Some(Stale::Missing), _, true) => "history-missing-redo",
        (Some(Stale::Changed), _, false) => "history-changed-undo",
        (Some(Stale::Changed), _, true) => "history-changed-redo",
        (None, true, false) => "history-next-undo",
        (None, true, true) => "history-next-redo",
        (None, false, false) => return undo_order().to_owned(),
        (None, false, true) => "history-redo-first",
    })
    .to_owned()
}

/// The time of a row: `14:32` for today (the day of `now` in `tz`), `10월 30일 14:32` before.
/// Nothing for a record whose time is not known (the epoch).
pub fn history_time(at: SystemTime, now: SystemTime, tz: &TimeZone) -> String {
    if at <= SystemTime::UNIX_EPOCH {
        return String::new();
    }
    let Ok(stamp) = Timestamp::try_from(at) else {
        return String::new();
    };
    let when = tz.to_datetime(stamp);
    let hour_minute = style().time(when);
    let today = Timestamp::try_from(now).map(|now| tz.to_datetime(now).date());
    if today.is_ok_and(|today| today == when.date()) {
        hour_minute
    } else {
        t(
            "history-time-day",
            &[
                ("month", number(u64::from(when.month().unsigned_abs()))),
                ("day", number(u64::from(when.day().unsigned_abs()))),
                ("time", hour_minute.into()),
            ],
        )
    }
}

/// The label of a row's button.
pub fn history_button(redo: bool) -> &'static str {
    t_static(if redo {
        "history-redo-button"
    } else {
        "history-undo-button"
    })
}

/// The default name of a new folder.
pub fn new_folder_name() -> &'static str {
    t_static("name-new-folder")
}

/// The title of the window that asks for a new folder's name.
pub fn new_folder_title() -> &'static str {
    t_static("name-new-folder-title")
}

/// The default name of a new empty text file (새 파일 ▸ 빈 텍스트 파일, OPS-01): File Explorer's
/// "새 텍스트 문서.txt" in the words of this app's menu.
pub fn new_file_name() -> &'static str {
    t_static("name-new-file")
}

/// The title of the window that asks for a new file's name.
pub fn new_file_title() -> &'static str {
    t_static("name-new-file-title")
}

/// The line of a folder in the visit history's menu (NAV-04): its name, and the folder it is in
/// (`parent`, its middle left out when it is long), so that two folders of one name tell apart;
/// a root, which is in no folder, by its name alone. A menu item has no description of its own
/// for a screen reader, so the folder it is in is in the line itself.
pub fn history_entry(name: &str, parent: Option<&str>) -> String {
    match parent {
        Some(parent) => format!("{name} — {parent}"),
        None => name.to_owned(),
    }
}

/// The title of the window that asks for an item's new name.
pub fn rename_title() -> &'static str {
    t_static("name-rename-title")
}

/// The warning under a name that holds a character no name may have on this system.
pub fn name_has_character(c: char) -> String {
    t("name-has-character", &[("char", quote_char(c).into())])
}

/// The warning under `.` or `..`, which name the folder itself and its parent.
pub fn name_is_dots() -> &'static str {
    t_static("name-is-dots")
}

/// The title of the confirmation before a permanent delete.
pub fn delete_permanently_title() -> &'static str {
    t_static("delete-permanently-title")
}

/// The label of the button that deletes for good.
pub fn delete_permanently_button() -> &'static str {
    t_static("delete-permanently-button")
}

/// The title of the window that asks before the split letters of names are joined (I18N-04).
pub fn compose_title() -> &'static str {
    t_static("compose-title")
}

/// Its button.
pub fn compose_button() -> &'static str {
    t_static("compose-button")
}

/// Its question when `n` of the items chosen have split names.
pub fn compose_names(n: usize) -> String {
    t("compose-names", &[("count", count(n))])
}

/// Its question when none has, for the names in the `n` folders among them.
pub fn compose_in_folders(n: usize) -> String {
    t("compose-in-folders", &[("count", count(n))])
}

/// Its checkbox: the names of all that is in the folders chosen too.
pub fn compose_inside() -> &'static str {
    t_static("compose-inside")
}

/// The notice of a job that gave `n` items other names: `이름 12개를 바꿨습니다`.
pub fn renamed(n: u64) -> String {
    t("names-renamed", &[("count", number(n))])
}

/// The notice of a job that joined the letters of `n` names, or found none to join.
pub fn composed(n: u64) -> String {
    match n {
        0 => t_static("compose-nothing").to_owned(),
        n => t("compose-done", &[("count", number(n))]),
    }
}

/// The question before a permanent delete the user asked for (Shift+Delete): what goes and
/// that nothing brings it back.
pub fn delete_permanently(n: usize) -> String {
    t("delete-permanently", &[("count", count(n))])
}

/// The question before 다시 시도 deletes for good again the `n` items a permanent delete could
/// not delete (XFER-09): that it skips the trash and that nothing brings them back.
pub fn retry_delete_for_good(n: usize) -> String {
    t("retry-delete-for-good", &[("count", count(n))])
}

/// The question before items of the trash are deleted for good (휴지통 ▸ 영구 삭제…, NAV-16):
/// how many, their size when the trash knows it for every one, and that nothing brings them
/// back.
pub fn delete_from_trash(n: usize, size: Option<u64>) -> String {
    sized("trash-delete-items", "trash-delete-items-sized", n, size)
}

/// The title and the button of the question before the trash is emptied.
pub fn empty_trash_title() -> &'static str {
    t_static("trash-empty-title")
}

/// The question before the trash is emptied (휴지통 비우기…): how many items it holds as the
/// list was read for the question, their size when the trash knows it for every one, and that
/// nothing brings them back.
pub fn empty_trash(n: usize, size: Option<u64>) -> String {
    sized("trash-empty", "trash-empty-sized", n, size)
}

/// The message `key` of `n` items, or `with_size` with their size (`1.2 MB`) when it is known.
fn sized(key: &str, with_size: &str, n: usize, size: Option<u64>) -> String {
    match size {
        Some(size) => t(
            with_size,
            &[("count", count(n)), ("size", format_size(size).into())],
        ),
        None => t(key, &[("count", count(n))]),
    }
}

/// The notice when 휴지통 비우기… is asked for again while it reads the trash for its question.
pub fn reading_trash() -> &'static str {
    t_static("trash-reading")
}

/// The notice after 휴지통 비우기… deleted `n` of the items its question counted: what came to the
/// trash since stays, so it says how many went, or no number when others had taken them all.
pub fn trash_emptied(n: u64) -> String {
    t("trash-emptied", &[("count", number(n))])
}

/// What the strip above the trash's list says it holds: how many items, and their size when the
/// trash knows it for every one (`항목 12개 · 1.2 GB`), or that it is empty.
pub fn trash_note(sum: &TrashSum) -> String {
    if sum.items == 0 {
        return trash_already_empty().to_owned();
    }
    sized("trash-note", "trash-note-sized", sum.items, sum.bytes)
}

/// `text`, the notice after 모두 복원, and how many items (`stay`) it left in the trash, which does
/// not keep where they were; `text` as it is for none.
pub fn and_stay(text: String, stay: usize) -> String {
    if stay == 0 {
        text
    } else {
        format!("{text} · {}", t("trash-stay", &[("count", count(stay))]))
    }
}

/// The notice when 휴지통 비우기… finds the trash empty, and the strip's note then.
pub fn trash_already_empty() -> &'static str {
    t_static("trash-already-empty")
}

/// The notice when the trash could not be read for 휴지통 비우기…, with why.
pub fn trash_unreadable(kind: ErrorKind) -> String {
    with_reason("trash-unreadable", kind)
}

/// The notice when 복원 is asked for items whose original place the trash does not keep (macOS,
/// or a record that cannot be read): only 위치를 골라 꺼내기… can take them out.
pub fn restore_place_unknown() -> &'static str {
    t_static("trash-place-unknown")
}

/// The notice after a restore that put every item back: how many, and where to (`to`, the name
/// of the one folder they went into; none when they went to several, each to its own).
pub fn restored(n: usize, to: Option<&str>) -> String {
    match to {
        Some(folder) => t(
            "trash-restored-to",
            &[("count", count(n)), ("folder", folder.into())],
        ),
        None => t("trash-restored", &[("count", count(n))]),
    }
}

/// The notice after a restore of which some items found their original folder gone: they stay
/// in the trash, and the toast's button finds them another place.
pub fn restore_folders_gone(n: usize) -> String {
    t("trash-folders-gone", &[("count", count(n))])
}

/// The notice when 위치를 골라 꺼내기… is asked for items that lie in the trashes of more than
/// one volume: a restore renames, so no one folder can take them all.
pub fn restore_from_two_volumes() -> &'static str {
    t_static("trash-restore-two-volumes")
}

/// The label of the button that takes items out of the trash to a folder the user chooses.
pub fn restore_elsewhere_action() -> &'static str {
    t_static("trash-restore-elsewhere")
}

/// The notice when an item of the trash is opened (Enter, a double click): it is opened once it
/// is back.
pub fn trash_item_not_opened() -> &'static str {
    t_static("trash-item-not-opened")
}

/// The notice when a drive of 내 PC cannot be opened: its row stands for no drive the sidebar
/// knows (any more).
pub fn drive_gone() -> &'static str {
    t_static("computer-drive-gone")
}

/// The disks `names` came while the app runs.
pub fn disks_came(names: &str) -> String {
    t("disk-came", &[("name", names.into())])
}

/// The label of the button that opens the disk that came.
pub fn disk_open_action() -> &'static str {
    t_static("disk-came-open")
}

/// The label of the button that shows all drives, after several came.
pub fn disks_open_action() -> &'static str {
    t_static("disk-came-computer")
}

/// What a command could not do in a place of the shell (NAV-16): the trash and the computer are
/// lists, not folders, and nothing is made, renamed, copied, read or moved in them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Blocked {
    NewFolder,
    NewFile,
    Paste,
    Rename,
    Link,
    Copy,
    Cut,
    Transfer,
    CopyPath,
    Properties,
    OpenWith,
    Terminal,
    SystemFiles,
    Preview,
    Share,
    Delete,
    Favorite,
    FlatView,
    Search,
    Pack,
    Collect,
    /// To give a label or a tag.
    Sticker,
}

impl Blocked {
    /// Whether it cannot be done in an archive either: it needs a file of the disk, or would change
    /// the archive and that takes no changes (`changes`).
    pub fn in_archive(self, changes: bool) -> bool {
        match self {
            Blocked::NewFolder
            | Blocked::NewFile
            | Blocked::Paste
            | Blocked::Rename
            | Blocked::Cut
            | Blocked::Delete => !changes,
            Blocked::Link
            | Blocked::OpenWith
            | Blocked::Terminal
            | Blocked::SystemFiles
            | Blocked::Share
            | Blocked::Pack
            | Blocked::Collect
            | Blocked::Sticker
            | Blocked::Favorite => true,
            Blocked::Copy
            | Blocked::Transfer
            | Blocked::CopyPath
            | Blocked::Properties
            | Blocked::Preview
            | Blocked::FlatView
            | Blocked::Search => false,
        }
    }
}

/// The notice when a command does nothing in the trash or the computer, and what is possible
/// there: `휴지통에서는 새 폴더를 만들 수 없습니다. 항목은 복원하거나 영구 삭제할 수 있습니다.`
pub fn shell_blocked(place: ShellPlace, what: Blocked) -> String {
    let place = match place {
        ShellPlace::Trash => "trash",
        ShellPlace::Computer => "computer",
    };
    blocked(place, what)
}

/// The notice when a command does nothing in an archive: `이 압축 파일 안에서는 이름을 바꿀 수
/// 없습니다. 폴더에 있는 ZIP과 7z(나뉜 것 제외)만 안을 고칠 수 있습니다.`
pub fn archive_blocked(what: Blocked) -> String {
    blocked("archive", what)
}

/// The notice when `what` cannot be done at `place`, as the message's `$place` selects it.
fn blocked(place: &'static str, what: Blocked) -> String {
    let what = match what {
        Blocked::NewFolder => "new_folder",
        Blocked::NewFile => "new_file",
        Blocked::Paste => "paste",
        Blocked::Rename => "rename",
        Blocked::Link => "link",
        Blocked::Copy => "copy",
        Blocked::Cut => "cut",
        Blocked::Transfer => "transfer",
        Blocked::CopyPath => "copy_path",
        Blocked::Properties => "properties",
        Blocked::OpenWith => "open_with",
        Blocked::Terminal => "terminal",
        Blocked::SystemFiles => "system_files",
        Blocked::Preview => "preview",
        Blocked::Share => "share",
        Blocked::Delete => "delete",
        Blocked::Favorite => "favorite",
        Blocked::FlatView => "flat_view",
        Blocked::Search => "search",
        Blocked::Pack => "pack",
        Blocked::Collect => "collect",
        Blocked::Sticker => "sticker",
    };
    t(
        "shell-blocked",
        &[("place", place.into()), ("what", what.into())],
    )
}

/// The notice when a command would make an item in a list of what is below a folder (the flat
/// view, what a search found), and the way back to the folder, by its key `up`: `하위 폴더까지
/// 모은 목록에는 새 폴더를 만들 수 없습니다. 위로(Alt+↑)를 누르면 폴더로 돌아갑니다.`
pub fn deep_blocked(what: Blocked, up: &str) -> String {
    let what = match what {
        Blocked::NewFolder => "new_folder",
        Blocked::NewFile => "new_file",
        _ => "paste",
    };
    t("deep-blocked", &[("what", what.into()), ("key", up.into())])
}

/// The notice when the folder of the item `name` was opened from a list of what is below another
/// (파일 위치 열기) and does not show it, for it is hidden, and what shows it: 숨김 파일 보기, by
/// its key. `protected`: the system's own files do not show with that either.
pub fn location_hidden(name: &str, protected: bool, key: &str) -> String {
    if protected {
        t("location-protected", &[("name", name.into())])
    } else {
        t(
            "location-hidden",
            &[("name", name.into()), ("key", key.into())],
        )
    }
}

/// What a list of what is below a folder is, over it and in the visit history's menu: `하위 항목
/// 모아 보기` for the flat view, with or without the folders. `named`: the name that the user gave a label.
pub fn deep_title<'n>(asked: &Asked, named: impl Fn(Label) -> Option<&'n str>) -> String {
    match asked {
        Asked::Flat(Flat::Files) => t_static("deep-title-files").to_owned(),
        Asked::Flat(Flat::All) => t_static("deep-title-items").to_owned(),
        Asked::Flat(Flat::ByFolder) => t_static("deep-title-by-folder").to_owned(),
        Asked::Search(search) => search_title(search, named),
    }
}

/// What a search looks for, in the order of the window's fields: `찾기: 보고서, 문서, 10 MB 이상,
/// 수정한 날짜 2026-12-01부터`.
fn search_title<'n>(search: &Search, named: impl Fn(Label) -> Option<&'n str>) -> String {
    let form = &search.form;
    let mut parts = Vec::new();
    if search.query.name.is_some() {
        parts.push(form.name.trim().to_owned());
    }
    if search.query.content.is_some() {
        let text = form.content.as_str();
        parts.push(t("search-part-content", &[("text", text.into())]));
    }
    if form.kind != SearchKind::All {
        parts.push(search_kind(form.kind).to_owned());
    }
    if let Some(sought) = &search.sought {
        match sought.label {
            SearchLabel::Any => {}
            SearchLabel::Some => parts.push(t_static("search-part-labels").to_owned()),
            SearchLabel::Is(label) => {
                let name = label_name(label, named(label));
                parts.push(t("search-part-label", &[("name", name.into())]));
            }
        }
        let tags = sought.tags.iter();
        parts.extend(tags.map(|tag| t("search-part-tag", &[("name", tag.text().into())])));
    }
    let size = search.query.size;
    let bytes = |bytes: u64| format_size(bytes).into();
    match (size.min, size.max) {
        (Some(min), Some(max)) if min != max => parts.push(t(
            "search-part-size-between",
            &[("min", bytes(min)), ("max", bytes(max))],
        )),
        (Some(min), Some(_)) => parts.push(format_size(min)),
        (Some(min), None) => parts.push(t("search-part-size-from", &[("size", bytes(min))])),
        (None, Some(max)) => parts.push(t("search-part-size-to", &[("size", bytes(max))])),
        (None, None) => {}
    }
    if let Some(when) = search_days(search) {
        let by = if form.by_created {
            "created"
        } else {
            "modified"
        };
        parts.push(t(
            "search-part-time",
            &[("by", by.into()), ("when", when.into())],
        ));
    }
    for (chosen, name) in [
        (form.readonly, t_static("attribute-read-only")),
        (form.hidden, t_static("attribute-hidden")),
        (form.system, t_static("attribute-system")),
    ] {
        if chosen {
            parts.push(name.to_owned());
        }
    }
    if let Some(depth) = search.depth {
        parts.push(t("search-part-depth", &[("depth", number(depth.into()))]));
    }
    if search.excluded.is_some() {
        let names = form.excluded.trim();
        parts.push(t("search-part-excluded", &[("names", names.into())]));
    }
    t("search-title", &[("what", parts.join(", ").into())])
}

/// The days of a search: `2026-12-01`, `2026-12-01~2026-12-22`, `2026-12-01부터`; `None` for any.
fn search_days(search: &Search) -> Option<String> {
    let text = |day: jiff::civil::Date| day.to_string().into();
    Some(match search.days {
        (Some(from), Some(until)) if from != until => t(
            "search-part-between",
            &[("from", text(from)), ("until", text(until))],
        ),
        (Some(day), Some(_)) => day.to_string(),
        (Some(from), None) => t("search-part-from", &[("day", text(from))]),
        (None, Some(until)) => t("search-part-until", &[("day", text(until))]),
        (None, None) => return None,
    })
}

/// A kind of items as the search window offers it.
fn search_kind(kind: SearchKind) -> &'static str {
    t_static(match kind {
        SearchKind::All => "search-kind-all",
        SearchKind::Files => "search-kind-files",
        SearchKind::Folders => "search-kind-folders",
        SearchKind::Documents => "search-kind-documents",
        SearchKind::Pictures => "search-kind-pictures",
        SearchKind::Videos => "search-kind-videos",
        SearchKind::Audio => "search-kind-audio",
        SearchKind::Archives => "search-kind-archives",
    })
}

/// A label as the search window offers it, `named` by the user.
pub fn search_label<'n>(label: SearchLabel, named: impl Fn(Label) -> Option<&'n str>) -> String {
    match label {
        SearchLabel::Any => t_static("search-label-any").to_owned(),
        SearchLabel::Some => t_static("search-label-some").to_owned(),
        SearchLabel::Is(label) => label_name(label, named(label)),
    }
}

/// Where the search window looks, under its title: `사진부터 그 아래 폴더까지`.
pub fn search_place(folder: &str) -> String {
    t("search-place", &[("folder", folder.into())])
}

/// Why the fields of the search window ask for nothing it can look for.
pub fn search_problem(error: SearchError) -> String {
    match error {
        SearchError::Pattern(field, problem) => {
            let field = match field {
                SearchField::Name => "name",
                SearchField::Content => "content",
                _ => "excluded",
            };
            let problem = pattern_problem(problem);
            t(
                "search-wrong-pattern",
                &[("field", field.into()), ("problem", problem.into())],
            )
        }
        SearchError::Size(_) => t_static("search-wrong-size").to_owned(),
        SearchError::SizeOrder => t_static("search-wrong-size-order").to_owned(),
        SearchError::Date(_) => t_static("search-wrong-date").to_owned(),
        SearchError::DateOrder => t_static("search-wrong-date-order").to_owned(),
        SearchError::Depth => t_static("search-wrong-depth").to_owned(),
        SearchError::Tag => tag_problem(TagProblem::TooLong),
        SearchError::FolderAsFile => t_static("search-wrong-folder").to_owned(),
        SearchError::Nothing => t_static("search-nothing").to_owned(),
    }
}

/// The words of this language that the fields of the search window take beside the English ones,
/// each a list with commas between them: the bytes of a size, 오늘 and 어제, what comes after a
/// while ago, the units of a while, and what follows the numbers of a date.
pub(crate) fn search_word_bytes() -> &'static str {
    t_static("search-word-bytes")
}

pub(crate) fn search_word_today() -> &'static str {
    t_static("search-word-today")
}

pub(crate) fn search_word_yesterday() -> &'static str {
    t_static("search-word-yesterday")
}

pub(crate) fn search_word_ago() -> &'static str {
    t_static("search-word-ago")
}

pub(crate) fn search_word_days() -> &'static str {
    t_static("search-word-days")
}

pub(crate) fn search_word_weeks() -> &'static str {
    t_static("search-word-weeks")
}

pub(crate) fn search_word_months() -> &'static str {
    t_static("search-word-months")
}

pub(crate) fn search_word_years() -> &'static str {
    t_static("search-word-years")
}

pub(crate) fn search_word_date_marks() -> &'static str {
    t_static("search-word-date-marks")
}

/// The name of such a list of the folder `name`, on its tab and in the visit history's menu:
/// `사진 (하위 폴더까지)`, `사진 (찾기)`.
pub fn deep_place(name: &str, asked: &Asked) -> String {
    let key = match asked {
        Asked::Flat(_) => "deep-place-flat",
        Asked::Search(_) => "deep-place-search",
    };
    t(key, &[("name", name.into())])
}

/// What the 경로 column of such a list says of an item in the folder itself, whose way from there
/// is empty: `이 폴더`.
pub fn deep_here() -> &'static str {
    t_static("deep-here")
}

/// How far such a list is, beside its title: how many items it has (`rows`, or what the walk
/// under way has found), the folders read while the walk is on its way or once the user stopped
/// it, that it stopped at its most, and what could not be read.
pub fn deep_note(deep: &Deep, rows: usize) -> String {
    let found = |n: usize| t("deep-found", &[("count", count(n))]);
    let folders = number(deep.folders());
    match deep.walk() {
        Walk::Going => {
            [found(deep.found()), t("deep-going", &[("count", folders)])].join(STATUS_SEPARATOR)
        }
        Walk::Stopped => {
            [found(rows), t("deep-stopped", &[("count", folders)])].join(STATUS_SEPARATOR)
        }
        Walk::Ended(walked) => {
            let mut parts = vec![found(rows)];
            if walked.limited {
                // By folder, the heads count too, and the rows do not tell how many there are.
                let key = if *deep.asked() == Asked::Flat(Flat::ByFolder) {
                    "deep-limited-folders"
                } else {
                    "deep-limited"
                };
                parts.push(t(key, &[("count", count(MAX_FOUND))]));
            }
            if walked.unread_folders > 0 {
                parts.push(t(
                    "deep-unread-folders",
                    &[("count", number(walked.unread_folders))],
                ));
            }
            if walked.unread_files > 0 {
                parts.push(t(
                    "deep-unread-files",
                    &[("count", number(walked.unread_files))],
                ));
            }
            parts.join(STATUS_SEPARATOR)
        }
    }
}

/// What such a list says in the place of its rows when it has none: nothing found yet, or
/// nothing there.
pub fn deep_empty(deep: &Deep) -> &'static str {
    t_static(match (deep.walk(), deep.asked()) {
        (Walk::Going, _) => "deep-empty-going",
        (_, Asked::Flat(Flat::Files | Flat::ByFolder)) => "deep-empty-files",
        (_, Asked::Flat(Flat::All)) => "deep-empty-items",
        (_, Asked::Search(_)) => "deep-empty-search",
    })
}

/// What shows beside the pointer of a drag over the 휴지통 of the sidebar: a drop there sends
/// the items to the trash.
pub fn drop_to_trash() -> &'static str {
    t_static("drop-to-trash")
}

/// The question when the folder's location has no trash (OPS-03): the items would go for
/// good, which only the user may choose.
pub fn trash_unavailable(n: usize) -> String {
    t("trash-unavailable", &[("count", count(n))])
}

/// The question when the trash refused some items of a trash job: they are still there, and
/// would go for good.
pub fn trash_refused(n: usize) -> String {
    t("trash-refused", &[("count", count(n))])
}

/// The question before items of an archive are deleted: no trash keeps them.
pub fn delete_in_archive(n: usize) -> String {
    t("delete-in-archive", &[("count", count(n))])
}

/// What the confirmation after an undo of a copy says first, once a worker has found every
/// copy's original as it was: the trash refused the copies, and nothing is lost without them.
pub fn copies_refused() -> &'static str {
    t_static("copies-refused")
}

/// The question of that confirmation, under the copies' paths.
pub fn delete_copies(n: usize) -> String {
    t("copies-delete", &[("count", count(n))])
}

/// The toast once the copies an undo could not trash are deleted for good: the copy is undone.
pub fn copies_deleted(n: usize) -> String {
    t("copies-deleted", &[("count", count(n))])
}

/// The toast when the copies an undo could not trash were all gone by the time their delete
/// ran: nothing was deleted, and the copy is undone all the same.
pub fn copies_were_gone() -> &'static str {
    t_static("copies-were-gone")
}

/// The notice while a worker looks at the copies an undo could not trash and their originals.
pub fn checking_originals() -> &'static str {
    t_static("copies-checking")
}

/// Why the copies an undo could not trash were not offered for a permanent delete, or not
/// deleted, after [`failure_line`] of a copy: its original is gone, it differs from the copy
/// (another kind, another size, something of the copy missing in it), or it could not be found
/// out; or the copy itself was written to, is gone, or could not be looked at.
pub fn copy_kept(why: CopyKept) -> &'static str {
    t_static(match why {
        CopyKept::OriginalMissing => "copy-kept-original-missing",
        CopyKept::OriginalChanged => "copy-kept-original-changed",
        CopyKept::OriginalUnknown => "copy-kept-original-unknown",
        CopyKept::CopyChanged => "copy-kept-copy-changed",
        CopyKept::CopyMissing => "copy-kept-copy-missing",
        CopyKept::CopyUnknown => "copy-kept-copy-unknown",
    })
}

/// Why a copy an undo could not trash stays ([`copy_kept`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyKept {
    OriginalMissing,
    OriginalChanged,
    OriginalUnknown,
    CopyChanged,
    CopyMissing,
    CopyUnknown,
}

impl CopyKept {
    /// Why a copy found as `found` stays: by the copy while it is not as its job left it, else
    /// by its original. `None` for a copy and an original as they were.
    pub fn of(found: CopyFound) -> Option<CopyKept> {
        Some(match found {
            CopyFound::SAME => return None,
            CopyFound {
                copy: Compared::Same,
                original,
            } => match original {
                Compared::Missing => CopyKept::OriginalMissing,
                Compared::Changed => CopyKept::OriginalChanged,
                Compared::Same | Compared::Unknown => CopyKept::OriginalUnknown,
            },
            CopyFound { copy, .. } => match copy {
                Compared::Missing => CopyKept::CopyMissing,
                Compared::Changed => CopyKept::CopyChanged,
                Compared::Same | Compared::Unknown => CopyKept::CopyUnknown,
            },
        })
    }
}

/// The names of the items a confirmation is about: up to three, in quotes, and how many more.
pub fn names_line(paths: &[VPath]) -> String {
    let names: Vec<String> = paths.iter().map(name_of).collect();
    shown_names_line(&names)
}

/// [`names_line`] of items by the names they show (an item of the trash by the name it had).
pub fn shown_names_line(names: &[String]) -> String {
    const SHOWN: usize = 3;
    let shown: Vec<String> = names
        .iter()
        .take(SHOWN)
        .map(|name| t("names-quoted", &[("name", name.as_str().into())]))
        .collect();
    let mut line = shown.join(", ");
    if names.len() > SHOWN {
        let more = t("names-more", &[("count", count(names.len() - SHOWN))]);
        let _ = write!(line, " {more}");
    }
    line
}

/// The title of the confirmation before the window closes while jobs run.
pub fn quit_title() -> &'static str {
    t_static("quit-title")
}

/// The label of the button that ends the app while jobs run.
pub fn quit_button() -> &'static str {
    t_static("quit-button")
}

/// The question before the window closes while jobs run: they stop, and the next start offers
/// them again.
pub fn quit_with_jobs(n: usize) -> String {
    t("quit-with-jobs", &[("count", count(n))])
}

/// What the window shows while the jobs stop before the app ends.
pub fn closing() -> &'static str {
    t_static("quit-closing")
}

/// The title of the window of the jobs that the last run did not finish.
pub fn recovery_title(n: usize) -> String {
    t("recovery-title", &[("count", count(n))])
}

/// What running a recovered job again may do (carry-m1-03 2), and what closing the window
/// does: a job starts over from its first item and meets what it had finished, and a job
/// neither run again nor dropped is offered again at the next start. One sentence a line, so
/// that a line breaks between words.
pub fn recovery_note() -> &'static str {
    t_static("recovery-note")
}

/// One recovered job: `복사 · assets → /…/작업/백업 · 2026-10-28 22:08`, the target with the
/// middle of a long path left out, and `(시작 전)` when it never started and so changed nothing.
pub fn recovered_job(spec: &JobSpec, submitted: &str, started: bool) -> String {
    let folder = |path: &VPath| short_path(&path.to_string(), ROW_PLACE_CHARS);
    let mut line = format!("{} · {}", JobWork::of(spec).noun(), detail(spec, folder));
    if !submitted.is_empty() {
        let _ = write!(line, " · {submitted}");
    }
    if !started {
        line.push(' ');
        line.push_str(t_static("recovery-not-started"));
    }
    line
}

/// The title of the conflict window, by what is at the target already.
pub fn conflict_title(existing: EntryKind) -> &'static str {
    t_static(match existing {
        EntryKind::File => "conflict-title-file",
        EntryKind::Dir => "conflict-title-folder",
        EntryKind::Symlink | EntryKind::Other => "conflict-title-item",
    })
}

/// What the conflict is about: `‘설계안.pdf’가 C:\…\백업 에 이미 있습니다.`
pub fn conflict_description(name: &str, folder: &str) -> String {
    t(
        "conflict-description",
        &[
            ("name", name.into()),
            ("folder", folder.into()),
            ("ko-final", ko_final(name)),
        ],
    )
}

/// Whether `word` ends in a final consonant as it is read, as the Korean messages' `$ko-final`
/// selects it (`yes` or `no`) to choose the particle after it: `이` after a final consonant,
/// else `가`.
fn ko_final(word: &str) -> FluentValue<'static> {
    FluentValue::from(if last_sound(word) == LastSound::Vowel {
        "no"
    } else {
        "yes"
    })
}

/// How a word ends as it is read, for the Korean particle after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LastSound {
    /// In no final consonant.
    Vowel,
    /// In ㄹ, which some particles take for none.
    Liquid,
    Consonant,
}

/// How `word` ends: Hangul is read by its last syllable, digits and Latin letters by their Korean
/// names (`1` 일, `L` 엘, `M` 엠, `N` 엔, `R` 알); anything else, and nothing, ends in no consonant.
fn last_sound(word: &str) -> LastSound {
    /// The first Hangul syllable, 가: the syllables after it come in runs of 28, the first of
    /// each with no final consonant, the ninth with ㄹ.
    const FIRST_SYLLABLE: u32 = 0xAC00;
    match word.chars().last() {
        Some(last @ '\u{AC00}'..='\u{D7A3}') => match (u32::from(last) - FIRST_SYLLABLE) % 28 {
            0 => LastSound::Vowel,
            8 => LastSound::Liquid,
            _ => LastSound::Consonant,
        },
        Some('1' | '7' | '8' | 'l' | 'L' | 'r' | 'R') => LastSound::Liquid,
        Some('0' | '3' | '6' | 'm' | 'M' | 'n' | 'N') => LastSound::Consonant,
        _ => LastSound::Vowel,
    }
}

/// An item of `kind` as the conflict window's messages' `$kind` selects it: `file`, `folder`, or
/// `item` for a link or anything else.
fn entry_arg(kind: EntryKind) -> FluentValue<'static> {
    FluentValue::from(match kind {
        EntryKind::File => "file",
        EntryKind::Dir => "folder",
        EntryKind::Symlink | EntryKind::Other => "item",
    })
}

/// The head of a conflict card: the item that would come, by what `work` does with it (`복사해
/// 올 파일`, `옮겨 올 폴더`), or the one that is there (`이미 있는 파일`), by its `kind`.
pub fn conflict_card(incoming: bool, kind: EntryKind, work: JobWork) -> String {
    let kind = [("kind", entry_arg(kind))];
    if incoming {
        work.says("conflict-card-incoming", &kind)
    } else {
        t("conflict-card-existing", &kind)
    }
}

/// The hint of the skip choice of a conflict: what `work` leaves out (`이 파일은 복사하지
/// 않습니다`), by the `kind` of the item that would come.
pub fn skip_hint(kind: EntryKind, work: JobWork) -> String {
    work.says("conflict-skip", &[("kind", entry_arg(kind))])
}

/// The size of a conflict card: `1.2 MB (1,258,291 바이트)`, and the rounded size alone
/// below 1 KB.
pub fn exact_size(bytes: u64) -> String {
    let rounded = format_size(bytes);
    if bytes < 1024 {
        return rounded;
    }
    t(
        "size-exact",
        &[("size", rounded.into()), ("bytes", grouped(bytes).into())],
    )
}

/// The hint of the overwrite choice, the file that would come named by what `work` does with
/// it, or why there is none: a file and a folder never replace each other.
pub fn overwrite_hint(can_overwrite: bool, work: JobWork) -> String {
    if can_overwrite {
        work.says("conflict-overwrite", &[])
    } else if work == JobWork::Restore {
        failure_reason(&FailureReason::RestoreNeverReplaces)
    } else {
        t_static("conflict-overwrite-kind-mismatch").to_owned()
    }
}

/// The hint of the rename choice, with the first numbered name the job tries.
pub fn rename_hint(numbered: &str) -> String {
    t("conflict-rename", &[("name", numbered.into())])
}

/// The warning while overwrite is chosen: what it does to the file that is there.
pub fn overwrite_warning(apply_all: bool) -> &'static str {
    t_static(if apply_all {
        "conflict-overwrite-warning-all"
    } else {
        "conflict-overwrite-warning"
    })
}

/// The hint of the conflict window's 더 새 파일만 덮어쓰기: what it does to this file, which it
/// replaces (`overwrites`) when the file that would come, named by what `work` does with it, is
/// the newer one. Empty where no overwrite is offered: the overwrite choice says why.
pub fn newer_hint(can_overwrite: bool, overwrites: bool, work: JobWork) -> String {
    if !can_overwrite {
        return String::new();
    }
    let key = if overwrites {
        "conflict-newer-overwrites"
    } else {
        "conflict-newer-skips"
    };
    work.says(key, &[])
}

/// The hint of the conflict window's 크기가 다를 때만 덮어쓰기: what it does to this file, which
/// it replaces (`overwrites`) when the two sizes differ. Empty where no overwrite is offered.
pub fn size_differs_hint(can_overwrite: bool, overwrites: bool) -> &'static str {
    match (can_overwrite, overwrites) {
        (false, _) => "",
        (true, true) => t_static("conflict-size-differs-overwrites"),
        (true, false) => t_static("conflict-size-same-skips"),
    }
}

/// The warning while a conditional overwrite is chosen for the remaining conflicts too: each
/// of them is decided by the same condition.
pub fn conditional_warning_all() -> &'static str {
    t_static("conflict-conditional-warning-all")
}

/// The title of the window that asks about an item a job could not process (XFER-09, 파일마다
/// 묻기), by what the job does: `복사 중 오류가 났습니다`.
pub fn error_ask_title(work: JobWork) -> String {
    work.says("error-ask-title", &[])
}

/// The item the error window asks about, by its whole path (the source, or the target when
/// there is no source), as [`failure_line`] names it; empty for a failure that names no item.
pub fn error_ask_item(failure: &ItemFailure) -> String {
    failure
        .source
        .as_ref()
        .or(failure.target.as_ref())
        .map(ToString::to_string)
        .unwrap_or_default()
}

/// Why the item the error window asks about failed, said while the job still waits for the
/// answer: the reasons the list at a job's end words as done ("…건너뛰었습니다", "…그대로
/// 두었습니다", [`failure_reason`]) say here only what is wrong, since whether the item is left
/// out is what the window asks. Any other failure reads as in that list ([`item_failure`]).
pub fn error_ask_reason(failure: &ItemFailure) -> String {
    t_static(match &failure.reason {
        Some(FailureReason::TooDeep) => "error-ask-too-deep",
        Some(FailureReason::NotARegularFile) => "error-ask-not-a-regular-file",
        Some(FailureReason::SourceCutShort) => "error-ask-source-cut-short",
        Some(FailureReason::NotTheSame) => "error-ask-not-the-same",
        Some(FailureReason::OntoItself) => "error-ask-onto-itself",
        Some(FailureReason::ChangedWhileMoved) => "error-ask-changed-while-moved",
        Some(FailureReason::CopyGone) => "error-ask-copy-gone",
        Some(FailureReason::OtherVolume) => "error-ask-other-volume",
        _ => return item_failure(failure),
    })
    .to_owned()
}

/// What the error window says while 남은 오류에도 같은 선택 is on: why 다시 시도 is off.
pub fn error_ask_retry_once() -> &'static str {
    t_static("error-ask-retry-once")
}

/// The items still to come in a job that asks about a conflict.
pub fn items_left(n: u64) -> String {
    t("job-items-left", &[("count", number(n))])
}

/// The title of the window of the pre-flight check.
pub fn preflight_title() -> &'static str {
    t_static("preflight-title")
}

/// One line of the pre-flight window: the item's name and its [`preflight_issue`].
pub fn preflight_line(target: &VPath, issue: &IssueKind) -> String {
    t(
        "preflight-line",
        &[
            ("name", name_of(target).into()),
            ("issue", issue_kind(issue).into()),
            ("follows", preflight_follows(issue).into()),
        ],
    )
}

/// The title of the destination picker.
pub fn pick_title(mode: TransferMode) -> &'static str {
    t_static(match mode {
        TransferMode::Copy => "pick-title-copy",
        TransferMode::Move => "pick-title-move",
    })
}

/// The confirm button of the destination picker.
pub fn pick_confirm(mode: TransferMode) -> &'static str {
    t_static(match mode {
        TransferMode::Copy => "pick-confirm-copy",
        TransferMode::Move => "pick-confirm-move",
    })
}

/// What the picker copies or moves: `항목 3개 · 1.2 GB` for `n` items whose `files`
/// files are `bytes` together, `항목 3개 · 파일 1.2 MB와 폴더 1개` with `folders` folders
/// among them (whose size is not known before the job looks inside), `항목 2개 · 폴더 2개`
/// without files, and `항목 1개` for links alone, which have no size. Every unit of a size ends
/// in a vowel when read, so `와` always follows it.
pub fn pick_summary(n: usize, files: usize, bytes: u64, folders: usize) -> String {
    let what = match (files, folders) {
        (0, 0) => return item_count(n),
        (_, 0) => format_size(bytes),
        (0, folders) => t("pick-summary-folders", &[("count", count(folders))]),
        (_, folders) => t(
            "pick-summary-files-and-folders",
            &[
                ("size", format_size(bytes).into()),
                ("count", count(folders)),
            ],
        ),
    };
    format!("{} · {what}", item_count(n))
}

/// After the names of the first items the picker shows: how many more there are.
pub fn pick_more(n: usize) -> String {
    t("pick-more", &[("count", count(n))])
}

/// The heads of the picker's quick targets.
pub fn pick_opposite() -> &'static str {
    t_static("pick-opposite")
}

pub fn pick_tabs() -> &'static str {
    t_static("pick-tabs")
}

pub fn pick_recent() -> &'static str {
    t_static("pick-recent")
}

pub fn pick_favorites() -> &'static str {
    t_static("pick-favorites")
}

/// Why a folder cannot be chosen, or what to beware of when it is; empty for a folder with
/// no problem. A need for room is rounded up and the room free rounded down, so that the two
/// never read as the same number; `at_least` when folders are among the items, whose content
/// adds to the need.
pub fn pick_problem(validity: Validity, mode: TransferMode, at_least: bool) -> String {
    t_static(match validity {
        Validity::Ok => return String::new(),
        Validity::IntoSource if mode == TransferMode::Copy => "pick-problem-into-copied",
        Validity::IntoSource => "pick-problem-into-moved",
        Validity::SameFolder => "pick-problem-same-folder",
        Validity::NotAFolder => "pick-problem-not-a-folder",
        // The picker's targets are folders: no list of what is below one is among them.
        Validity::ShellPlace
        | Validity::ForeignToTrash
        | Validity::DeepList
        | Validity::InCollection
        | Validity::FromCollection
        | Validity::Worn(_)
        | Validity::FromWearing
        | Validity::FromArchive => "pick-problem-shell-place",
        Validity::InArchive => "pick-problem-in-archive",
        Validity::NotWritable => "pick-problem-not-writable",
        Validity::OtherVolume => "pick-problem-other-volume",
        Validity::NotEnoughSpace { need, available } => {
            return t(
                if at_least {
                    "pick-problem-space-at-least"
                } else {
                    "pick-problem-space"
                },
                &[
                    ("need", format_size_rounded(need, Rounding::Up).into()),
                    (
                        "available",
                        format_size_rounded(available, Rounding::Down).into(),
                    ),
                ],
            );
        }
    })
    .to_owned()
}

/// The free room at the picker's target: `남은 공간 212 GB`, rounded down like the status
/// bar's.
pub fn pick_space(available: u64) -> String {
    t(
        "pick-space",
        &[(
            "free",
            format_size_rounded(available, Rounding::Down).into(),
        )],
    )
}

/// The picker's space line while a worker looks at the target.
pub fn pick_space_pending() -> &'static str {
    t_static("pick-space-pending")
}

/// What the picker says while a worker looks at a path typed into it.
pub fn pick_path_pending() -> &'static str {
    t_static("pick-path-pending")
}

/// What the picker says while its path field holds a path typed and not entered: its button
/// is off until the path is entered (or another folder is chosen).
pub fn pick_path_unentered() -> &'static str {
    t_static("pick-path-unentered")
}

/// What the picker says while its path field has been cleared: there is nothing to enter, and
/// its button is off until a path is entered or a folder is chosen.
pub fn pick_path_blank() -> &'static str {
    t_static("pick-path-blank")
}

/// What the picker says while its policy overwrites: Enter does not confirm it.
pub fn pick_overwrite_by_button() -> &'static str {
    t_static("pick-overwrite-by-button")
}

/// Why a path typed into the picker cannot be the target.
pub fn pick_path_error(kind: ErrorKind) -> String {
    match kind {
        ErrorKind::NotADirectory => t_static("pick-path-not-a-folder").to_owned(),
        kind => error_kind(kind).to_owned(),
    }
}

/// What the picker's conflict policy does, said under its buttons; `true` with it when the
/// policy destroys something, which the picker then shows in the text's color and never
/// confirms with Enter alone.
pub fn pick_policy(policy: ConflictPolicy) -> (&'static str, bool) {
    // One sentence a line, so that a narrow window breaks the line between them.
    match policy {
        ConflictPolicy::Overwrite => (t_static("pick-policy-overwrite"), true),
        ConflictPolicy::OverwriteIfNewer => (t_static("pick-policy-if-newer"), true),
        ConflictPolicy::OverwriteIfSizeDiffers => (t_static("pick-policy-if-size-differs"), true),
        ConflictPolicy::Skip => (t_static("pick-policy-skip"), false),
        ConflictPolicy::AutoRename => (t_static("pick-policy-auto-rename"), false),
        ConflictPolicy::Ask => (t_static("pick-policy-ask"), false),
    }
}

/// What the picker's folder tree shows when its filter finds nothing: it looks only among
/// the folders listed so far.
pub fn pick_no_match() -> &'static str {
    t_static("pick-no-match")
}

/// What a drop at the place under the pointer would do, beside the pointer while a drag hovers
/// there (DND-03): `이동 → 백업`, with `folder`, the name of the folder the items would go
/// into, or why the keys held refuse the drop.
pub fn drop_badge(choice: DropChoice, folder: &str) -> String {
    let key = match choice {
        DropChoice::Do(DropEffect::Move) => "drop-badge-move",
        DropChoice::Do(DropEffect::Copy) => "drop-badge-copy",
        DropChoice::Ask => "drop-badge-ask",
        DropChoice::Do(DropEffect::Link) => "drop-badge-link",
        DropChoice::Refuse(Refusal::NotAllowed) => {
            return t_static("drop-badge-refused").to_owned();
        }
    };
    t(key, &[("folder", folder.into())])
}

/// What a drop on the collection `name` does, beside the pointer (FIND-07): the items are put in it,
/// and nothing is moved.
pub fn drop_collects(name: &str) -> String {
    t("drop-badge-collect", &[("folder", name.into())])
}

/// The name of a kind of link in the item menu's 링크 만들기 ▸: the shortcut of Windows (바로
/// 가기), the alias of macOS (별칭), a symbolic link, a junction.
pub fn link_kind(kind: LinkKind, os: Os) -> &'static str {
    t_static(match (kind, os) {
        (LinkKind::Shortcut, Os::MacOs) => "link-kind-alias",
        (LinkKind::Shortcut, _) => "link-kind-shortcut",
        (LinkKind::Symlink, _) => "link-kind-symlink",
        (LinkKind::Junction, _) => "link-kind-junction",
    })
}

/// The word a new shortcut's name takes after the name of its target on `os`, which
/// [`rf_platform::link_name`] puts in the system's form: `바로 가기` on Windows (`보고서.docx -
/// 바로 가기.lnk`), `별칭` on macOS (`사진 별칭`).
pub fn link_name_word(os: Os) -> &'static str {
    t_static(match os {
        Os::MacOs => "link-name-alias",
        Os::Windows | Os::Other => "link-name-shortcut",
    })
}

/// The entry of a kind of link in 링크 만들기 ▸: its name, and for one that is off (`enabled`
/// false: a symbolic link without the rights for one) the reason, since a menu item has no
/// tooltip to carry it.
pub fn link_entry(kind: LinkKind, enabled: bool, os: Os) -> String {
    let name = link_kind(kind, os);
    if enabled {
        name.to_owned()
    } else {
        t("link-entry-off", &[("name", name.into())])
    }
}

/// What a click on a symbolic link that is off says: why, and what to do.
pub fn link_needs_privilege() -> &'static str {
    t_static("link-needs-privilege")
}

/// The notice of links made: `링크 3개를 만들었습니다`, with how many of them (`dangling`)
/// point to nothing: `링크 3개를 만들었습니다 · 대상이 없는 링크 1개`.
pub fn links_made(n: u64, dangling: usize) -> String {
    let made = t("links-made", &[("count", number(n))]);
    if dangling == 0 {
        made
    } else {
        format!(
            "{made} · {}",
            t("links-dangling", &[("count", count(dangling))])
        )
    }
}

/// The notice of a link that could not be made, with why: `링크를 만들지 못했습니다: 같은 이름의
/// 항목이 이미 있습니다`.
pub fn link_refused(failure: &ItemFailure) -> String {
    t("link-refused", &[("reason", item_failure(failure).into())])
}

/// The title of the picker that finds where links go (PICK-09).
pub fn pick_link_title() -> &'static str {
    t_static("pick-link-title")
}

/// The picker's confirm button when it finds where links go.
pub fn pick_link_confirm() -> &'static str {
    t_static("pick-link-confirm")
}

/// The title of the picker that finds where items of the trash are taken out to
/// (위치를 골라 꺼내기…).
pub fn pick_restore_title() -> &'static str {
    t_static("pick-restore-title")
}

/// The picker's line under its title when it finds where `n` items of the trash go.
pub fn pick_restore_summary(n: usize) -> String {
    t("pick-restore-summary", &[("count", count(n))])
}

/// The confirm button of the picker that takes items out of the trash.
pub fn pick_restore_confirm() -> &'static str {
    t_static("pick-restore-confirm")
}

/// The title of the picker that finds where archives are unpacked (위치를 골라 풀기…).
pub fn pick_unpack_title() -> &'static str {
    t_static("pick-unpack-title")
}

/// The picker's line under its title when it finds where `n` archives are unpacked.
pub fn pick_unpack_summary(n: usize) -> String {
    t("pick-unpack-summary", &[("count", count(n))])
}

/// The confirm button of the picker that finds where archives are unpacked.
pub fn pick_unpack_confirm() -> &'static str {
    t_static("pick-unpack-confirm")
}

/// The title of the picker that finds where the archive of the window under it goes.
pub fn pick_pack_title() -> &'static str {
    t_static("pick-pack-title")
}

/// The confirm button of that picker.
pub fn pick_pack_confirm() -> &'static str {
    t_static("pick-pack-confirm")
}

/// The picker's line under its title when it finds where `n` links of `kind` go.
pub fn pick_link_summary(kind: LinkKind, n: usize, os: Os) -> String {
    t(
        "pick-link-summary",
        &[("count", count(n)), ("kind", link_kind(kind, os).into())],
    )
}

/// Why the picker cannot find a folder for links: one of the items, or a folder inside one, or
/// else what [`pick_problem`] says.
pub fn pick_link_problem(validity: Validity) -> String {
    match validity {
        Validity::IntoSource => t_static("pick-problem-into-linked").to_owned(),
        other => pick_problem(other, TransferMode::Copy, false),
    }
}

/// A drop from another app that left out `n` of its paths, which name no folder or file it
/// can take (a device or a volume of Windows, a relative path): the others go.
pub fn dropped_left_out(n: usize) -> String {
    t("dropped-left-out", &[("count", count(n))])
}

/// A drop from another app whose `n` paths all name no folder or file it can take: nothing
/// goes.
pub fn dropped_skipped(n: usize) -> String {
    t("dropped-skipped", &[("count", count(n))])
}

/// What the window says while a drag of another app whose paths all name no folder or file it
/// can take hovers over a place (the pointer says so too).
pub fn drop_no_paths() -> &'static str {
    t_static("drop-no-paths")
}

/// The head of the sidebar's group of the folders visited last.
pub fn recent_folders() -> &'static str {
    t_static("sidebar-recent")
}

/// What a drop between the favorites, or in the empty part of their list, would do, beside the
/// pointer (NAV-05, DND-01): the folders are kept as favorites, and nothing is moved.
pub fn drop_keeps() -> &'static str {
    t_static("drop-keeps")
}

/// Why the list of favorites takes the drag: it holds files, and the list takes folders only.
pub fn drop_only_folders() -> &'static str {
    t_static("drop-only-folders")
}

/// Why the list of favorites takes nothing of a drag whose keys ask for a link: it makes none
/// (OPS-08): the drop is refused, and the words say what is taken, without the link key.
pub fn drop_favorites_no_links() -> &'static str {
    t_static("drop-favorites-no-links")
}

/// The notice for a folder the user asked to keep as a favorite that is one already.
pub fn favorite_already(name: &str) -> String {
    t("favorite-already", &[("name", name.into())])
}

/// The title of the window that asks for a favorite's new name.
pub fn favorite_rename_title() -> &'static str {
    t_static("favorite-rename-title")
}

/// What the window says while a drag of items hovers over a place that does not take them
/// (the pointer says so too): why, for the reason `validity` gives.
pub fn drop_refused(validity: Validity) -> String {
    t_static(match validity {
        Validity::IntoSource => "drop-refused-into-source",
        Validity::SameFolder => "drop-refused-same-folder",
        Validity::NotAFolder => "drop-refused-not-a-folder",
        Validity::ShellPlace => "drop-refused-shell-place",
        Validity::InArchive => "drop-refused-in-archive",
        Validity::FromArchive => "drop-refused-from-archive",
        Validity::DeepList => "drop-refused-deep-list",
        Validity::InCollection => "drop-refused-in-collection",
        Validity::FromCollection => "drop-refused-from-collection",
        Validity::Worn(Said::Label) => "drop-refused-has-label",
        Validity::Worn(Said::Tags) => "drop-refused-has-tag",
        Validity::FromWearing => "drop-refused-from-wearing",
        Validity::ForeignToTrash => "drop-refused-foreign-to-trash",
        // A place that takes them with a warning is no refusal; a drop never takes items out of
        // the trash.
        Validity::Ok
        | Validity::NotWritable
        | Validity::NotEnoughSpace { .. }
        | Validity::OtherVolume => "drop-refused",
    })
    .to_owned()
}

/// What the preview panel and quick look say of an item that cannot be shown: it could not be
/// read, or its content is broken (a damaged image, bytes not valid in their encoding).
pub fn preview_unavailable() -> &'static str {
    t_static("preview-unavailable")
}

/// What the preview says of a document while the program that draws it starts.
pub fn preview_document_opening() -> &'static str {
    t_static("preview-document-opening")
}

/// What it says under the first page of one, which is all that macOS draws.
pub fn preview_document_page() -> &'static str {
    t_static("preview-document-page")
}

/// What it says when no program of the computer draws such documents.
pub fn preview_document_nobody() -> &'static str {
    t_static("preview-document-nobody")
}

/// What it says of one that Windows hands to no such program, and what to do about it.
pub fn preview_document_withheld(why: Withheld) -> &'static str {
    t_static(match why {
        Withheld::Downloaded => "preview-document-internet",
        Withheld::InDownloaded => "preview-document-archive",
        Withheld::Far => "preview-document-far",
    })
}

/// What it says while the program that draws such ones is not asked.
pub fn preview_document_paused() -> &'static str {
    t_static("preview-document-paused")
}

/// What it says under the last picture of one whose program is gone.
pub fn preview_document_ended() -> &'static str {
    t_static("preview-document-ended")
}

/// What the preview says of an image file too large to decode (over 50 MB): its size shows
/// beside it.
pub fn preview_too_large() -> &'static str {
    t_static("preview-too-large")
}

/// How many items a folder in the preview shows: `항목 12개`, or `항목 10,000개 이상` past the
/// count's cap (`more`).
pub fn preview_items(items: usize, more: bool) -> String {
    if more {
        t("preview-items-at-least", &[("count", count(items))])
    } else {
        item_count(items)
    }
}

/// What a folder in the preview holds: `항목 12개 · 1.2 GB`, with `이상` after the size when that is
/// not all of it, and without it until it is known.
pub fn preview_folder(count: ItemCount, size: Option<FolderSize>) -> String {
    let items = preview_items(count.items, count.more);
    match size {
        Some(size) => format!("{items} · {}", so_far(format_size(size.bytes), size.whole)),
        None => items,
    }
}

/// What is in an archive in the preview: `파일 123개, 폴더 4개 · 풀면 1.2 GB`, and `· 앞 300개만
/// 보입니다` when there are more items than show.
pub fn preview_archive(archive: &ArchivePreview) -> String {
    let what = so_far(contents(archive.files, archive.folders), archive.whole);
    let size = so_far(format_size(archive.bytes), archive.whole);
    let mut note = format!(
        "{what} · {}",
        t("preview-unpacked", &[("size", size.into())])
    );
    if archive.more {
        let shown = [("count", count(crate::preview::SHOWN_ITEMS))];
        note.push_str(" · ");
        note.push_str(&t("preview-first-items", &shown));
    }
    note
}

/// What a font in the preview calls itself, and how many its file has: `나눔고딕 · Bold ·
/// 글꼴 4개`.
pub fn preview_font(font: &FontPreview) -> String {
    let faces = (font.faces > 1).then(|| t("preview-fonts", &[("count", count(font.faces))]));
    let parts = [font.family.clone(), font.style.clone(), faces];
    parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// The sentences a font is shown with, that of the app's language first.
pub fn font_sentences() -> Vec<String> {
    let korean = t_static("preview-font-korean");
    let latin = t_static("preview-font-latin");
    let digits = t_static("preview-font-digits");
    let first = match i18n::lang() {
        Lang::Ko => [korean, latin, digits],
        Lang::En => [latin, digits, korean],
    };
    let others = [
        t_static("preview-font-kana"),
        t_static("preview-font-chinese"),
    ];
    first.into_iter().chain(others).map(str::to_owned).collect()
}

/// How many pages a document in the preview has: `12쪽`.
pub fn preview_pages(pages: usize) -> String {
    t("preview-pages", &[("count", number(pages as u64))])
}

/// How many pages a PDF file has, in the column of them: `1,204`.
pub fn page_count(pages: u32) -> String {
    grouped(u64::from(pages))
}

/// The size of an image in the preview, as its file has it: `3200 × 800`.
pub fn preview_image_size(width: u32, height: u32) -> String {
    format!("{width} × {height}")
}

/// What the preview says of a text: the encoding it was read in, and when the file goes on past
/// its first 256 KB, that only those show: `EUC-KR · 앞 256 KB만 보입니다`.
pub fn preview_text_note(encoding: &str, truncated: bool) -> String {
    let shown = truncated.then_some(crate::preview::TEXT_BYTES);
    with_the_first(encoding, shown)
}

/// What the preview says of a table that has more rows or columns than it shows.
pub fn preview_table_part(encoding: &str) -> String {
    format!("{encoding} · {}", t_static("preview-table-part"))
}

/// What the preview says of the bytes of a file that is no text: `16진수 · 앞 4 KB만 보입니다`.
pub fn preview_bytes_note(truncated: bool) -> String {
    let shown = truncated.then_some(crate::preview::SHOWN_BYTES);
    with_the_first(t_static("preview-bytes"), shown)
}

/// `note`, and that only the first `shown` bytes of the file show.
fn with_the_first(note: &str, shown: Option<usize>) -> String {
    let Some(shown) = shown else {
        return note.to_owned();
    };
    let size = format_size(u64::try_from(shown).unwrap_or(u64::MAX));
    let first = t("preview-text-first", &[("size", size.into())]);
    format!("{note} · {first}")
}

/// The facts the preview shows under an item: its kind, its size (`size`, for a file) and when
/// it was last changed (`modified`, when known): `PNG 이미지 · 1.2 MB · 2026-10-30 09:12`. Each
/// fact keeps its words together with no-break spaces, so that a narrow panel breaks the line
/// only between the facts (never between a date and its time).
pub fn preview_facts(kind: &str, size: Option<&str>, modified: Option<&str>) -> String {
    let mut parts = vec![kind];
    parts.extend(size);
    parts.extend(modified.filter(|modified| !modified.is_empty()));
    parts
        .iter()
        .map(|part| part.replace(' ', "\u{a0}"))
        .collect::<Vec<_>>()
        .join(" · ")
}

/// What a sound or a video says of itself besides its names: `1920 × 1080 · 3:05 · 320 kbps ·
/// Jazz · 2019`, what is known of it.
pub fn preview_media(about: &Media) -> String {
    let parts = [
        about
            .size
            .map(|(width, height)| preview_image_size(width, height)),
        about.length.map(format_play_time),
        about
            .bitrate
            .map(|rate| t("preview-bitrate", &[("rate", number(rate.into()))])),
        about.genre.clone(),
        about.year.map(|year| year.to_string()),
    ];
    parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// Who made a song, and its album: `가수 · 앨범`.
pub fn media_byline(about: &Media) -> String {
    let parts = [about.artist.as_deref(), about.album.as_deref()];
    parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// Where a sound or a video is, for the reader of the screen: `3분 5초 중 1분 20초`.
pub fn media_said(at: Duration, length: Option<Duration>) -> String {
    let at = if at < Duration::from_secs(1) {
        t("duration-seconds", &[("seconds", number(0))])
    } else {
        took(at)
    };
    match length {
        Some(length) => t(
            "media-said",
            &[("at", at.into()), ("length", took(length).into())],
        ),
        None => at,
    }
}

/// How loud a sound plays, 0 to 100.
pub fn volume(percent: u8) -> String {
    format!("{percent}%")
}

/// What the preview says of a film that plays without its sound.
pub fn media_silent() -> &'static str {
    t_static("media-silent")
}

/// Why a sound or a video (`kind`) does not play. Windows gets some of its codecs of videos from the
/// Microsoft Store, and an edition of it comes without its media features.
pub fn no_play(why: NoPlay, kind: MediaKind) -> &'static str {
    t_static(match why {
        NoPlay::NoFeature if cfg!(windows) => "media-no-feature-windows",
        NoPlay::NoFeature => "media-no-feature",
        NoPlay::NoCodec if cfg!(windows) && kind == MediaKind::Video => "media-no-codec-windows",
        NoPlay::NoCodec => "media-no-codec",
        NoPlay::NoSoundDevice => "media-no-sound-device",
        NoPlay::NotAllowed => "media-not-allowed",
        NoPlay::Broken => "media-broken",
        NoPlay::Gone => "media-gone",
    })
}

/// What the preview says of a picture the system has no codec for. Windows gets those of HEIC and
/// AVIF from the Microsoft Store.
pub fn preview_no_codec() -> &'static str {
    if cfg!(windows) {
        t_static("preview-no-codec-windows")
    } else {
        t_static("preview-no-codec")
    }
}

/// What the preview says of a file stored online only (a cloud drive's placeholder): it is not
/// downloaded to be shown.
pub fn preview_online_only() -> &'static str {
    t_static("preview-online-only")
}

/// What the preview says of a file of an archive that a password locks.
pub fn preview_locked() -> &'static str {
    t_static("preview-locked")
}

/// The notice when 사진 뷰어로 보기 finds no picture in the folder.
pub fn no_photos() -> &'static str {
    t_static("photo-none")
}

/// The notice when the window of the photo viewer could not be made.
pub fn photo_window_failed() -> &'static str {
    t_static("photo-window-failed")
}

/// The title of the photo viewer's window, which shows the file called `name`.
pub fn photo_window_title(name: &str) -> String {
    t(
        "photo-window-title",
        &[
            ("name", name.into()),
            ("app", rf_core::identity::DISPLAY_NAME.into()),
        ],
    )
}

/// Which photo of how many shows: `3 / 128`.
pub fn photo_place(at: usize, count: usize) -> String {
    format!("{} / {count}", at + 1)
}

/// How large the photo shows, of its own size: `42%`.
pub fn photo_zoom(zoom: f64) -> String {
    format!("{:.0}%", zoom * 100.0)
}

/// What shows in the place of a photo that does not.
pub fn no_photo(why: NoPhoto) -> &'static str {
    match why {
        NoPhoto::TooLarge => t_static("photo-too-large"),
        NoPhoto::NoCodec => preview_no_codec(),
        NoPhoto::OnlineOnly => t_static("photo-online-only"),
        NoPhoto::Locked => t_static("photo-locked"),
        NoPhoto::Unavailable => t_static("photo-unavailable"),
    }
}

/// The notice when the window of the text viewer could not be made.
pub fn text_window_failed() -> &'static str {
    t_static("text-window-failed")
}

/// The title of the text viewer's window, which shows the file called `name`.
pub fn text_window_title(name: &str) -> String {
    t(
        "text-window-title",
        &[
            ("name", name.into()),
            ("app", rf_core::identity::DISPLAY_NAME.into()),
        ],
    )
}

/// What shows for a file with nothing in it.
pub fn empty_text() -> &'static str {
    t_static("text-empty")
}

/// What shows in the place of a text that does not.
pub fn no_text(why: NoText) -> &'static str {
    match why {
        NoText::OnlineOnly => t_static("text-online-only"),
        NoText::Locked => t_static("text-locked"),
        NoText::TooLarge => t_static("text-too-large"),
        NoText::Unavailable => t_static("text-unavailable"),
    }
}

/// How many lines a text has, or how many were counted so far; or how many bytes there are.
pub fn text_lines(facts: &FileFacts) -> String {
    if facts.bytes {
        return t("text-bytes", &[("count", number(facts.end))]);
    }
    let key = if facts.counted {
        "text-lines"
    } else {
        "text-lines-counting"
    };
    t(key, &[("count", number(facts.lines))])
}

/// What is said beside a text.
pub fn text_note(note: Note) -> String {
    let said = match note {
        Note::Changed => t_static("text-changed"),
        Note::Gone => t_static("text-gone"),
        Note::TooMuch(most) => {
            let limit = format_size(most);
            return t("text-too-much", &[("limit", limit.into())]);
        }
        Note::Copied => t_static("text-copied"),
        Note::NotCopied => t_static("text-not-copied"),
    };
    said.to_owned()
}

/// How far the search in a text is: `3 / 128`, or how many places so far.
pub fn text_tally(tally: Tally) -> String {
    let shown = |count: usize| ("count", number(count as u64));
    match tally {
        Tally::Nothing => String::new(),
        Tally::Wrong => t_static("text-found-wrong").to_owned(),
        Tally::None => t_static("text-found-none").to_owned(),
        Tally::Looking(count) => t("text-found-looking", &[shown(count)]),
        Tally::Many(count) => t("text-found-many", &[shown(count)]),
        Tally::All(place, count) => {
            format!("{} / {}", grouped(place as u64), grouped(count as u64))
        }
    }
}

/// The notice when the window of the PDF viewer could not be made.
pub fn pdf_window_failed() -> &'static str {
    t_static("pdf-window-failed")
}

/// The title of the PDF viewer's window, which shows the file called `name`.
pub fn pdf_window_title(name: &str) -> String {
    t(
        "pdf-window-title",
        &[
            ("name", name.into()),
            ("app", rf_core::identity::DISPLAY_NAME.into()),
        ],
    )
}

/// What shows in the place of a PDF file that does not. For one whose password is asked for there
/// is a field instead.
pub fn no_pdf(why: NoDocument) -> &'static str {
    match why {
        NoDocument::OnlineOnly => t_static("text-online-only"),
        NoDocument::LockedArchive => t_static("pdf-locked-archive"),
        NoDocument::Unavailable => t_static("pdf-unavailable"),
        NoDocument::Pdf(why) => match why {
            NoPdf::Broken => t_static("pdf-broken"),
            NoPdf::Locked | NoPdf::WrongPassword => t_static("preview-locked"),
            NoPdf::UnknownLock => t_static("pdf-unknown-lock"),
            NoPdf::TooLarge => t_static("pdf-too-large"),
            NoPdf::NoPages => t_static("pdf-no-pages"),
            NoPdf::NoReader => t_static("pdf-no-reader"),
        },
    }
}

/// What shows in the place of a page that does not.
pub fn no_pdf_page(why: NoPage) -> &'static str {
    match why {
        NoPage::TooMuch => t_static("pdf-page-too-much"),
        NoPage::Failed | NoPage::Stopped => t_static("pdf-page-failed"),
    }
}

/// The name of the page `page` of a PDF file, counted from zero.
pub fn pdf_page_name(page: usize) -> String {
    let number = number(page as u64 + 1);
    t("pdf-page-name", &[("number", number)])
}

/// How many pages are named that could not be printed.
const MOST_NUMBERS: usize = 10;

/// What is said over the pages of a PDF file.
pub fn pdf_note(note: &pdf_viewer::Note) -> String {
    let said = match note {
        pdf_viewer::Note::Changed => t_static("text-changed"),
        pdf_viewer::Note::Copied => t_static("text-copied"),
        pdf_viewer::Note::NotCopied => t_static("text-not-copied"),
        pdf_viewer::Note::TooMuch => {
            let limit = format_size(crate::pdf::MOST_COPIED as u64);
            return t("text-too-much", &[("limit", limit.into())]);
        }
        pdf_viewer::Note::NoLetters => t_static("pdf-no-letters"),
        pdf_viewer::Note::Web(address) => {
            // Where it leads is told by its start; all of it could cover the page.
            let end = address.char_indices().nth(300);
            let shown = end.map(|(end, _)| format!("{}…", &address[..end]));
            let shown = shown.as_ref().unwrap_or(address);
            return t("pdf-web", &[("address", shown.as_str().into())]);
        }
        // The page that is on its way.
        pdf_viewer::Note::Printing(done, all) => {
            let page = grouped(done.saturating_add(1).min(*all) as u64);
            let all = grouped(*all as u64);
            return t(
                "pdf-printing",
                &[("page", page.into()), ("all", all.into())],
            );
        }
        pdf_viewer::Note::Printed => t_static("pdf-printed"),
        pdf_viewer::Note::Blank(pages) => {
            let number = |page: &usize| grouped(page.saturating_add(1) as u64);
            let mut numbers: Vec<String> = pages.iter().take(MOST_NUMBERS).map(number).collect();
            if pages.len() > MOST_NUMBERS {
                numbers.push("…".to_owned());
            }
            return t("pdf-printed-blank", &[("pages", numbers.join(", ").into())]);
        }
        pdf_viewer::Note::NotPrinted => t_static("pdf-not-printed"),
    };
    said.to_owned()
}

/// The name of an encoding the text viewer reads a file in.
pub fn text_encoding(encoding: &'static encoding_rs::Encoding) -> &'static str {
    let is = |other| encoding == other;
    match encoding.name() {
        _ if is(encoding_rs::EUC_KR) => t_static("text-encoding-korean"),
        _ if is(encoding_rs::SHIFT_JIS) => t_static("text-encoding-japanese"),
        _ if is(encoding_rs::GB18030) || is(encoding_rs::GBK) => t_static("text-encoding-chinese"),
        _ if is(encoding_rs::BIG5) => t_static("text-encoding-taiwanese"),
        _ if is(encoding_rs::WINDOWS_1252) => t_static("text-encoding-western"),
        _ if is(encoding_rs::UTF_16LE) => "UTF-16 LE",
        _ if is(encoding_rs::UTF_16BE) => "UTF-16 BE",
        name => name,
    }
}

/// The item of the encodings that shows the bytes of a file instead.
pub fn text_encoding_bytes() -> &'static str {
    t_static("text-encoding-bytes")
}

/// The item of the encodings that leaves it to the app, with the `name` of the one it found out.
pub fn text_encoding_auto(name: Option<&str>) -> String {
    match name {
        Some(name) => t("text-encoding-auto-named", &[("name", name.into())]),
        None => t_static("text-encoding-auto").to_owned(),
    }
}

/// The size of a photo, and the smaller one it shows at when it is too large for the screen's
/// memory.
fn photo_size(photo: &Loaded) -> String {
    let size = preview_image_size(photo.width, photo.height);
    match photo.levels.first() {
        Some(level) if level.width() < photo.width => {
            let shown = preview_image_size(level.width(), level.height());
            t(
                "photo-size-reduced",
                &[("size", size.into()), ("shown", shown.into())],
            )
        }
        _ => size,
    }
}

/// The facts of a photo, each with its name: its size, that of its file, and what the camera
/// wrote.
pub fn photo_facts(photo: &Loaded) -> Vec<(&'static str, String)> {
    let facts = &photo.facts;
    let mut lines = vec![
        (t_static("photo-fact-size"), photo_size(photo)),
        (t_static("photo-fact-file"), format_size(photo.file)),
    ];
    if let Some(taken) = facts.taken {
        lines.push((t_static("photo-fact-taken"), format_moment(taken)));
    }
    if let Some(camera) = &facts.camera {
        lines.push((t_static("photo-fact-camera"), camera.clone()));
    }
    if let Some(lens) = &facts.lens {
        lines.push((t_static("photo-fact-lens"), lens.clone()));
    }
    if let Some((parts, of)) = facts.exposure {
        let time = exposure_time(parts, of);
        let time = t("photo-exposure", &[("time", time.into())]);
        lines.push((t_static("photo-fact-exposure"), time));
    }
    if let Some(aperture) = facts.aperture {
        let aperture = format!("f/{}", one_decimal(aperture));
        lines.push((t_static("photo-fact-aperture"), aperture));
    }
    if let Some(focal) = facts.focal {
        let focal = format!("{} mm", one_decimal(focal));
        lines.push((t_static("photo-fact-focal"), focal));
    }
    if let Some(iso) = facts.iso {
        lines.push((t_static("photo-fact-iso"), iso.to_string()));
    }
    if let Some((north, east)) = facts.place {
        // As maps take it.
        lines.push((
            t_static("photo-fact-place"),
            format!("{north:.5}, {east:.5}"),
        ));
    }
    lines
}

/// The exposure `parts`/`of` of a second as cameras write it: `1/250`, or `2.5` above a quarter of
/// a second, where it is no part of one.
fn exposure_time(parts: u32, of: u32) -> String {
    let seconds = f64::from(parts) / f64::from(of.max(1));
    if parts == 1 && of > 1 {
        format!("1/{of}")
    } else if seconds > 0.0 && seconds <= 0.25 {
        format!("1/{:.0}", 1.0 / seconds)
    } else {
        one_decimal(seconds)
    }
}

/// `number` with one decimal, or none where that is 0.
fn one_decimal(number: f64) -> String {
    let text = format!("{number:.1}");
    text.strip_suffix(".0").map_or(text.clone(), str::to_owned)
}

/// The notice when the preview panel is hidden because the window is too narrow for it; it
/// comes back when the window is wide enough.
pub fn preview_no_room() -> &'static str {
    t_static("preview-no-room")
}

/// The labels of the facts of the properties window (OPS-06), in their order.
pub fn fact_kind() -> &'static str {
    t_static("fact-kind")
}

pub fn fact_place() -> &'static str {
    t_static("fact-place")
}

pub fn fact_size() -> &'static str {
    t_static("fact-size")
}

/// What a folder holds, everything under it.
pub fn fact_contents() -> &'static str {
    t_static("fact-contents")
}

pub fn fact_link_target() -> &'static str {
    t_static("fact-link-target")
}

pub fn fact_created() -> &'static str {
    t_static("fact-created")
}

pub fn fact_modified() -> &'static str {
    t_static("fact-modified")
}

pub fn fact_accessed() -> &'static str {
    t_static("fact-accessed")
}

pub fn fact_attributes() -> &'static str {
    t_static("fact-attributes")
}

/// Where a cloud drive has the content of an item, for one of its items.
pub fn fact_cloud() -> &'static str {
    t_static("fact-cloud")
}

/// Where the content of an item of a cloud drive is: what a list says of its mark.
pub fn cloud_state(cloud: Cloud) -> &'static str {
    match cloud {
        Cloud::Online => t_static("row-online"),
        Cloud::Local => t_static("row-local"),
        Cloud::Kept => t_static("row-kept"),
    }
}

/// The tags that Finder gave an item, for one that has any.
pub fn fact_tags() -> &'static str {
    t_static("fact-tags")
}

/// The names of `tags`, in their order.
pub fn tag_names(tags: &[Tag]) -> String {
    let names: Vec<&str> = tags.iter().map(|tag| &*tag.name).collect();
    names.join(", ")
}

/// What a screen reader hears of the `tags` of a row (`FileRow.tags`).
pub fn row_tags(tags: &[Tag]) -> String {
    t("row-tags", &[("names", tag_names(tags).into())])
}

/// What a fact of the properties window says while a worker reads it.
pub fn reading() -> &'static str {
    t_static("properties-reading")
}

/// A time the system does not keep for the item (the creation time on some Linux file
/// systems).
pub fn unknown_time() -> &'static str {
    t_static("properties-unknown-time")
}

/// The kinds of several items in the properties window, as File Explorer counts them: `파일 2개,
/// 폴더 1개` (a link or a special file is a file there).
pub fn chosen_kinds(files: u64, folders: u64) -> String {
    match (files, folders) {
        (files, 0) => t("properties-files", &[("files", number(files))]),
        (0, folders) => t("properties-folders", &[("folders", number(folders))]),
        (files, folders) => contents(files, folders),
    }
}

/// What the folders of the properties window hold: `파일 12,345개, 폴더 678개`.
pub fn contents(files: u64, folders: u64) -> String {
    t(
        "properties-files-and-folders",
        &[("files", number(files)), ("folders", number(folders))],
    )
}

/// The size of the properties window: `1.2 MB (1,258,291 바이트)`, and `이상` after it while it
/// is not the whole size (`whole` off: the count goes on, stopped or failed).
pub fn size_fact(bytes: u64, whole: bool) -> String {
    so_far(exact_size(bytes), whole)
}

/// `size`, with `이상` after it when it is not the `whole` size.
fn so_far(size: String, whole: bool) -> String {
    if whole {
        size
    } else {
        t("properties-size-at-least", &[("size", size.into())])
    }
}

/// The read-only, hidden, system and archive attributes of the properties window: the names
/// of those that `flagged` (how many of `of` items have each) has, `(일부)` after one that
/// only some of them have, or `없음`.
pub fn attribute_names(flagged: &[usize; 4], of: usize) -> String {
    let all = [
        t_static("attribute-read-only"),
        t_static("attribute-hidden"),
        t_static("attribute-system"),
        t_static("attribute-archive"),
    ];
    let names: Vec<String> = all
        .into_iter()
        .zip(flagged)
        .filter(|(_, flagged)| **flagged > 0)
        .map(|(name, flagged)| {
            if *flagged < of {
                t("attribute-partly", &[("name", name.into())])
            } else {
                name.to_owned()
            }
        })
        .collect();
    if names.is_empty() {
        t_static("attribute-none").to_owned()
    } else {
        names.join(", ")
    }
}

/// The count of the properties window's folders goes on.
pub fn counting() -> &'static str {
    t_static("properties-counting")
}

/// 중지 stopped the count: the size is what it had found.
pub fn count_stopped() -> &'static str {
    t_static("properties-count-stopped")
}

/// The count failed (its worker did).
pub fn count_failed() -> &'static str {
    t_static("properties-count-failed")
}

/// The folders under the properties window's that could not be listed.
pub fn unreadable_folders(n: u64) -> String {
    t("properties-unreadable-folders", &[("count", number(n))])
}

/// The folders under the properties window's that are on another file system (a drive mounted
/// in a folder), which the count does not enter.
pub fn folders_elsewhere(n: u64) -> String {
    t("properties-folders-elsewhere", &[("count", number(n))])
}

/// The size of the properties window's folder that could not be listed: why, in place of a size
/// of nothing.
pub fn folder_unreadable(kind: ErrorKind) -> String {
    with_reason("properties-folder-unreadable", kind)
}

/// A file whose checksum 중지 stopped before it was made.
pub fn hash_stopped() -> &'static str {
    t_static("hash-stopped")
}

/// 중지 stopped the checksums, and how to go on.
pub fn hashes_stopped() -> &'static str {
    t_static("hashes-stopped")
}

/// A file whose checksum waits for the files before it.
pub fn hash_waiting() -> &'static str {
    t_static("hash-waiting")
}

/// How far a file's checksum is: `42%`.
pub fn hash_percent(fraction: f32) -> String {
    // A whole percentage: the cast takes what the clamp left.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "0 to 100"
    )]
    let percent = (fraction.clamp(0.0, 1.0) * 100.0).floor() as u32;
    format!("{percent}%")
}

/// Why a file has no checksum.
pub fn hash_failure(failure: HashFailure) -> String {
    match failure {
        HashFailure::NotAFile => t_static("hash-not-a-file").to_owned(),
        HashFailure::Unreadable(kind) => with_reason("hash-unreadable", kind),
    }
}

/// A file stored online only, which reading would download, has no checksum.
pub fn hash_online_only() -> &'static str {
    t_static("hash-online-only")
}

/// The properties window shows no file to hash (folders, links, special files).
pub fn only_files_hashed() -> &'static str {
    t_static("hash-only-files")
}

/// Before an algorithm is chosen.
pub fn choose_algorithm() -> &'static str {
    t_static("hash-choose-algorithm")
}

/// How far the checksums of several files are: `계산 중… 파일 3/10`.
pub fn hashing_files(finished: usize, total: usize) -> String {
    t(
        "hash-progress",
        &[("done", count(finished)), ("total", count(total))],
    )
}

/// The files past the first `n` have no checksum.
pub fn hashed_first(n: usize) -> String {
    t(
        "hash-first-files",
        &[("count", number(u64::try_from(n).unwrap_or(u64::MAX)))],
    )
}

/// What the comparison with a pasted hash says when a checksum is it: `일치`, with the name of
/// its file among several (`일치: a.txt`) or how many are (`일치: 파일 2개`).
pub fn verdict_match(name: Option<&str>, n: usize) -> String {
    match name {
        Some(name) => t("hash-match-named", &[("name", name.into())]),
        None if n > 1 => t(
            "hash-match-files",
            &[("count", number(u64::try_from(n).unwrap_or(u64::MAX)))],
        ),
        None => t_static("hash-match").to_owned(),
    }
}

/// No checksum is the pasted hash.
pub fn verdict_mismatch() -> &'static str {
    t_static("hash-mismatch")
}

/// No checksum is the pasted hash so far, and some are still to come.
pub fn verdict_waiting() -> &'static str {
    t_static("hash-waiting-to-compare")
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::ffi::OsString;

    use rf_core::VPath;
    use rf_jobs::{
        CreateKind, DeleteSpec, ErrorPolicy, NewName, PackSpec, TransferItem, TransferMode,
        TransferOptions, TransferSpec,
    };

    use rf_vfs::PackHow;

    use super::*;
    use crate::i18n::{Lang, Localizer};

    /// Whether `text` reads as Korean: it holds at least one Hangul syllable.
    fn is_korean(text: &str) -> bool {
        text.chars().any(|c| ('\u{AC00}'..='\u{D7A3}').contains(&c))
    }

    const ERROR_KINDS: [ErrorKind; 26] = [
        ErrorKind::NotFound,
        ErrorKind::PermissionDenied,
        ErrorKind::PrivacyDenied,
        ErrorKind::AlreadyExists,
        ErrorKind::InvalidPath,
        ErrorKind::NotADirectory,
        ErrorKind::IsADirectory,
        ErrorKind::DirectoryNotEmpty,
        ErrorKind::StorageFull,
        ErrorKind::ReadOnly,
        ErrorKind::CrossesDevices,
        ErrorKind::Busy,
        ErrorKind::TimedOut,
        ErrorKind::Disconnected,
        ErrorKind::Interrupted,
        ErrorKind::FileTooLarge,
        ErrorKind::Unsupported,
        ErrorKind::Cancelled,
        ErrorKind::PasswordNeeded,
        ErrorKind::PasswordWrong,
        ErrorKind::Damaged,
        ErrorKind::Swells,
        ErrorKind::ArchiveChanged,
        ErrorKind::PartMissing,
        ErrorKind::OutOfMemory,
        ErrorKind::Other,
    ];

    #[test]
    fn cannot_open_names_the_reason() {
        assert_eq!(
            cannot_open(ErrorKind::PermissionDenied),
            "열 수 없습니다: 권한이 없습니다"
        );
        assert_eq!(
            cannot_open(ErrorKind::NotFound),
            "열 수 없습니다: 찾을 수 없습니다"
        );
        assert_eq!(
            background_failed(),
            "시스템 자원이 부족해 일을 시작하지 못했습니다. 잠시 뒤에 다시 해 보세요"
        );
    }

    #[test]
    fn the_status_line_says_all_that_the_rows_are_filtered_by() {
        let says = |text, worn, problem| {
            let filter = StatusFilter {
                text,
                worn,
                problem,
                shown: 4,
                of: 9,
            };
            let parts = status_parts(&StatusFacts {
                items: 4,
                selected: 0,
                selected_bytes: None,
                selected_folders: 0,
                filter: Some(filter),
                free: None,
                reading: None,
            });
            parts[1..].to_vec()
        };
        let worn = ["라벨 중요".to_owned(), "태그 여행".to_owned()];
        // What they wear says so beside the text, and alone.
        assert_eq!(
            says("*.jpg", &worn, None),
            ["거르기: *.jpg, 라벨 중요, 태그 여행 · 4/9"]
        );
        assert_eq!(
            says("", &worn, None),
            ["거르기: 라벨 중요, 태그 여행 · 4/9"]
        );
        // A text that is no pattern says why, and what they wear hides rows all the same.
        assert_eq!(
            says("[a-", &worn, Some(PatternError::Invalid)),
            [
                "거르기: [a- · 올바른 정규식이 아닙니다",
                "거르기: 라벨 중요, 태그 여행 · 4/9"
            ]
        );
    }

    #[test]
    fn the_status_line_lists_its_parts_in_the_order_of_their_worth() {
        const GB: u64 = 1 << 30;
        let facts = |selected, bytes, folders, filter, free| StatusFacts {
            items: 9,
            selected,
            selected_bytes: bytes,
            selected_folders: folders,
            filter,
            free,
            reading: None,
        };
        // Nothing selected: the count, then the room.
        assert_eq!(
            status_parts(&facts(0, None, 0, None, Some(212 * GB))),
            ["항목 9개", "남은 공간 212 GB"]
        );
        // The room is left out while it is not known.
        assert_eq!(status_parts(&facts(0, None, 0, None, None)), ["항목 9개"]);
        // Files and a folder: the folder adds to the count but not to the size.
        assert_eq!(
            status_parts(&facts(3, Some(1_477_427), 1, None, Some(212 * GB))),
            [
                "3개 선택",
                "크기 1.4 MB",
                "+폴더 1개",
                "항목 9개",
                "남은 공간 212 GB"
            ]
        );
        // Files alone have no folder note; folders alone have no size.
        assert_eq!(
            status_parts(&facts(2, Some(0), 0, None, None)),
            ["2개 선택", "크기 0 바이트", "항목 9개"]
        );
        assert_eq!(
            status_parts(&facts(2, None, 2, None, None)),
            ["2개 선택", "폴더 2개", "항목 9개"]
        );
        // A link or another item alone: counted, with nothing to add up.
        assert_eq!(
            status_parts(&facts(1, None, 0, None, None)),
            ["1개 선택", "항목 9개"]
        );
        // A filter comes after the count and says how many rows show of how many.
        let filter = Some(StatusFilter {
            text: "*.jpg",
            worn: &[],
            problem: None,
            shown: 4,
            of: 9,
        });
        assert_eq!(
            status_parts(&facts(0, None, 0, filter, Some(212 * GB))),
            ["항목 9개", "거르기: *.jpg · 4/9", "남은 공간 212 GB"]
        );
        // One that is no pattern says why instead.
        let wrong = filter.map(|filter| StatusFilter {
            text: "[a-",
            problem: Some(PatternError::Invalid),
            ..filter
        });
        assert_eq!(
            status_parts(&facts(0, None, 0, wrong, None)),
            ["항목 9개", "거르기: [a- · 올바른 정규식이 아닙니다"]
        );
        // Every part at once, in order.
        assert_eq!(
            status_parts(&facts(3, Some(1_477_427), 1, filter, Some(212 * GB))),
            [
                "3개 선택",
                "크기 1.4 MB",
                "+폴더 1개",
                "항목 9개",
                "거르기: *.jpg · 4/9",
                "남은 공간 212 GB"
            ]
        );
        // An empty folder.
        let empty = StatusFacts {
            items: 0,
            ..facts(0, None, 0, None, None)
        };
        assert_eq!(status_parts(&empty), ["항목 0개"]);
        // While the files are read for an order, that is first, once one of them was.
        let reads = |read, of| StatusFacts {
            reading: Some((read, of)),
            ..empty
        };
        assert_eq!(status_parts(&reads(0, 5000)), ["항목 0개"]);
        assert_eq!(
            status_parts(&reads(1200, 5000)),
            ["파일 정보를 읽는 중 1,200/5,000", "항목 0개"]
        );
        // The room is rounded down, as in the sidebar.
        let free = 4 * GB + 2 * GB / 3;
        assert_eq!(
            status_parts(&facts(0, None, 0, None, Some(free)))[1],
            "남은 공간 4.6 GB"
        );
        assert!(drive_space(free, 64 * GB).starts_with("4.6 GB 남음"));
    }

    #[test]
    fn a_long_filter_is_cut_at_a_whole_character() {
        let text = "아주아주아주아주아주아주아주아주 긴 거르기 글";
        let parts = status_parts(&StatusFacts {
            items: 3,
            selected: 0,
            selected_bytes: None,
            selected_folders: 0,
            filter: Some(StatusFilter {
                text,
                worn: &[],
                problem: None,
                shown: 1,
                of: 3,
            }),
            free: None,
            reading: None,
        });
        let filter = &parts[1];
        assert!(filter.starts_with("거르기: 아주아주"), "{filter}");
        assert!(filter.ends_with("… · 1/3"), "{filter}");
        assert!(text_cells(filter) < text_cells(text), "{filter}");
    }

    #[test]
    fn text_cells_count_a_hangul_syllable_as_two() {
        assert_eq!(text_cells(""), 0);
        assert_eq!(text_cells("abc 12"), 6);
        assert_eq!(text_cells("선택 2개"), 4 + 1 + 1 + 2);
        assert_eq!(text_cells("…"), 1);
    }

    #[test]
    fn a_narrow_status_line_drops_its_parts_from_the_right() {
        let parts = [
            "3개 선택",
            "크기 1.4 MB",
            "+폴더 1개",
            "항목 9개",
            "남은 공간 212 GB",
        ];
        let at = |cells| fit_status(&parts, cells);
        let all = "3개 선택 · 크기 1.4 MB · +폴더 1개 · 항목 9개 · 남은 공간 212 GB";
        assert_eq!(text_cells(all), 64);
        assert_eq!(at(64), all);
        assert_eq!(at(1000), all);
        // The room goes first, then the count, then the folders, then the size.
        assert_eq!(at(63), "3개 선택 · 크기 1.4 MB · +폴더 1개 · 항목 9개");
        assert_eq!(at(45), "3개 선택 · 크기 1.4 MB · +폴더 1개 · 항목 9개");
        assert_eq!(at(44), "3개 선택 · 크기 1.4 MB · +폴더 1개");
        assert_eq!(at(34), "3개 선택 · 크기 1.4 MB · +폴더 1개");
        assert_eq!(at(33), "3개 선택 · 크기 1.4 MB");
        assert_eq!(at(22), "3개 선택 · 크기 1.4 MB");
        assert_eq!(at(21), "3개 선택");
        // What comes first stays, however narrow, and is never cut in the middle.
        assert_eq!(at(8), "3개 선택");
        assert_eq!(at(1), "3개 선택");
        assert_eq!(at(0), "3개 선택");
        assert_eq!(fit_status(&[] as &[&str], 10), "");
    }

    #[test]
    fn the_status_line_of_a_filtered_folder_fits_a_narrow_pane() {
        const GB: u64 = 1 << 30;
        let parts = status_parts(&StatusFacts {
            items: 4,
            selected: 0,
            selected_bytes: None,
            selected_folders: 0,
            filter: Some(StatusFilter {
                text: "*.jpg",
                worn: &[],
                problem: None,
                shown: 4,
                of: 9,
            }),
            free: Some(212 * GB),
            reading: None,
        });
        let line = |cells| fit_status(&parts, cells);
        assert_eq!(
            line(80),
            "항목 4개 · 거르기: *.jpg · 4/9 · 남은 공간 212 GB"
        );
        // 8 + 3 + 19 = 30 cells for the first two.
        assert_eq!(line(40), "항목 4개 · 거르기: *.jpg · 4/9");
        assert_eq!(line(29), "항목 4개");
    }

    #[test]
    fn history_rows_say_what_was_done() {
        let names = |from: &str, to: &str| (path(from), path(to));
        let (from, to) = names("a.txt", "b.txt");
        let renamed = UndoRecord::Renamed { from, to };
        assert_eq!(
            history_action(&renamed, false),
            "이름 바꾸기: a.txt → b.txt"
        );
        // Doing it again after an undo renames the other way round: the record is the undo's.
        assert_eq!(history_action(&renamed, true), "이름 바꾸기: b.txt → a.txt");

        let moved = |count: usize| UndoRecord::Moved {
            moves: (0..count)
                .map(|i| MovedItem {
                    from: path(&format!("src/f{i}.txt")),
                    to: path(&format!("dest/f{i}.txt")),
                })
                .collect(),
            created_dirs: Vec::new(),
            removed_dirs: Vec::new(),
            overwritten: 0,
            copied_dirs: Vec::new(),
        };
        assert_eq!(history_action(&moved(3), false), "이동: 3개 항목 → dest");
        assert_eq!(history_action(&moved(1), false), "이동: f0.txt → dest");
        assert_eq!(history_action(&moved(3), true), "이동: 3개 항목 → src");

        let copied = UndoRecord::Copied {
            created: vec![rf_jobs::CreatedItem {
                path: path("dest/c.txt"),
                is_dir: false,
                size: 1,
                modified: None,
                identity: None,
            }],
            overwritten: 0,
            at: None,
            by: CopiedBy::Copy,
        };
        assert_eq!(history_action(&copied, false), "복사: c.txt → dest");
        // Doing a copy's undo again takes the copy out of the trash.
        assert_eq!(history_action(&copied, true), "휴지통으로: c.txt");

        let made = |kind| UndoRecord::Created {
            path: path("새 폴더"),
            kind,
        };
        assert_eq!(
            history_action(&made(CreateKind::Dir), false),
            "새 폴더: 새 폴더"
        );
        assert_eq!(
            history_action(&made(CreateKind::File), false),
            "새 파일: 새 폴더"
        );
        // Doing the creation again after its undo is a record of a removal.
        let removed = UndoRecord::Removed {
            path: path("새 폴더"),
            kind: CreateKind::Dir,
        };
        assert_eq!(history_action(&removed, true), "새 폴더: 새 폴더");
        assert_eq!(
            history_action(&made(CreateKind::Dir), true),
            "삭제: 새 폴더"
        );

        let trashed = |count: usize| UndoRecord::Trashed {
            items: (0..count)
                .map(|i| rf_jobs::TrashedItem {
                    original: path(&format!("t{i}.txt")),
                    location: None,
                    stamp: None,
                })
                .collect(),
        };
        assert_eq!(history_action(&trashed(1), false), "휴지통으로: t0.txt");
        assert_eq!(history_action(&trashed(4), false), "휴지통으로: 4개 항목");
        assert_eq!(
            history_action(&trashed(4), true),
            "휴지통에서 꺼내기: 4개 항목"
        );

        let links = UndoRecord::LinksMade {
            at: vec![(path("l.lnk"), LinkKind::Shortcut, path("t"))],
        };
        assert_eq!(history_action(&links, false), "링크 만들기: l.lnk");
        assert_eq!(history_action(&links, true), "링크 지우기: l.lnk");
    }

    #[test]
    fn undo_names_the_folders_made() {
        let at = |names: &[&str]| names.iter().map(|name| path(name)).collect::<Vec<_>>();
        let three = at(&["반/1", "반/2", "반/3"]);
        let made = UndoRecord::FoldersMade { at: three.clone() };
        let removed = UndoRecord::FoldersRemoved { at: three };
        assert_eq!(history_action(&made, false), "폴더 3개 만들기");
        assert_eq!(history_action(&made, true), "삭제: 3개 항목");
        // The row of a redo says what it does, and that of a redo that was undone what it did.
        assert_eq!(history_action(&removed, true), "폴더 3개 만들기");
        assert_eq!(history_action(&removed, false), "삭제: 3개 항목");
        assert_eq!(undone(&made), "폴더 만들기를 되돌렸습니다");
        // One is a new folder as any other.
        let made = UndoRecord::FoldersMade { at: at(&["반/1"]) };
        assert_eq!(history_action(&made, false), "새 폴더: 1");
        assert_eq!(history_action(&made, true), "삭제: 1");
        assert_eq!(undone(&made), "만들기를 되돌렸습니다");

        let english = Localizer::new(Lang::En);
        for (key, n, said) in [
            ("undo-folders-made", 1, "Making 1 folder"),
            ("undo-folders-made", 3, "Making 3 folders"),
            ("job-make-folders", 1, "Make 1 folder"),
            ("job-make-folders", 3, "Make 3 folders"),
            (
                "undo-folders-kept",
                1,
                "1 folder was kept because it is not empty",
            ),
            (
                "undo-folders-kept",
                3,
                "3 folders were kept because they are not empty",
            ),
        ] {
            assert_eq!(english.text(key, &[("count", count(n))]), said);
        }
        let undone = english.text("job-undone", &[("work", "folders".into())]);
        assert_eq!(undone, "Undid the new folders");
    }

    #[test]
    fn a_long_name_in_a_history_row_is_cut_in_the_middle() {
        let long = "가".repeat(40);
        let renamed = UndoRecord::Renamed {
            from: path(&long),
            to: path("b.txt"),
        };
        let text = history_action(&renamed, false);
        assert!(text.starts_with("이름 바꾸기: 가가"), "{text}");
        assert!(text.contains('…') && text.ends_with(" → b.txt"), "{text}");
        assert!(text_cells(&text) < 70, "{text}");
    }

    #[test]
    fn history_notes_mark_the_next_row_and_say_why_a_row_waits_or_may_not_run() {
        assert_eq!(history_note(false, true, None), "다음에 되돌릴 작업");
        assert_eq!(history_note(true, true, None), "다음에 다시 실행할 작업");
        assert_eq!(history_note(false, false, None), undo_order());
        assert_eq!(
            history_note(true, false, None),
            "먼저 다시 실행할 작업이 있습니다"
        );
        assert_eq!(
            history_note(false, true, Some(Stale::Missing)),
            "항목이 목록에 보이지 않아 되돌리지 못할 수 있습니다"
        );
        assert_eq!(
            history_note(false, true, Some(Stale::Changed)),
            "그 뒤에 항목이 바뀌어 되돌리지 못할 수 있습니다"
        );
        assert_eq!(
            history_note(true, true, Some(Stale::Missing)),
            "항목이 목록에 보이지 않아 다시 실행하지 못할 수 있습니다"
        );
        // Why it may not run comes before where it stands in the order.
        assert_eq!(
            history_note(false, false, Some(Stale::Missing)),
            "항목이 목록에 보이지 않아 되돌리지 못할 수 있습니다"
        );
        assert_eq!(history_button(false), "되돌리기");
        assert_eq!(history_button(true), "다시 실행");
        assert_eq!(history_head(3), "되돌리기 기록 3개");
        assert_eq!(history_undo_section(2), "되돌릴 수 있음 2개");
        assert_eq!(history_redo_section(1), "다시 실행할 수 있음 1개");
    }

    #[test]
    fn history_times_show_the_day_only_when_it_is_not_today() {
        use std::time::{Duration, SystemTime};
        let seoul = TimeZone::get("Asia/Seoul").expect("Asia/Seoul is in the database");
        // 2026-10-30 05:32:00 UTC is 14:32 in Seoul.
        let at = SystemTime::UNIX_EPOCH + Duration::from_mins(29_888_972);
        let same_day = at + Duration::from_hours(3);
        let next_day = at + Duration::from_hours(24);
        assert_eq!(history_time(at, same_day, &seoul), "14:32");
        assert_eq!(history_time(at, next_day, &seoul), "10월 30일 14:32");
        // A row that was never stamped shows no time.
        assert_eq!(history_time(SystemTime::UNIX_EPOCH, same_day, &seoul), "");
    }

    #[test]
    fn places_have_sidebar_names() {
        let names: Vec<&str> = KnownFolder::ALL.into_iter().map(favorite).collect();
        assert_eq!(
            names,
            [
                "홈",
                "바탕 화면",
                "문서",
                "다운로드",
                "사진",
                "음악",
                "동영상"
            ]
        );
        assert_eq!(drive_letter('C'), "로컬 디스크 (C:)");
        assert_eq!(drive_letter('D'), "드라이브 (D:)");
        assert_eq!(system_disk(), "시스템 디스크");
    }

    #[test]
    fn drive_space_matches_mockup() {
        const GB: u64 = 1 << 30;
        assert_eq!(drive_space(128 * GB, 512 * GB), "128 GB 남음 / 512 GB");
        assert_eq!(drive_space(212 * GB, 1024 * GB), "212 GB 남음 / 1 TB");
        // Free space just below 10 GB does not round up to 10 GB.
        assert_eq!(drive_space(10 * GB - 1, 64 * GB), "9.9 GB 남음 / 64 GB");
    }

    #[test]
    fn a_gone_start_folder_is_named_by_its_end() {
        // Eight folders of ten characters: far past the 60 a notice shows of a path, wherever
        // the system's temporary folder is.
        let names: Vec<String> = (0..8).map(|i| format!("긴-폴더-이름-{i:02}")).collect();
        let gone = names
            .iter()
            .try_fold(path("작업"), |folder, name| folder.join(name))
            .expect("plain names");
        let notice = start_folder_gone(&gone);
        let shown = notice
            .strip_prefix("열려던 폴더를 찾을 수 없습니다: ")
            .unwrap_or_else(|| panic!("{notice}"));
        // The middle goes; the root, and the last five folders that fit, stay.
        let sep = std::path::MAIN_SEPARATOR.to_string();
        let end = names[3..].join(&sep);
        assert!(shown.ends_with(&format!("…{sep}{end}")), "{shown}");
        assert!(!shown.contains(&names[2]), "{shown}");
        assert!(shown.chars().count() <= 60, "{shown}");
    }

    #[test]
    fn every_error_kind_has_words() {
        assert_eq!(error_kind(ErrorKind::NotFound), "찾을 수 없습니다");
        assert_eq!(error_kind(ErrorKind::PermissionDenied), "권한이 없습니다");
        assert_eq!(
            error_kind(ErrorKind::AlreadyExists),
            "같은 이름의 항목이 이미 있습니다"
        );
        assert_eq!(
            error_kind(ErrorKind::StorageFull),
            "디스크 공간이 부족합니다"
        );
        assert_eq!(error_kind(ErrorKind::ReadOnly), "읽기 전용 위치입니다");
        assert_eq!(error_kind(ErrorKind::Busy), "다른 프로그램이 사용 중입니다");
        assert_eq!(error_kind(ErrorKind::Other), "알 수 없는 오류가 났습니다");
        // The item that is no folder may be the last one of the path, too.
        assert_eq!(
            error_kind(ErrorKind::NotADirectory),
            "경로에 폴더가 아닌 항목이 있습니다"
        );

        let mut seen = HashSet::new();
        for kind in ERROR_KINDS {
            let words = error_kind(kind);
            assert!(is_korean(words), "{kind:?}: {words:?}");
            assert!(!words.contains(". "), "{kind:?} is one sentence: {words:?}");
            assert!(seen.insert(words), "{kind:?} shares its words: {words:?}");
        }
    }

    fn all_reasons() -> Vec<FailureReason> {
        vec![
            FailureReason::IntoItself,
            FailureReason::NoTargetFolder,
            FailureReason::TargetNotAFolder,
            FailureReason::TooDeep,
            FailureReason::LinkLoop,
            FailureReason::TooManyLinks,
            FailureReason::LinkChanged,
            FailureReason::AbsoluteLink,
            FailureReason::UnsafeLink,
            FailureReason::ArchiveInItself,
            FailureReason::UnseenThere,
            FailureReason::ArchiveReadOnly,
            FailureReason::NotARegularFile,
            FailureReason::SourceCutShort,
            FailureReason::NotTheSame,
            FailureReason::CopiedAgain,
            FailureReason::KindMismatch,
            FailureReason::NoFreeName,
            FailureReason::OntoItself,
            FailureReason::ChangedWhileMoved,
            FailureReason::CopyGone,
            FailureReason::KeptAsTargetFolder,
            FailureReason::CannotTellOwnFolder,
            FailureReason::OtherVolume,
            FailureReason::TrashRefused,
            FailureReason::DeletedNotTrashed,
            FailureReason::ChangedWhileDeleted,
            FailureReason::Overwritten,
            FailureReason::ChangedSinceCopy,
            FailureReason::ChangedSinceReplaced,
            FailureReason::ChangedSinceCompared,
            FailureReason::KeptForWhatDidNotCome,
            FailureReason::ChangedSinceFound,
            FailureReason::NoneWouldBeLeft,
            FailureReason::OnlyInTrash,
            FailureReason::NoMoreNames,
            FailureReason::ChangedSinceCreated,
            FailureReason::NotEmpty,
            FailureReason::TrashLocationUnknown,
            FailureReason::AcrossLocations,
            FailureReason::LeftAside,
            FailureReason::TempLeftBehind,
            FailureReason::Issue(IssueKind::ReservedName),
        ]
        .into_iter()
        .chain(
            [
                (Compared::Same, Compared::Missing),
                (Compared::Same, Compared::Changed),
                (Compared::Same, Compared::Unknown),
                (Compared::Changed, Compared::Unknown),
                (Compared::Missing, Compared::Unknown),
                (Compared::Unknown, Compared::Unknown),
            ]
            .map(|(copy, original)| FailureReason::CopyKept(CopyFound { copy, original })),
        )
        .chain([FailureReason::CopyPartlyDeleted])
        .collect()
    }

    #[test]
    fn every_failure_reason_has_words() {
        assert_eq!(
            failure_reason(&FailureReason::IntoItself),
            "폴더를 자기 안으로 복사하거나 옮길 수 없습니다"
        );
        assert_eq!(
            failure_reason(&FailureReason::TrashRefused),
            "휴지통으로 보낼 수 없습니다"
        );
        assert_eq!(
            failure_reason(&FailureReason::OtherVolume),
            "다른 드라이브의 항목이라 건너뛰었습니다"
        );
        assert_eq!(
            failure_reason(&FailureReason::ChangedSinceCopy),
            "만든 뒤 바뀌어 되돌리지 않았습니다"
        );
        // A copy that a delete of copies kept, by why it stays.
        let kept =
            |copy, original| failure_reason(&FailureReason::CopyKept(CopyFound { copy, original }));
        assert_eq!(
            kept(Compared::Same, Compared::Changed),
            "원본이 바뀌어 복사본을 지우지 않았습니다"
        );
        assert_eq!(
            kept(Compared::Changed, Compared::Unknown),
            "복사본이 바뀌어 지우지 않았습니다"
        );
        // The engine cannot tell its own delete from another change: it may have been one.
        assert_eq!(
            failure_reason(&FailureReason::CopyPartlyDeleted),
            "복사본의 일부를 이미 지웠을 수 있어 나머지는 안전하게 비교할 수 없으므로 남겨 두었습니다"
        );

        let mut seen = HashSet::new();
        for reason in all_reasons() {
            let words = failure_reason(&reason);
            assert!(is_korean(&words), "{reason:?}: {words:?}");
            assert!(
                seen.insert(words.clone()),
                "{reason:?} shares its words: {words:?}"
            );
        }
        assert_eq!(
            failure_reason(&FailureReason::LinkLoop),
            "바로 가기가 자기를 담은 폴더를 다시 가리켜 따라갈 수 없습니다"
        );
        assert_eq!(
            failure_reason(&FailureReason::SourceCutShort),
            "복사하는 동안 원본 파일이 줄어들어 사본을 만들지 않았습니다"
        );
    }

    #[test]
    fn every_problem_of_a_server_has_words() {
        let problems = [
            RemoteProblem::LoginNeeded,
            RemoteProblem::LoginRefused,
            RemoteProblem::NotTrusted,
            RemoteProblem::NoHost,
            RemoteProblem::NotThatService,
            RemoteProblem::TooOld,
            RemoteProblem::BadKeyFile,
            RemoteProblem::Lost,
            RemoteProblem::Slow,
            RemoteProblem::Refused,
            RemoteProblem::Odd,
        ];
        // None shares its words with an error that is no server's: the kinds alone are not enough.
        let mut seen: HashSet<_> = ERROR_KINDS.into_iter().map(error_kind).collect();
        for problem in problems {
            let words = server_problem(problem);
            assert!(is_korean(words), "{problem:?}: {words:?}");
            assert!(
                !words.contains(". "),
                "{problem:?} is one sentence: {words:?}"
            );
            assert!(
                seen.insert(words),
                "{problem:?} shares its words: {words:?}"
            );
        }
        let failure = ItemFailure {
            source: None,
            target: None,
            stage: rf_jobs::Stage::Write,
            kind: RemoteProblem::LoginRefused.kind(),
            message: String::new(),
            reason: Some(FailureReason::Server(RemoteProblem::LoginRefused)),
        };
        let words = "사용자 이름이나 비밀번호가 맞지 않습니다";
        assert_eq!(item_failure(&failure), words);
        assert_eq!(error_ask_reason(&failure), words);
    }

    #[test]
    fn a_refused_name_says_it_was_not_used() {
        // A rename or a create refuses every name with an issue, warnings too.
        let reserved = failure_reason(&FailureReason::Issue(IssueKind::ReservedName));
        assert_eq!(
            reserved,
            "Windows가 장치 이름으로 쓰는 이름입니다(CON, NUL 등). 이 이름은 쓸 수 없습니다"
        );
        assert!(!reserved.contains("열기 어려울"), "{reserved}");
        assert_eq!(
            failure_reason(&FailureReason::Issue(IssueKind::TrailingDotOrSpace)),
            "이름이 마침표나 공백으로 끝납니다. 이 이름은 쓸 수 없습니다"
        );
        assert_eq!(
            failure_reason(&FailureReason::Issue(IssueKind::NameTooLong {
                len: 300,
                max: 255
            })),
            "이름이 너무 깁니다. 더 짧게 바꿔 주세요"
        );
        assert_eq!(
            failure_reason(&FailureReason::Issue(IssueKind::PathTooLong {
                len: 300,
                max: 260
            })),
            "경로가 너무 깁니다. 더 얕은 폴더나 짧은 이름을 써 주세요"
        );
        // Every issue starts with its fact.
        for issue in all_issues() {
            let words = failure_reason(&FailureReason::Issue(issue.clone()));
            assert!(words.starts_with(&issue_kind(&issue)), "{issue:?}: {words}");
            assert!(words.len() > issue_kind(&issue).len(), "{issue:?}: {words}");
        }
    }

    #[test]
    fn the_review_says_what_follows_from_an_issue() {
        assert_eq!(
            preflight_issue(&IssueKind::ReservedName),
            "Windows가 장치 이름으로 쓰는 이름입니다(CON, NUL 등). 그대로 두면 Windows에서 열기 어려울 수 있습니다"
        );
        assert_eq!(
            preflight_issue(&IssueKind::TrailingDotOrSpace),
            "이름이 마침표나 공백으로 끝납니다. 그대로 두면 Windows에서 열기 어려울 수 있습니다"
        );
        assert_eq!(
            preflight_issue(&IssueKind::NameTooLong { len: 300, max: 255 }),
            "이름이 너무 깁니다. 이 항목은 대상 위치에 둘 수 없습니다"
        );
        let space = preflight_issue(&IssueKind::NotEnoughSpace {
            needed: 2048,
            available: 1024,
        });
        assert!(
            space.ends_with("계속하면 공간이 모자라 중간에 멈출 수 있습니다"),
            "{space}"
        );
        let mut seen = HashSet::new();
        for issue in all_issues() {
            let words = preflight_issue(&issue);
            assert!(words.starts_with(&issue_kind(&issue)), "{issue:?}: {words}");
            assert!(
                seen.insert(words.clone()),
                "{issue:?} shares its words: {words:?}"
            );
        }
    }

    fn all_issues() -> [IssueKind; 9] {
        [
            IssueKind::InvalidCharacter(':'),
            IssueKind::ReservedName,
            IssueKind::TrailingDotOrSpace,
            IssueKind::NameTooLong { len: 300, max: 255 },
            IssueKind::PathTooLong { len: 300, max: 260 },
            IssueKind::FileTooLarge {
                size: 5 * 1024 * 1024 * 1024,
                max: 4 * 1024 * 1024 * 1024 - 1,
            },
            IssueKind::CaseCollision {
                other: OsString::from("Readme.md"),
            },
            IssueKind::NotEnoughSpace {
                needed: 3 * 1024 * 1024,
                available: 1024 * 1024,
            },
            IssueKind::Inflates {
                packed: 42 * 1024,
                size: 5 * 1024 * 1024 * 1024,
            },
        ]
    }

    #[test]
    fn every_issue_kind_has_words() {
        let issues = all_issues();
        let mut seen = HashSet::new();
        for issue in &issues {
            let words = issue_kind(issue);
            assert!(is_korean(&words), "{issue:?}: {words:?}");
            assert!(
                seen.insert(words.clone()),
                "{issue:?} shares its words: {words:?}"
            );
        }
        // The details of the issue are part of the words.
        assert!(issue_kind(&issues[0]).contains("‘:’"));
        // The issue states a fact; what follows from it depends on the job.
        assert_eq!(
            issue_kind(&issues[1]),
            "Windows가 장치 이름으로 쓰는 이름입니다(CON, NUL 등)"
        );
        // A length may count bytes or UTF-16 units, or the temporary path: no numbers.
        assert_eq!(issue_kind(&issues[3]), "이름이 너무 깁니다");
        assert_eq!(issue_kind(&issues[4]), "경로가 너무 깁니다");
        assert!(issue_kind(&issues[5]).contains("(5 GB, 최대 3.9 GB)"));
        assert!(issue_kind(&issues[6]).contains("Readme.md"));
        assert!(issue_kind(&issues[7]).contains("(필요 3 MB, 남은 공간 1 MB)"));
        assert_eq!(
            issue_kind(&issues[8]),
            "압축을 풀면 5 GB로, 압축 파일(42 KB)에 비해 지나치게 큽니다"
        );
        // A size over a limit never reads as the limit: 4 GiB on FAT32.
        let fat32 = issue_kind(&IssueKind::FileTooLarge {
            size: 4 * 1024 * 1024 * 1024,
            max: 4 * 1024 * 1024 * 1024 - 1,
        });
        assert!(fat32.contains("(4 GB, 최대 3.9 GB)"), "{fat32}");
        // Nor a need a few bytes over what is free.
        let space = issue_kind(&IssueKind::NotEnoughSpace {
            needed: 1_288_490_192,
            available: 1_288_490_189,
        });
        assert!(space.contains("(필요 1.3 GB, 남은 공간 1.2 GB)"), "{space}");
        // A control character is spelled out, not printed.
        assert!(issue_kind(&IssueKind::InvalidCharacter('\u{1}')).contains("U+0001"));
    }

    fn path(text: &str) -> VPath {
        VPath::local(std::env::temp_dir().join(text)).expect("a local path")
    }

    #[test]
    fn work_follows_the_spec() {
        let transfer = |mode| {
            JobSpec::Transfer(TransferSpec {
                mode,
                items: Vec::new(),
                options: TransferOptions::default(),
                retried: false,
                to_open: false,
                resumes: None,
            })
        };
        let delete = |method| {
            JobSpec::Delete(DeleteSpec {
                paths: Vec::new(),
                method,
                errors: ErrorPolicy::default(),
                retried: false,
            })
        };
        assert_eq!(JobWork::of(&transfer(TransferMode::Copy)), JobWork::Copy);
        // What is in archives is unpacked, unless something else is copied with it.
        let inside = |name: &str| VPath::archive(&path("a.zip")).join(name).expect("a name");
        let item = |source: VPath| TransferItem {
            source,
            target: path("b"),
        };
        let options = TransferOptions::default();
        let copies = |items| JobSpec::Transfer(TransferSpec::copies(items, options));
        let unpack = copies(vec![
            item(inside("x")),
            item(VPath::archive(&path("a.zip"))),
        ]);
        assert_eq!(JobWork::of(&unpack), JobWork::Unpack);
        let both = copies(vec![item(inside("x")), item(path("x"))]);
        assert_eq!(JobWork::of(&both), JobWork::Copy);
        // From one archive into another it is a copy.
        let across = TransferItem {
            source: inside("x"),
            target: VPath::archive(&path("b.zip")),
        };
        assert_eq!(JobWork::of(&copies(vec![across])), JobWork::Copy);
        assert_eq!(JobWork::of(&copies(Vec::new())), JobWork::Copy);
        let pack = JobSpec::Pack(PackSpec {
            sources: vec![path("x"), path("y")],
            target: path("모음.zip"),
            how: PackHow::default(),
            piece: None,
            conflict: ConflictPolicy::Ask,
            errors: ErrorPolicy::Continue,
        });
        assert_eq!(JobWork::of(&pack), JobWork::Pack);
        assert_eq!(job_detail(&pack), "항목 2개 → 모음.zip");
        assert_eq!(JobWork::of(&transfer(TransferMode::Move)), JobWork::Move);
        let file = VPath::archive(&path("a.zip"))
            .join("b.txt")
            .expect("a name");
        let open = TransferSpec::copy_to_open(&file, &path("cache")).expect("a copy");
        let open = JobSpec::Transfer(open);
        assert_eq!(JobWork::of(&open), JobWork::Open);
        assert_eq!(job_detail(&open), "b.txt");
        assert_eq!(JobWork::of(&delete(DeleteMethod::Trash)), JobWork::Trash);
        assert_eq!(
            JobWork::of(&delete(DeleteMethod::Permanent)),
            JobWork::Delete
        );
        let rename = JobSpec::Rename {
            from: path("a"),
            to: path("b"),
        };
        assert_eq!(JobWork::of(&rename), JobWork::Rename);
        let compose = JobSpec::ComposeNames {
            items: vec![path("a"), path("b")],
            inside: true,
            given: Vec::new(),
        };
        assert_eq!(JobWork::of(&compose), JobWork::Compose);
        assert_eq!(job_detail(&compose), "항목 2개");
        let create = JobSpec::Create {
            parent: path("a"),
            name: OsString::from("새 폴더"),
            kind: CreateKind::Dir,
        };
        assert_eq!(JobWork::of(&create), JobWork::Create);
        // A redo is an undo spec too; only the caller knows it asked for a redo.
        let undo = JobSpec::Undo(UndoRecord::Trashed { items: Vec::new() });
        assert_eq!(JobWork::of(&undo), JobWork::Undo);
    }

    #[test]
    fn many_names_are_a_rename_and_joined_letters_are_not() {
        let name = |of: &str| NewName {
            path: path(of),
            name: "c".to_owned(),
        };
        let many = |names: &[&str]| JobSpec::RenameMany {
            items: names.iter().map(|of| name(of)).collect(),
            before: None,
        };
        assert_eq!(JobWork::of(&many(&["a"])), JobWork::Rename);
        assert_eq!(job_detail(&many(&["a"])), "a → c");
        assert_eq!(job_detail(&many(&["a", "b"])), "항목 2개");
        // What an undo of many names gives back, by the names themselves.
        let renamed = |pairs: &[(&str, &str)]| UndoRecord::RenamedMany {
            items: pairs
                .iter()
                .map(|(from, to)| MovedItem {
                    from: path(from),
                    to: path(to),
                })
                .collect(),
        };
        let split = "\u{1112}\u{1161}\u{11ab}";
        for joined in [[(split, "한")], [("한", split)]] {
            assert_eq!(
                undone(&renamed(&joined)),
                "풀어진 이름 합치기를 되돌렸습니다"
            );
        }
        let both = renamed(&[(split, "한"), ("a", "b")]);
        assert_eq!(undone(&both), "이름 바꾸기를 되돌렸습니다");
    }

    #[test]
    fn a_sync_says_which_way_it_goes() {
        let copy = |from: &VPath, to: &VPath| rf_sync::Copy {
            from: from.join("a").unwrap(),
            to: to.join("a").unwrap(),
            over: None,
        };
        let delete = |from: &VPath| rf_sync::Delete {
            path: from.join("b").unwrap(),
            seen: rf_sync::Seen::Link { modified: None },
        };
        let (left, right) = (path("사진"), path("백업"));
        let sync = |copies: Vec<rf_sync::Copy>, deletes: Vec<rf_sync::Delete>| {
            JobSpec::Sync(Box::new(rf_jobs::SyncSpec {
                left: left.clone(),
                right: right.clone(),
                work: rf_sync::Work {
                    folders: Vec::new(),
                    copies,
                    deletes,
                },
                trash: [true; 2],
                errors: ErrorPolicy::Continue,
                verify: rf_jobs::Verify::default(),
            }))
        };
        let forth = sync(vec![copy(&left, &right)], vec![delete(&right)]);
        assert_eq!(JobWork::of(&forth), JobWork::Sync);
        assert_eq!(job_detail(&forth), "사진 → 백업");
        assert_eq!(
            job_detail(&sync(Vec::new(), vec![delete(&left)])),
            "백업 → 사진"
        );
        let both = sync(vec![copy(&left, &right), copy(&right, &left)], Vec::new());
        assert_eq!(job_detail(&both), "사진 ↔ 백업");
        let record = UndoRecord::Synced {
            items: 3,
            steps: Vec::new(),
            by: SyncedBy::Sync,
        };
        assert_eq!(undone(&record), "폴더 동기화를 되돌렸습니다");
        for redo in [false, true] {
            assert_eq!(history_action(&record, redo), "폴더 동기화: 3개 항목");
        }
    }

    #[test]
    fn a_job_of_files_alike_says_what_becomes_of_them() {
        let file = |name: &str| rf_jobs::CreatedItem {
            path: path(name),
            is_dir: false,
            size: 1,
            modified: None,
            identity: None,
        };
        let job = |act, go: &[&str]| {
            JobSpec::Dedupe(Box::new(rf_jobs::DedupeSpec {
                alike: go
                    .iter()
                    .map(|name| rf_jobs::Alike {
                        keep: file("keep"),
                        go: vec![file(name)],
                    })
                    .collect(),
                act,
                errors: ErrorPolicy::Continue,
                resumed: false,
            }))
        };
        let took = Duration::from_secs(2);
        for (act, work, done, undid) in [
            (
                DedupeAct::Trash,
                JobWork::Dupes,
                "휴지통으로 보낸 중복 파일 2개",
                "항목 2개를 휴지통으로 보냈습니다",
            ),
            (
                DedupeAct::Link,
                JobWork::HardLink,
                "하드 링크로 바꾼 파일 2개",
                "항목 2개를 하드 링크로 바꿨습니다",
            ),
        ] {
            assert_eq!(JobWork::of(&job(act, &["a"])), work);
            assert_eq!(job_detail(&job(act, &["a"])), "a");
            assert_eq!(job_detail(&job(act, &["a", "b"])), "항목 2개");
            let report = job_report(work, 2, 0, 0, None, took);
            assert!(report.starts_with(done), "{report}");
            assert_eq!(items_done(work, 2, 2, 0), undid);
        }
        let record = UndoRecord::Synced {
            items: 3,
            steps: Vec::new(),
            by: SyncedBy::Links,
        };
        assert_eq!(undone(&record), "하드 링크로 바꾸기를 되돌렸습니다");
        for redo in [false, true] {
            assert_eq!(
                history_action(&record, redo),
                "하드 링크로 바꾼 파일: 3개 항목"
            );
        }
    }

    const WORKS: [JobWork; 18] = [
        JobWork::Copy,
        JobWork::Move,
        JobWork::Unpack,
        JobWork::Pack,
        JobWork::Convert,
        JobWork::Link,
        JobWork::Trash,
        JobWork::Delete,
        JobWork::Rename,
        JobWork::Compose,
        JobWork::Sync,
        JobWork::Dupes,
        JobWork::HardLink,
        JobWork::Create,
        JobWork::Restore,
        JobWork::Undo,
        JobWork::Redo,
        JobWork::Other,
    ];

    #[test]
    fn what_cannot_be_unpacked_says_so() {
        let archive = VPath::archive(&path("a.zip"));
        let why = |source: VPath, kind| {
            item_failure(&ItemFailure {
                source: Some(source),
                target: None,
                stage: rf_jobs::Stage::Read,
                kind,
                message: String::new(),
                reason: None,
            })
        };
        assert_eq!(
            why(archive.clone(), ErrorKind::Unsupported),
            "압축 파일이 아니거나 이 앱이 읽을 수 없는 형식입니다"
        );
        let item = archive.join("x").expect("a name");
        assert_eq!(
            why(item.clone(), ErrorKind::Unsupported),
            "이 앱이 풀 수 없는 방식으로 압축되어 있습니다"
        );
        assert_eq!(
            why(path("a.zip"), ErrorKind::Unsupported),
            error_kind(ErrorKind::Unsupported)
        );
        assert_eq!(
            why(item, ErrorKind::Damaged),
            error_kind(ErrorKind::Damaged)
        );
    }

    #[test]
    fn a_job_s_row_names_its_file_and_a_waiting_one_what_it_will_do() {
        let file =
            |name: &str| VPath::local(std::env::temp_dir().join(name)).expect("a local path");
        // The name alone, whatever its folders.
        assert_eq!(job_current(&file("보고서.pdf")), "보고서.pdf");
        // A name as wide as the line stays whole.
        let fits = format!("{}.txt", "a".repeat(JOB_FILE_CELLS - 4));
        assert_eq!(job_current(&file(&fits)), fits);
        // A longer one loses its middle: the beginning and the extension stay.
        let long = format!("{}.tar.gz", "backup-2026-11-18-".repeat(6));
        let shown = job_current(&file(&long));
        assert!(text_cells(&shown) <= JOB_FILE_CELLS, "{shown}");
        assert!(shown.starts_with("backup-2026-11-18-"), "{shown}");
        assert!(shown.ends_with(".tar.gz"), "{shown}");
        assert_eq!(shown.matches('…').count(), 1, "{shown}");
        // Hangul counts two cells a syllable.
        let korean = format!("{}.hwp", "회의록".repeat(15));
        let shown = job_current(&file(&korean));
        assert!(text_cells(&shown) <= JOB_FILE_CELLS, "{shown}");
        assert!(
            shown.starts_with("회의록") && shown.ends_with("회의록.hwp"),
            "{shown}"
        );

        // A job that waits says what it will do, and on what.
        assert_eq!(
            queued_detail(JobWork::Copy, "assets → 백업"),
            "복사 · assets → 백업"
        );
        assert_eq!(
            queued_detail(JobWork::Move, "항목 3개 → 백업"),
            "이동 · 항목 3개 → 백업"
        );
        assert_eq!(
            queued_detail(JobWork::Trash, "a.txt"),
            "휴지통으로 보내기 · a.txt"
        );
        // One whose items are not known yet says the work alone.
        assert_eq!(queued_detail(JobWork::Other, ""), "작업");
        for work in WORKS {
            assert!(is_korean(&queued_detail(work, "")), "{work:?}");
        }

        // The window of the job panel is named after the app, wherever the name comes from.
        assert_eq!(
            job_window_title(),
            format!("작업 - {}", rf_core::identity::DISPLAY_NAME)
        );
        assert!(is_korean(job_window_failed()));
    }

    #[test]
    fn job_titles_follow_state() {
        let running = [
            (JobWork::Copy, "복사 중"),
            (JobWork::Move, "이동 중"),
            (JobWork::Trash, "휴지통으로 보내는 중"),
            (JobWork::Delete, "삭제 중"),
            (JobWork::Rename, "이름 바꾸는 중"),
            (JobWork::Compose, "풀어진 이름 합치는 중"),
            (JobWork::Sync, "폴더 동기화하는 중"),
            (JobWork::Dupes, "중복 파일을 휴지통으로 보내는 중"),
            (JobWork::HardLink, "하드 링크로 바꾸는 중"),
            (JobWork::Create, "만드는 중"),
            (JobWork::Undo, "되돌리는 중"),
            (JobWork::Redo, "다시 실행하는 중"),
            (JobWork::Other, "작업 중"),
        ];
        for (work, title) in running {
            assert_eq!(job_title(work, JobState::Running), title);
            assert_eq!(job_title(work, JobState::Planning), title);
            // A question does not change the title; the panel shows the question.
            assert_eq!(job_title(work, JobState::Waiting), title);
            assert_eq!(job_title(work, JobState::Away), title);
            assert_eq!(job_title(work, JobState::Paused), "일시정지됨");
            assert_eq!(job_title(work, JobState::Queued), "대기 중");
        }
        assert_eq!(
            job_title(JobWork::Move, JobState::Finished(Outcome::Completed)),
            "이동했습니다"
        );
    }

    #[test]
    fn job_progress_shows_what_is_known() {
        assert_eq!(
            job_progress(3, 12, 48 * 1024 * 1024, Some(Duration::from_secs(20)), 1),
            "3 / 12 항목 · 48 MB/s · 남은 시간 약 20초 · 대기 중인 작업 1개"
        );
        // One that has no speed to tell can still say how long it takes.
        assert_eq!(
            job_progress(0, 12, 0, Some(Duration::from_secs(20)), 0),
            "0 / 12 항목 · 남은 시간 약 20초"
        );
        assert_eq!(
            job_progress(0, 12, 0, Some(Duration::ZERO), 0),
            "0 / 12 항목"
        );
        assert_eq!(job_progress(0, 0, 0, None, 2), "대기 중인 작업 2개");
        assert_eq!(job_progress(0, 0, 0, None, 0), "");
        // Never more done than planned.
        assert_eq!(job_progress(13, 12, 0, None, 0), "12 / 12 항목");
        assert_eq!(job_checking("3 / 12 항목"), "확인하는 중 · 3 / 12 항목");
        assert_eq!(job_checking(""), "확인하는 중");
        assert_eq!(
            time_left(Duration::from_millis(19_200)),
            "남은 시간 약 20초"
        );
        assert_eq!(time_left(Duration::from_secs(150)), "남은 시간 약 3분");
        assert_eq!(time_left(Duration::from_hours(1)), "남은 시간 약 1시간");
        assert_eq!(time_left(Duration::from_mins(65)), "남은 시간 약 1시간 5분");
    }

    #[test]
    fn a_finished_job_tells_what_it_did_and_how_long_it_took() {
        assert_eq!(
            job_report(
                JobWork::Copy,
                12,
                1,
                0,
                Some(48 * 1024 * 1024),
                Duration::from_secs(80)
            ),
            "복사 12개 · 건너뜀 1개 · 오류 0개 · 평균 48 MB/s · 걸린 시간 1분 20초"
        );
        assert_eq!(
            job_report(JobWork::Delete, 3, 0, 2, None, Duration::from_millis(400)),
            "삭제 3개 · 건너뜀 0개 · 오류 2개 · 걸린 시간 1초 미만"
        );
        for (secs, text) in [
            (0, "1초 미만"),
            (12, "12초"),
            (60, "1분"),
            (80, "1분 20초"),
            (3600, "1시간"),
            (3900, "1시간 5분"),
        ] {
            assert_eq!(took(Duration::from_secs(secs)), text);
        }
    }

    #[test]
    fn a_job_that_ended_unseen_is_told_unless_it_was_cancelled() {
        assert_eq!(
            job_notice(JobWork::Copy, Outcome::Completed, 12, 0).as_deref(),
            Some("복사를 마쳤습니다 · 항목 12개")
        );
        assert_eq!(
            job_notice(JobWork::Move, Outcome::CompletedWithErrors, 5, 2).as_deref(),
            Some("이동을 마쳤지만 항목 2개를 처리하지 못했습니다")
        );
        assert_eq!(
            job_notice(JobWork::Trash, Outcome::Aborted, 1, 0).as_deref(),
            Some("문제가 생겨 휴지통으로 보내기를 중단했습니다")
        );
        assert_eq!(job_notice(JobWork::Copy, Outcome::Cancelled, 1, 0), None);
    }

    #[test]
    fn the_tray_is_named_as_the_system_names_it() {
        assert_eq!(continue_in_tray(Os::Windows), "트레이에서 계속");
        assert_eq!(continue_in_tray(Os::MacOs), "메뉴 막대에서 계속");
        assert_eq!(
            quit_or_tray(Os::Windows),
            "작업이 끝날 때까지 트레이에서 계속할까요?"
        );
        assert_eq!(
            quit_or_tray(Os::MacOs),
            "작업이 끝날 때까지 메뉴 막대에서 계속할까요?"
        );
    }

    #[test]
    fn the_tray_tooltip_shows_how_far_the_jobs_have_got() {
        let row = |title: &str, fraction: f32, progress: &str| JobRow {
            id: rf_jobs::JobId(1),
            title: title.to_owned(),
            detail: String::new(),
            fraction,
            progress: progress.to_owned(),
            paused: false,
            waiting: false,
            current: String::new(),
            speeds: None,
            queued: None,
        };
        assert_eq!(tray_status("앱", &[]), "앱\n대기 중");
        assert_eq!(
            tray_status(
                "앱",
                &[
                    row("복사 중", 0.257, "3 / 12 항목 · 대기 중인 작업 1개"),
                    row("일시정지됨", 1.0, "")
                ]
            ),
            "앱\n복사 중 25%\n일시정지됨 100%\n3 / 12 항목 · 대기 중인 작업 1개"
        );
        assert_eq!(percent(0.0), "0%");
        assert_eq!(percent(0.999), "99%");
        assert_eq!(percent(2.0), "100%");
    }

    #[test]
    fn the_log_picker_and_its_notices_say_what_they_are_for() {
        assert_eq!(pick_log_title(), "로그를 어디에 저장할까요?");
        assert_eq!(
            pick_log_summary("복사했습니다", "assets → 백업"),
            "복사했습니다 · assets → 백업"
        );
        assert_eq!(pick_log_summary("복사했습니다", ""), "복사했습니다");
        assert_eq!(
            log_saved("job-copy-20261030-143207.log"),
            "로그를 저장했습니다: job-copy-20261030-143207.log"
        );
        assert_eq!(
            log_failed(ErrorKind::PermissionDenied),
            "로그를 저장하지 못했습니다: 권한이 없습니다"
        );
    }

    #[test]
    fn the_trash_s_jobs_are_named_by_their_items() {
        let item = |name: &str| {
            rf_vfs::TrashItem::at(std::env::temp_dir().join("Trash").join(name), false)
        };
        let one = JobSpec::DeleteFromTrash {
            items: vec![item("a.txt")],
        };
        assert_eq!(job_detail(&one), "a.txt");
        let two = JobSpec::RestoreFromTrash {
            items: vec![
                (item("a.txt"), std::env::temp_dir().join("a.txt")),
                (item("b.txt"), std::env::temp_dir().join("b.txt")),
            ],
        };
        assert_eq!(job_detail(&two), item_count(2));
        assert_eq!(JobWork::of(&two), JobWork::Restore);
        assert_eq!(queued_detail(JobWork::Restore, "a.txt"), "복원 · a.txt");
    }

    #[test]
    fn job_details_name_the_items_and_the_target() {
        let copy = JobSpec::Transfer(
            TransferSpec::into_dir(
                TransferMode::Copy,
                &[path("assets")],
                &path("백업"),
                TransferOptions::default(),
            )
            .expect("a transfer"),
        );
        // The panel names the target folder, as the 화면 사양 shows it.
        assert_eq!(job_detail(&copy), "assets → 백업");
        let delete = JobSpec::Delete(DeleteSpec {
            paths: vec![path("a"), path("b")],
            method: DeleteMethod::Trash,
            errors: ErrorPolicy::default(),
            retried: false,
        });
        assert_eq!(job_detail(&delete), "항목 2개");
        let rename = JobSpec::Rename {
            from: path("a.txt"),
            to: path("b.txt"),
        };
        assert_eq!(job_detail(&rename), "a.txt → b.txt");
        let create = JobSpec::Create {
            parent: path("작업"),
            name: "새 폴더".into(),
            kind: CreateKind::Dir,
        };
        assert_eq!(job_detail(&create), "새 폴더 → 작업");
        let folders = |names: &[&str]| JobSpec::MakeFolders {
            parent: path("작업"),
            names: names.iter().map(OsString::from).collect(),
        };
        assert_eq!(job_detail(&folders(&["1", "2"])), "폴더 2개 만들기 → 작업");
        assert_eq!(job_detail(&folders(&["1"])), "1 → 작업");
        // A recovered job shows where, the middle of a long path left out.
        assert_eq!(
            recovered_job(&copy, "2026-10-28 22:08", true),
            format!(
                "복사 · assets → {} · 2026-10-28 22:08",
                short_path(&path("백업").to_string(), ROW_PLACE_CHARS)
            )
        );
        let deep = std::env::temp_dir()
            .join("a-long-folder-name")
            .join("another-long-folder")
            .join("작업")
            .join("백업");
        let deep = VPath::local(deep).expect("a local path");
        let line = recovered_job(
            &JobSpec::Transfer(
                TransferSpec::into_dir(
                    TransferMode::Move,
                    &[path("assets")],
                    &deep,
                    TransferOptions::default(),
                )
                .expect("a transfer"),
            ),
            "",
            true,
        );
        let sep = std::path::MAIN_SEPARATOR;
        assert!(line.contains('…'), "{line}");
        assert!(line.ends_with(&format!("작업{sep}백업")), "{line}");
        // Closing the window keeps the jobs for the next start, and says so; one sentence a
        // line, so that no line breaks inside a word.
        assert!(recovery_note().ends_with("닫으면 다음 실행 때 다시 묻습니다."));
        assert_eq!(recovery_note().lines().count(), 3);
        assert_eq!(
            recovered_job(&delete, "", false),
            "휴지통으로 보내기 · 항목 2개 (시작 전)"
        );
    }

    #[test]
    fn toasts_tell_what_happened() {
        assert_eq!(
            items_done(JobWork::Move, 3, 3, 0),
            "항목 3개를 이동했습니다"
        );
        // Skipped items are not counted as done.
        assert_eq!(
            items_done(JobWork::Copy, 3, 1, 2),
            "항목 3개 중 1개를 복사했습니다 · 2개 건너뜀"
        );
        assert_eq!(
            items_done(JobWork::Copy, 3, 0, 3),
            "항목 3개를 건너뛰었습니다"
        );
        assert_eq!(
            items_done(JobWork::Trash, 1, 1, 0),
            "항목 1개를 휴지통으로 보냈습니다"
        );
        // What the location deleted for good instead of trashing it is said so.
        assert_eq!(trash_done(2, 0), "항목 2개를 휴지통으로 보냈습니다");
        assert_eq!(
            trash_done(0, 1),
            "항목 1개가 휴지통에 들어가지 않고 영구 삭제되었습니다"
        );
        assert_eq!(
            trash_done(2, 1),
            "항목 2개를 휴지통으로 보냈고, 1개는 휴지통 대신 영구 삭제되었습니다"
        );
        assert_eq!(items_failed(2), "항목 2개를 처리하지 못했습니다");
        let moved = UndoRecord::Moved {
            moves: Vec::new(),
            created_dirs: Vec::new(),
            removed_dirs: Vec::new(),
            overwritten: 0,
            copied_dirs: Vec::new(),
        };
        assert_eq!(undone(&moved), "이동을 되돌렸습니다");
        let copied = |by| UndoRecord::Copied {
            created: Vec::new(),
            overwritten: 0,
            at: None,
            by,
        };
        assert_eq!(undone(&copied(CopiedBy::Copy)), "복사를 되돌렸습니다");
        let unpacked = undone(&copied(CopiedBy::Unpack));
        assert_eq!(unpacked, "압축 풀기를 되돌렸습니다");
        assert_eq!(undone(&copied(CopiedBy::Pack)), "압축을 되돌렸습니다");
        assert_eq!(
            undone(&UndoRecord::Trashed { items: Vec::new() }),
            "휴지통으로 보내기를 되돌렸습니다"
        );
        let failure = ItemFailure {
            source: Some(path("a.txt")),
            target: Some(path("b.txt")),
            stage: rf_jobs::Stage::Rename,
            kind: ErrorKind::AlreadyExists,
            message: String::new(),
            reason: None,
        };
        let rename = JobSpec::Rename {
            from: path("a.txt"),
            to: path("b.txt"),
        };
        assert_eq!(
            name_refused(&rename, &failure),
            "이름을 바꾸지 못했습니다: 같은 이름의 항목이 이미 있습니다"
        );
        assert_eq!(
            failure_line(&failure),
            format!("{}: 같은 이름의 항목이 이미 있습니다", path("a.txt"))
        );
        // A long path is shown whole: the window wraps it.
        let deep = VPath::local(
            std::env::temp_dir()
                .join("a-long-folder-name")
                .join("another-long-folder")
                .join("작업")
                .join("a.txt"),
        )
        .expect("a local path");
        let deep_failure = ItemFailure {
            source: Some(deep.clone()),
            ..failure.clone()
        };
        assert_eq!(
            failure_line(&deep_failure),
            format!("{deep}: 같은 이름의 항목이 이미 있습니다")
        );
        assert!(!failure_line(&deep_failure).contains('…'));
        let refused = ItemFailure {
            reason: Some(FailureReason::Issue(IssueKind::ReservedName)),
            kind: ErrorKind::InvalidPath,
            ..failure
        };
        let create = |kind| JobSpec::Create {
            parent: path("docs"),
            name: "CON".into(),
            kind,
        };
        assert_eq!(
            name_refused(&create(CreateKind::Dir), &refused),
            "새 폴더를 만들지 못했습니다: Windows가 장치 이름으로 쓰는 이름입니다(CON, NUL 등). 이 이름은 쓸 수 없습니다"
        );
        assert!(name_refused(&create(CreateKind::File), &refused).starts_with("새 파일을 "));
    }

    #[test]
    fn a_create_that_failed_names_what_it_made() {
        let refused = ItemFailure {
            source: None,
            target: None,
            stage: rf_jobs::Stage::Create,
            kind: ErrorKind::AlreadyExists,
            message: String::new(),
            reason: None,
        };
        let create = |kind| JobSpec::Create {
            parent: VPath::local(std::env::temp_dir()).expect("a local path"),
            name: "a".into(),
            kind,
        };
        assert_eq!(
            name_refused(&create(CreateKind::File), &refused),
            "새 파일을 만들지 못했습니다: 같은 이름의 항목이 이미 있습니다"
        );
        assert_eq!(
            name_refused(&create(CreateKind::Dir), &refused),
            "새 폴더를 만들지 못했습니다: 같은 이름의 항목이 이미 있습니다"
        );
        // English says which too.
        let english = Localizer::new(Lang::En);
        for (kind, said) in [
            ("folder", "Couldn't create the new folder: x"),
            ("file", "Couldn't create the new file: x"),
        ] {
            let args = [("kind", kind.into()), ("reason", "x".into())];
            assert_eq!(english.text("job-create-refused", &args), said);
        }
    }

    #[test]
    fn links_made_for_one_item_say_link_in_the_singular() {
        let english = Localizer::new(Lang::En);
        let said = |n: usize| {
            let args = [("work", "link".into()), ("count", count(n))];
            english.text("job-items-done", &args)
        };
        assert_eq!(said(1), "Link created for 1 item");
        assert_eq!(said(3), "Links created for 3 items");
    }

    #[test]
    fn a_drive_that_is_gone_says_the_refresh_key_of_its_system() {
        let korean = Localizer::new(Lang::Ko);
        let said = |os| korean.text("computer-drive-gone", &[(OS_ARG, os_arg(os))]);
        assert_eq!(
            said(Os::MacOs),
            "드라이브를 찾을 수 없습니다. 새로 고침(⌘R)으로 목록을 다시 읽으세요."
        );
        for os in [Os::Windows, Os::Other] {
            assert_eq!(
                said(os),
                "드라이브를 찾을 수 없습니다. 새로 고침(F5)으로 목록을 다시 읽으세요."
            );
        }
        assert_eq!(drive_gone(), said(Os::CURRENT));
    }

    #[test]
    fn the_window_that_asks_about_a_failure_does_not_say_it_was_already_left_out() {
        let failure = |reason: Option<FailureReason>| ItemFailure {
            source: None,
            target: None,
            stage: rf_jobs::Stage::Read,
            kind: ErrorKind::PermissionDenied,
            message: String::new(),
            reason,
        };
        // The reasons the list at a job's end words as done have lines of their own here.
        for reason in [
            FailureReason::TooDeep,
            FailureReason::NotARegularFile,
            FailureReason::SourceCutShort,
            FailureReason::NotTheSame,
            FailureReason::OntoItself,
            FailureReason::ChangedWhileMoved,
            FailureReason::CopyGone,
            FailureReason::OtherVolume,
        ] {
            let listed = failure_reason(&reason);
            let asked = error_ask_reason(&failure(Some(reason.clone())));
            assert_ne!(asked, listed, "{reason:?}");
            for done in ["건너뛰었습니다", "두었습니다", "않았습니다"] {
                assert!(!asked.contains(done), "{reason:?}: {asked}");
            }
        }
        assert_eq!(
            error_ask_reason(&failure(Some(FailureReason::NotARegularFile))),
            "장치나 파이프 같은 특수 파일이라 처리할 수 없습니다"
        );
        // Any other failure reads as in the list: an error of the system, a rule that says
        // what is wrong.
        assert_eq!(error_ask_reason(&failure(None)), "권한이 없습니다");
        let mismatch = failure(Some(FailureReason::KindMismatch));
        assert_eq!(error_ask_reason(&mismatch), item_failure(&mismatch));
    }

    #[test]
    fn a_stopped_job_says_that_it_stopped_and_what_it_left() {
        assert_eq!(
            job_stopped(JobWork::Copy, 1, Some(2)),
            "복사를 중단했습니다 · 실패 1개 · 남은 항목 2개는 처리하지 않았습니다"
        );
        assert_eq!(
            job_stopped(JobWork::Move, 3, None),
            "이동을 중단했습니다 · 실패 3개 · 남은 항목은 처리하지 않았습니다"
        );
        assert_eq!(
            job_stopped(JobWork::Copy, 1, Some(0)),
            "복사를 중단했습니다 · 실패 1개"
        );
        assert_eq!(
            job_stopped_note(JobWork::Copy, Some(2)),
            "복사를 중단했습니다. 아래 항목에서 멈췄고 그 뒤의 항목 2개는 처리하지 않았습니다. \
             마저 하려면 복사를 다시 시작하세요."
        );
        assert_eq!(
            job_stopped_note(JobWork::Move, None),
            "이동을 중단했습니다. 아래 항목에서 멈췄고 그 뒤의 항목은 처리하지 않았습니다. \
             마저 하려면 이동을 다시 시작하세요."
        );
        assert_eq!(
            job_stopped_note(JobWork::Copy, Some(0)),
            "복사를 중단했습니다. 아래 항목에서 멈췄습니다."
        );
    }

    #[test]
    fn conflict_words_follow_the_mockup() {
        assert_eq!(
            conflict_description("설계안.pdf", "C:\\사용자\\문서\\백업"),
            "‘설계안.pdf’가 C:\\사용자\\문서\\백업 에 이미 있습니다."
        );
        // The particle follows how the name ends.
        assert!(conflict_description("사진", "x").starts_with("‘사진’이"));
        assert!(conflict_description("보고서", "x").starts_with("‘보고서’가"));
        assert!(conflict_description("data.xml", "x").starts_with("‘data.xml’이"));
        assert!(conflict_description("v3", "x").starts_with("‘v3’이"));
        assert!(conflict_description("v2", "x").starts_with("‘v2’가"));
        assert_eq!(exact_size(1_258_291), "1.2 MB (1,258,291 바이트)");
        assert_eq!(exact_size(1_003_520), "980 KB (1,003,520 바이트)");
        assert_eq!(exact_size(512), "512 바이트");
        assert_eq!(
            conflict_title(EntryKind::File),
            "같은 이름의 파일이 이미 있습니다"
        );
        assert_eq!(
            conflict_title(EntryKind::Dir),
            "같은 이름의 폴더가 이미 있습니다"
        );
        // The item that would come is named by what the job does with it, and by its kind.
        assert_eq!(
            conflict_card(true, EntryKind::File, JobWork::Move),
            "옮겨 올 파일"
        );
        assert_eq!(
            conflict_card(true, EntryKind::File, JobWork::Copy),
            "복사해 올 파일"
        );
        assert_eq!(
            conflict_card(true, EntryKind::Dir, JobWork::Copy),
            "복사해 올 폴더"
        );
        assert_eq!(
            conflict_card(true, EntryKind::Symlink, JobWork::Move),
            "옮겨 올 항목"
        );
        assert_eq!(
            conflict_card(false, EntryKind::Dir, JobWork::Copy),
            "이미 있는 폴더"
        );
        assert_eq!(
            conflict_card(false, EntryKind::File, JobWork::Move),
            "이미 있는 파일"
        );
        assert_eq!(
            skip_hint(EntryKind::File, JobWork::Copy),
            "이 파일은 복사하지 않습니다"
        );
        assert_eq!(
            skip_hint(EntryKind::Dir, JobWork::Move),
            "이 폴더는 옮기지 않습니다"
        );
        assert_eq!(
            skip_hint(EntryKind::Dir, JobWork::Copy),
            "이 폴더는 복사하지 않습니다"
        );
        assert_eq!(
            skip_hint(EntryKind::Symlink, JobWork::Move),
            "이 항목은 옮기지 않습니다"
        );
        assert_eq!(
            overwrite_hint(true, JobWork::Copy),
            "있던 파일을 복사해 올 파일로 바꿉니다"
        );
        assert_eq!(
            rename_hint("설계안 (2).pdf"),
            "‘설계안 (2).pdf’처럼 번호를 붙여 저장합니다"
        );
        assert_eq!(
            overwrite_hint(true, JobWork::Move),
            "있던 파일을 옮겨 올 파일로 바꿉니다"
        );
        assert!(overwrite_warning(true).contains("남은 충돌도 모두 덮어씁니다"));
        assert_eq!(names_line(&[path("a")]), "‘a’");
    }

    #[test]
    fn outcomes_name_the_work() {
        assert_eq!(outcome(Outcome::Completed, JobWork::Copy), "복사했습니다");
        assert_eq!(
            outcome(Outcome::Completed, JobWork::Unpack),
            "압축을 풀었습니다"
        );
        assert_eq!(outcome(Outcome::Completed, JobWork::Pack), "압축했습니다");
        assert_eq!(outcome(Outcome::Completed, JobWork::Move), "이동했습니다");
        assert_eq!(
            outcome(Outcome::Completed, JobWork::Trash),
            "휴지통으로 보냈습니다"
        );
        assert_eq!(
            outcome(Outcome::Completed, JobWork::Rename),
            "이름을 바꿨습니다"
        );
        assert_eq!(
            outcome(Outcome::CompletedWithErrors, JobWork::Copy),
            "복사했지만 일부 항목을 처리하지 못했습니다"
        );
        assert_eq!(
            outcome(Outcome::Cancelled, JobWork::Move),
            "이동을 취소했습니다"
        );
        assert_eq!(
            outcome(Outcome::Cancelled, JobWork::Trash),
            "휴지통으로 보내기를 취소했습니다"
        );
        assert_eq!(
            outcome(Outcome::Aborted, JobWork::Delete),
            "문제가 생겨 삭제를 중단했습니다"
        );
        assert_eq!(outcome(Outcome::Completed, JobWork::Undo), "되돌렸습니다");
        assert_eq!(
            outcome(Outcome::Completed, JobWork::Redo),
            "다시 실행했습니다"
        );
        let outcomes = [
            Outcome::Completed,
            Outcome::CompletedWithErrors,
            Outcome::Cancelled,
            Outcome::Aborted,
        ];
        let mut seen = HashSet::new();
        for work in WORKS {
            for end in outcomes {
                let words = outcome(end, work);
                assert!(is_korean(&words), "{end:?} {work:?}: {words:?}");
                assert!(
                    seen.insert(words.clone()),
                    "{end:?} {work:?} repeats {words:?}"
                );
            }
        }
    }

    #[test]
    fn a_drag_says_what_its_drop_would_do() {
        assert_eq!(
            drop_badge(DropChoice::Do(DropEffect::Move), "백업"),
            "이동 → 백업"
        );
        assert_eq!(
            drop_badge(DropChoice::Do(DropEffect::Copy), "Downloads"),
            "복사 → Downloads"
        );
        assert_eq!(drop_badge(DropChoice::Ask, "백업"), "놓을 때 묻기 → 백업");
        assert_eq!(
            drop_badge(DropChoice::Do(DropEffect::Link), "백업"),
            "링크 만들기: 백업"
        );
        assert_eq!(
            drop_badge(DropChoice::Refuse(Refusal::NotAllowed), "백업"),
            "여기에는 놓을 수 없습니다"
        );
        // A drag of another app that carries no path to take.
        assert_eq!(
            drop_no_paths(),
            "여기에 놓을 수 없습니다: 받을 수 있는 경로가 없습니다"
        );
    }

    #[test]
    fn a_dragged_move_says_what_it_moved() {
        assert_eq!(dragged_move_done(3, 7, 0), "항목 3개를 옮겼습니다");
        // What it skipped, as the other jobs say it.
        assert_eq!(
            dragged_move_done(3, 1, 2),
            "항목 3개 중 1개를 옮겼습니다 · 2개 건너뜀"
        );
        assert_eq!(dragged_move_done(2, 0, 2), "항목 2개를 건너뛰었습니다");
    }

    #[test]
    fn the_facts_of_a_preview_break_only_between_them() {
        let facts = preview_facts("JPG 이미지", Some("98 KB"), Some("2026-10-30 01:29"));
        assert_eq!(
            facts,
            "JPG\u{a0}이미지 · 98\u{a0}KB · 2026-10-30\u{a0}01:29"
        );
        // A date that cannot be told is left out.
        assert_eq!(preview_facts("파일 폴더", None, Some("")), "파일\u{a0}폴더");
    }

    #[test]
    fn shell_failures_say_what_was_not_done() {
        use ShellAction as A;
        assert_eq!(
            shell_failed(A::OpenWith, ErrorKind::Unsupported, Os::Other),
            "이 시스템에서는 연결 프로그램 고르기를 지원하지 않습니다"
        );
        assert_eq!(
            shell_failed(A::SystemProperties, ErrorKind::Unsupported, Os::Other),
            "이 시스템에서는 OS 속성 창을 지원하지 않습니다"
        );
        // No terminal program, and a folder gone since.
        assert_eq!(
            shell_failed(A::Terminal, ErrorKind::Unsupported, Os::Other),
            "터미널 프로그램을 찾지 못했습니다"
        );
        assert_eq!(
            shell_failed(A::Terminal, ErrorKind::NotFound, Os::Windows),
            "터미널을 열지 못했습니다: 찾을 수 없습니다"
        );
        assert_eq!(
            shell_failed(A::SystemFiles, ErrorKind::NotFound, Os::Windows),
            "탐색기로 열지 못했습니다: 찾을 수 없습니다"
        );
        assert_eq!(
            shell_failed(A::SystemFiles, ErrorKind::NotFound, Os::MacOs),
            "Finder에서 열지 못했습니다: 찾을 수 없습니다"
        );
        // Only macOS asks the user to let the app control Finder.
        let refused = shell_failed(A::SystemProperties, ErrorKind::PermissionDenied, Os::MacOs);
        assert!(refused.contains("자동화"), "{refused}");
        assert_eq!(
            shell_failed(
                A::SystemProperties,
                ErrorKind::PermissionDenied,
                Os::Windows
            ),
            "OS 속성 창을 열지 못했습니다: 권한이 없습니다"
        );
        assert_eq!(
            shell_failed(A::RunAsAdmin, ErrorKind::Other, Os::Windows),
            "관리자 권한으로 실행하지 못했습니다: 알 수 없는 오류가 났습니다"
        );
        // The settings of macOS name the way to the page, which is where the user would go by hand.
        assert_eq!(
            shell_failed(A::PrivacySettings, ErrorKind::Other, Os::MacOs),
            "시스템 설정을 열지 못했습니다: 알 수 없는 오류가 났습니다"
        );
        // Windows' own menu, and 공유… of macOS.
        assert_eq!(
            shell_failed(A::SystemMenu, ErrorKind::NotFound, Os::Windows),
            "Windows 메뉴를 띄우지 못했습니다: 찾을 수 없습니다"
        );
        assert_eq!(
            shell_failed(A::SystemMenu, ErrorKind::Unsupported, Os::Other),
            "이 시스템에는 Windows 메뉴가 없습니다"
        );
        assert_eq!(
            shell_failed(A::Share, ErrorKind::Other, Os::MacOs),
            "공유하지 못했습니다: 알 수 없는 오류가 났습니다"
        );
        assert_eq!(
            shell_failed(A::Share, ErrorKind::Unsupported, Os::Other),
            "이 시스템에서는 공유를 지원하지 않습니다"
        );
        for action in [
            A::OpenWith,
            A::RunAsAdmin,
            A::Terminal,
            A::SystemFiles,
            A::SystemProperties,
            A::SystemMenu,
            A::Share,
        ] {
            for kind in ERROR_KINDS {
                for os in [Os::Windows, Os::MacOs, Os::Other] {
                    let words = shell_failed(action, kind, os);
                    assert!(is_korean(&words), "{action:?} {kind:?}: {words:?}");
                }
            }
        }
    }

    #[test]
    fn the_default_app_says_so() {
        let app = |default| App {
            name: "미리보기".to_owned(),
            path: std::path::PathBuf::from("/System/Applications/Preview.app"),
            default,
        };
        assert_eq!(app_title(&app(true)), "미리보기 (기본)");
        assert_eq!(app_title(&app(false)), "미리보기");
        assert!(is_korean(no_apps()));
        assert!(batch_path_refused().starts_with("이 경로의 배치 파일은"));
        assert_eq!(link_elsewhere(true), "링크가 폴더를 가리키지 않습니다");
        assert_eq!(link_elsewhere(false), "링크가 파일을 가리키지 않습니다");
    }

    #[test]
    fn the_preview_says_what_is_inside() {
        let count = |items, more| ItemCount { items, more };
        let size = |bytes, whole| Some(FolderSize { bytes, whole });
        assert_eq!(preview_folder(count(12, false), None), "항목 12개");
        assert_eq!(
            preview_folder(count(12, false), size(1_258_291, true)),
            "항목 12개 · 1.2 MB"
        );
        assert_eq!(
            preview_folder(count(10_000, true), size(1_258_291, false)),
            "항목 10,000개 이상 · 1.2 MB 이상"
        );
        let mut archive = ArchivePreview {
            rows: crate::marks::Rows::None,
            files: 1234,
            folders: 4,
            bytes: 1_258_291,
            whole: true,
            more: false,
        };
        assert_eq!(
            preview_archive(&archive),
            "파일 1,234개, 폴더 4개 · 풀면 1.2 MB"
        );
        (archive.whole, archive.more) = (false, true);
        assert_eq!(
            preview_archive(&archive),
            "파일 1,234개, 폴더 4개 이상 · 풀면 1.2 MB 이상 · 앞 300개만 보입니다"
        );
        let font = |family: Option<&str>, faces| FontPreview {
            family: family.map(str::to_owned),
            style: Some("Bold".to_owned()),
            faces,
            letters: None,
        };
        assert_eq!(preview_font(&font(Some("나눔고딕"), 1)), "나눔고딕 · Bold");
        assert_eq!(preview_font(&font(None, 4)), "Bold · 글꼴 4개");
        assert_eq!(font_sentences().len(), 5);
        assert!(is_korean(&font_sentences()[0]));
    }

    #[test]
    fn the_particle_follows_how_a_name_is_read() {
        let particle = |name: &str| {
            let words = conflict_description(name, "x");
            let quoted = format!("‘{name}’");
            words
                .strip_prefix(quoted.as_str())
                .and_then(|rest| rest.chars().next())
                .unwrap_or_else(|| panic!("{words}"))
        };
        // The last syllable, with or without a final consonant: 가 is the first of a run of 28.
        for (name, after) in [("가", '가'), ("각", '이'), ("힣", '이'), ("해", '가')] {
            assert_eq!(particle(name), after, "{name}");
        }
        // Digits and Latin letters by their Korean names.
        for (digit, after) in ('0'..='9').zip("이이가이가가이이이가".chars()) {
            assert_eq!(particle(&format!("v{digit}")), after, "{digit}");
        }
        for letter in ['l', 'M', 'n', 'R'] {
            assert_eq!(particle(&format!("a{letter}")), '이', "{letter}");
        }
        for name in ["ab", "aZ", "", "🦝", "日本"] {
            assert_eq!(particle(name), '가', "{name}");
        }
    }

    /// The Korean word of a new link's name, as the app gives it to rf-platform: a shortcut on
    /// Windows, an alias on macOS (their names are the system's form with the word).
    #[test]
    fn a_new_shortcut_or_alias_is_named_with_the_korean_word() {
        use std::ffi::OsStr;
        let named = |target: &str, os| {
            rf_platform::link_name(
                OsStr::new(target),
                LinkKind::Shortcut,
                os,
                link_name_word(os),
            )
        };
        assert_eq!(
            named("보고서.docx", Os::Windows),
            "보고서.docx - 바로 가기.lnk"
        );
        assert_eq!(named("사진", Os::MacOs), "사진 별칭");
    }

    #[test]
    fn the_text_viewer_counts_and_names_the_encodings() {
        assert_eq!(text_tally(Tally::Nothing), "");
        assert_eq!(text_tally(Tally::Looking(1200)), "1,200개, 찾는 중…");
        assert_eq!(text_tally(Tally::Many(100_000)), "100,000개 넘음");
        assert_eq!(text_tally(Tally::All(3, 1128)), "3 / 1,128");
        for (encoding, name) in [
            (encoding_rs::UTF_8, "UTF-8"),
            (encoding_rs::EUC_KR, "한국어 (CP949)"),
            (encoding_rs::SHIFT_JIS, "일본어 (Shift_JIS)"),
            (encoding_rs::GBK, "중국어 간체 (GB18030)"),
            (encoding_rs::BIG5, "중국어 번체 (Big5)"),
            (encoding_rs::WINDOWS_1252, "서유럽어 (Windows-1252)"),
            (encoding_rs::UTF_16LE, "UTF-16 LE"),
        ] {
            assert_eq!(text_encoding(encoding), name);
            assert_eq!(text_encoding_auto(Some(name)), format!("자동 ({name})"));
        }
        assert_eq!(text_encoding_auto(None), "자동");
    }

    #[test]
    fn grouped_counts_show_their_commas_and_give_english_its_plural() {
        let en = Localizer::new(Lang::En);
        let files = |n| en.text("properties-files", &[("files", number(n))]);
        assert_eq!(files(1), "1 file");
        assert_eq!(files(999), "999 files");
        assert_eq!(files(1000), "1,000 files");
        assert_eq!(files(12_345), "12,345 files");
        let pages = |n| en.text("preview-pages", &[("count", number(n))]);
        assert_eq!(
            (pages(1), pages(1234)),
            ("1 page".into(), "1,234 pages".into())
        );
        assert_eq!(preview_pages(1234), "1,234쪽");
        // Korean shows the same digits.
        assert_eq!(chosen_kinds(12_345, 0), "파일 12,345개");
        assert_eq!(chosen_kinds(0, 999), "폴더 999개");
        assert_eq!(contents(1, 1000), "파일 1개, 폴더 1,000개");
    }

    #[test]
    fn a_photo_says_its_size_and_its_exposure() {
        let photo = |width, shown| Loaded {
            width,
            height: 9,
            file: 1,
            see_through: false,
            levels: vec![crate::state::photo::Pixels::new(shown, 5)],
            frames: Vec::new(),
            facts: rf_preview::Facts::default(),
        };
        assert_eq!(photo_size(&photo(40, 40)), "40 × 9");
        assert_eq!(
            photo_size(&photo(40, 20)),
            "40 × 9 (줄여 보이는 크기 20 × 5)"
        );
        for (parts, of, says) in [
            (1, 250, "1/250"),
            (10, 2500, "1/250"),
            (10, 40, "1/4"),
            (3, 10, "0.3"),
            (1, 2, "1/2"),
            (25, 10, "2.5"),
            (30, 1, "30"),
        ] {
            assert_eq!(exposure_time(parts, of), says, "{parts}/{of}");
        }
    }
}
