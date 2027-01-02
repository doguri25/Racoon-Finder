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
use std::path::PathBuf;

use jiff::tz::TimeZone;
use rf_core::{EntryKind, ErrorKind, Os, VPath};
use rf_jobs::{
    Conflict, ConflictAction, ConflictAnswer, ConflictPolicy, CreateKind, Decision,
    DeleteCopiesSpec, DeleteMethod, DeleteSpec, ErrorAction, ErrorAnswer, ErrorPolicy,
    IncompleteJob, Issue, IssueKind, ItemFailure, JobId, JobSpec, MTIME_TOLERANCE, PreflightAnswer,
    Severity, UndoRecord, decide, numbered_name,
};
use rf_vfs::TrashItem;

use crate::batch::Batch;
use crate::collections::{BadName, Kept};
use crate::convert::ConvertDraft;
use crate::i18n::Spoken;
use crate::pack::PackDraft;
use crate::pick::Picker;
use crate::resolver::QuestionId;
use crate::search::{Search, SearchError, SearchField, SearchForm};
use crate::state::{AiDraft, FolderView, LabelNames, OfferKey, TagForm, TagProblem, TagWords};
use crate::stickers::past::Said;
use crate::stickers::{BadTag, Tag, Wears};
use crate::unpack::Unpack;
use crate::update::NewVersion;
use crate::words::{self, JobWork};
use rf_search::{NamePattern, PatternError, PatternSyntax};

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
    /// The password of an archive (ARC-08).
    Password(PasswordDialog),
    /// What to make an archive as (압축하기…, ARC-03).
    Pack(Box<PackDraft>),
    /// The pages or the password that a way of 바꾸기 needs (CONV).
    Convert(Box<ConvertDraft>),
    /// Where to copy or move the items to (PICK).
    Pick(Box<Picker>),
    /// Which rows to select by a pattern of their names (NAV-15).
    Pattern(PatternDialog),
    /// What to look for below a folder (찾기…, FIND-02).
    Search(Box<SearchDialog>),
    /// The new names of many items (REN-01).
    Batch(Box<Batch>),
    /// The tags of the chosen items (태그 달기…, META-02).
    Tags(Box<TagForm>),
    /// What the labels are called (라벨 이름 바꾸기…, META-01).
    LabelNames(Box<LabelNames>),
    /// The settings of AI (AI-01).
    Ai(Box<AiDraft>),
    /// The properties of the chosen items and the checksums of their files (OPS-06, OPS-10).
    /// What it shows is the state's (`AppState::properties`): it changes as workers report,
    /// which this window's place among the others does not.
    Properties,
}

impl Modal {
    /// The language changed (I18N-01): the words the window keeps (a confirmation's, a list of
    /// failed items') show in the new one. The other windows make their words as they show.
    pub fn reword(&mut self) {
        match self {
            Modal::Confirm(confirm) => confirm.reword(),
            Modal::Failures(failures) => failures.reword(),
            Modal::Name(_)
            | Modal::Recovery(_)
            | Modal::Conflict(_)
            | Modal::Error(_)
            | Modal::Preflight(_)
            | Modal::Password(_)
            | Modal::Pack(_)
            | Modal::Convert(_)
            | Modal::Pick(_)
            | Modal::Pattern(_)
            | Modal::Search(_)
            | Modal::Batch(_)
            | Modal::Tags(_)
            | Modal::LabelNames(_)
            | Modal::Ai(_)
            | Modal::Properties => {}
        }
    }

    /// The job question this window asks, if it asks one.
    pub fn question(&self) -> Option<QuestionId> {
        match self {
            Modal::Conflict(question) => Some(question.id),
            Modal::Error(question) => Some(question.id),
            Modal::Preflight(question) => Some(question.id),
            Modal::Password(dialog) => match dialog.asks {
                PasswordFor::Job(id) | PasswordFor::Document(id) => Some(id),
                PasswordFor::List(_) | PasswordFor::Unpack { .. } => None,
            },
            Modal::Name(_)
            | Modal::Confirm(_)
            | Modal::Failures(_)
            | Modal::Recovery(_)
            | Modal::Pack(_)
            | Modal::Convert(_)
            | Modal::Pick(_)
            | Modal::Pattern(_)
            | Modal::Search(_)
            | Modal::Batch(_)
            | Modal::Tags(_)
            | Modal::LabelNames(_)
            | Modal::Ai(_)
            | Modal::Properties => None,
        }
    }
}

