//! What the window asks of the job engine and what it makes of the engine's news: the file
//! commands, the dialogs over the main window, the job panel, the toasts, the trash check and
//! the app's end. A child of [`state`](super), so these methods see the fields of
//! [`AppState`].
//!
//! XFER-09: a copy or a move runs under the error policy of 보기 ▸ 설정
//! ([`AppState::on_error`]): by default it carries on past an item that fails and its end
//! lists the failed items, whose window offers 다시 시도 ([`AppState::failures_retried`]: a new
//! job of the failed items alone, once for each job); with 파일마다 묻기 the job asks about each
//! failed item ([`AppState::error_answered`]). A job that was stopped (중단) says so in its
//! notice and at the head of its failed items, with how many items it never came to, and
//! offers no retry: the failed items are not all it left undone ([`retry_of`]).

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::slice;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rf_core::{EntryKind, ErrorKind, Missing, Os, VPath};
use rf_jobs::{
    CopiedBy, DeleteMethod, DeleteSpec, ErrorPolicy, FailureReason, ItemFailure, JobEvent,
    JobReport, JobSpec, LanePolicy, MovedItem, Outcome, Stage, TransferMode, TransferOptions,
    TransferSpec, UndoRecord,
};
use rf_vfs::{NameFolding, fold_name};

use super::compose::renamed_items;
use super::follow::now_of;
use super::stickers::ToTurn;
use super::wearing::ask_originals;
use super::{
    AppState, Effect, MOVE_TOAST_TIME, RIGHT, ToAll, ToOriginals, ToastAction, UpdateWork,
};
use crate::dialogs::{
    Confirm, ConfirmPurpose, ConflictChoice, ConflictQuestion, DeleteWhy, ErrorChoice,
    ErrorQuestion, Failures, Modal, NameCheck, NameDialog, NamePurpose, PasswordFor,
    PreflightQuestion, Recovery, Retry,
};
use crate::jobs::{Ended, JobEffect, JobRow, Started};
use crate::loader::LoadRequest;
use crate::pane::{Pane, Row, Tab};
use crate::pick::moving;
use crate::resolver::{Asked, Question, SKIP_ERROR};
use crate::settings::{OnError, TransferSettings};
use crate::words::{self, Blocked, JobWork};

impl AppState {
    /// Copies or moves the items of pane `side` (the selected rows, or the cursor's row) into
    /// the folder `dest`, with `options`, at once: for a target already known, without the
    /// destination picker. Nothing for a pane with no item to act on.
    pub fn transfer(
        &mut self,
        side: usize,
        mode: TransferMode,
        dest: &VPath,
        options: TransferOptions,
    ) -> Vec<Effect> {
        let sources = self.targets(side);
        if sources.is_empty() {
            return Vec::new();
        }
        let sources = moving(mode, &sources, dest);
        match TransferSpec::into_dir(mode, &sources, dest, options) {
            Ok(spec) => vec![submit(JobSpec::Transfer(spec), Some(side))],
            Err(error) => vec![Effect::Notice(words::cannot_transfer(error.kind()))],
        }
    }

    /// What a copy or a move does about an item that fails (보기 ▸ 설정, XFER-09).
    pub fn on_error(&self) -> OnError {
        self.transfers.0
    }

    /// Sets what a copy or a move does about an item that fails. The jobs submitted from now on
    /// follow it; one that runs keeps the policy it was submitted with.
    pub fn set_on_error(&mut self, on_error: OnError) {
        self.transfers.0 = on_error;
    }

    /// The error policy the transfers this window submits run under ([`AppState::on_error`]).
    pub(super) fn error_policy(&self) -> ErrorPolicy {
        self.transfers.0.policy()
    }

    /// What 보기 ▸ 설정 ▸ 복사와 이동 says of what is checked and which jobs run at the same time.
    pub fn transfer_settings(&self) -> TransferSettings {
        self.transfers.1
    }

    /// Takes them as they were kept, or as another window changed them.
    pub fn set_transfer_settings(&mut self, settings: TransferSettings) {
        self.transfers.1 = settings;
    }

    /// The user changed them. The transfers submitted from now on are checked as they say; the jobs
    /// that are there already follow the order.
    pub fn change_transfer_settings(&mut self, settings: TransferSettings) -> Vec<Effect> {
        self.transfers.1 = settings;
        vec![Effect::Job(JobEffect::Schedule(settings.scheduling))]
    }

    /// How the transfers of `mode` that this window submits are done, as 보기 ▸ 설정 says.
    pub(super) fn transfer_options(&self, mode: TransferMode) -> TransferOptions {
        TransferOptions {
            errors: self.error_policy(),
            verify: self.transfers.1.verify(mode),
            compose: self.transfers.1.compose_names,
            ..TransferOptions::default()
        }
    }

    /// The window over the main window, if one shows.
    pub fn modal(&self) -> Option<&Modal> {
        self.modal.as_ref()
    }

    /// The rows of the job panel.
    pub fn job_rows(&self) -> Vec<JobRow> {
        self.jobs.rows()
    }

    /// The number of jobs that have not ended.
    pub fn active_jobs(&self) -> usize {
        self.jobs.active()
    }

    /// Whether a job is at work now ([`JobRows::at_work`](crate::jobs::JobRows::at_work)).
    pub fn jobs_at_work(&self) -> bool {
        self.jobs.at_work()
    }

    /// Takes the speed samples of the running jobs that are due at `now`, for the graphs of
    /// their rows ([`crate::jobs::SpeedSamples`]); the window calls it about every second while
    /// jobs are under way. `true` if a graph has a new sample to show.
    pub fn sample_speeds(&mut self, now: Instant) -> bool {
        self.jobs.sample_speeds(now)
    }

    /// Whether Undo has something to do now ([`AppState::to_undo`]).
    pub fn can_undo(&self) -> bool {
        self.to_undo().is_some()
    }

    /// Whether the undo of a job can start now: there is one to undo, and no undo or redo is under
    /// way (one runs at a time).
    pub(super) fn can_undo_job(&self) -> bool {
        self.history.top.is_some() && !self.jobs.undo_running()
    }

    /// Whether Redo has something to do now ([`AppState::to_redo`]).
    pub fn can_redo(&self) -> bool {
        self.to_redo().is_some()
    }

    /// Whether the redo of a job can start now.
    pub(super) fn can_redo_job(&self) -> bool {
        self.history.can_redo && !self.jobs.undo_running()
    }

    /// Whether the app is ending.
    pub fn quitting(&self) -> bool {
        self.quitting
    }

    /// Follows the job the engine started for an [`Effect::Job`]. A move a drop submitted is
    /// noted under its job, for the toast of its end (DND-07), as is one that clears the trash.
    pub fn track(&mut self, started: Started) {
        self.trash_job_started(&started);
        if let Some(spec) = started.spec.as_deref().filter(|_| !started.via_history)
            && let Some(at) = self
                .drag_submits
                .iter()
                .position(|(submitted, _)| submitted == spec)
        {
            let (_, count) = self.drag_submits.remove(at);
            self.dragged_moves.insert(started.id, count);
        }
        let marks = self
            .panes
            .iter()
            .flat_map(Pane::tabs)
            .map(|tab| (tab.id(), tab.selection_epoch()))
            .collect();
        self.selections_at_submit.insert(started.id, marks);
        self.jobs.track(started);
    }

    /// Takes the lanes the engine runs the jobs in ([`Jobs::lanes`](crate::jobs::Jobs::lanes)),
    /// which tell which queued jobs wait behind a paused one.
    pub fn set_lanes(&mut self, lanes: Arc<dyn LanePolicy>) {
        self.jobs.set_lanes(lanes);
    }

    /// Takes an event of the job engine: the job panel follows it, a job that ended is told of
    /// (a toast, its new item selected, the items the trash refused offered for a permanent
    /// delete), and the jobs the last run left unfinished are offered again.
    pub fn job_event(&mut self, event: JobEvent) -> Vec<Effect> {
        match event {
            JobEvent::Recovered { jobs, .. } => {
                if !jobs.is_empty() && !self.quitting {
                    self.open(Modal::Recovery(Recovery { jobs }));
                }
                Vec::new()
            }
            JobEvent::JournalError { .. } => {
                if self.journal_error_told || self.quitting {
                    return Vec::new();
                }
                self.journal_error_told = true;
                vec![Effect::Notice(words::journal_error().to_owned())]
            }
            event => {
                let queue_news = matches!(event, JobEvent::Queue { .. });
                let ended = self.jobs.apply(event);
                if queue_news {
                    self.follow_moved_job();
                }
                match ended {
                    Some(ended) => self.finished(ended),
                    None => Vec::new(),
                }
            }
        }
    }

    /// Takes a question of a job: it shows once the windows before it have closed. While the
    /// app ends, it is left unanswered, for the release that follows the engine's shutdown.
    pub fn question(&mut self, question: Question) -> Vec<Effect> {
        // While the app removes itself, a question that comes before the engine ends is kept
        // aside with the windows that were open ([`AppState::removal_stopped`]); so is one that
        // comes while the installer of a new version starts ([`AppState::install_failed`]).
        if self.quitting && !self.removing && !self.installing {
            return Vec::new();
        }
        let Question { id, job, asked } = question;
        let modal = match asked {
            Asked::Conflict(conflict) => Modal::Conflict(ConflictQuestion {
                id,
                job,
                conflict,
                items_left: self.jobs.items_left(job),
                work: self.jobs.work(job).unwrap_or(JobWork::Other),
            }),
            Asked::Error(failure) => Modal::Error(ErrorQuestion {
                id,
                job,
                failure,
                items_left: self.jobs.items_left(job),
                work: self.jobs.work(job).unwrap_or(JobWork::Other),
            }),
            Asked::Preflight(issues) => Modal::Preflight(PreflightQuestion { id, job, issues }),
            Asked::Password(ask) => {
                let asks = match self.jobs.work(job) {
                    Some(JobWork::Convert) => PasswordFor::Document(id),
                    _ => PasswordFor::Job(id),
                };
                Modal::Password(self.password_dialog(ask.archive, asks, ask.wrong))
            }
        };
        if self.removing {
            self.removal_stash.push(modal);
            return Vec::new();
        }
        // Kept, not lost, while the installer of a new version starts: it shows should the
        // installer not start.
        if self.installing {
            self.install_stash.push(modal);
            return Vec::new();
        }
        self.open(modal);
        // Behind the tray icon, nobody would see it: the window comes back to ask.
        self.follow_background()
    }

