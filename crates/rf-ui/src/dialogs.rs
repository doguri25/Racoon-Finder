//! The windows that open over the main window, as plain data: the name of a new folder, of a
//! new file or of a rename, a confirmation, the failed items of a job (which 다시 시도 tries again, XFER-09), the
//! jobs the last run left unfinished, the questions of the jobs (a name that is taken, an item
//! that failed, the pre-flight check), the destination picker ([`Picker`]) and the properties
//! window.
//! [`AppState`](crate::state::AppState) keeps the one that shows and the ones waiting behind
//! it; `dialogs.slint`, `conflict-dialog.slint`, `pick-dialog.slint` and `properties.slint`
//! draw them.
//!
//! Nothing here touches a file: a dialog that is answered gives the job to submit, and the
//! state hands it to the engine.

use std::ffi::OsString;

use rf_core::{EntryKind, Os, VPath};
use rf_jobs::{
    Conflict, ConflictAction, ConflictAnswer, ConflictPolicy, CreateKind, Decision,
    DeleteCopiesSpec, DeleteMethod, DeleteSpec, ErrorAction, ErrorAnswer, ErrorPolicy,
    IncompleteJob, Issue, IssueKind, ItemFailure, JobId, JobSpec, MTIME_TOLERANCE, PreflightAnswer,
    Severity, UndoRecord, decide, numbered_name,
};
use rf_vfs::TrashItem;

use crate::pattern::{NamePattern, PatternError, PatternSyntax};
use crate::pick::Picker;
use crate::resolver::QuestionId;
use crate::state::FolderView;
use crate::words::{self, JobWork};

/// A window over the main window. While one shows, the main window takes no keys or clicks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Modal {
    Name(NameDialog),
    Confirm(Confirm),
    Failures(Failures),
    Recovery(Recovery),
    Conflict(ConflictQuestion),
    /// An item of a job failed, and the job asks what to do about it (XFER-09, 파일마다 묻기).
    Error(ErrorQuestion),
    Preflight(PreflightQuestion),
    /// Where to copy or move the items to (PICK).
    Pick(Box<Picker>),
    /// Which rows to select by a pattern of their names (NAV-15).
    Pattern(PatternDialog),
    /// The properties of the chosen items and the checksums of their files (OPS-06, OPS-10).
    /// What it shows is the state's (`AppState::properties`): it changes as workers report,
    /// which this window's place among the others does not.
    Properties,
}

impl Modal {
    /// The job question this window asks, if it asks one.
    pub fn question(&self) -> Option<QuestionId> {
        match self {
            Modal::Conflict(question) => Some(question.id),
            Modal::Error(question) => Some(question.id),
            Modal::Preflight(question) => Some(question.id),
            Modal::Name(_)
            | Modal::Confirm(_)
            | Modal::Failures(_)
            | Modal::Recovery(_)
            | Modal::Pick(_)
            | Modal::Pattern(_)
            | Modal::Properties => None,
        }
    }
}

/// What a name window names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NamePurpose {
    /// A new folder in `parent`, asked for in pane `origin`.
    NewFolder { parent: VPath, origin: usize },
    /// A new empty file in `parent` (새 파일 ▸ 빈 텍스트 파일, OPS-01), asked for in pane
    /// `origin`.
    NewFile { parent: VPath, origin: usize },
    /// A new name for `from`, asked for in pane `origin`.
    Rename { from: VPath, origin: usize },
    /// A new folder in `parent`, asked for by the destination picker's 새 폴더, which takes it
    /// as its target once it is made.
    PickFolder { parent: VPath },
    /// A new name for the favorite at `index` of the sidebar's list, which is a label only: no
    /// folder is renamed.
    Favorite { index: usize },
}

/// The window that asks for a name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NameDialog {
    pub purpose: NamePurpose,
    /// The name the window starts with: the default name of a new item, or the name the item
    /// has.
    pub initial: String,
    /// Where the selection the field starts with ends, in bytes from the start of `text`:
    /// before the extension of a file, so that typing replaces the name and keeps the
    /// extension.
    pub select_end: usize,
    /// What the field holds now; it starts with `initial`, or with a name refused before
    /// ([`NameDialog::rename_again`]).
    pub text: String,
    /// A name the window refused (it is taken), with why: the warning shows, and the name is
    /// not asked for, while the field holds it ([`NameDialog::refuse`]).
    pub refused: Option<(String, String)>,
}

/// What [`NameDialog::check`] makes of the field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NameCheck {
    /// The name can be asked for.
    Ready,
    /// Nothing but spaces.
    Empty,
    /// A rename to the name the item has.
    Unchanged,
    /// The name cannot be a name; the warning says why.
    Invalid(String),
}

impl NameDialog {
    /// The window for a new folder in `parent`, with the default name.
    pub fn new_folder(parent: VPath, origin: usize) -> NameDialog {
        let name = words::new_folder_name().to_owned();
        NameDialog {
            purpose: NamePurpose::NewFolder { parent, origin },
            select_end: name.len(),
            text: name.clone(),
            initial: name,
            refused: None,
        }
    }

    /// The window for a new empty text file in `parent`, with the default name
    /// (`새 텍스트 파일.txt`), its part before the extension selected.
    pub fn new_file(parent: VPath, origin: usize) -> NameDialog {
        let name = words::new_file_name().to_owned();
        NameDialog {
            purpose: NamePurpose::NewFile { parent, origin },
            select_end: stem_end(&name, false),
            text: name.clone(),
            initial: name,
            refused: None,
        }
    }

    /// The window for a new folder in `parent` that the destination picker asks for, with the
    /// default name.
    pub fn pick_folder(parent: VPath) -> NameDialog {
        let name = words::new_folder_name().to_owned();
        NameDialog {
            purpose: NamePurpose::PickFolder { parent },
            select_end: name.len(),
            text: name.clone(),
            initial: name,
            refused: None,
        }
    }

    /// The window for a new name of the favorite at `index` of the sidebar's list, now called
    /// `name`: all of the name is selected.
    pub fn favorite(index: usize, name: &str) -> NameDialog {
        NameDialog {
            purpose: NamePurpose::Favorite { index },
            select_end: name.len(),
            text: name.to_owned(),
            initial: name.to_owned(),
            refused: None,
        }
    }

    /// The window for a new name of `from`, a folder when `is_dir`; `None` for a path without
    /// a name (a root).
    pub fn rename(from: VPath, is_dir: bool, origin: usize) -> Option<NameDialog> {
        let name = from.file_name()?.to_string_lossy().into_owned();
        Some(NameDialog {
            select_end: stem_end(&name, is_dir),
            purpose: NamePurpose::Rename { from, origin },
            text: name.clone(),
            initial: name,
            refused: None,
        })
    }