/// The window that asks for the password of an archive (ARC-08). What is typed stays in its field:
/// it is told once, with 확인.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasswordDialog {
    /// The archive's file, or the document's.
    pub archive: VPath,
    pub asks: PasswordFor,
    /// The one given just before was wrong.
    pub wrong: bool,
    /// A worker tries the one given.
    pub trying: bool,
    /// Whether 기억 is on as the window opens.
    pub keep: bool,
    /// Another number for each time the window asks: its field is empty again then.
    pub serial: i32,
}

/// Who needs a password.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PasswordFor {
    /// The tabs that show this archive, whose list is locked: what `Provider::unlock` takes.
    List(VPath),
    /// A job, with this question.
    Job(QuestionId),
    /// A job that reads a document (바꾸기, CONV), with this question: it alone has the password, which
    /// is not kept.
    Document(QuestionId),
    /// The look into archives to unpack, `asked` for, before the job: the list at `path` is locked.
    Unpack { path: VPath, asked: Unpack },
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
    /// A new name for the favorite at `index` of the sidebar's list, whose folder is `folder`. It is a
    /// label only: no folder is renamed.
    Favorite { index: usize, folder: VPath },
    /// A new collection (FIND-07), which gets `items`.
    NewCollection { items: Vec<Kept> },
    /// A new name for the collection `name`.
    Collection { name: String },
    /// A new name for the tag `name`, on all items that have it (META-02).
    Tag { name: Tag },
    /// The name of the rules in the window that gives many names, which is under this one (REN-06).
    Preset,
}