    /// The name in the name window changed to `text`.
    pub fn name_edited(&mut self, text: &str) {
        if let Some(Modal::Name(dialog)) = &mut self.modal {
            text.clone_into(&mut dialog.text);
        }
    }

    /// The name window was confirmed with `text`: its job is submitted and it closes. A name
    /// that cannot be used keeps it open with its warning, and so does a rename to a name
    /// another item of the list has ([`AppState::refuse_taken`]); the name the item has
    /// already closes it with nothing to do. A rename the job finds taken all the same asks
    /// again with the name typed ([`RenameWalk`]). The destination picker under a window for
    /// its 새 폴더 shows again, and waits for the folder.
    pub fn name_confirmed(&mut self, text: &str) -> Vec<Effect> {
        let Some(Modal::Name(dialog)) = &mut self.modal else {
            return Vec::new();
        };
        text.clone_into(&mut dialog.text);
        if dialog.is_label() {
            return self.label_confirmed();
        }
        let for_picker = matches!(dialog.purpose, NamePurpose::PickFolder { .. });
        if self.refuse_taken() {
            return Vec::new();
        }
        let Some(Modal::Name(dialog)) = &self.modal else {
            return Vec::new();
        };
        match (dialog.check(), dialog.job()) {
            (_, Ok(Some((spec, origin)))) => {
                self.close();
                self.rename_walk = self.walk_of(&spec, origin, None);
                if for_picker
                    && let JobSpec::Create { parent, name, .. } = &spec
                    && let Some(Modal::Pick(picker)) = &mut self.modal
                {
                    picker.making = Some((parent.clone(), name.clone()));
                }
                vec![submit(spec, origin)]
            }
            (NameCheck::Unchanged, _) => {
                self.close();
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// The name window was confirmed with a name that the state keeps ([`NameDialog::is_label`]): no
    /// job renames anything. One that no collection can have keeps the window open with its warning.
    fn label_confirmed(&mut self) -> Vec<Effect> {
        let Some(Modal::Name(dialog)) = &mut self.modal else {
            return Vec::new();
        };
        match dialog.check() {
            NameCheck::Ready => {}
            NameCheck::Unchanged => {
                self.close();
                return Vec::new();
            }
            NameCheck::Empty | NameCheck::Invalid(_) => return Vec::new(),
        }
        let name = dialog.text.clone();
        let can_be = match &dialog.purpose {
            NamePurpose::NewCollection { .. } => self.collections.check_new(&name),
            NamePurpose::Collection { name: from } => self.collections.check_rename(from, &name),
            NamePurpose::Preset => return self.preset_named(&name),
            _ => Ok(()),
        };
        if let Err(why) = can_be {
            dialog.refuse_collection(why);
            return Vec::new();
        }
        let purpose = dialog.purpose.clone();
        self.close();
        match purpose {
            // The list may have changed since the window opened.
            NamePurpose::Favorite { index, folder } => {
                let there = self.favorite_at(index, &folder);
                there.map_or_else(Vec::new, |index| self.favorite_rename(index, &name))
            }
            NamePurpose::NewCollection { items } => self.collection_made(&name, items),
            NamePurpose::Collection { name: from } => self.collection_renamed(&from, &name),
            NamePurpose::Tag { name: from } => self.tag_renamed(from, &name),
            NamePurpose::NewFolder { .. }
            | NamePurpose::NewFile { .. }
            | NamePurpose::Rename { .. }
            | NamePurpose::PickFolder { .. }
            | NamePurpose::Preset => Vec::new(),
        }
    }

    /// Tab (`backward`: Shift+Tab) in the name window, which holds `text` (OPS-02). In the
    /// window of a rename, the name is applied as Enter applies it, and the rename of the item
    /// after it in the list as it is ordered now (before it, with Shift+Tab) opens once that
    /// rename has landed ([`RenameWalk`]); after the last item (before the first) none opens. A
    /// name kept as it is moves on at once, unless another window (a job's question) came up as
    /// this one closed. A name that cannot be used keeps the window open with its warning, and
    /// so does a name another item of the list has ([`AppState::refuse_taken`]); a rename the
    /// job finds taken all the same (an item the list does not show) asks again with the name
    /// typed and moves on to nothing. Each rename is a job of its own, with its own undo. In any
    /// other name window Tab applies the name, as Enter does.
    pub fn name_tabbed(&mut self, text: &str, backward: bool) -> Vec<Effect> {
        let Some(Modal::Name(dialog)) = &mut self.modal else {
            return Vec::new();
        };
        text.clone_into(&mut dialog.text);
        let Some((from, side)) = dialog.renames().map(|(from, side)| (from.clone(), side)) else {
            return self.name_confirmed(text);
        };
        if self.refuse_taken() {
            return Vec::new();
        }
        let Some(Modal::Name(dialog)) = &self.modal else {
            return Vec::new();
        };
        let (check, job) = (dialog.check(), dialog.job());
        let next = self.beside(side, &from, backward);
        match (check, job) {
            (NameCheck::Unchanged, _) => {
                self.close();
                match next {
                    Some(next) if self.modal.is_none() => self.rename_named(side, &next),
                    _ => Vec::new(),
                }
            }
            (NameCheck::Ready, Ok(Some((spec, origin)))) => {
                self.close();
                self.rename_walk = self.walk_of(&spec, origin, next);
                vec![submit(spec, origin)]
            }
            _ => Vec::new(),
        }
    }

    /// The rename the name window asks for is to a name another item of its pane's list has,
    /// hidden ones too, as this system's file systems compare names (`rf_vfs::fold_name`; the
    /// item's own name in another case is no other item): the window refuses it with why and
    /// keeps the name typed, before any job. `true` when it did. Nothing is looked at on the
    /// disk: a name the list does not know of is the job's to refuse.
    fn refuse_taken(&mut self) -> bool {
        let Some(Modal::Name(dialog)) = &self.modal else {
            return false;
        };
        let Some((from, side)) = dialog.renames() else {
            return false;
        };
        if dialog.check() != NameCheck::Ready || !self.name_taken(side, from, &dialog.text) {
            return false;
        }
        if let Some(Modal::Name(dialog)) = &mut self.modal {
            dialog.refuse(ErrorKind::AlreadyExists);
        }
        true
    }

    /// Whether an item of pane `side` other than `item`, in the same folder, has the name
    /// `name`, as the file systems of this system compare names.
    fn name_taken(&self, side: usize, item: &VPath, name: &str) -> bool {
        let tab = self.tab(side);
        let Some(own) = tab.name_of(item) else {
            return false;
        };
        let folder = Path::new(&own).parent();
        let folding = NameFolding::of(Os::CURRENT);
        let wanted = fold_name(OsStr::new(name), folding);
        tab.all()
            .iter()
            .filter(|entry| entry.name != own)
            .map(|entry| Path::new(&entry.name))
            .filter(|row| row.parent() == folder)
            .filter_map(Path::file_name)
            .any(|name| fold_name(name, folding) == wanted)
    }

    /// The walk of the rename `spec`, asked for in pane `origin`, which opens the rename of
    /// `next` once it has landed, or asks again with the name typed when the name is taken;
    /// `None` for a job that is no rename.
    fn walk_of(
        &self,
        spec: &JobSpec,
        origin: Option<usize>,
        next: Option<OsString>,
    ) -> Option<RenameWalk> {
        let side = origin.filter(|_| matches!(spec, JobSpec::Rename { .. }))?;
        let tab = self.tab(side);
        Some(RenameWalk {
            spec: spec.clone(),
            side,
            tab: tab.id(),
            folder: tab.location().clone(),
            next,
        })
    }

    /// The name of the item beside `item` in pane `side`, after it in the order of its rows (or
    /// before it, `backward`); `None` at that end, or when the pane no longer shows it. The rows below
    /// `item` itself, in a list of many folders, are passed over: they have other places once it has
    /// another name.
    fn beside(&self, side: usize, item: &VPath, backward: bool) -> Option<OsString> {
        let tab = self.tab(side);
        let name = tab.name_of(item)?;
        let rows = tab.visible();
        let at = rows.iter().position(|entry| entry.name == name)?;
        let stays = |entry: &&Row| {
            !tab.path_of(entry)
                .is_some_and(|path| path.starts_with(item))
        };
        let other = if backward {
            rows[..at].iter().rev().find(stays)
        } else {
            rows[at + 1..].iter().find(stays)
        };
        other.map(|entry| entry.name.clone())
    }

    /// The name window of the rename of the item called `name` in pane `side`, which becomes
    /// the selection, as F2 on it would open it; nothing when the pane no longer shows it.
    fn rename_named(&mut self, side: usize, name: &OsStr) -> Vec<Effect> {
        let tab = self.tab_mut(side);
        let Some(entry) = tab.visible().iter().find(|entry| entry.name == name) else {
            return Vec::new();
        };
        let is_dir = entry.kind == EntryKind::Dir;
        let Some(path) = tab.path_of(entry) else {
            return Vec::new();
        };
        let effects = tab
            .select_names(&[name.to_os_string()])
            .map(|row| Effect::ScrollTo { side, row })
            .into_iter()
            .collect();
        if let Some(dialog) = NameDialog::rename(path, is_dir, side) {
            self.open(Modal::Name(dialog));
        }
        effects
    }

    /// The rename of `walk` (if one waited for this job), which the name window applied, ended
    /// as `report` tells, while its pane still shows the same tab at the same folder and nothing
    /// is over the main window; what it asks for goes to `effects`. Renamed: the rename of the
    /// item it noted beside it opens, found by its name (the rows may have changed meanwhile:
    /// the watch, a sort). The name was taken (an item the list does not show, or one made
    /// since): the rename of the same item opens again with the name typed and why, which is
    /// then all that tells of the failure (`true`).
    fn walk_on(
        &mut self,
        walk: Option<&RenameWalk>,
        report: &JobReport,
        effects: &mut Vec<Effect>,
    ) -> bool {
        let Some(walk) = walk else {
            return false;
        };
        let tab = self.tab(walk.side);
        let here = self.modal.is_none()
            && !self.quitting
            && tab.id() == walk.tab
            && *tab.location() == walk.folder;
        if !here {
            return false;
        }
        if report.outcome == Outcome::Completed {
            if let Some(next) = &walk.next {
                effects.extend(self.rename_named(walk.side, next));
            }
            return false;
        }
        let taken = report
            .failures
            .iter()
            .any(|failure| failure.kind == ErrorKind::AlreadyExists);
        let JobSpec::Rename { from, to } = &walk.spec else {
            return false;
        };
        if !taken {
            return false;
        }
        let typed = to
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        effects.extend(self.rename_again(walk.side, from, &typed));
        matches!(&self.modal, Some(Modal::Name(dialog)) if dialog.refused.is_some())
    }

    /// The rename of `item` in pane `side` opens again with `typed`, a name the job found
    /// taken, and why; the item becomes the selection. Nothing when the pane no longer shows it.
    fn rename_again(&mut self, side: usize, item: &VPath, typed: &str) -> Vec<Effect> {
        let tab = self.tab_mut(side);
        let Some(name) = tab.name_of(item) else {
            return Vec::new();
        };
        let Some(entry) = tab.visible().iter().find(|entry| entry.name == name) else {
            return Vec::new();
        };
        let is_dir = entry.kind == EntryKind::Dir;
        let effects = tab
            .select_names(slice::from_ref(&name))
            .map(|row| Effect::ScrollTo { side, row })
            .into_iter()
            .collect();
        let why = ErrorKind::AlreadyExists;
        if let Some(dialog) = NameDialog::rename_again(item.clone(), is_dir, side, typed, why) {
            self.open(Modal::Name(dialog));
        }
        effects
    }

    /// The window that shows was closed without its main button (Esc, Cancel, the close
    /// button): a job question is answered with its cancelling choice, which stops the job;
    /// the question about an item that failed with the skip of that item, after which the job
    /// goes on (XFER-09); one for a password with none, after which the job leaves out what is
    /// locked. Without the password of a locked list, its panes go back (module `archive`), and an
    /// unpack goes on with the other archives.
    pub fn dialog_cancelled(&mut self) -> Vec<Effect> {
        let effects = match &self.modal {
            Some(Modal::Password(dialog)) => match dialog.asks.clone() {
                PasswordFor::Job(id) | PasswordFor::Document(id) => {
                    AppState::job_password_refused(id)
                }
                PasswordFor::List(path) => self.password_refused(&path),
                PasswordFor::Unpack { path, asked } => self.unpack_others(&path, asked),
            },
            Some(Modal::Conflict(question)) => vec![Effect::Job(JobEffect::AnswerConflict(
                question.id,
                rf_jobs::ConflictAnswer::once(rf_jobs::ConflictAction::Cancel),
            ))],
            Some(Modal::Error(question)) => {
                vec![Effect::Job(JobEffect::AnswerError(question.id, SKIP_ERROR))]
            }
            Some(Modal::Preflight(question)) => vec![Effect::Job(JobEffect::AnswerPreflight(
                question.id,
                rf_jobs::PreflightAnswer::Cancel,
            ))],
            Some(Modal::Ai(_)) => self.ai_closing(),
            _ => Vec::new(),
        };
        self.close();
        effects
    }

    /// The confirmation that shows was accepted: its job is submitted, or the app ends. The
    /// delete of the copies an undo could not trash looks at each copy and its original once
    /// more itself before it deletes it.
    pub fn confirm_accepted(&mut self) -> Vec<Effect> {
        let Some(Modal::Confirm(confirm)) = &self.modal else {
            return Vec::new();
        };
        match &confirm.purpose {
            ConfirmPurpose::Quit => self.begin_quit(),
            ConfirmPurpose::DeleteCopies { spec, record } => {
                let (spec, record) = (spec.clone(), UndoRecord::clone(record));
                self.close();
                self.copies_confirmed(spec, record)
            }
            ConfirmPurpose::DeletePermanently(_) | ConfirmPurpose::DeleteFromTrash(_) => {
                let spec = confirm.job();
                self.close();
                spec.map(|spec| submit(spec, None)).into_iter().collect()
            }
            ConfirmPurpose::EmptyTrash(_) => {
                let spec = confirm.job();
                self.close();
                let submitted = spec.map(|spec| self.empty_confirmed(spec));
                submitted.into_iter().collect()
            }
            ConfirmPurpose::ComposeNames { side, .. } => {
                let (side, spec) = (*side, confirm.job());
                self.close();
                let submitted = spec.map(|spec| submit(spec, Some(side)));
                submitted.into_iter().collect()
            }
            // The retry is used up now that its question was answered yes, once for its job.
            ConfirmPurpose::RetryDeleteFromTrash { job, .. }
            | ConfirmPurpose::RetryDeleteForGood { job, .. } => {
                let (job, spec) = (*job, confirm.job());
                self.close();
                if !self.retried_jobs.insert(job) {
                    return Vec::new();
                }
                spec.map(|spec| submit(spec, None)).into_iter().collect()
            }
            ConfirmPurpose::ApplyViewBelow { folder, view } => {
                let (folder, view) = (folder.clone(), view.clone());
                self.close();
                self.apply_view_below(&folder, view)
            }
            ConfirmPurpose::OpenProgram(file) => {
                let file = file.clone();
                self.close();
                AppState::copy_out(file)
            }
            ConfirmPurpose::RemoveCollection(name) => {
                let name = name.clone();
                self.close();
                self.remove_collection(&name)
            }
            ConfirmPurpose::MergeTags { from, to } => {
                let (from, to) = (from.clone(), to.clone());
                self.close();
                self.change_everywhere(ToAll::Rename { from, to })
            }
            ConfirmPurpose::TakeOffEverywhere(what) => {
                let what = what.clone();
                self.close();
                self.change_everywhere(ToAll::TakeOff(what))
            }
            ConfirmPurpose::RemoveApp => {
                let backup = confirm.checked;
                self.removal_confirmed(backup)
            }
            ConfirmPurpose::RemoveAppWithJobs { backup } => {
                let backup = *backup;
                self.begin_removal(backup)
            }
            // 내려받기 페이지.
            ConfirmPurpose::NewVersion(new) => {
                let page = new.release.page.clone();
                self.close();
                vec![Effect::Update(UpdateWork::OpenPage(page))]
            }
            ConfirmPurpose::QuitToUpdate(step) => {
                let step = step.clone();
                self.close();
                self.update_step(step)
            }
            ConfirmPurpose::InstallDownloaded(file) => {
                let file = file.clone();
                self.close();
                self.install_downloaded_accepted(file)
            }
        }
    }

    /// The conflict window was answered with `choice`, for the remaining conflicts of the job
    /// too when `apply_all`. An overwrite that is not offered does nothing.
    pub fn conflict_answered(&mut self, choice: ConflictChoice, apply_all: bool) -> Vec<Effect> {
        let Some(Modal::Conflict(question)) = &self.modal else {
            return Vec::new();
        };
        let Some(answer) = question.answer(choice, apply_all) else {
            return Vec::new();
        };
        let id = question.id;
        self.close();
        vec![Effect::Job(JobEffect::AnswerConflict(id, answer))]
    }

    /// The error window was answered with `choice`, for the later failures of the job too when
    /// `apply_all` (남은 오류에도 같은 선택). A retry of every later failure is not offered, and
    /// does nothing.
    pub fn error_answered(&mut self, choice: ErrorChoice, apply_all: bool) -> Vec<Effect> {
        let Some(Modal::Error(question)) = &self.modal else {
            return Vec::new();
        };
        let Some(answer) = ErrorQuestion::answer(choice, apply_all) else {
            return Vec::new();
        };
        let id = question.id;
        self.close();
        vec![Effect::Job(JobEffect::AnswerError(id, answer))]
    }

    /// 다시 시도 of the window of failed items (XFER-09): the job of the failed items alone is
    /// submitted ([`Retry`]), the window closes, and the job they come from offers them no
    /// second time (its retry tells of its own failures). A delete from the trash and a delete
    /// for good ask first ([`Confirm::retry_delete_from_trash`],
    /// [`Confirm::retry_delete_for_good`]), and their retry is used up only when that question
    /// is answered yes: a cancel keeps it. A send to the trash goes at once, as a job of its
    /// own with an undo record of its own. Nothing for a window without the button.
    pub fn failures_retried(&mut self) -> Vec<Effect> {
        let Some(Modal::Failures(failures)) = &self.modal else {
            return Vec::new();
        };
        let Some(Retry { job, spec }) = failures.retry.clone() else {
            return Vec::new();
        };
        self.close();
        // Once for each job, whichever window of it the press came from.
        if self.retried_jobs.contains(&job) {
            return Vec::new();
        }
        // What deletes for good is asked about again, the items named: it cannot be undone. A
        // trash can, and goes at once.
        match spec {
            JobSpec::DeleteFromTrash { items } => {
                self.open(Modal::Confirm(Confirm::retry_delete_from_trash(job, items)));
                Vec::new()
            }
            JobSpec::Delete(delete) if delete.method == DeleteMethod::Permanent => {
                self.open(Modal::Confirm(Confirm::retry_delete_for_good(job, delete)));
                Vec::new()
            }
            spec => {
                self.retried_jobs.insert(job);
                vec![submit(spec, None)]
            }
        }
    }

    /// The pre-flight window was answered with button `choice`
    /// ([`PreflightQuestion::answer`]).
    pub fn preflight_answered(&mut self, choice: i32) -> Vec<Effect> {
        let Some(Modal::Preflight(question)) = &self.modal else {
            return Vec::new();
        };
        let id = question.id;
        self.close();
        vec![Effect::Job(JobEffect::AnswerPreflight(
            id,
            PreflightQuestion::answer(choice),
        ))]
    }

    /// Recovered job `index` of the recovery window is run again (`run_again`) or dropped. The
    /// window closes with its last job. One that needs a password again asks for it first
    /// ([`AppState::pack_again`]).
    pub fn recovery_chosen(&mut self, index: usize, run_again: bool) -> Vec<Effect> {
        let Some(Modal::Recovery(recovery)) = &mut self.modal else {
            return Vec::new();
        };
        let Some(job) = recovery.jobs.get(index) else {
            return Vec::new();
        };
        if run_again && !job.spec.can_run_again() {
            return self.pack_again(index);
        }
        let job = recovery.jobs.remove(index);
        if recovery.jobs.is_empty() {
            self.close();
        }
        let effect = if run_again {
            JobEffect::Resubmit {
                id: job.id,
                spec: job.spec,
            }
        } else {
            JobEffect::Dismiss(job.id)
        };
        vec![Effect::Job(effect)]
    }

    /// The pause (`0`), resume (`1`) or cancel (`2`) button of row `row` of the job panel.
    pub fn job_control(&mut self, row: usize, button: i32) -> Vec<Effect> {
        let Some(id) = self.jobs.row_id(row) else {
            return Vec::new();
        };
        let effect = match button {
            0 => JobEffect::Pause(id),
            1 => JobEffect::Resume(id),
            _ => JobEffect::Cancel(id),
        };
        vec![Effect::Job(effect)]
    }

    /// 위로 (`up`) or 아래로 of row `row` of the job panel (XFER-01): the job, which waits in the
    /// queue, goes one place earlier or later in it, past the job that waits above or below
    /// (`JobEngine::move_to`). Nothing for a job a worker has taken up (it runs, is paused in
    /// mid-run or asks, and has left the queue; one that ended has no row at all), and nothing
    /// for the first one going up or the last one going down.
    ///
    /// The place is the job's own among the rows that wait, one up or one down
    /// ([`JobRows::move_target`](crate::jobs::JobRows::move_target)): the queue as the engine
    /// last told it, less the jobs a worker is known to have taken up since, so the move is
    /// one place also just after a worker took a job. Only a click that comes before any news
    /// of that (the worker took the job, and the window has heard nothing yet) can be a place
    /// off, either way: the engine puts the job at that place of the queue as it is then, or
    /// leaves alone a job that waits no more. It never touches a job that runs.
    pub fn job_move(&mut self, row: usize, up: bool) -> Vec<Effect> {
        match self.jobs.move_target(row, up) {
            Some((id, position)) => vec![Effect::Job(JobEffect::MoveTo { id, position })],
            None => Vec::new(),
        }
    }

    /// The button of the toast `token` was clicked. An undo starts only while the toast's job
    /// is the next one the history undoes; otherwise a notice says why not, so that the button
    /// never undoes another job.
    pub fn toast_clicked(&mut self, token: u64) -> Vec<Effect> {
        let Some((shown, _)) = &self.toast else {
            return Vec::new();
        };
        if *shown != token || self.modal.is_some() || self.quitting {
            return Vec::new();
        }
        let Some((_, action)) = self.toast.take() else {
            return Vec::new();
        };
        match action {
            // The window hides the button when it would not undo; a click that came first is
            // told why.
            ToastAction::Undo(_) if self.jobs.undo_running() => {
                vec![Effect::Notice(words::undo_busy().to_owned())]
            }
            ToastAction::Undo(record) if self.history.top.as_ref() != Some(&record) => {
                vec![Effect::Notice(words::undo_order().to_owned())]
            }
            ToastAction::Undo(_) => vec![Effect::Job(JobEffect::Undo)],
            ToastAction::Details(mut failures) => {
                // Its failed items may have been tried again from 최근 완료 since the toast
                // showed: they are not offered a second time.
                let retried = |retry: &Retry| self.retried_jobs.contains(&retry.job);
                if failures.retry.as_ref().is_some_and(retried) {
                    failures.retry = None;
                }
                self.open(Modal::Failures(failures));
                Vec::new()
            }
            ToastAction::RestoreElsewhere(items) => self.restore_elsewhere_items(items),
            ToastAction::Step(step) if self.to_undo() == Some(ToTurn::Collection(step)) => {
                self.turn_step(false)
            }
            ToastAction::Stickers(stamp) if self.undoes_stickers(stamp) => {
                self.turn_stickers(false, stamp)
            }
            ToastAction::Step(_) | ToastAction::Stickers(_) => {
                vec![Effect::Notice(words::undo_order().to_owned())]
            }
            ToastAction::OpenDisks(disks) => self.open_disks(&disks),
        }
    }

    /// Whether the button of the toast on screen still does what it says. The window hides it
    /// once it does not: an undo whose job is no longer the next one to undo, or while an undo
    /// or a redo runs; and any button once the history has moved on from the toast (an undo
    /// from the keyboard drops the toast's action).
    pub fn toast_button_live(&self) -> bool {
        match &self.toast {
            None => false,
            Some((_, ToastAction::Undo(record))) => {
                !self.jobs.undo_running() && self.history.top.as_ref() == Some(record)
            }
            Some((_, ToastAction::Step(step))) => self.to_undo() == Some(ToTurn::Collection(*step)),
            Some((_, ToastAction::Stickers(stamp))) => self.undoes_stickers(*stamp),
            Some((_, ToastAction::OpenDisks(disks))) => self.has_one_of(disks),
            Some((_, ToastAction::Details(_) | ToastAction::RestoreElsewhere(_))) => true,
        }
    }

    /// The toast or notice `token` closed (its close button, its time ran out, or another took
    /// its place).
    pub fn toast_closed(&mut self, token: u64) {
        if self
            .toast
            .as_ref()
            .is_some_and(|(shown, _)| *shown == token)
        {
            self.toast = None;
        }
        self.copies_note_closed(token);
        self.update_note_closed(token);
    }

    /// The window's close button: with jobs under way, a confirmation first (over any window
    /// that shows, which comes back if the user stays), which may offer to go on behind the
    /// tray icon (module `tray`); without, the app ends. A resident app's window hides behind
    /// that icon instead, with or without jobs (WINX-04).
    pub fn request_close(&mut self) -> Vec<Effect> {
        if self.closes_to_tray() {
            return self.wait_in_tray();
        }
        self.ask_to_end(true)
    }

    /// [`AppState::request_close`], with the tray offered only where `tray_allowed`: only the
    /// last window open hides behind it (LAY-07).
    pub(super) fn ask_to_end(&mut self, tray_allowed: bool) -> Vec<Effect> {
        if self.quitting {
            return Vec::new();
        }
        let running = self.jobs.active();
        if running == 0 {
            return self.begin_quit();
        }
        if let Some(Modal::Confirm(confirm)) = &self.modal
            && confirm.purpose == ConfirmPurpose::Quit
        {
            return Vec::new();
        }
        // The jobs may go on behind the tray icon, where it is offered and nothing else waits
        // for the user.
        let tray = self.tray_offer().filter(|_| tray_allowed);
        if let Some(shown) = self.modal.take() {
            self.later.push_front(shown);
        }
        self.modal = Some(Modal::Confirm(Confirm::quit(running, tray)));
        Vec::new()
    }

    /// The app ends: every window closes, no new one opens, and the questions still open stay
    /// unanswered here. [`Effect::Quit`] then shuts the engine down before it releases them
    /// (carry-m1-03 "quit order").
    pub fn begin_quit(&mut self) -> Vec<Effect> {
        if self.quitting {
            return Vec::new();
        }
        self.close_for_end();
        vec![Effect::Quit]
    }

    /// Another window ends the app ([`Effect::Quit`]): this one closes for the end as well, as
    /// the window that asked did ([`AppState::begin_quit`]): it shows the closing note, and
    /// nothing opens or asks here any more, 끝내기 included. Says whether it was not closed for
    /// the end yet.
    pub fn app_ends(&mut self) -> bool {
        if self.quitting {
            return false;
        }
        self.close_for_end();
        true
    }

    /// Every window closes and nothing opens or asks any more: the app ends, or the removal of
    /// the app works ([`AppState::begin_removal`]).
    pub(super) fn close_for_end(&mut self) {
        self.quitting = true;
        self.modal = None;
        self.later.clear();
        self.behind.clear();
        self.drop_closed_picker();
        self.drop_closed_pattern();
        self.toast = None;
    }

    /// Which items of a delete are where there is a trash, as the worker found
    /// ([`Effect::CheckTrash`]): `with_trash` go to it; for `without`, a confirmation asks
    /// before they are deleted for good, which never happens without it (OPS-03).
    pub fn trash_checked(&mut self, with_trash: Vec<VPath>, without: Vec<VPath>) -> Vec<Effect> {
        if self.quitting {
            return Vec::new();
        }
        if !without.is_empty() {
            self.open(Modal::Confirm(Confirm::delete_permanently(
                without,
                DeleteWhy::NoTrash,
            )));
        }
        if with_trash.is_empty() {
            self.trash_leaves = None;
            return Vec::new();
        }
        vec![submit(
            JobSpec::Delete(DeleteSpec {
                paths: with_trash,
                method: DeleteMethod::Trash,
                errors: ErrorPolicy::Continue,
                retried: false,
            }),
            None,
        )]
    }

    /// The folders `folders` changed through a job of this window (a create, a rename, a
    /// delete, a transfer, an undo). The panes follow their folders' watches, and the tree
    /// follows a folder a pane shows through that pane's listing ([`AppState::loaded`]); the
    /// tree's other listed nodes of these folders are listed again, and a folder in the preview is
    /// counted again.
    pub fn folders_changed(&mut self, folders: &[VPath]) -> Vec<Effect> {
        let mut effects: Vec<Effect> = self.folder_preview_changed(folders).into_iter().collect();
        let mut hidden: HashSet<&VPath> = folders.iter().collect();
        for tab in self.panes.iter().flat_map(Pane::tabs) {
            if tab.lists(tab.location()) {
                hidden.remove(tab.location());
            }
        }
        if hidden.is_empty() {
            return effects;
        }
        let mut requests: Vec<LoadRequest> = Vec::new();
        for tree in &mut self.trees {
            requests.extend(tree.relist_folders(&hidden));
        }
        requests.extend(self.pick_tree.relist_folders(&hidden));
        effects.extend(requests.into_iter().map(Effect::LoadChildren));
        effects
    }

    /// The job of `report` ended, of this window or another one: what it touched below the
    /// folder of a tab that lists what is there is looked at again, and a collection is listed again
    /// when it touched its items, since no watch follows such a list; but for the collections
    /// `listed`, which have just been asked for.
    pub(super) fn items_changed(&mut self, report: &JobReport, listed: &[VPath]) -> Vec<Effect> {
        let mut tabs = self.panes.iter().flat_map(Pane::tabs);
        if self.quitting || !tabs.any(Tab::gathers) {
            return Vec::new();
        }
        let touched = touched_items(report);
        let mut effects = self.relist_touched(&touched, listed);
        let tabs = self
            .panes
            .iter_mut()
            .flat_map(|pane| pane.tabs_mut().iter_mut());
        if self.folders_rest {
            tabs.for_each(|tab| tab.note_touched(&touched));
            return Vec::new();
        }
        let rechecks = tabs.filter_map(|tab| tab.recheck(&touched));
        effects.extend(rechecks.map(Effect::Recheck));
        effects
    }

    /// Tells of the job that ended: see [`AppState::job_event`].
    pub(super) fn job_ended(&mut self, ended: Ended) -> Vec<Effect> {
        let Ended {
            work,
            origin,
            report,
            ..
        } = ended;
        // A move a drop made, and how many items it carried.
        let dragged = self.dragged_moves.remove(&report.id);
        // The folders it has renamed have their new names from here on.
        let mut effects = self.follow_renames(&report, false);
        let listed = self.collections_follow(&report, &mut effects);
        let touched = touched_folders(&report);
        effects.extend(self.folders_changed(&touched));
        effects.extend(self.items_changed(&report, &listed));
        effects.extend(self.archives_changed(&report));
        effects.extend(self.trash_changed(&report));
        // A move a paste submitted empties the clipboard once it has moved everything.
        effects.extend(self.paste_ended(&report));
        let pasted_in = self.pasted_in(&report);
        effects.extend(self.pick_made(&report));
        // Whatever it did, a cancelled job too, it may have changed the room left.
        if !self.quitting {
            effects.push(self.space_to_read(&touched));
        }
        // What the selection was when the job was submitted.
        let marks = self.selections_at_submit.remove(&report.id);
        // Before the end of a cancelled copy, which may have made some of its items.
        self.note_copies(&report);
        // The rename a Tab applied moves on to the item beside it once it has landed (OPS-02),
        // after what selects the renamed item.
        let walk = self.rename_walk.take_if(|walk| walk.spec == report.spec);
        let left = self.left_by(&report);
        if let Some(done) = self.copies_deleted(&report) {
            effects.extend(done);
            return effects;
        }
        if self.quitting || report.outcome == Outcome::Cancelled {
            return effects;
        }
        if report.outcome == Outcome::Completed
            && matches!(work, JobWork::Create | JobWork::Rename)
            && !makes_folders(&report.spec)
            && let (Some(side), Some(output)) = (origin, report.outputs.first())
        {
            effects.extend(self.select_outputs(side, slice::from_ref(output), marks.as_deref()));
        }
        effects.extend(self.select_made(work, origin, &report, marks.as_deref()));
        effects.extend(self.select_unpacked(work, origin, &report, marks.as_deref()));
        effects.extend(self.select_renamed(origin, &report, marks.as_deref()));
        let asked_again = self.walk_on(walk.as_ref(), &report, &mut effects);
        // What a paste made is selected in the pane it was asked in, as File Explorer does;
        // what it could not make (a failure) is not among its outputs.
        if matches!(
            report.outcome,
            Outcome::Completed | Outcome::CompletedWithErrors
        ) && let Some((side, mark)) = pasted_in
        {
            // Only while the selection is as it was when the paste was asked, before its read.
            effects.extend(self.select_outputs(side, &report.outputs, Some(&[mark])));
        }
        effects.extend(self.select_brought_back(work, &report, marks.as_deref()));

        // A trash job offers to delete for good what its trash refused, and so does the undo of
        // a copy, for the copies it could not trash, once their originals are found as they
        // were ([`AppState::copies_refused`]). No other undo does: an undo never deletes
        // anything for good itself (the undo contract of rf-jobs), and the refusals of an undo
        // of another record are failures like any other: of an archive or a file of another
        // kind that was made there is no original to look at.
        let copied = match &report.spec {
            JobSpec::Undo(
                record @ UndoRecord::Copied {
                    by: CopiedBy::Copy | CopiedBy::Unpack,
                    ..
                },
            ) => Some(record),
            _ => None,
        };
        let refusal = |failure: &&ItemFailure| {
            (work == JobWork::Trash || copied.is_some())
                && failure.reason == Some(FailureReason::TrashRefused)
        };
        let refused: Vec<VPath> = report
            .failures
            .iter()
            .filter(refusal)
            .filter_map(|failure| failure.source.clone())
            .collect();
        let failures: Vec<&ItemFailure> = report
            .failures
            .iter()
            .filter(|failure| !refusal(failure))
            .collect();
        if let Some(record) = copied.filter(|_| !refused.is_empty()) {
            let record = record.clone();
            effects.extend(self.copies_refused(&record, refused, &failures, &report));
            return effects;
        }
        // A move a drop made that moved everything offers its undo for a moment (DND-07); one
        // that was cut short, or copied for want of rights on the source, is told as others are.
        let moved_by_drag = dragged
            .filter(|_| report.outcome == Outcome::Completed && !report.copied_instead_of_moved);
        if asked_again {
            // The name window says why, with the name typed.
        } else if !failures.is_empty() {
            effects.push(self.failure_notice(work, &failures, &report));
        } else if work == JobWork::Trash {
            effects.extend(self.trash_toast(&report, left));
        } else if let Some(count) = moved_by_drag {
            effects.extend(self.dragged_toast(count, &report));
        } else {
            effects.extend(self.done_toast(work, &report));
        }
        // The items the trash refused are still there; only the user may delete them for good,
        // after what did go to the trash has been told.
        if !refused.is_empty() {
            self.open(Modal::Confirm(Confirm::delete_permanently(
                refused,
                DeleteWhy::TrashRefused,
            )));
        }
        effects
    }

    /// The notice of a job some items of which failed: why, for a rename or a create (one
    /// item); for the others a toast whose button lists the items and why, and after them the
    /// items of `report` the location deleted for good instead of trashing them. A job that was
    /// stopped says that instead, in the toast and as the first line of the list
    /// ([`stopped_note`]).
    fn failure_notice(
        &mut self,
        work: JobWork,
        failures: &[&ItemFailure],
        report: &JobReport,
    ) -> Effect {
        if gives_one_name(work, &report.spec) {
            return Effect::Notice(words::name_refused(&report.spec, failures[0]));
        }
        // A restore that found original folders gone offers another place for those items.
        if let Some(toast) = self.restore_toast(report) {
            return toast;
        }
        // One link that could not be made says why in the notice itself.
        if work == JobWork::Link && failures.len() == 1 {
            return Effect::Notice(words::link_refused(failures[0]));
        }
        let gone: Vec<&ItemFailure> = deleted_for_good(report).collect();
        let partly: Vec<&ItemFailure> = partly_converted(report).collect();
        let listed = failures.iter().chain(&gone).chain(&partly);
        let shown = Failures::said(retry_of(report), || {
            let lines = stopped_note(work, report)
                .into_iter()
                .chain(listed.clone().map(|failure| words::failure_line(failure)))
                .collect();
            (words::failures_title().to_owned(), lines)
        });
        let text = if let Some(whole) = pack_failure(report) {
            words::pack_refused(whole)
        } else if work == JobWork::Pack && !report.outputs.is_empty() {
            words::packed(
                &report.outputs,
                failures.len(),
                self.shows_folder_of(&report.outputs),
            )
        } else if let Some(text) =
            converted(report, failures, self.shows_folder_of(&report.outputs))
        {
            text
        } else if report.outcome == Outcome::Aborted {
            words::job_stopped(work, failures.len(), not_reached(report))
        } else if kept_folders(failures, report) {
            words::folders_kept(failures.len())
        } else {
            words::items_failed(failures.len())
        };
        self.toast(
            words::and_gone(text, gone.len()),
            Some(ToastAction::Details(shown)),
        )
    }

    /// Whether a pane shows the folder of the first of `outputs`: an archive of items of a collection is
    /// made beside the first of them.
    fn shows_folder_of(&self, outputs: &[VPath]) -> bool {
        let folder = outputs.first().and_then(VPath::parent);
        folder.is_none_or(|folder| (0..2).any(|side| *self.tab(side).location() == folder))
    }

    /// The toast of a trash job without failures other than refusals: what went to the trash,
    /// which its button brings back, and what the location deleted for good instead, which
    /// nothing brings back (a `DeletedNotTrashed` warning). `left` others that were chosen stayed, as their
    /// disks are not there.
    fn trash_toast(&mut self, report: &JobReport, left: usize) -> Option<Effect> {
        let trashed = report.undo.as_ref().map_or(0, UndoRecord::item_count);
        let gone = deleted_for_good(report).count();
        if trashed == 0 && gone == 0 {
            return (report.outcome == Outcome::Aborted)
                .then(|| self.toast(words::outcome(Outcome::Aborted, JobWork::Trash), None));
        }
        let action = report
            .undo
            .clone()
            .filter(|_| trashed > 0)
            .map(ToastAction::Undo);
        let text = words::and_left(words::trash_done(trashed, gone), left);
        Some(self.toast(text, action))
    }

    /// How many items that were chosen with those of the trash job of `report` are still to be told of, as they
    /// stay where they are ([`AppState::originals_asked`]).
    fn left_by(&mut self, report: &JobReport) -> usize {
        let JobSpec::Delete(spec) = &report.spec else {
            return 0;
        };
        let first = spec.paths.first();
        let is_its =
            |(paths, _): &mut (Vec<VPath>, usize)| first.is_some_and(|first| paths.contains(first));
        let leaves = self.trash_leaves.take_if(is_its);
        leaves.map_or(0, |(_, left)| left)
    }

    /// The toast of a job other than a trash that ended without failures. An undo or a redo
    /// trashes too (what it takes back): it also tells what the location deleted for good
    /// instead.
    fn done_toast(&mut self, work: JobWork, report: &JobReport) -> Option<Effect> {
        let (text, action) = match (report.outcome, work) {
            (Outcome::Completed, JobWork::Copy | JobWork::Move | JobWork::Unpack) => {
                let work = if report.copied_instead_of_moved {
                    JobWork::Copy
                } else {
                    work
                };
                let done = report.done.files.saturating_add(report.done.dirs);
                let count = top_level_count(&report.spec);
                let text = words::items_done(work, count, done, report.skipped);
                (text, report.undo.clone().map(ToastAction::Undo))
            }
            (Outcome::Completed, JobWork::Undo) => match &report.spec {
                JobSpec::Undo(record) => (words::undone(record), None),
                _ => return None,
            },
            (Outcome::Completed, JobWork::Link) => {
                let dangling = report
                    .warnings
                    .iter()
                    .filter(|warning| warning.reason == Some(FailureReason::LinkTargetMissing))
                    .count();
                let text = words::links_made(report.done.files, dangling);
                (text, report.undo.clone().map(ToastAction::Undo))
            }
            (Outcome::Completed, JobWork::Pack) if !report.outputs.is_empty() => {
                let undo = report.undo.clone().map(ToastAction::Undo);
                let shown = self.shows_folder_of(&report.outputs);
                (words::packed(&report.outputs, 0, shown), undo)
            }
            (Outcome::Completed, JobWork::Convert) => {
                let shown = self.shows_folder_of(&report.outputs);
                let text = converted(report, &[], shown)?;
                // What is not whole is told of before the way back, which the menu and a key have too.
                let action = if partly_converted(report).next().is_some() {
                    Some(ToastAction::Details(Failures::said(None, || {
                        let lines = partly_converted(report).map(words::failure_line).collect();
                        (words::partly_title().to_owned(), lines)
                    })))
                } else {
                    report.undo.clone().map(ToastAction::Undo)
                };
                (text, action)
            }
            (Outcome::Completed, JobWork::Compose) => {
                let names = report.done.files.saturating_add(report.done.dirs);
                let undo = report.undo.clone().map(ToastAction::Undo);
                (words::composed(names), undo)
            }
            (Outcome::Completed, JobWork::Rename) if renames_many(&report.spec) => {
                // Those that had theirs from a run that was cut off are in the undo too.
                let names = report.done.files.saturating_add(report.done.dirs);
                let names = names.saturating_add(report.skipped);
                let undo = report.undo.clone().map(ToastAction::Undo);
                (words::renamed(names), undo)
            }
            (Outcome::Completed, JobWork::Create) if makes_folders(&report.spec) => {
                let count = top_level_count(&report.spec);
                let text = words::items_done(work, count, report.done.dirs, report.skipped);
                (text, report.undo.clone().map(ToastAction::Undo))
            }
            (Outcome::Completed, JobWork::Sync) => {
                let undo = report.undo.clone().map(ToastAction::Undo);
                (words::outcome(Outcome::Completed, work), undo)
            }
            (Outcome::Completed, JobWork::Dupes | JobWork::HardLink) => {
                let count = top_level_count(&report.spec);
                let text = words::items_done(work, count, report.done.files, report.skipped);
                (text, report.undo.clone().map(ToastAction::Undo))
            }
            (Outcome::Completed, JobWork::Redo) => (words::outcome(Outcome::Completed, work), None),
            (Outcome::Completed, JobWork::Delete) => (self.emptied_text(report)?, None),
            // Where the items went, with the undo that sends them back to the trash.
            (Outcome::Completed, JobWork::Restore) => return self.restore_toast(report),
            (Outcome::Aborted, _) => (words::outcome(Outcome::Aborted, work), None),
            _ => return None,
        };
        let gone = deleted_for_good(report).count();
        Some(self.toast(words::and_gone(text, gone), action))
    }

    /// The toast of a move of `count` items that a drop made and that moved them without
    /// failures (DND-07): what it moved, for [`MOVE_TOAST_TIME`], with a button that undoes it
    /// (as the history's record, whose undo checks for later changes). None while 보기 ▸ 설정
    /// has it off: Ctrl+Z undoes the move then.
    fn dragged_toast(&mut self, count: usize, report: &JobReport) -> Option<Effect> {
        if !self.move_undo_toast {
            return None;
        }
        let done = report.done.files.saturating_add(report.done.dirs);
        let text = words::dragged_move_done(count, done, report.skipped);
        let action = report.undo.clone().map(ToastAction::Undo);
        let gone = deleted_for_good(report).count();
        Some(self.toast_for(words::and_gone(text, gone), action, Some(MOVE_TOAST_TIME)))
    }

    /// What an undo or a redo brought back (a name, a folder, an item from the trash) is selected
    /// where a pane shows its folder, the active one first.
    fn select_brought_back(
        &mut self,
        work: JobWork,
        report: &JobReport,
        marks: Option<&[(u64, u64)]>,
    ) -> Vec<Effect> {
        let Some(output) = report
            .outputs
            .first()
            .filter(|_| matches!(work, JobWork::Undo | JobWork::Redo))
        else {
            return Vec::new();
        };
        let shows = |side: &usize| self.name_in(self.tab(*side), output).is_some();
        match [self.active, RIGHT - self.active].into_iter().find(shows) {
            Some(side) => self.select_outputs(side, slice::from_ref(output), marks),
            None => Vec::new(),
        }
    }

    /// The items whose split names were joined, or are split again, are selected in the pane that
    /// asked for it; after an undo or a redo in the one that shows them, the active one first.
    fn select_renamed(
        &mut self,
        origin: Option<usize>,
        report: &JobReport,
        marks: Option<&[(u64, u64)]>,
    ) -> Vec<Effect> {
        let Some(items) = renamed_items(report) else {
            return Vec::new();
        };
        let shows = |side: &usize| {
            let tab = self.tab(*side);
            items.iter().any(|item| self.name_in(tab, item).is_some())
        };
        let sides = [self.active, RIGHT - self.active];
        match origin.or_else(|| sides.into_iter().find(shows)) {
            Some(side) => self.select_outputs(side, &items, marks),
            None => Vec::new(),
        }
    }

    /// What came out of archives, or the archive that was made, is selected in the pane it was asked
    /// in, when that shows it.
    fn select_unpacked(
        &mut self,
        work: JobWork,
        origin: Option<usize>,
        report: &JobReport,
        marks: Option<&[(u64, u64)]>,
    ) -> Vec<Effect> {
        let ended = matches!(
            report.outcome,
            Outcome::Completed | Outcome::CompletedWithErrors
        );
        match origin.filter(|_| work.makes_files() && ended) {
            Some(side) => self.select_outputs(side, &report.outputs, marks),
            None => Vec::new(),
        }
    }

    /// What a job made of links or of many folders is selected in the pane it was asked in, so that they
    /// are what the next key acts on (OPS-08, EDU-02); see [`AppState::select_outputs`].
    fn select_made(
        &mut self,
        work: JobWork,
        origin: Option<usize>,
        report: &JobReport,
        marks: Option<&[(u64, u64)]>,
    ) -> Vec<Effect> {
        match origin {
            Some(side)
                if (work == JobWork::Link || makes_folders(&report.spec))
                    && matches!(
                        report.outcome,
                        Outcome::Completed | Outcome::CompletedWithErrors
                    ) =>
            {
                self.select_outputs(side, &report.outputs, marks)
            }
            _ => Vec::new(),
        }
    }

    /// Selects `outputs`, the items a create, a rename, an undo or a paste made, in pane `side`:
    /// those its list reaches, now if their rows are there, else as they come. Not
    /// when the user has changed the selection of that tab since the job was submitted, as
    /// `marks` (the tabs' selection epochs then, if they were noted) tell, or when the tab was
    /// not there then: what the user chose stays, so that a key pressed right then (Delete) acts
    /// on it.
    pub(super) fn select_outputs(
        &mut self,
        side: usize,
        outputs: &[VPath],
        marks: Option<&[(u64, u64)]>,
    ) -> Vec<Effect> {
        let tab = self.tab(side);
        let names: Vec<OsString> = outputs
            .iter()
            .filter_map(|output| self.name_in(tab, output))
            .collect();
        if names.is_empty() {
            return Vec::new();
        }
        let tab = self.tab_mut(side);
        let untouched =
            marks.is_none_or(|marks| marks.contains(&(tab.id(), tab.selection_epoch())));
        if !untouched {
            return Vec::new();
        }
        tab.select_names(&names)
            .map(|row| Effect::ScrollTo { side, row })
            .into_iter()
            .collect()
    }

    /// The notice `text` that stays while a worker is at something ([`Effect::Busy`]),
    /// replacing the toast on screen, with its token.
    pub(super) fn busy(&mut self, text: &str) -> (u64, Effect) {
        self.toast_token += 1;
        let token = self.toast_token;
        self.toast = None;
        let text = text.to_owned();
        (token, Effect::Busy { token, text })
    }

    /// A toast with `text`, whose button does `action`, replacing the one on screen.
    pub(super) fn toast(&mut self, text: String, action: Option<ToastAction>) -> Effect {
        self.toast_for(text, action, None)
    }

    /// [`AppState::toast`] for `time`, or for the window's usual time (`None`).
    pub(super) fn toast_for(
        &mut self,
        text: String,
        action: Option<ToastAction>,
        time: Option<Duration>,
    ) -> Effect {
        self.toast_token += 1;
        let token = self.toast_token;
        let label = match &action {
            Some(ToastAction::Undo(_) | ToastAction::Step(_) | ToastAction::Stickers(_)) => {
                words::undo_action()
            }
            Some(ToastAction::Details(_)) => words::details_action(),
            Some(ToastAction::RestoreElsewhere(_)) => words::restore_elsewhere_action(),
            Some(ToastAction::OpenDisks(disks)) if disks.len() == 1 => words::disk_open_action(),
            Some(ToastAction::OpenDisks(_)) => words::disks_open_action(),
            None => "",
        };
        self.toast = action.map(|action| (token, action));
        Effect::Toast {
            token,
            text,
            action: label.to_owned(),
            time,
        }
    }

    /// Shows `modal` now, or after the windows before it have closed. Nothing opens while the
    /// app ends.
    pub(super) fn open(&mut self, modal: Modal) {
        if self.quitting {
            return;
        }
        // The same confirmation twice (Delete pressed again before the first one showed, or a
        // refusal of items already asked about) asks once.
        if let Modal::Confirm(confirm) = &modal {
            let asks_the_same = |other: &Modal| matches!(other, Modal::Confirm(other) if other.purpose == confirm.purpose);
            if self.modal.iter().chain(&self.later).any(asks_the_same) {
                return;
            }
        }
        if self.modal.is_none() {
            self.modal = Some(modal);
        } else {
            self.later.push_back(modal);
        }
    }

    /// Closes the window that shows; the next one waiting shows instead.
    pub(super) fn close(&mut self) {
        self.modal = self.later.pop_front();
        self.drop_closed_picker();
        self.drop_closed_pattern();
    }

    /// The items a command acts on in pane `side`: the selected rows, or the cursor's row
    /// when none is selected and the user put the cursor there ([`AppState::target_entries`]).
    pub(super) fn targets(&self, side: usize) -> Vec<VPath> {
        self.target_entries(side)
            .into_iter()
            .map(|(path, _)| path)
            .collect()
    }

    /// F7, Ctrl+Shift+N: the name window for a new folder in the active tab's folder.
    pub(super) fn new_folder(&mut self, side: usize) -> Vec<Effect> {
        let parent = self.tab(side).location().clone();
        self.open(Modal::Name(NameDialog::new_folder(parent, side)));
        Vec::new()
    }

    /// 새 파일 ▸ 빈 텍스트 파일 of the folder's menu and the item menu (OPS-01): the name window for
    /// a new empty text file in the active tab's folder, which the job makes under the next free
    /// numbered name when the name is taken, as it makes a new folder. No key: neither File
    /// Explorer nor Finder has one.
    pub fn new_file(&mut self) -> Vec<Effect> {
        if let Some(refused) = self
            .blocked_here(self.active, Blocked::NewFile)
            .or_else(|| self.blocked_in_deep(self.active, Blocked::NewFile))
            .or_else(|| self.blocked_in_gathered(self.active, Blocked::NewFile))
        {
            return refused;
        }
        if self.quitting {
            return Vec::new();
        }
        let side = self.active;
        let parent = self.tab(side).location().clone();
        self.open(Modal::Name(NameDialog::new_file(parent, side)));
        Vec::new()
    }

    /// F2: the window for the names of several items when several are selected
    /// ([`AppState::open_batch_for`]); else the name window for the cursor's row, once the user put the
    /// cursor there and while it is not unselected (or else the first selected row).
    pub(super) fn rename(&mut self, side: usize) -> Vec<Effect> {
        if self.open_batch_for(side, 2, None) {
            return Vec::new();
        }
        let tab = self.tab(side);
        let row = tab
            .selection()
            .user_cursor()
            .filter(|&row| row < tab.visible().len())
            .or_else(|| tab.selection().indices(tab.visible()).first().copied());
        let Some(entry) = row.and_then(|row| tab.visible().get(row)) else {
            return Vec::new();
        };
        let is_dir = entry.kind == EntryKind::Dir;
        let Some(path) = tab.path_of(entry) else {
            return Vec::new();
        };
        if let Some(dialog) = NameDialog::rename(path, is_dir, side) {
            self.open(Modal::Name(dialog));
        }
        Vec::new()
    }

    /// Delete: the items go to the trash once a worker has found that there is one where they
    /// are ([`Effect::CheckTrash`]). An archive has none: the user is asked at once. Those of the list of a label
    /// have to be on their disks first, and the user is told of those that are known not to be.
    pub(super) fn trash(&mut self, side: usize) -> Vec<Effect> {
        if self.in_archive(side) {
            return self.delete_permanently(side);
        }
        let paths = self.targets(side);
        let wears = self.wears_of(side);
        let left_out = match &wears {
            Some(_) => {
                let (tab, rows) = (self.tab(side), self.chosen_rows(side));
                let away = rows.iter().filter(|row| tab.path_of(row).is_none());
                away.count()
            }
            None => 0,
        };
        if paths.first().and_then(VPath::parent).is_none() {
            let text = words::original_missing(Missing::Offline);
            let told = (left_out > 0).then(|| Effect::Notice(text.to_owned()));
            return told.into_iter().collect();
        }
        match wears {
            Some(what) => ask_originals(what, paths, ToOriginals::Trash { left_out }),
            None => vec![Effect::CheckTrash { paths }],
        }
    }

    /// Shift+Delete: a confirmation before the items are deleted for good.
    pub(super) fn delete_permanently(&mut self, side: usize) -> Vec<Effect> {
        let paths = self.targets(side);
        let why = if self.in_archive(side) {
            DeleteWhy::InArchive
        } else {
            DeleteWhy::Asked
        };
        if !paths.is_empty() {
            self.open(Modal::Confirm(Confirm::delete_permanently(paths, why)));
        }
        Vec::new()
    }

    /// Ctrl+Z, or the toolbar's button: the last thing done is undone, a change of a collection
    /// ([`AppState::turn_step`]), one of labels and tags ([`AppState::turn_stickers`]) or a job. While the
    /// last one is still to be done to labels and tags, the user means that, and nothing before it is undone.
    pub(crate) fn undo(&mut self) -> Vec<Effect> {
        if self.stickers_wait {
            return vec![Effect::Notice(words::stickers_busy().to_owned())];
        }
        match self.to_undo() {
            Some(ToTurn::Collection(_)) => self.turn_step(false),
            Some(ToTurn::Stickers(_, stamp)) => self.turn_stickers(false, stamp),
            Some(ToTurn::Job) | None => self.undo_job(),
        }
    }

    /// The last job is undone, when one can be. The button of a toast on screen does nothing from
    /// then on: the history has moved.
    pub(super) fn undo_job(&mut self) -> Vec<Effect> {
        if self.can_undo_job() {
            self.toast = None;
            vec![Effect::Job(JobEffect::Undo)]
        } else {
            Vec::new()
        }
    }

    /// Ctrl+Y, Ctrl+Shift+Z: what was undone last is done again, a change of a collection, one of labels
    /// and tags or a job. As with [`AppState::undo`], not while labels and tags are changed.
    pub(crate) fn redo(&mut self) -> Vec<Effect> {
        if self.stickers_wait {
            return vec![Effect::Notice(words::stickers_busy().to_owned())];
        }
        match self.to_redo() {
            Some(ToTurn::Collection(_)) => self.turn_step(true),
            Some(ToTurn::Stickers(_, stamp)) => self.turn_stickers(true, stamp),
            Some(ToTurn::Job) | None => self.redo_job(),
        }
    }

    /// The last undo of a job is done again, when one can be.
    pub(super) fn redo_job(&mut self) -> Vec<Effect> {
        if self.can_redo_job() {
            self.toast = None;
            vec![Effect::Job(JobEffect::Redo)]
        } else {
            Vec::new()
        }
    }
}

/// The rename the name window applied (OPS-02): once its job `spec` has renamed the item, the
/// rename of the item called `next` opens, which was beside it in pane `side` when Tab was
/// pressed (none for Enter, or at the end of the list); when the job finds the name taken, the
/// rename of the same item opens again with the name typed. Either only while that pane still
/// shows the same tab (its id) at `folder`. A key, a left press, an edit of the filter in the
/// meantime drop it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RenameWalk {
    spec: JobSpec,
    side: usize,
    tab: u64,
    folder: VPath,
    next: Option<OsString>,
}

/// The effect that submits `spec`, asked for in pane `origin`.
pub(super) fn submit(spec: JobSpec, origin: Option<usize>) -> Effect {
    Effect::Job(JobEffect::Submit { spec, origin })
}

/// What 다시 시도 of the window of the failed items of `report` submits (XFER-09): for a copy or
/// a move, the transfer of the failed items alone, with the mode, the targets and the policies
/// of the job they come from; for folders of a list of names, the names that gave none; for a send
/// to the trash and a delete for good, the paths that failed, with the method and the error policy of the job, but not what the trash refused
/// (offered for a delete for good of its own); for a restore from the trash and a delete from
/// it (an emptying is one, of the items its question counted), the items that failed, as the
/// trash's list showed them (`rf_jobs::retry_spec`; a delete for good asks again before it
/// goes, [`AppState::failures_retried`]). `None` for another kind of job, and for one none of
/// whose failures can be tried again (a source that could not be removed after its copy was in
/// place, a link that leads back to its own folder, a folder on another volume, an item of the
/// trash that changed since it was listed).
///
/// `None` too for a job that was stopped (`Outcome::Aborted`): the items it never came to are
/// no failures, and the report does not name them (it counts them at most), so a retry would
/// redo the failed item alone and look as if it had finished the job. The window says that
/// the job was stopped instead ([`stopped_note`]).
pub(super) fn retry_of(report: &JobReport) -> Option<Retry> {
    let retried = matches!(
        report.spec,
        JobSpec::Transfer(_)
            | JobSpec::Delete(_)
            | JobSpec::RenameMany { .. }
            | JobSpec::MakeFolders { .. }
            | JobSpec::Sync(_)
            | JobSpec::Dedupe(_)
            | JobSpec::RestoreFromTrash { .. }
            | JobSpec::DeleteFromTrash { .. }
    );
    if !retried || report.outcome == Outcome::Aborted {
        return None;
    }
    // What the trash refused is offered for a delete for good of its own (OPS-03), never sent to
    // the trash again; for a sync the folders are to be compared again, and files alike stay. An
    // emptying of the trash tries again the items it listed and could not delete, never what was
    // trashed since.
    let trash = matches!(
        &report.spec,
        JobSpec::Delete(DeleteSpec {
            method: DeleteMethod::Trash,
            ..
        }) | JobSpec::Sync(_)
            | JobSpec::Dedupe(_)
    );
    let failed: Vec<ItemFailure> = report
        .failures
        .iter()
        .filter(|failure| !(trash && failure.reason == Some(FailureReason::TrashRefused)))
        .cloned()
        .collect();
    let spec = report.retry_of(&failed)?;
    Some(Retry {
        job: report.id,
        spec,
    })
}

/// How many items a job that was stopped never came to, as far as `report` tells: what it
/// planned, less what it did, what it skipped, and the planned items it failed at. `None`
/// when it cannot be told, so that no wrong number is ever said: the job stopped while it was
/// still counting, or it has a failure whose place in the plan is not known here. `Some(0)`
/// when the item it stopped at was its last.
///
/// Not every failure is a planned item that was not done:
/// - one of `Stage::Plan` was never in the plan (a source that is gone is not counted);
/// - one of `Stage::DeleteSource` is a file whose copy is in place and counted as done, its
///   source alone stayed.
///
/// A folder that failed counts what is in it as not reached, which it was not.
pub(super) fn not_reached(report: &JobReport) -> Option<u64> {
    let items = |totals: rf_jobs::Totals| totals.files.saturating_add(totals.dirs);
    let planned = items(report.planned);
    if planned == 0 {
        return None;
    }
    let mut failed: u64 = 0;
    for failure in &report.failures {
        match failure.stage {
            Stage::Plan | Stage::DeleteSource => {}
            Stage::Preflight
            | Stage::Conflict
            | Stage::Read
            | Stage::Write
            | Stage::Verify
            | Stage::Commit => {
                failed = failed.saturating_add(1);
            }
            // A step of another kind of job, or of the engine itself.
            _ => return None,
        }
    }
    Some(
        planned
            .saturating_sub(items(report.done))
            .saturating_sub(report.skipped)
            .saturating_sub(failed),
    )
}

/// The line that heads the failed items of a job that was stopped (`Outcome::Aborted`: 중단 in
/// the window that asks about a failed item, or an error that stopped the job): that it was
/// stopped, and that what came after the listed items was not processed. `None` for a job
/// that ran to its end.
pub(super) fn stopped_note(work: JobWork, report: &JobReport) -> Option<String> {
    (report.outcome == Outcome::Aborted).then(|| words::job_stopped_note(work, not_reached(report)))
}

/// The warnings of `report` for the items the location deleted for good when they were to go
/// to the trash (`DeletedNotTrashed`): nothing brings them back.
pub(super) fn deleted_for_good(report: &JobReport) -> impl Iterator<Item = &ItemFailure> {
    report
        .warnings
        .iter()
        .filter(|warning| warning.reason == Some(FailureReason::DeletedNotTrashed))
}

/// What went wrong with the archive itself that a job of `report` was to make: the archive is not
/// there then. An item that could not go into it is another matter.
fn pack_failure(report: &JobReport) -> Option<&ItemFailure> {
    let failed = report.failures.last()?;
    let packs = matches!(report.spec, JobSpec::Pack(_)) && report.outputs.is_empty();
    (packs && failed.source.is_none()).then_some(failed)
}

/// The number of items a job was asked to act on at its top level: the items of a transfer,
/// the items that go into an archive, the paths of a delete, and one for the others.
pub(super) fn top_level_count(spec: &JobSpec) -> usize {
    match spec {
        JobSpec::Transfer(transfer) => transfer.items.len(),
        JobSpec::Delete(delete) => delete.paths.len(),
        JobSpec::DeleteCopies(delete) => delete.copies.len(),
        JobSpec::MakeLink { links } => links.len(),
        JobSpec::MakeFolders { names, .. } => names.len(),
        JobSpec::Pack(pack) => pack.sources.len(),
        JobSpec::Convert(convert) => convert.sources.len(),
        JobSpec::ComposeNames { items, .. } => items.len(),
        JobSpec::RenameMany { items, .. } => items.len(),
        JobSpec::Sync(sync) => {
            let work = &sync.work;
            work.folders.len() + work.copies.len() + work.deletes.len()
        }
        JobSpec::Dedupe(dedupe) => dedupe.alike.iter().map(|alike| alike.go.len()).sum(),
        JobSpec::Undo(record) => record.item_count(),
        _ => 1,
    }
}

/// What the notice of a job that made files of another kind says (CONV), with those of `failures`. `shown`
/// is whether a pane shows the folder of the first.
fn converted(report: &JobReport, failures: &[&ItemFailure], shown: bool) -> Option<String> {
    let JobSpec::Convert(convert) = &report.spec else {
        return None;
    };
    let ended = report.outcome != Outcome::Aborted;
    ended
        .then(|| {
            let partly = partly_converted(report).count();
            let sources = convert.sources.len();
            words::converted(&report.outputs, failures, sources, partly, shown)
        })
        .flatten()
}

/// The warnings of `report` for the sources of which something is not in what was made of them.
fn partly_converted(report: &JobReport) -> impl Iterator<Item = &ItemFailure> {
    let is_one = |it: &&ItemFailure| it.reason == Some(FailureReason::PartlyConverted);
    report.warnings.iter().filter(is_one)
}

fn renames_many(spec: &JobSpec) -> bool {
    matches!(spec, JobSpec::RenameMany { .. })
}

/// Whether the job of `spec` makes folders of a list of names, which are told of as many items are.
fn makes_folders(spec: &JobSpec) -> bool {
    matches!(spec, JobSpec::MakeFolders { .. })
}

/// Whether the `failures` of the job of `report` are folders alone that its undo left where they are, since
/// something is in them by now: that is as it should be.
fn kept_folders(failures: &[&ItemFailure], report: &JobReport) -> bool {
    let undoes = matches!(report.spec, JobSpec::Undo(UndoRecord::FoldersMade { .. }));
    undoes
        && failures
            .iter()
            .all(|failure| failure.kind == ErrorKind::DirectoryNotEmpty)
}

/// Whether the job of `spec`, which ended as `work`, made or renamed one item, which the window tells of in
/// a line alone.
pub(super) fn gives_one_name(work: JobWork, spec: &JobSpec) -> bool {
    matches!(work, JobWork::Create | JobWork::Rename) && !renames_many(spec) && !makes_folders(spec)
}

/// The paths of the items the job that left `record` worked on.
fn record_paths(record: &UndoRecord) -> Vec<&VPath> {
    match record {
        UndoRecord::Copied { created, .. } => created.iter().map(|item| &item.path).collect(),
        UndoRecord::Moved { moves, .. } => moves.iter().flat_map(|m| [&m.from, &m.to]).collect(),
        UndoRecord::Renamed { from, to } => vec![from, to],
        UndoRecord::RenamedMany { items } => items
            .iter()
            .flat_map(|item| [&item.from, &item.to])
            .collect(),
        UndoRecord::Created { path, .. } | UndoRecord::Removed { path, .. } => vec![path],
        UndoRecord::Trashed { items } | UndoRecord::Restored { items } => {
            items.iter().map(|item| &item.original).collect()
        }
        UndoRecord::LinksMade { at: links } | UndoRecord::LinksRemoved { links } => {
            links.iter().map(|(link, _, _)| link).collect()
        }
        UndoRecord::FoldersMade { at } | UndoRecord::FoldersRemoved { at } => at.iter().collect(),
        UndoRecord::Synced { steps, .. } => steps.iter().flat_map(record_paths).collect(),
        // A record added after this was written.
        _ => Vec::new(),
    }
}

/// The paths of the items the job of `report` changed, made or took away.
fn touched_paths(report: &JobReport) -> Vec<&VPath> {
    let mut paths: Vec<&VPath> = report.outputs.iter().collect();
    match &report.spec {
        JobSpec::Transfer(transfer) => {
            for item in &transfer.items {
                paths.extend([&item.source, &item.target]);
            }
        }
        JobSpec::Delete(delete) => paths.extend(&delete.paths),
        JobSpec::DeleteCopies(delete) => paths.extend(delete.copies.iter().map(|c| &c.made.path)),
        JobSpec::Rename { from, to } => paths.extend([from, to]),
        // What was in the folders among them as well.
        JobSpec::ComposeNames { items, .. } => {
            paths.extend(items);
            paths.extend(report.undo.iter().flat_map(record_paths));
        }
        JobSpec::RenameMany { items, .. } => {
            paths.extend(items.iter().map(|item| &item.path));
            paths.extend(report.undo.iter().flat_map(record_paths));
        }
        JobSpec::MakeLink { links } => paths.extend(links.iter().map(|(_, at, _)| at)),
        JobSpec::Sync(sync) => {
            let work = &sync.work;
            paths.extend(work.folders.iter().map(|folder| &folder.to));
            paths.extend(work.copies.iter().map(|copy| &copy.to));
            paths.extend(work.deletes.iter().map(|delete| &delete.path));
        }
        JobSpec::Dedupe(dedupe) => {
            let go = dedupe.alike.iter().flat_map(|alike| &alike.go);
            paths.extend(go.map(|item| &item.path));
        }
        // What an undo took away is in its record; what it put back is in its outputs.
        JobSpec::Undo(record) => paths.extend(record_paths(record)),
        // A create's output is the item it made; a kind of job added after this was written
        // has its outputs.
        _ => {}
    }
    paths
}

/// `paths`, the items of a delete, parted into those in a folder where there is a trash, as
/// `supported` tells of the folder, and the others. The items of a list of what is below a
/// folder are in many, which can be on several volumes; each folder is asked about once.
pub fn by_trash(paths: Vec<VPath>, supported: impl Fn(&VPath) -> bool) -> (Vec<VPath>, Vec<VPath>) {
    let mut asked: HashMap<VPath, bool> = HashMap::new();
    paths.into_iter().partition(|path| {
        let Some(folder) = path.parent() else {
            return false;
        };
        if let Some(there) = asked.get(&folder) {
            return *there;
        }
        let there = supported(&folder);
        asked.insert(folder, there);
        there
    })
}

/// The folders the job of `report` changed: the folders of its
/// sources and targets, each once, and a transfer's targets themselves, which it merged into
/// where a folder of the same name was there (the tree lists again only the folders it has
/// listed, so a target that is a file, or a folder the job made, costs nothing).
pub(super) fn touched_folders(report: &JobReport) -> Vec<VPath> {
    let targets: Vec<VPath> = match &report.spec {
        JobSpec::Transfer(transfer) => transfer.items.iter().map(|i| i.target.clone()).collect(),
        JobSpec::Sync(sync) => sync
            .work
            .copies
            .iter()
            .map(|copy| copy.to.clone())
            .collect(),
        _ => Vec::new(),
    };
    let mut seen = HashSet::new();
    targets
        .into_iter()
        .chain(touched_paths(report).into_iter().filter_map(VPath::parent))
        .filter(|folder| seen.insert(folder.clone()))
        .collect()
}

/// The items the job of `report` may have changed with all that is in them, each once: those it made or took
/// away, and those it put others into, but for what a copy only read.
pub(crate) fn changed_items(report: &JobReport) -> Vec<VPath> {
    let mut items: Vec<VPath> = touched_items(report)
        .into_iter()
        .map(|(item, _)| item)
        .collect();
    if let JobSpec::Transfer(transfer) = &report.spec {
        // A target may be among what the same copy read, as one of two that come together.
        let into = transfer.items.iter().filter(|it| it.target != it.source);
        items.extend(into.map(|it| it.target.clone()));
    }
    let mut seen = HashSet::new();
    items.retain(|item| seen.insert(item.clone()));
    items
}

/// The items the job of `report` touched, as [`touched_paths`] names them but for what a copy only
/// read, each once, with the address it had when the job renamed it.
pub(super) fn touched_items(report: &JobReport) -> Vec<(VPath, Option<VPath>)> {
    let spec = &report.spec;
    let many: &[MovedItem] = match &report.undo {
        Some(UndoRecord::RenamedMany { items }) => items,
        _ => &[],
    };
    let now = now_of(many);
    let mut renamed: HashMap<&VPath, &VPath> = HashMap::new();
    match spec {
        JobSpec::Rename { from, to } => renamed.extend([(to, from)]),
        JobSpec::Undo(UndoRecord::Renamed { from, to }) => renamed.extend([(from, to)]),
        _ => renamed.extend(now.iter().zip(many.iter().map(|item| &item.from))),
    }
    let read: HashSet<&VPath> = match spec {
        JobSpec::Transfer(transfer) if transfer.mode == TransferMode::Copy => {
            transfer.items.iter().map(|item| &item.source).collect()
        }
        _ => HashSet::new(),
    };
    let mut seen = HashSet::new();
    touched_paths(report)
        .into_iter()
        .chain(&now)
        .filter(|path| !read.contains(path) && seen.insert(*path))
        .map(|path| (path.clone(), renamed.get(path).copied().cloned()))
        .collect()
}