    /// The window for a new name of `from` that starts with `text`, a name refused before for
    /// `warning` (it is taken), with the part of it before the extension selected: the rename
    /// of a name another item has is asked again, the name typed kept.
    pub fn rename_again(
        from: VPath,
        is_dir: bool,
        origin: usize,
        text: &str,
        warning: String,
    ) -> Option<NameDialog> {
        let mut dialog = NameDialog::rename(from, is_dir, origin)?;
        text.clone_into(&mut dialog.text);
        dialog.select_end = stem_end(text, is_dir);
        dialog.refuse(warning);
        Some(dialog)
    }

    /// The name the field holds cannot be had, for `warning`: the window says so and asks for
    /// nothing until the name changes.
    pub fn refuse(&mut self, warning: String) {
        self.refused = Some((self.text.clone(), warning));
    }

    pub fn title(&self) -> &'static str {
        match self.purpose {
            NamePurpose::NewFolder { .. } | NamePurpose::PickFolder { .. } => {
                words::new_folder_title()
            }
            NamePurpose::NewFile { .. } => words::new_file_title(),
            NamePurpose::Rename { .. } => words::rename_title(),
            NamePurpose::Favorite { .. } => words::favorite_rename_title(),
        }
    }

    /// The item the window renames, with the pane that asked; `None` for another name.
    pub fn renames(&self) -> Option<(&VPath, usize)> {
        match &self.purpose {
            NamePurpose::Rename { from, origin } => Some((from, *origin)),
            _ => None,
        }
    }

    /// What the field holds now, for this system's names.
    pub fn check(&self) -> NameCheck {
        if self.text.trim().is_empty() {
            return NameCheck::Empty;
        }
        // A favorite's name is a label, not a name in a file system: any text will do.
        let is_label = matches!(self.purpose, NamePurpose::Favorite { .. });
        if !is_label && let Some(problem) = name_problem(&self.text, Os::CURRENT) {
            return NameCheck::Invalid(problem);
        }
        if let Some((text, warning)) = &self.refused
            && *text == self.text
        {
            return NameCheck::Invalid(warning.clone());
        }
        if matches!(
            self.purpose,
            NamePurpose::Rename { .. } | NamePurpose::Favorite { .. }
        ) && self.text == self.initial
        {
            return NameCheck::Unchanged;
        }
        NameCheck::Ready
    }

    /// The job the field asks for, with the pane that asked (none for the picker's folder);
    /// `Err` with the warning when the name cannot be used, `Ok(None)` when there is nothing
    /// to do (an empty or unchanged name).
    pub fn job(&self) -> Result<Option<(JobSpec, Option<usize>)>, String> {
        match self.check() {
            NameCheck::Ready => {}
            NameCheck::Empty | NameCheck::Unchanged => return Ok(None),
            NameCheck::Invalid(problem) => return Err(problem),
        }
        let name = OsString::from(&self.text);
        match &self.purpose {
            NamePurpose::NewFolder { parent, origin } => Ok(Some((
                JobSpec::Create {
                    parent: parent.clone(),
                    name,
                    kind: CreateKind::Dir,
                },
                Some(*origin),
            ))),
            NamePurpose::NewFile { parent, origin } => Ok(Some((
                JobSpec::Create {
                    parent: parent.clone(),
                    name,
                    kind: CreateKind::File,
                },
                Some(*origin),
            ))),
            NamePurpose::PickFolder { parent } => Ok(Some((
                JobSpec::Create {
                    parent: parent.clone(),
                    name,
                    kind: CreateKind::Dir,
                },
                None,
            ))),
            // A favorite is renamed by the state, with no job: see `AppState::name_confirmed`.
            NamePurpose::Favorite { .. } => Ok(None),
            NamePurpose::Rename { from, origin } => {
                let to = from
                    .parent()
                    .and_then(|parent| parent.join(&name).ok())
                    .ok_or_else(|| words::error_kind(rf_core::ErrorKind::InvalidPath).to_owned())?;
                Ok(Some((
                    JobSpec::Rename {
                        from: from.clone(),
                        to,
                    },
                    Some(*origin),
                )))
            }
        }
    }
}

/// What the pattern window asks for: the pattern, how it is written, whether case counts, and
/// whether the rows it matches join the selection or replace it. The next window starts with
/// the choices of the last one confirmed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PatternChoice {
    pub text: String,
    pub syntax: PatternSyntax,
    /// Case counts; off (대소문자 무시) by default.
    pub match_case: bool,
    /// The rows join the selection (선택에 더하기); off (선택 바꾸기) by default.
    pub add: bool,
}

impl PatternChoice {
    /// The pattern of the choices, for the names of this system; `Ok(None)` for one with
    /// nothing to match.
    pub fn pattern(&self) -> Result<Option<NamePattern>, PatternError> {
        NamePattern::new(&self.text, self.syntax, !self.match_case, Os::CURRENT)
    }
}

/// The window that selects the rows whose names match a pattern (NAV-15 패턴으로 선택). A
/// worker matches the names as they are typed, for the count it shows: the window keeps how
/// far that is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatternDialog {
    /// The pane whose rows it selects, and the tab that showed there (its id): a tab that has
    /// left the pane since takes nothing.
    pub side: usize,
    pub tab: u64,
    pub choice: PatternChoice,
    /// The text the field starts with.
    pub initial: String,
    /// Why the text is no pattern; `None` when it is one, or is empty.
    pub problem: Option<PatternError>,
    /// The text has nothing to match: it is empty, or wildcards of nothing but `;` and spaces.
    pub empty: bool,
    /// The request of the worker's match for the choices as they are.
    pub generation: u64,
    /// How many rows the pattern matches: for `generation` once the worker is done, the last
    /// count meanwhile.
    pub count: Option<usize>,
    /// Where the worker's match for `generation` stands.
    pub counting: Counting,
    /// 선택 was chosen while the worker matched: the rows are selected once it is done.
    pub confirming: bool,
}

/// Where the pattern window's worker stands with the pattern as it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Counting {
    /// It is not asked: the text is no pattern, or its count is in.
    Idle,
    /// It matches the names.
    Running,
    /// It could not match them (it panicked, or no thread could be started for it): 선택
    /// matches them on the UI thread when it is pressed.
    Failed,
}

impl PatternDialog {
    /// The window for the rows of tab `tab` of pane `side`, starting with `choice`.
    pub fn new(side: usize, tab: u64, choice: PatternChoice) -> PatternDialog {
        PatternDialog {
            side,
            tab,
            initial: choice.text.clone(),
            choice,
            problem: None,
            empty: true,
            generation: 0,
            count: None,
            counting: Counting::Idle,
            confirming: false,
        }
    }

    /// Whether 선택 can select now: the text is a pattern with something to match, and 선택
    /// was not chosen already.
    pub fn can_confirm(&self) -> bool {
        self.problem.is_none() && !self.empty && !self.confirming
    }
}