/// Why a name window refuses a name that is one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The folder does not take it.
    Item(ErrorKind),
    /// No collection can have it.
    Collection(BadName),
    /// Another list of rules has it.
    Preset,
    /// No more lists of rules are kept.
    PresetsFull,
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
    /// A name the window refused (it is taken), with why: the warning shows, in the language
    /// of the moment, and the name is not asked for, while the field holds it
    /// ([`NameDialog::refuse`]).
    pub refused: Option<(String, Refused)>,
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

    /// The window for a new name of the favorite at `index` of the sidebar's list, whose folder is
    /// `folder`, now called `name`: all of the name is selected.
    pub fn favorite(index: usize, folder: VPath, name: &str) -> NameDialog {
        NameDialog::label(NamePurpose::Favorite { index, folder }, name)
    }

    /// The window for the name of a new collection, which gets `items`. It starts with `name`.
    pub fn new_collection(name: &str, items: Vec<Kept>) -> NameDialog {
        NameDialog::label(NamePurpose::NewCollection { items }, name)
    }

    /// The window for a new name of the collection `name`.
    pub fn collection(name: &str) -> NameDialog {
        let purpose = NamePurpose::Collection {
            name: name.to_owned(),
        };
        NameDialog::label(purpose, name)
    }

    /// The window for a new name of the tag `name`, written as the items have it.
    pub fn tag(name: Tag) -> NameDialog {
        let text = name.text().to_owned();
        NameDialog::label(NamePurpose::Tag { name }, &text)
    }

    /// The window for the name of a list of rules, starting with `name`, that of the list they were
    /// taken from.
    pub fn preset(name: &str) -> NameDialog {
        NameDialog::label(NamePurpose::Preset, name)
    }

    /// The window for `purpose`, a name that no file has, starting with `name`, all of it selected.
    fn label(purpose: NamePurpose, name: &str) -> NameDialog {
        NameDialog {
            purpose,
            select_end: name.len(),
            text: name.to_owned(),
            initial: name.to_owned(),
            refused: None,
        }
    }

    /// Whether the name is a label that the app keeps, of a favorite, a collection or a tag, and no name in
    /// a file system.
    pub fn is_label(&self) -> bool {
        matches!(
            self.purpose,
            NamePurpose::Favorite { .. }
                | NamePurpose::NewCollection { .. }
                | NamePurpose::Collection { .. }
                | NamePurpose::Tag { .. }
                | NamePurpose::Preset
        )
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
    /// `why` (it is taken), with the part of it before the extension selected: the rename of a
    /// name another item has is asked again, the name typed kept.
    pub fn rename_again(
        from: VPath,
        is_dir: bool,
        origin: usize,
        text: &str,
        why: ErrorKind,
    ) -> Option<NameDialog> {
        let mut dialog = NameDialog::rename(from, is_dir, origin)?;
        text.clone_into(&mut dialog.text);
        dialog.select_end = stem_end(text, is_dir);
        dialog.refuse(why);
        Some(dialog)
    }

    /// The name the field holds cannot be had, for `why`: the window says so
    /// ([`words::error_kind`]) and asks for nothing until the name changes.
    pub fn refuse(&mut self, why: ErrorKind) {
        self.refused = Some((self.text.clone(), Refused::Item(why)));
    }

    /// The same for the name of a collection ([`words::collection_name_refused`]).
    pub fn refuse_collection(&mut self, why: BadName) {
        self.refused = Some((self.text.clone(), Refused::Collection(why)));
    }

    /// The same for the name of a list of rules: another has it, or as many are kept as there can be
    /// (`full`).
    pub fn refuse_preset(&mut self, full: bool) {
        let why = if full {
            Refused::PresetsFull
        } else {
            Refused::Preset
        };
        self.refused = Some((self.text.clone(), why));
    }

    pub fn title(&self) -> &'static str {
        match self.purpose {
            NamePurpose::NewFolder { .. } | NamePurpose::PickFolder { .. } => {
                words::new_folder_title()
            }
            NamePurpose::NewFile { .. } => words::new_file_title(),
            NamePurpose::Rename { .. } => words::rename_title(),
            NamePurpose::Favorite { .. } => words::favorite_rename_title(),
            NamePurpose::NewCollection { .. } => words::collection_new_title(),
            NamePurpose::Collection { .. } => words::collection_rename_title(),
            NamePurpose::Tag { .. } => words::tag_rename_title(),
            NamePurpose::Preset => words::preset_title(),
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
        // Any text will do for a label.
        if !self.is_label()
            && let Some(problem) = name_problem(&self.text, Os::CURRENT)
        {
            return NameCheck::Invalid(problem);
        }
        // What is longer, or nothing but signs that no tag begins with, is none.
        if matches!(self.purpose, NamePurpose::Tag { .. }) {
            match Tag::new(&self.text) {
                Ok(_) => {}
                Err(BadTag::Empty) => return NameCheck::Empty,
                Err(BadTag::TooLong) => {
                    return NameCheck::Invalid(words::tag_problem(TagProblem::TooLong));
                }
            }
        }
        if let Some((text, why)) = &self.refused
            && *text == self.text
        {
            return NameCheck::Invalid(match *why {
                Refused::Item(why) => words::error_kind(why).to_owned(),
                Refused::Collection(why) => words::collection_name_refused(why),
                Refused::Preset => words::preset_name_taken().to_owned(),
                Refused::PresetsFull => words::presets_full(),
            });
        }
        if matches!(
            self.purpose,
            NamePurpose::Rename { .. }
                | NamePurpose::Favorite { .. }
                | NamePurpose::Collection { .. }
                | NamePurpose::Tag { .. }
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
            // The state keeps these names, with no job: see `AppState::label_confirmed`.
            NamePurpose::Favorite { .. }
            | NamePurpose::NewCollection { .. }
            | NamePurpose::Collection { .. }
            | NamePurpose::Tag { .. }
            | NamePurpose::Preset => Ok(None),
            NamePurpose::Rename { from, origin } => {
                let to = from
                    .parent()
                    .and_then(|parent| parent.join(&name).ok())
                    .ok_or_else(|| words::error_kind(ErrorKind::InvalidPath).to_owned())?;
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

/// The search window (찾기…, FIND-02): what to look for below the folder of a tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchDialog {
    /// The pane and the tab that list what it finds.
    pub side: usize,
    pub tab: u64,
    pub folder: VPath,
    /// The fields as the window was given them, and as they stand.
    pub initial: SearchForm,
    pub form: SearchForm,
    /// What is wrong with the fields: nothing when 찾기 can search.
    pub errors: Vec<SearchError>,
    /// Another number for each time the window was given its fields: it takes them then.
    pub serial: i32,
    /// The tags that are offered for the field of the tags.
    pub words: TagWords,
    /// Another number for each time the text of that field was changed here and not by the keys: it takes it
    /// then.
    pub takes: i32,
    /// The time zone its days are in.
    zone: TimeZone,
}

impl SearchDialog {
    /// The window for tab `tab` of pane `side`, which shows `folder`, starting with `form`; its
    /// days are those of `zone`, and it offers the tags of `words`.
    pub fn new(
        (side, tab): (usize, u64),
        folder: VPath,
        form: SearchForm,
        serial: i32,
        zone: TimeZone,
        words: TagWords,
    ) -> SearchDialog {
        let mut dialog = SearchDialog {
            side,
            tab,
            folder,
            initial: SearchForm::default(),
            form: SearchForm::default(),
            errors: Vec::new(),
            serial,
            words,
            takes: 0,
            zone,
        };
        dialog.fill(form, serial);
        dialog
    }

    /// Gives the window the fields of `form`, as its number `serial` says.
    pub fn fill(&mut self, form: SearchForm, serial: i32) {
        self.initial = form.clone();
        self.form = form;
        self.serial = serial;
        self.words.close_for(&self.form.tags);
        self.search();
    }

    /// Changes the fields with `change`.
    pub fn change(&mut self, change: impl FnOnce(&mut SearchForm)) {
        change(&mut self.form);
        self.words.close();
        self.search();
    }

    /// The text of `field` is `text` now.
    pub fn edit(&mut self, field: SearchField, text: &str) {
        let before = std::mem::replace(self.form.text_mut(field), text.to_owned());
        if field == SearchField::Tags {
            self.words.edited(&before, text);
        }
        self.search();
    }

    /// Does `key` with the tags that are offered.
    pub fn offer_key(&mut self, key: OfferKey) {
        if let Some(text) = self.words.key(key, &self.form.tags) {
            self.form.tags = text;
            self.takes = self.takes.wrapping_add(1);
            self.search();
        }
    }

    /// The search the fields ask for now; `None`, and why in `errors`, when they ask for none.
    pub fn search(&mut self) -> Option<Search> {
        match self.form.read(&crate::search::now(&self.zone)) {
            Ok(search) => {
                self.errors.clear();
                Some(search)
            }
            Err(errors) => {
                self.errors = errors;
                None
            }
        }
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
    /// The items are in an archive, which keeps nothing it loses.
    InArchive,
}

/// What a confirmation is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfirmPurpose {
    /// Delete these items for good.
    DeletePermanently(Vec<VPath>),
    /// 풀어진 이름 합치기…, asked for in pane `side`: join the split letters of the names of these
    /// items, and with `inside`, or [`Confirm::checked`], of all that is in the folders among
    /// them.
    ComposeNames {
        items: Vec<VPath>,
        inside: bool,
        side: usize,
    },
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
    /// Open this file of an archive, which runs as it opens.
    OpenProgram(VPath),
    /// 모음 지우기…: this collection goes, and what it lists stays where it is.
    RemoveCollection(String),
    /// The tag `from` is called `to` from then on, as another tag is already: the two are one.
    MergeTags { from: Tag, to: Tag },
    /// The label or the tag comes off all items that have it.
    TakeOffEverywhere(Wears),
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
    /// A newer version was found: its button (내려받기 페이지) opens its page; its third answer
    /// (설치하고 다시 시작), offered when it can be installed, downloads and installs it; 나중에
    /// does nothing.
    NewVersion(Box<NewVersion>),
    /// 설치하고 다시 시작 while jobs run: the question before the app ends, then `step`.
    QuitToUpdate(UpdateStep),
    /// The installer downloaded to this file is here while a window shows something else: its
    /// button (설치하고 다시 시작) starts it; 나중에 does nothing.
    InstallDownloaded(PathBuf),
}

/// What 설치하고 다시 시작 does once the question before the app ends is answered yes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateStep {
    /// Download the new version's package, then start it.
    Download(Box<NewVersion>),
    /// Start the installer downloaded to this file.
    Install(PathBuf),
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
    /// The label of the button that closes it without an answer; empty for 취소.
    pub cancel: String,
    /// The words above in every language, which [`Confirm::reword`] shows in the language of
    /// the moment.
    words: Box<Spoken<ConfirmWords>>,
}

/// The words of a [`Confirm`]: its fields of the same names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ConfirmWords {
    title: String,
    message: String,
    detail: String,
    lines: Vec<String>,
    question: String,
    ok: String,
    alt: String,
    check: String,
    cancel: String,
}

impl Confirm {
    /// The question for `purpose`, with the words `words` makes (in each language) and a
    /// checkbox that is off.
    fn said(purpose: ConfirmPurpose, danger: bool, words: impl Fn() -> ConfirmWords) -> Confirm {
        Confirm::spoken(purpose, danger, Spoken::new(words))
    }

    /// [`Confirm::said`] with the words made already: for a purpose that takes what they are
    /// made of.
    fn spoken(purpose: ConfirmPurpose, danger: bool, words: Spoken<ConfirmWords>) -> Confirm {
        let mut confirm = Confirm {
            purpose,
            title: String::new(),
            message: String::new(),
            detail: String::new(),
            lines: Vec::new(),
            question: String::new(),
            ok: String::new(),
            danger,
            alt: String::new(),
            check: String::new(),
            checked: false,
            cancel: String::new(),
            words: Box::new(words),
        };
        confirm.reword();
        confirm
    }

    /// Its words in the language of the moment: after a change of the language (I18N-01) the
    /// window says the same in the new one. The checkbox stays as it is.
    pub fn reword(&mut self) {
        let ConfirmWords {
            title,
            message,
            detail,
            lines,
            question,
            ok,
            alt,
            check,
            cancel,
        } = self.words.now().clone();
        self.title = title;
        self.message = message;
        self.detail = detail;
        self.lines = lines;
        self.question = question;
        self.ok = ok;
        self.alt = alt;
        self.check = check;
        self.cancel = cancel;
    }

    /// The question before `paths` are deleted for good.
    pub fn delete_permanently(paths: Vec<VPath>, why: DeleteWhy) -> Confirm {
        let words = || {
            let count = paths.len();
            ConfirmWords {
                title: words::delete_permanently_title().to_owned(),
                message: match why {
                    DeleteWhy::Asked => words::delete_permanently(count),
                    DeleteWhy::NoTrash => words::trash_unavailable(count),
                    DeleteWhy::TrashRefused => words::trash_refused(count),
                    DeleteWhy::InArchive => words::delete_in_archive(count),
                },
                detail: words::names_line(&paths),
                ok: words::delete_permanently_button().to_owned(),
                ..ConfirmWords::default()
            }
        };
        let words = Spoken::new(words);
        Confirm::spoken(ConfirmPurpose::DeletePermanently(paths), true, words)
    }

    /// The question before the split letters of names are joined (I18N-04), of `items`, which pane
    /// `side` has chosen: `split` of them have such names, and `folders` are folders. Names in the
    /// folders are what its checkbox is about, on at first; when no name chosen is split, they are
    /// all it is about.
    pub fn compose_names(
        items: Vec<VPath>,
        split: &[VPath],
        folders: &[VPath],
        side: usize,
    ) -> Confirm {
        let in_folders = split.is_empty();
        let words = Spoken::new(|| ConfirmWords {
            title: words::compose_title().to_owned(),
            message: if in_folders {
                words::compose_in_folders(folders.len())
            } else {
                words::compose_names(split.len())
            },
            detail: words::names_line(if in_folders { folders } else { split }),
            ok: words::compose_button().to_owned(),
            check: if in_folders || folders.is_empty() {
                String::new()
            } else {
                words::compose_inside().to_owned()
            },
            ..ConfirmWords::default()
        });
        let purpose = ConfirmPurpose::ComposeNames {
            items,
            inside: in_folders,
            side,
        };
        Confirm {
            checked: !in_folders && !folders.is_empty(),
            ..Confirm::spoken(purpose, false, words)
        }
    }

    /// The question before `file`, which is in an archive and runs as it opens, is opened.
    pub fn open_program(file: VPath) -> Confirm {
        let words = Spoken::new(|| ConfirmWords {
            title: words::open_program_title().to_owned(),
            message: words::open_program(&file),
            detail: words::open_program_detail().to_owned(),
            ok: words::open_program_button().to_owned(),
            ..ConfirmWords::default()
        });
        Confirm::spoken(ConfirmPurpose::OpenProgram(file), true, words)
    }

    /// The question before the collection `name`, which lists `count` items, is removed.
    pub fn remove_collection(name: &str, count: usize) -> Confirm {
        let words = Spoken::new(|| ConfirmWords {
            title: words::collection_remove_title().to_owned(),
            message: words::collection_remove(name, count),
            ok: words::collection_remove_button().to_owned(),
            ..ConfirmWords::default()
        });
        Confirm::spoken(
            ConfirmPurpose::RemoveCollection(name.to_owned()),
            true,
            words,
        )
    }

    /// The question before the tag `from` gets the name of the tag `to`, which `count` items have.
    pub fn merge_tags(from: Tag, to: Tag, count: usize) -> Confirm {
        let words = Spoken::new(|| ConfirmWords {
            title: words::tags_merge_title().to_owned(),
            message: words::tags_merge(from.text(), to.text(), count),
            ok: words::tags_merge_button().to_owned(),
            ..ConfirmWords::default()
        });
        Confirm::spoken(ConfirmPurpose::MergeTags { from, to }, true, words)
    }

    /// The question before `what`, which is called `name`, comes off the `count` items that have it.
    pub fn take_off_everywhere(what: Wears, name: &str, count: usize) -> Confirm {
        let said = Said::of(&what);
        let words = Spoken::new(|| ConfirmWords {
            title: words::worn_take_off_title(said),
            message: words::worn_take_off(said, name, count),
            ok: words::worn_take_off_button().to_owned(),
            ..ConfirmWords::default()
        });
        Confirm::spoken(ConfirmPurpose::TakeOffEverywhere(what), true, words)
    }

    /// The question before the copies of `spec` are deleted for good: the copies an undo of
    /// the copy `record` could not send to the trash, which are as they were, with their
    /// originals. It lists every copy by its whole path.
    pub fn delete_copies(spec: DeleteCopiesSpec, record: UndoRecord) -> Confirm {
        let words = Spoken::new(|| ConfirmWords {
            title: words::delete_permanently_title().to_owned(),
            message: words::copies_refused().to_owned(),
            lines: spec
                .copies
                .iter()
                .map(|copy| copy.made.path.to_string())
                .collect(),
            question: words::delete_copies(spec.copies.len()),
            ok: words::delete_permanently_button().to_owned(),
            ..ConfirmWords::default()
        });
        let purpose = ConfirmPurpose::DeleteCopies {
            spec,
            record: Box::new(record),
        };
        Confirm::spoken(purpose, true, words)
    }

    /// The question before the app ends while `running` jobs run. With `tray`, the system the
    /// app runs on where the jobs can go on behind the tray icon (XFER-15), it offers that too,
    /// as its main answer.
    pub fn quit(running: usize, tray: Option<Os>) -> Confirm {
        Confirm::said(ConfirmPurpose::Quit, false, || ConfirmWords {
            title: words::quit_title().to_owned(),
            message: words::quit_with_jobs(running),
            question: tray.map(words::quit_or_tray).unwrap_or_default().to_owned(),
            ok: words::quit_button().to_owned(),
            alt: tray
                .map(words::continue_in_tray)
                .unwrap_or_default()
                .to_owned(),
            ..ConfirmWords::default()
        })
    }

    /// The question before the app ends to install a new version, while `running` jobs run: the
    /// question before the app ends ([`Confirm::quit`], without the tray), and then `step`.
    pub fn quit_to_update(running: usize, step: UpdateStep) -> Confirm {
        Confirm::said(ConfirmPurpose::QuitToUpdate(step), false, || ConfirmWords {
            title: words::quit_title().to_owned(),
            message: words::quit_with_jobs(running),
            ok: words::quit_button().to_owned(),
            ..ConfirmWords::default()
        })
    }

    /// The window of a newer version `new`: what it is, beside the running one, and why it is not
    /// installed here when it is not. 내려받기 페이지 opens its page; 설치하고 다시 시작, the main
    /// button, is there when it can be installed; 나중에, in 취소's place, closes it. It may show
    /// by itself while the user types, a while after the start: the keys start on 나중에, as on
    /// 취소 of a question that destroys something (`danger`), so that Enter alone never opens the
    /// browser or ends the app.
    pub fn new_version(new: NewVersion) -> Confirm {
        let words = Spoken::new(|| ConfirmWords {
            title: words::update_title().to_owned(),
            message: words::update_message(&new.release.version, &new.current),
            detail: match new.install {
                Ok(_) => String::new(),
                Err(why) => words::update_why(why).to_owned(),
            },
            ok: words::update_page_button().to_owned(),
            alt: if new.install.is_ok() {
                words::update_install_button().to_owned()
            } else {
                String::new()
            },
            cancel: words::update_later_button().to_owned(),
            ..ConfirmWords::default()
        });
        Confirm::spoken(ConfirmPurpose::NewVersion(Box::new(new)), true, words)
    }

    /// The installer of a new version, downloaded to `file`, is here while a window shows
    /// something else (a name being typed, a question): the window asks before the installer ends
    /// the app over it. 설치하고 다시 시작 starts it; 나중에, in 취소's place, where the keys start
    /// (it shows by itself), does nothing.
    pub fn install_downloaded(file: PathBuf) -> Confirm {
        Confirm::said(ConfirmPurpose::InstallDownloaded(file), true, || {
            ConfirmWords {
                title: words::update_title().to_owned(),
                message: words::update_downloaded().to_owned(),
                ok: words::update_install_button().to_owned(),
                cancel: words::update_later_button().to_owned(),
                ..ConfirmWords::default()
            }
        })
    }

    /// The question before 하위 폴더에 적용 gives `view` to `folder`, called `name`, and the
    /// folders below it, of which `below` have views of their own that they would forget.
    pub fn apply_view_below(folder: VPath, view: FolderView, name: &str, below: usize) -> Confirm {
        let purpose = ConfirmPurpose::ApplyViewBelow { folder, view };
        Confirm::said(purpose, false, || ConfirmWords {
            title: words::view_apply_title().to_owned(),
            message: words::view_apply_below(name, below),
            ok: words::view_apply_button().to_owned(),
            ..ConfirmWords::default()
        })
    }

    /// The question before 완전 삭제…: `lines` list what goes, one step a line, and the checkbox
    /// asks whether the settings are copied to the documents folder first (off at first). The
    /// lines are made by the worker that found what goes, in the language of then.
    pub fn remove_app(lines: &[String]) -> Confirm {
        Confirm::said(ConfirmPurpose::RemoveApp, true, || ConfirmWords {
            title: words::removal_title(),
            message: words::removal_message(),
            detail: words::removal_backup_note(),
            lines: lines.to_vec(),
            ok: words::removal_button().to_owned(),
            check: words::removal_backup_label().to_owned(),
            ..ConfirmWords::default()
        })
    }

    /// The question when `running` jobs run as 완전 삭제… is confirmed, with `backup` as the
    /// checkbox was: 취소 waits, the button stops them and goes on.
    pub fn remove_with_jobs(running: usize, backup: bool) -> Confirm {
        let purpose = ConfirmPurpose::RemoveAppWithJobs { backup };
        Confirm::said(purpose, true, || ConfirmWords {
            title: words::removal_jobs_title().to_owned(),
            message: words::removal_with_jobs(running),
            ok: words::removal_jobs_button().to_owned(),
            ..ConfirmWords::default()
        })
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
        let words = Spoken::new(|| ConfirmWords {
            title: words::delete_permanently_title().to_owned(),
            message: words::retry_delete_for_good(spec.paths.len()),
            detail: words::names_line(&spec.paths),
            ok: words::delete_permanently_button().to_owned(),
            ..ConfirmWords::default()
        });
        Confirm::spoken(
            ConfirmPurpose::RetryDeleteForGood { job, spec },
            true,
            words,
        )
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
        let words = Spoken::new(|| ConfirmWords {
            title: words::delete_permanently_title().to_owned(),
            message: words::delete_from_trash(items.len(), total_size(&items)),
            detail: words::shown_names_line(&names),
            ok: words::delete_permanently_button().to_owned(),
            ..ConfirmWords::default()
        });
        Confirm::spoken(purpose(items), true, words)
    }

    /// The question before the trash is emptied (휴지통 비우기…, NAV-16): how many items it holds
    /// as `items` (a listing read for the question) show, their size when the trash knows it for
    /// each, and that it cannot be undone. Only its button empties the trash, never Enter alone
    /// (`danger`), and it empties `items` alone ([`ConfirmPurpose::EmptyTrash`]).
    pub fn empty_trash(items: Vec<TrashItem>) -> Confirm {
        let words = Spoken::new(|| ConfirmWords {
            title: words::empty_trash_title().to_owned(),
            message: words::empty_trash(items.len(), total_size(&items)),
            ok: words::empty_trash_title().to_owned(),
            ..ConfirmWords::default()
        });
        Confirm::spoken(ConfirmPurpose::EmptyTrash(items), true, words)
    }

    /// The job the confirmation asks for, if it asks for one. For the copies an undo could not
    /// trash, it is a delete of those copies that looks at each one and its original once more
    /// before it deletes it (`JobSpec::DeleteCopies`): one that changed after the question
    /// stays.
    pub fn job(&self) -> Option<JobSpec> {
        match &self.purpose {
            ConfirmPurpose::DeletePermanently(paths) => Some(permanent_delete(paths.clone())),
            ConfirmPurpose::ComposeNames { items, inside, .. } => Some(JobSpec::ComposeNames {
                items: items.clone(),
                inside: *inside || self.checked,
                given: Vec::new(),
            }),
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
            | ConfirmPurpose::OpenProgram(_)
            | ConfirmPurpose::RemoveCollection(_)
            | ConfirmPurpose::MergeTags { .. }
            | ConfirmPurpose::TakeOffEverywhere(_)
            | ConfirmPurpose::RemoveApp
            | ConfirmPurpose::RemoveAppWithJobs { .. }
            | ConfirmPurpose::NewVersion(_)
            | ConfirmPurpose::QuitToUpdate(_)
            | ConfirmPurpose::InstallDownloaded(_) => None,
        }
    }
}

/// The size of `items` of the trash together, when the trash knows the size of every one (a
/// trashed folder's is often not known); `None` otherwise.
pub fn total_size<'a>(items: impl IntoIterator<Item = &'a TrashItem>) -> Option<u64> {
    items
        .into_iter()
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
    /// The title and the lines in every language, which [`Failures::reword`] shows in the
    /// language of the moment; `None` for words made in one language only, which stay.
    pub spoken: Option<Spoken<(String, Vec<String>)>>,
}