/// Why `text` can be no name of an item on `os`, as the warning the name window shows while
/// it is typed; `None` when it can. A name the target's file system refuses for other reasons
/// (a reserved name, a trailing dot, a length) is the job's to refuse, with its own words.
pub fn name_problem(text: &str, os: Os) -> Option<String> {
    if text == "." || text == ".." {
        return Some(words::name_is_dots().to_owned());
    }
    let forbidden: &[char] = match os {
        Os::Windows => &['\\', '/', ':', '*', '?', '"', '<', '>', '|'],
        Os::MacOs | Os::Other => &['/'],
    };
    text.chars()
        .find(|c| forbidden.contains(c) || *c == '\0' || (os == Os::Windows && c.is_control()))
        .map(words::name_has_character)
}

/// The byte offset where the stem of `name` ends: before its last dot for a file with an
/// extension, the whole name for a folder, for a name without a dot and for a dot file
/// (`.bashrc`).
pub fn stem_end(name: &str, is_dir: bool) -> usize {
    if is_dir {
        return name.len();
    }
    match name.rfind('.') {
        Some(dot) if dot > 0 => dot,
        _ => name.len(),
    }
}

/// Why a permanent delete is asked about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeleteWhy {
    /// The user asked for it (Shift+Delete, or the menu).
    Asked,
    /// The folder's location has no trash (OPS-03).
    NoTrash,
    /// The trash refused the items.
    TrashRefused,
}

/// What a confirmation is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfirmPurpose {
    /// Delete these items for good.
    DeletePermanently(Vec<VPath>),
    /// Delete for good (`spec`) the copies an undo of the copy `record` could not send to the
    /// trash, which a worker has found as they were, with their originals.
    DeleteCopies {
        spec: DeleteCopiesSpec,
        record: Box<UndoRecord>,
    },
    /// End the app while jobs run.
    Quit,
    /// 하위 폴더에 적용: `view` for `folder` and the folders below it, which forget their own
    /// views.
    ApplyViewBelow { folder: VPath, view: FolderView },
    /// 완전 삭제…: the list of what goes was shown. Its checkbox, [`Confirm::checked`], is 설정
    /// 백업.
    RemoveApp,
    /// 완전 삭제… was confirmed while jobs run: they stop for good if this is, and the removal
    /// waits if it is not. `backup`: the settings are copied first.
    RemoveAppWithJobs { backup: bool },
    /// Delete these items of the trash for good (휴지통 ▸ 영구 삭제…), as the trash's list showed
    /// them: each is deleted only while the trash holds that very item.
    DeleteFromTrash(Vec<TrashItem>),
    /// 다시 시도 of the delete from the trash `job`: delete its failed `items` for good, as
    /// [`ConfirmPurpose::DeleteFromTrash`] does. The retry of `job` is used up only once this is
    /// accepted; a cancel keeps it for its window of failed items.
    RetryDeleteFromTrash { job: JobId, items: Vec<TrashItem> },
    /// 다시 시도 of the delete for good `job`: delete for good again what it could not, as
    /// `spec` (the failed paths, with the method and the error policy of `job`) says. The retry
    /// of `job` is used up only once this is accepted; a cancel keeps it for its window of
    /// failed items.
    RetryDeleteForGood { job: JobId, spec: DeleteSpec },
    /// Empty the trash (휴지통 비우기…) of exactly these items, the stamped records of the
    /// listing the question counted: what came into the trash since stays there, and an item that
    /// changed since is not deleted (`TrashItemChanged`).
    EmptyTrash(Vec<TrashItem>),
}

/// A window that asks before something happens that cannot be taken back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Confirm {
    pub purpose: ConfirmPurpose,
    pub title: String,
    /// What will happen, in full.
    pub message: String,
    /// The items it happens to, when there are some.
    pub detail: String,
    /// The items it happens to, one whole path a line, for a list; empty for none.
    pub lines: Vec<String>,
    /// What it asks, after the list; empty when the message asks it.
    pub question: String,
    /// The label of the button that does it.
    pub ok: String,
    /// Whether it destroys something: then Enter does not confirm, only the button does.
    pub danger: bool,
    /// The label of a third answer, which keeps things as they are and is the main button (Enter
    /// takes it); empty for none. The question before the app ends while jobs run has one where
    /// they can go on behind the tray icon: 트레이에서 계속.
    pub alt: String,
    /// The label of a checkbox under the list, a choice that goes with the answer (설정 백업 of
    /// 완전 삭제…); empty for none.
    pub check: String,
    /// Whether the checkbox is on.
    pub checked: bool,
}

impl Confirm {
    /// The question before `paths` are deleted for good.
    pub fn delete_permanently(paths: Vec<VPath>, why: DeleteWhy) -> Confirm {
        let count = paths.len();
        let message = match why {
            DeleteWhy::Asked => words::delete_permanently(count),
            DeleteWhy::NoTrash => words::trash_unavailable(count),
            DeleteWhy::TrashRefused => words::trash_refused(count),
        };
        Confirm {
            title: words::delete_permanently_title().to_owned(),
            message,
            detail: words::names_line(&paths),
            lines: Vec::new(),
            question: String::new(),
            ok: words::delete_permanently_button().to_owned(),
            danger: true,
            alt: String::new(),
            check: String::new(),
            checked: false,
            purpose: ConfirmPurpose::DeletePermanently(paths),
        }
    }

    /// The question before the copies of `spec` are deleted for good: the copies an undo of
    /// the copy `record` could not send to the trash, which are as they were, with their
    /// originals. It lists every copy by its whole path.
    pub fn delete_copies(spec: DeleteCopiesSpec, record: UndoRecord) -> Confirm {
        Confirm {
            title: words::delete_permanently_title().to_owned(),
            message: words::copies_refused().to_owned(),
            detail: String::new(),
            lines: spec
                .copies
                .iter()
                .map(|copy| copy.made.path.to_string())
                .collect(),
            question: words::delete_copies(spec.copies.len()),
            ok: words::delete_permanently_button().to_owned(),
            danger: true,
            alt: String::new(),
            check: String::new(),
            checked: false,
            purpose: ConfirmPurpose::DeleteCopies {
                spec,
                record: Box::new(record),
            },
        }
    }

    /// The question before the app ends while `running` jobs run. With `tray`, the system the
    /// app runs on where the jobs can go on behind the tray icon (XFER-15), it offers that too,
    /// as its main answer.
    pub fn quit(running: usize, tray: Option<Os>) -> Confirm {
        Confirm {
            purpose: ConfirmPurpose::Quit,
            title: words::quit_title().to_owned(),
            message: words::quit_with_jobs(running),
            detail: String::new(),
            lines: Vec::new(),
            question: tray.map(words::quit_or_tray).unwrap_or_default().to_owned(),
            ok: words::quit_button().to_owned(),
            danger: false,
            alt: tray
                .map(words::continue_in_tray)
                .unwrap_or_default()
                .to_owned(),
            check: String::new(),
            checked: false,
        }
    }

    /// The question before 하위 폴더에 적용 gives `view` to `folder`, called `name`, and the
    /// folders below it, of which `below` have views of their own that they would forget.
    pub fn apply_view_below(folder: VPath, view: FolderView, name: &str, below: usize) -> Confirm {
        Confirm {
            purpose: ConfirmPurpose::ApplyViewBelow { folder, view },
            title: words::view_apply_title().to_owned(),
            message: words::view_apply_below(name, below),
            detail: String::new(),
            lines: Vec::new(),
            question: String::new(),
            ok: words::view_apply_button().to_owned(),
            danger: false,
            alt: String::new(),
            check: String::new(),
            checked: false,
        }
    }

    /// The question before 완전 삭제…: `lines` list what goes, one step a line, and the checkbox
    /// asks whether the settings are copied to the documents folder first (off at first).
    pub fn remove_app(lines: Vec<String>) -> Confirm {
        Confirm {
            purpose: ConfirmPurpose::RemoveApp,
            title: words::removal_title(),
            message: words::removal_message(),
            detail: words::removal_backup_note(),
            lines,
            question: String::new(),
            ok: words::removal_button().to_owned(),
            danger: true,
            alt: String::new(),
            check: words::removal_backup_label().to_owned(),
            checked: false,
        }
    }

    /// The question when `running` jobs run as 완전 삭제… is confirmed, with `backup` as the
    /// checkbox was: 취소 waits, the button stops them and goes on.
    pub fn remove_with_jobs(running: usize, backup: bool) -> Confirm {
        Confirm {
            purpose: ConfirmPurpose::RemoveAppWithJobs { backup },
            title: words::removal_jobs_title().to_owned(),
            message: words::removal_with_jobs(running),
            detail: String::new(),
            lines: Vec::new(),
            question: String::new(),
            ok: words::removal_jobs_button().to_owned(),
            danger: true,
            alt: String::new(),
            check: String::new(),
            checked: false,
        }
    }

    /// The question before `items` of the trash are deleted for good (휴지통 ▸ 영구 삭제…,
    /// NAV-16): how many, their size when the trash knows it for each, their names, and that it
    /// cannot be undone. Only its button deletes them, never Enter alone (`danger`).
    pub fn delete_from_trash(items: Vec<TrashItem>) -> Confirm {
        Confirm::trash_delete(ConfirmPurpose::DeleteFromTrash, items)
    }

    /// The question before 다시 시도 of the delete from the trash `job` deletes its failed
    /// `items` for good: the same window as [`Confirm::delete_from_trash`]'s, which uses the
    /// retry up only when it is accepted ([`ConfirmPurpose::RetryDeleteFromTrash`]).
    pub fn retry_delete_from_trash(job: JobId, items: Vec<TrashItem>) -> Confirm {
        Confirm::trash_delete(
            |items| ConfirmPurpose::RetryDeleteFromTrash { job, items },
            items,
        )
    }

    /// The question before 다시 시도 of the delete for good `job` deletes for good again what it
    /// could not, the paths of `spec`: how many, their names, and that it cannot be undone. Only
    /// its button deletes them, never Enter alone (`danger`), and it uses the retry up only
    /// when it is accepted ([`ConfirmPurpose::RetryDeleteForGood`]).
    pub fn retry_delete_for_good(job: JobId, spec: DeleteSpec) -> Confirm {
        Confirm {
            title: words::delete_permanently_title().to_owned(),
            message: words::retry_delete_for_good(spec.paths.len()),
            detail: words::names_line(&spec.paths),
            lines: Vec::new(),
            question: String::new(),
            ok: words::delete_permanently_button().to_owned(),
            danger: true,
            alt: String::new(),
            check: String::new(),
            checked: false,
            purpose: ConfirmPurpose::RetryDeleteForGood { job, spec },
        }
    }

    /// The question before `items` of the trash are deleted for good, for `purpose`.
    fn trash_delete(
        purpose: impl FnOnce(Vec<TrashItem>) -> ConfirmPurpose,
        items: Vec<TrashItem>,
    ) -> Confirm {
        let names: Vec<String> = items
            .iter()
            .map(|item| item.name.to_string_lossy().into_owned())
            .collect();
        Confirm {
            title: words::delete_permanently_title().to_owned(),
            message: words::delete_from_trash(items.len(), total_size(&items)),
            detail: words::shown_names_line(&names),
            lines: Vec::new(),
            question: String::new(),
            ok: words::delete_permanently_button().to_owned(),
            danger: true,
            alt: String::new(),
            check: String::new(),
            checked: false,
            purpose: purpose(items),
        }
    }

    /// The question before the trash is emptied (휴지통 비우기…, NAV-16): how many items it holds
    /// as `items` (a listing read for the question) show, their size when the trash knows it for
    /// each, and that it cannot be undone. Only its button empties the trash, never Enter alone
    /// (`danger`), and it empties `items` alone ([`ConfirmPurpose::EmptyTrash`]).
    pub fn empty_trash(items: Vec<TrashItem>) -> Confirm {
        Confirm {
            title: words::empty_trash_title().to_owned(),
            message: words::empty_trash(items.len(), total_size(&items)),
            detail: String::new(),
            lines: Vec::new(),
            question: String::new(),
            ok: words::empty_trash_title().to_owned(),
            danger: true,
            alt: String::new(),
            check: String::new(),
            checked: false,
            purpose: ConfirmPurpose::EmptyTrash(items),
        }
    }

    /// The job the confirmation asks for, if it asks for one. For the copies an undo could not
    /// trash, it is a delete of those copies that looks at each one and its original once more
    /// before it deletes it (`JobSpec::DeleteCopies`): one that changed after the question
    /// stays.
    pub fn job(&self) -> Option<JobSpec> {
        match &self.purpose {
            ConfirmPurpose::DeletePermanently(paths) => Some(permanent_delete(paths.clone())),
            ConfirmPurpose::DeleteCopies { spec, .. } => Some(JobSpec::DeleteCopies(spec.clone())),
            ConfirmPurpose::RetryDeleteForGood { spec, .. } => Some(JobSpec::Delete(spec.clone())),
            // On every system, the items the question counted, each while it is that very item:
            // never the whole trash as a job would find it, which would take what came in since,
            // by this app's own jobs queued before it too (there is no such job).
            ConfirmPurpose::DeleteFromTrash(items)
            | ConfirmPurpose::RetryDeleteFromTrash { items, .. }
            | ConfirmPurpose::EmptyTrash(items) => Some(JobSpec::DeleteFromTrash {
                items: items.clone(),
            }),
            ConfirmPurpose::Quit
            | ConfirmPurpose::ApplyViewBelow { .. }
            | ConfirmPurpose::RemoveApp
            | ConfirmPurpose::RemoveAppWithJobs { .. } => None,
        }
    }
}