impl Failures {
    /// The window with the title and the lines `words` makes, in each language, and `retry`.
    pub fn said(retry: Option<Retry>, words: impl Fn() -> (String, Vec<String>)) -> Failures {
        let spoken = Spoken::new(words);
        let (title, lines) = spoken.now().clone();
        Failures {
            title,
            lines,
            retry,
            spoken: Some(spoken),
        }
    }

    /// Its words in the language of the moment (I18N-01).
    pub fn reword(&mut self) {
        if let Some(spoken) = &self.spoken {
            (self.title, self.lines) = spoken.now().clone();
        }
    }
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

    /// A confirmation and a list of failed items keep their words in every language: after a
    /// change of the language they say the same in the new one, and what was chosen stays.
    #[test]
    fn a_confirmation_and_a_list_of_failures_say_their_words_again() {
        use crate::i18n::{Lang, Localizer, speaking};

        let english = Localizer::new(Lang::En);
        let mut confirm = Confirm::quit(2, Some(Os::Windows));
        confirm.checked = true;
        let korean = confirm.clone();
        assert_eq!(confirm.title, words::quit_title());
        speaking(Lang::En, || confirm.reword());
        assert_eq!(confirm.title, english.text("quit-title", &[]));
        assert_eq!(confirm.ok, english.text("quit-button", &[]));
        assert!(!confirm.alt.is_empty() && confirm.alt != korean.alt);
        assert!(confirm.message.contains('2') && confirm.message != korean.message);
        assert!(confirm.checked, "the checkbox stays");
        assert_eq!(confirm.purpose, korean.purpose);
        confirm.reword();
        assert_eq!(confirm, korean);
        // The items of a delete are named as each language quotes a name.
        let mut delete = Confirm::delete_permanently(vec![path("a.txt")], DeleteWhy::Asked);
        let detail = delete.detail.clone();
        speaking(Lang::En, || delete.reword());
        assert!(delete.detail.contains("a.txt") && delete.detail != detail);
        assert_eq!(delete.ok, english.text("delete-permanently-button", &[]));

        let mut failures = Failures::said(None, || {
            let title = words::failures_title().to_owned();
            let line = format!("a.txt: {}", words::error_kind(ErrorKind::NotFound));
            (title, vec![line])
        });
        assert_eq!(failures.title, words::failures_title());
        speaking(Lang::En, || failures.reword());
        assert_eq!(failures.title, english.text("job-failures-title", &[]));
        assert_eq!(
            failures.lines,
            [format!("a.txt: {}", english.text("error-not-found", &[]))]
        );
        // Words made in one language only stay as they are.
        let mut plain = Failures {
            spoken: None,
            ..failures.clone()
        };
        plain.reword();
        assert_eq!(plain.lines, failures.lines);
    }

    #[test]
    fn a_refused_name_warns_until_it_changes() {
        let mut dialog = NameDialog::rename(path("a.txt"), false, 0).expect("a name");
        dialog.text = "b.txt".to_owned();
        dialog.refuse(ErrorKind::AlreadyExists);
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
            ErrorKind::AlreadyExists,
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
            by: rf_jobs::CopiedBy::Copy,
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