/// The size of `items` of the trash together, when the trash knows the size of every one (a
/// trashed folder's is often not known); `None` otherwise.
pub fn total_size(items: &[TrashItem]) -> Option<u64> {
    items
        .iter()
        .try_fold(0u64, |sum, item| Some(sum.saturating_add(item.size?)))
}

/// The job that deletes `paths` for good, going on past an item that fails.
pub fn permanent_delete(paths: Vec<VPath>) -> JobSpec {
    JobSpec::Delete(DeleteSpec {
        paths,
        method: DeleteMethod::Permanent,
        errors: ErrorPolicy::Continue,
        retried: false,
    })
}

/// The items a job could not process, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failures {
    pub title: String,
    pub lines: Vec<String>,
    /// What the window's 다시 시도 submits; `None` for a window without the button (nothing of
    /// it can be tried again, or it was tried again already).
    pub retry: Option<Retry>,
}

/// What 다시 시도 of the window of failed items submits (XFER-09): the job that tries again the
/// items job `job` could not process, and nothing else of what that job was asked
/// (`rf_jobs::retry_spec`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Retry {
    /// The job whose failed items these are.
    pub job: JobId,
    pub spec: JobSpec,
}

/// The jobs the last run of the app left unfinished, still to be run again or dropped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recovery {
    pub jobs: Vec<IncompleteJob>,
}

/// A conflict question of a job: the name of an item is taken at the target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictQuestion {
    pub id: QuestionId,
    pub job: JobId,
    pub conflict: Box<Conflict>,
    /// The items the job has still to do after this one.
    pub items_left: u64,
    /// What the job does with the items (a copy or a move), as far as the window knows it.
    pub work: JobWork,
}

/// What the user chose in the conflict window (XFER-06).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictChoice {
    Overwrite,
    Skip,
    Rename,
    /// 더 새 파일만 덮어쓰기: overwrite when the item that would come is the newer one, skip
    /// otherwise.
    OverwriteIfNewer,
    /// 크기가 다를 때만 덮어쓰기: overwrite when the sizes differ, skip otherwise.
    OverwriteIfSizeDiffers,
}

impl ConflictChoice {
    /// Whether the choice may replace the file that is there, always or when its condition is
    /// met: it is offered between two files only, and never confirmed by Enter alone.
    pub fn overwrites(self) -> bool {
        match self {
            ConflictChoice::Overwrite
            | ConflictChoice::OverwriteIfNewer
            | ConflictChoice::OverwriteIfSizeDiffers => true,
            ConflictChoice::Skip | ConflictChoice::Rename => false,
        }
    }

    /// The answer the engine takes for the choice. A conditional one is decided by the engine
    /// for each conflict it settles, as the policy of the same name would decide it.
    fn action(self) -> ConflictAction {
        match self {
            ConflictChoice::Overwrite => ConflictAction::Overwrite,
            ConflictChoice::Skip => ConflictAction::Skip,
            ConflictChoice::Rename => ConflictAction::Rename,
            ConflictChoice::OverwriteIfNewer => ConflictAction::OverwriteIfNewer,
            ConflictChoice::OverwriteIfSizeDiffers => ConflictAction::OverwriteIfSizeDiffers,
        }
    }
}

impl ConflictQuestion {
    /// Whether the overwrite choice is offered: a file and a folder never replace each other,
    /// two folders merge without a question, and a restore from the trash never replaces what
    /// is there ([`ConflictQuestion::offers_overwrite`]).
    pub fn can_overwrite(&self) -> bool {
        self.offers_overwrite()
            && self.conflict.incoming.kind != EntryKind::Dir
            && self.conflict.existing.kind != EntryKind::Dir
    }

    /// Whether the window shows the overwrites at all: not for a restore from the trash, which
    /// never replaces anything (the engine refuses it, `RestoreNeverReplaces`): skip, a numbered
    /// name or stopping the job are its choices.
    pub fn offers_overwrite(&self) -> bool {
        self.work != JobWork::Restore
    }

    /// Whether the item that would come was changed later than the one that is there (by more
    /// than the clock tolerance of the jobs), and the other way round.
    pub fn newer(&self) -> (bool, bool) {
        let (Some(incoming), Some(existing)) = (
            self.conflict.incoming.modified,
            self.conflict.existing.modified,
        ) else {
            return (false, false);
        };
        let after = |a: std::time::SystemTime, b: std::time::SystemTime| {
            b.checked_add(MTIME_TOLERANCE)
                .is_some_and(|limit| a > limit)
        };
        (after(incoming, existing), after(existing, incoming))
    }

    /// The first numbered name a rename gives the incoming item.
    pub fn numbered_name(&self) -> String {
        let name = self
            .conflict
            .target
            .file_name()
            .map(std::ffi::OsStr::to_os_string)
            .unwrap_or_default();
        let is_dir = self.conflict.incoming.kind == EntryKind::Dir;
        numbered_name(&name, 2, is_dir, Os::CURRENT)
            .to_string_lossy()
            .into_owned()
    }

    /// Whether `choice` would replace the file that is there in this conflict: an overwrite
    /// does, a conditional one when this pair meets its condition (as the engine decides it,
    /// `rf_jobs::decide`), the others never. The window says so beside the choice.
    pub fn would_overwrite(&self, choice: ConflictChoice) -> bool {
        let policy = match choice {
            ConflictChoice::Overwrite => ConflictPolicy::Overwrite,
            ConflictChoice::OverwriteIfNewer => ConflictPolicy::OverwriteIfNewer,
            ConflictChoice::OverwriteIfSizeDiffers => ConflictPolicy::OverwriteIfSizeDiffers,
            ConflictChoice::Skip | ConflictChoice::Rename => return false,
        };
        let conflict = &self.conflict;
        decide(policy, &conflict.incoming, &conflict.existing) == Decision::Overwrite
    }

    /// The answer for `choice`, for this conflict or (`apply_all`) every later one of the job
    /// too; `None` for an overwrite, conditional or not, that is not offered.
    pub fn answer(&self, choice: ConflictChoice, apply_all: bool) -> Option<ConflictAnswer> {
        if choice.overwrites() && !self.can_overwrite() {
            return None;
        }
        Some(ConflictAnswer {
            action: choice.action(),
            apply_to_all: apply_all,
        })
    }
}

/// An error question of a job (XFER-09, 파일마다 묻기): an item failed, and the job waits to hear
/// whether to try it again, leave it out or stop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ErrorQuestion {
    pub id: QuestionId,
    pub job: JobId,
    /// The item that failed, and why.
    pub failure: Box<ItemFailure>,
    /// The items the job has still to do after this one.
    pub items_left: u64,
    /// What the job does with the items, as far as the window knows it.
    pub work: JobWork,
}

/// What the user chose in the error window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorChoice {
    /// 다시 시도: try the item again.
    Retry,
    /// 건너뛰기: leave the item out and go on; it is listed among the failed items at the end.
    Skip,
    /// 중단: stop the job.
    Abort,
}

impl ErrorQuestion {
    /// The answer for `choice`, for this failure or (`apply_all`, 남은 오류에도 같은 선택) every
    /// later one of the job too. `None` for a retry of every later failure, which the window
    /// does not offer: the engine tries an item again only when it is asked to for that item,
    /// so a failure that stays would otherwise be tried without end. A window closed without a
    /// choice answers [`SKIP_ERROR`](crate::resolver::SKIP_ERROR).
    pub fn answer(choice: ErrorChoice, apply_all: bool) -> Option<ErrorAnswer> {
        let action = match choice {
            ErrorChoice::Retry if apply_all => return None,
            ErrorChoice::Retry => ErrorAction::Retry,
            ErrorChoice::Skip => ErrorAction::Skip,
            ErrorChoice::Abort => ErrorAction::Abort,
        };
        Some(ErrorAnswer {
            action,
            apply_to_all: apply_all,
        })
    }
}

/// The pre-flight question of a transfer: problems found on the target before anything was
/// written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreflightQuestion {
    pub id: QuestionId,
    pub job: JobId,
    pub issues: Vec<Issue>,
}

impl PreflightQuestion {
    /// The lines of the window: each item and what its problem means.
    pub fn lines(&self) -> Vec<String> {
        self.issues
            .iter()
            .map(|issue| words::preflight_line(&issue.target, &issue.kind))
            .collect()
    }

    /// Whether an item cannot be written at all, which makes "skip the blocked items" a choice.
    /// Too little space is no such item: the engine leaves nothing out for it, so the choice
    /// would do what "go on" does.
    pub fn has_blocked(&self) -> bool {
        self.issues.iter().any(|issue| {
            issue.kind.severity() == Severity::Blocking
                && !matches!(issue.kind, IssueKind::NotEnoughSpace { .. })
        })
    }

    /// The answer for the button `choice`: 0 go on as it is, 1 leave out the blocked items,
    /// anything else cancel.
    pub fn answer(choice: i32) -> PreflightAnswer {
        match choice {
            0 => PreflightAnswer::Proceed,
            1 => PreflightAnswer::SkipBlocked,
            _ => PreflightAnswer::Cancel,
        }
    }
}

#[cfg(test)]
mod tests {
    use rf_core::Entry;
    use rf_jobs::{CopyOf, CreatedItem};

    use super::*;

    fn path(name: &str) -> VPath {
        VPath::local(std::env::temp_dir().join(name)).expect("a local path")
    }

    #[test]
    fn rename_selects_the_stem() {
        assert_eq!(stem_end("설계안.pdf", false), "설계안".len());
        assert_eq!(stem_end("a.tar.gz", false), "a.tar".len());
        assert_eq!(stem_end(".bashrc", false), ".bashrc".len());
        assert_eq!(stem_end("README", false), 6);
        assert_eq!(stem_end("photos.2026", true), "photos.2026".len());

        let dialog = NameDialog::rename(path("설계안.pdf"), false, 0).expect("a name");
        assert_eq!(dialog.title(), "이름 바꾸기");
        assert_eq!(dialog.initial, "설계안.pdf");
        assert_eq!(&dialog.initial[..dialog.select_end], "설계안");
        // The name as it is, or nothing at all, asks for nothing.
        assert_eq!(dialog.check(), NameCheck::Unchanged);
        assert_eq!(dialog.job(), Ok(None));
    }

    #[test]
    fn names_are_checked_while_typed() {
        let mut dialog = NameDialog::new_folder(path("parent"), 1);
        assert_eq!(dialog.title(), "새 폴더");
        assert_eq!(dialog.text, "새 폴더");
        assert_eq!(dialog.check(), NameCheck::Ready);
        dialog.text = "   ".to_owned();
        assert_eq!(dialog.check(), NameCheck::Empty);
        dialog.text = "a/b".to_owned();
        assert_eq!(
            dialog.check(),
            NameCheck::Invalid("이름에 ‘/’ 문자를 쓸 수 없습니다".to_owned())
        );
        assert!(dialog.job().is_err());
        dialog.text = "..".to_owned();
        assert!(matches!(dialog.check(), NameCheck::Invalid(_)));

        // Windows refuses more characters; other systems take them.
        assert!(name_problem("a:b", Os::Windows).is_some());
        assert!(name_problem("a?b", Os::Windows).is_some());
        assert_eq!(name_problem("a:b", Os::Other), None);
        assert_eq!(name_problem("a:b", Os::MacOs), None);
        assert!(name_problem("a\\b", Os::Windows).is_some());
        assert!(name_problem("a\u{1}b", Os::Windows).is_some());
        assert_eq!(name_problem("보고서 (최종).txt", Os::Windows), None);

        dialog.text = "자료".to_owned();
        assert_eq!(
            dialog.job(),
            Ok(Some((
                JobSpec::Create {
                    parent: path("parent"),
                    name: OsString::from("자료"),
                    kind: CreateKind::Dir,
                },
                Some(1)
            )))
        );
        // The picker's folder belongs to no pane.
        let mut picked = NameDialog::pick_folder(path("parent"));
        assert_eq!(picked.title(), "새 폴더");
        picked.text = "자료".to_owned();
        assert_eq!(
            picked.job(),
            Ok(Some((
                JobSpec::Create {
                    parent: path("parent"),
                    name: OsString::from("자료"),
                    kind: CreateKind::Dir,
                },
                None
            )))
        );
    }

    #[test]
    fn a_new_file_starts_as_a_text_file_with_its_name_selected() {
        let mut dialog = NameDialog::new_file(path("parent"), 1);
        assert_eq!(dialog.title(), "새 파일");
        assert_eq!(dialog.initial, "새 텍스트 파일.txt");
        // Typing replaces the name and keeps the extension, as in a rename.
        assert_eq!(&dialog.initial[..dialog.select_end], "새 텍스트 파일");
        assert_eq!(dialog.renames(), None);
        // The name as it is makes the file: a new item has no name to keep.
        assert_eq!(dialog.check(), NameCheck::Ready);
        assert_eq!(
            dialog.job(),
            Ok(Some((
                JobSpec::Create {
                    parent: path("parent"),
                    name: OsString::from("새 텍스트 파일.txt"),
                    kind: CreateKind::File,
                },
                Some(1)
            )))
        );
        dialog.text = "a/b.txt".to_owned();
        assert!(dialog.job().is_err());
        let rename = NameDialog::rename(path("a.txt"), false, 0).expect("a name");
        assert_eq!(rename.renames(), Some((&path("a.txt"), 0)));
    }

    #[test]
    fn a_refused_name_warns_until_it_changes() {
        let mut dialog = NameDialog::rename(path("a.txt"), false, 0).expect("a name");
        dialog.text = "b.txt".to_owned();
        dialog.refuse("같은 이름의 항목이 이미 있습니다".to_owned());
        let taken = NameCheck::Invalid("같은 이름의 항목이 이미 있습니다".to_owned());
        assert_eq!(dialog.check(), taken);
        assert_eq!(
            dialog.job(),
            Err("같은 이름의 항목이 이미 있습니다".to_owned())
        );
        // Another name is asked for again; the refused one, typed back, is not.
        dialog.text = "c.txt".to_owned();
        assert_eq!(dialog.check(), NameCheck::Ready);
        dialog.text = "b.txt".to_owned();
        assert_eq!(dialog.check(), taken);
        // Asked again: the window starts with the name typed, its stem selected, and the
        // warning; the name the item has is still the one that changes nothing.
        let again = NameDialog::rename_again(
            path("a.txt"),
            false,
            0,
            "설계안.pdf",
            "같은 이름의 항목이 이미 있습니다".to_owned(),
        )
        .expect("a name");
        assert_eq!(again.initial, "a.txt");
        assert_eq!(again.text, "설계안.pdf");
        assert_eq!(&again.text[..again.select_end], "설계안");
        assert!(matches!(again.check(), NameCheck::Invalid(_)));
    }

    #[test]
    fn a_rename_stays_in_its_folder() {
        let mut dialog = NameDialog::rename(path("a.txt"), false, 0).expect("a name");
        dialog.text = "b.txt".to_owned();
        assert_eq!(
            dialog.job(),
            Ok(Some((
                JobSpec::Rename {
                    from: path("a.txt"),
                    to: path("b.txt"),
                },
                Some(0)
            )))
        );
    }

    #[test]
    fn a_permanent_delete_says_what_happens() {
        let paths = vec![path("a.txt"), path("b"), path("c"), path("d")];
        let asked = Confirm::delete_permanently(paths.clone(), DeleteWhy::Asked);
        assert!(asked.danger);
        assert_eq!(asked.ok, "영구 삭제");
        assert_eq!(
            asked.message,
            "항목 4개를 영구 삭제할까요?\n휴지통을 거치지 않으며 되돌릴 수 없습니다."
        );
        assert_eq!(asked.detail, "‘a.txt’, ‘b’, ‘c’ 외 1개");
        let no_trash = Confirm::delete_permanently(paths[..1].to_vec(), DeleteWhy::NoTrash);
        assert_eq!(
            no_trash.message,
            "휴지통을 쓸 수 없는 위치입니다.\n항목 1개를 영구 삭제할까요? 되돌릴 수 없습니다."
        );
        assert_eq!(no_trash.detail, "‘a.txt’");
        assert_eq!(
            no_trash.job(),
            Some(JobSpec::Delete(DeleteSpec {
                paths: vec![path("a.txt")],
                method: DeleteMethod::Permanent,
                errors: ErrorPolicy::Continue,
                retried: false,
            }))
        );
        let refused = Confirm::delete_permanently(paths, DeleteWhy::TrashRefused);
        assert!(refused.message.contains("휴지통이 받지 않은 항목이 4개"));
        assert!(refused.message.ends_with("되돌릴 수 없습니다."));

        // The copies an undo could not trash go through a job that looks at each one and its
        // original once more before it deletes it.
        let record = UndoRecord::Copied {
            created: Vec::new(),
            overwritten: 0,
            at: None,
        };
        let spec = DeleteCopiesSpec {
            copies: vec![CopyOf {
                made: CreatedItem {
                    path: path("a.txt"),
                    is_dir: false,
                    size: 1,
                    modified: None,
                    identity: None,
                },
                original: path("b.txt"),
            }],
            at: None,
            resumed: false,
        };
        let copies = Confirm::delete_copies(spec.clone(), record);
        assert!(copies.danger);
        assert_eq!(copies.lines, [path("a.txt").to_string()]);
        assert_eq!(copies.job(), Some(JobSpec::DeleteCopies(spec)));

        let quit = Confirm::quit(2, None);
        assert!(!quit.danger);
        assert_eq!(quit.job(), None);
        assert_eq!(
            quit.message,
            "진행 중인 작업 2개가 있습니다.\n끝내면 다음 실행 때 이어서 할 수 있습니다."
        );
        // Without a tray, the question and the buttons are as they were.
        assert_eq!((quit.question.as_str(), quit.alt.as_str()), ("", ""));
        // With one, it asks whether the jobs go on behind it, the main answer.
        let tray = Confirm::quit(1, Some(Os::Windows));
        assert_eq!(tray.question, "작업이 끝날 때까지 트레이에서 계속할까요?");
        assert_eq!(
            (tray.ok.as_str(), tray.alt.as_str()),
            ("끝내기", "트레이에서 계속")
        );
        let menu_bar = Confirm::quit(1, Some(Os::MacOs));
        assert_eq!(menu_bar.alt, "메뉴 막대에서 계속");
    }

    fn conflict(incoming: EntryKind, existing: EntryKind) -> ConflictQuestion {
        ConflictQuestion {
            id: 1,
            job: JobId(9),
            conflict: Box::new(Conflict {
                source: path("src/설계안.pdf"),
                target: path("설계안.pdf"),
                incoming: Entry::new("설계안.pdf", incoming),
                existing: Entry::new("설계안.pdf", existing),
            }),
            items_left: 0,
            work: JobWork::Copy,
        }
    }

    #[test]
    fn a_file_never_overwrites_a_folder() {
        let files = conflict(EntryKind::File, EntryKind::File);
        assert!(files.can_overwrite());
        assert_eq!(
            files.answer(ConflictChoice::Overwrite, true),
            Some(ConflictAnswer::all(ConflictAction::Overwrite))
        );
        assert_eq!(
            files.answer(ConflictChoice::Rename, false),
            Some(ConflictAnswer::once(ConflictAction::Rename))
        );
        let mixed = conflict(EntryKind::File, EntryKind::Dir);
        assert!(!mixed.can_overwrite());
        assert_eq!(mixed.answer(ConflictChoice::Overwrite, false), None);
        assert_eq!(
            mixed.answer(ConflictChoice::Skip, false),
            Some(ConflictAnswer::once(ConflictAction::Skip))
        );
        assert!(!conflict(EntryKind::Dir, EntryKind::File).can_overwrite());
    }

    #[test]
    fn the_conditional_choices_reach_the_engine_as_its_own_answers() {
        let files = conflict(EntryKind::File, EntryKind::File);
        // Each choice of the window is the engine's answer of the same name, once or for the
        // conflicts that follow.
        for (choice, action) in [
            (ConflictChoice::Overwrite, ConflictAction::Overwrite),
            (ConflictChoice::Skip, ConflictAction::Skip),
            (ConflictChoice::Rename, ConflictAction::Rename),
            (
                ConflictChoice::OverwriteIfNewer,
                ConflictAction::OverwriteIfNewer,
            ),
            (
                ConflictChoice::OverwriteIfSizeDiffers,
                ConflictAction::OverwriteIfSizeDiffers,
            ),
        ] {
            assert_eq!(
                files.answer(choice, false),
                Some(ConflictAnswer::once(action))
            );
            assert_eq!(
                files.answer(choice, true),
                Some(ConflictAnswer::all(action))
            );
        }
        // A file and a folder never replace each other, by a condition either.
        let mixed = conflict(EntryKind::Dir, EntryKind::File);
        for choice in [
            ConflictChoice::OverwriteIfNewer,
            ConflictChoice::OverwriteIfSizeDiffers,
        ] {
            assert!(choice.overwrites());
            assert_eq!(mixed.answer(choice, true), None);
            assert!(!mixed.would_overwrite(choice));
        }
        assert!(!ConflictChoice::Skip.overwrites() && !ConflictChoice::Rename.overwrites());
    }

    #[test]
    fn a_conditional_choice_says_what_it_does_to_this_file() {
        let mut question = conflict(EntryKind::File, EntryKind::File);
        let now = std::time::SystemTime::now();
        let minute = std::time::Duration::from_secs(60);
        question.conflict.incoming.size = 3;
        question.conflict.existing.size = 3;
        // The file that would come is the newer one: 더 새 파일만 replaces, 크기가 다를 때만 (the
        // sizes are the same) leaves it.
        question.conflict.incoming.modified = Some(now);
        question.conflict.existing.modified = Some(now - minute);
        assert!(question.would_overwrite(ConflictChoice::Overwrite));
        assert!(question.would_overwrite(ConflictChoice::OverwriteIfNewer));
        assert!(!question.would_overwrite(ConflictChoice::OverwriteIfSizeDiffers));
        // The other way round.
        question.conflict.existing.modified = Some(now + minute);
        question.conflict.existing.size = 4;
        assert!(!question.would_overwrite(ConflictChoice::OverwriteIfNewer));
        assert!(question.would_overwrite(ConflictChoice::OverwriteIfSizeDiffers));
        // Within the clock tolerance of the jobs neither is newer; without a time, too.
        question.conflict.existing.modified = Some(now - std::time::Duration::from_secs(1));
        assert!(!question.would_overwrite(ConflictChoice::OverwriteIfNewer));
        question.conflict.existing.modified = None;
        assert!(!question.would_overwrite(ConflictChoice::OverwriteIfNewer));
        // Skipping and keeping both replace nothing.
        assert!(!question.would_overwrite(ConflictChoice::Skip));
        assert!(!question.would_overwrite(ConflictChoice::Rename));
    }

    #[test]
    fn an_error_is_answered_for_its_item_or_for_the_rest() {
        let once = |action| ErrorAnswer {
            action,
            apply_to_all: false,
        };
        assert_eq!(
            ErrorQuestion::answer(ErrorChoice::Retry, false),
            Some(once(ErrorAction::Retry))
        );
        assert_eq!(
            ErrorQuestion::answer(ErrorChoice::Skip, false),
            Some(once(ErrorAction::Skip))
        );
        assert_eq!(
            ErrorQuestion::answer(ErrorChoice::Abort, false),
            Some(once(ErrorAction::Abort))
        );
        // 남은 오류에도 같은 선택: the engine remembers a skip, and stops for good on 중단.
        assert_eq!(
            ErrorQuestion::answer(ErrorChoice::Skip, true),
            Some(ErrorAnswer {
                action: ErrorAction::Skip,
                apply_to_all: true,
            })
        );
        assert_eq!(
            ErrorQuestion::answer(ErrorChoice::Abort, true),
            Some(ErrorAnswer {
                action: ErrorAction::Abort,
                apply_to_all: true,
            })
        );
        // A retry is asked for one item at a time: with the box on it is not offered.
        assert_eq!(ErrorQuestion::answer(ErrorChoice::Retry, true), None);
        // A window closed without a choice leaves the item out, this once.
        assert_eq!(crate::resolver::SKIP_ERROR, once(ErrorAction::Skip));
    }

    #[test]
    fn the_newer_side_is_marked() {
        let mut question = conflict(EntryKind::File, EntryKind::File);
        assert_eq!(question.newer(), (false, false));
        let now = std::time::SystemTime::now();
        question.conflict.incoming.modified = Some(now);
        question.conflict.existing.modified = Some(now - std::time::Duration::from_secs(60));
        assert_eq!(question.newer(), (true, false));
        // Within the clock tolerance neither is newer.
        question.conflict.existing.modified = Some(now - std::time::Duration::from_secs(1));
        assert_eq!(question.newer(), (false, false));
        question.conflict.existing.modified = Some(now + std::time::Duration::from_secs(60));
        assert_eq!(question.newer(), (false, true));
        let numbered = question.numbered_name();
        assert!(
            numbered == "설계안 (2).pdf" || numbered == "설계안 2.pdf",
            "{numbered}"
        );
    }

    #[test]
    fn preflight_answers_follow_the_buttons() {
        assert_eq!(PreflightQuestion::answer(0), PreflightAnswer::Proceed);
        assert_eq!(PreflightQuestion::answer(1), PreflightAnswer::SkipBlocked);
        assert_eq!(PreflightQuestion::answer(2), PreflightAnswer::Cancel);
        let question = PreflightQuestion {
            id: 1,
            job: JobId(1),
            issues: vec![Issue {
                target: path("CON"),
                kind: IssueKind::ReservedName,
            }],
        };
        assert!(!question.has_blocked());
        // Too little space lets the job start; leaving out "blocked" items changes nothing.
        let space = PreflightQuestion {
            issues: vec![Issue {
                target: path("백업"),
                kind: IssueKind::NotEnoughSpace {
                    needed: 2048,
                    available: 1024,
                },
            }],
            ..question.clone()
        };
        assert!(!space.has_blocked());
        let long = PreflightQuestion {
            issues: vec![Issue {
                target: path("a"),
                kind: IssueKind::NameTooLong { len: 300, max: 255 },
            }],
            ..question.clone()
        };
        assert!(long.has_blocked());
        assert_eq!(
            question.lines(),
            [
                "CON: Windows가 장치 이름으로 쓰는 이름입니다(CON, NUL 등).\n그대로 두면 Windows에서 열기 어려울 수 있습니다"
            ]
        );
    }
}
