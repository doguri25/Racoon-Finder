//! A newer version in the window (PRD 4.3): its window, and the steps of 설치하고 다시 시작. A
//! child of [`state`](super), so these methods see the fields of [`AppState`]. The check itself
//! is the app's, not a window's (`controller::update`): what it found comes to the window that is
//! active then ([`AppState::new_version_found`]).
//!
//! The window of a newer version ([`Confirm::new_version`]) has three answers:
//!
//! - 내려받기 페이지 opens the release's page in the browser ([`UpdateWork::OpenPage`]);
//! - 설치하고 다시 시작, only where it can be installed, asks the question before the app ends
//!   first when jobs run ([`Confirm::quit_to_update`]); 취소 there does nothing. Then a worker
//!   downloads the package ([`UpdateWork::Download`]) under a note that stays while it does;
//! - 나중에 (and Esc) closes it.
//!
//! Once the package is there ([`AppState::update_downloaded`]), jobs that run then are asked
//! about the same way. With none, a window that shows something else then (a name being typed,
//! a question), this one or another, asks again ([`Confirm::install_downloaded`]) once it is
//! answered, rather than drop it. Without either, or once that is answered yes, the window is the
//! closing note and takes no click until a worker has started the installer
//! ([`UpdateWork::Install`]); every other window takes no more work meanwhile either
//! ([`AppState::install_elsewhere`]). Started, the app ends the way it always does
//! ([`AppState::install_started`]): the settings are written and the lock goes. Not started, the
//! windows are the windows again, with what they showed, and a notice says why
//! ([`AppState::install_failed`], [`AppState::install_released`]). Jobs are never ended without
//! the question.
//!
//! "The installer" here is whatever takes the update over (`update::install`): the new version's
//! installer on Windows; on macOS and Linux the helper that finishes it once the app has ended,
//! which starts once the new version is ready beside the app.

use std::path::PathBuf;

use rf_update::UpdateError;

use super::{AppState, Effect};
use crate::dialogs::{Confirm, ConfirmPurpose, Modal, UpdateStep};
use crate::notify::Notice;
use crate::update::NewVersion;
use crate::words;

/// What the window asks of the update's workers ([`Effect::Update`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateWork {
    /// Open the release's page (`https://github.com/…/releases/tag/…`) in the browser, on a
    /// worker thread; a failure shows as a notice.
    OpenPage(String),
    /// Download the package of the new version on a worker thread, then hand the file to
    /// [`AppState::update_downloaded`]. Only one download at a time; a check may run beside it.
    Download(Box<NewVersion>),
    /// Start the installer downloaded to this file on a worker thread, without waiting for it,
    /// then hand how it went to [`AppState::install_started`] or [`AppState::install_failed`].
    Install(PathBuf),
}

impl AppState {
    /// A check found a newer version, `new`: its window shows, after any that shows now. Behind a
    /// resident app's tray icon it does not bring the window up: a notification tells of it, and
    /// its window shows with the main one. Nothing as the app ends.
    pub fn new_version_found(&mut self, new: NewVersion) -> Vec<Effect> {
        if self.background && self.resident() {
            let notice = Notice {
                title: words::update_title().to_owned(),
                body: words::update_message(&new.release.version, &new.current),
            };
            let waits = self.wait_behind(Modal::Confirm(Confirm::new_version(new)));
            return waits
                .then_some(Effect::Notify(notice))
                .into_iter()
                .collect();
        }
        self.open(Modal::Confirm(Confirm::new_version(new)));
        Vec::new()
    }

    /// 설치하고 다시 시작 of the window of `new`: with jobs running, the question before the app
    /// ends; without, the download. Nothing for a version that cannot be installed here.
    pub(super) fn install_asked(&mut self, new: Box<NewVersion>) -> Vec<Effect> {
        if new.install.is_err() {
            return Vec::new();
        }
        self.ask_before_update(UpdateStep::Download(new))
    }

    /// `step`, at once when no job runs, or once the question before the app ends is answered
    /// yes when jobs do.
    fn ask_before_update(&mut self, step: UpdateStep) -> Vec<Effect> {
        let running = self.jobs.active();
        if running > 0 {
            self.open(Modal::Confirm(Confirm::quit_to_update(running, step)));
            return Vec::new();
        }
        self.update_step(step)
    }

    /// The question before the app ends to update was answered yes, or there was none: `step`.
    pub(super) fn update_step(&mut self, step: UpdateStep) -> Vec<Effect> {
        match step {
            UpdateStep::Download(new) => vec![Effect::Update(UpdateWork::Download(new))],
            UpdateStep::Install(file) => self.begin_install(file),
        }
    }

    /// The download has begun: a note says so until it ends ([`AppState::update_downloaded`]).
    pub fn update_downloading(&mut self) -> Vec<Effect> {
        let (token, note) = self.busy(words::update_downloading());
        self.update_note = Some(token);
        vec![note]
    }

    /// The note of the download under way, while it shows, in the language of the moment, under
    /// its token (I18N-01): at a change of the language the window drops every notice but this
    /// one, which says itself again.
    pub(super) fn update_note_again(&self) -> Option<Effect> {
        self.update_note.map(|token| Effect::Busy {
            token,
            text: words::update_downloading().to_owned(),
        })
    }

    /// The notice `token` went: when it was the note of the download, it does not show again.
    pub(super) fn update_note_closed(&mut self, token: u64) {
        if self.update_note == Some(token) {
            self.update_note = None;
        }
    }

    /// The download has ended with `result`, the installer's file or why not: the note goes.
    /// With the file, the installer starts ([`AppState::install_downloaded`]; `shows_elsewhere`:
    /// another window shows something, a name being typed or a question). A download that failed
    /// says why; one stopped as the app ends says nothing.
    pub fn update_downloaded(
        &mut self,
        result: Result<PathBuf, UpdateError>,
        shows_elsewhere: bool,
    ) -> Vec<Effect> {
        let mut effects: Vec<Effect> = self
            .update_note
            .take()
            .map(Effect::NotBusy)
            .into_iter()
            .collect();
        if self.quitting {
            return effects;
        }
        match result {
            Ok(file) => effects.extend(self.install_downloaded(file, shows_elsewhere)),
            Err(UpdateError::Stopped) => {}
            Err(error) => effects.push(Effect::Notice(words::update_download_failed(&error))),
        }
        effects
    }

    /// The installer downloaded to `file` is here. Jobs that run are asked about first
    /// ([`Confirm::quit_to_update`]). With none, the installer starts at once, unless this
    /// window shows something (a name being typed, a question), or another one does
    /// (`shows_elsewhere`): the installer would end the app over it, so the window asks again
    /// ([`Confirm::install_downloaded`]), after what this one shows, and 나중에 there does
    /// nothing (the folder goes a day later).
    fn install_downloaded(&mut self, file: PathBuf, shows_elsewhere: bool) -> Vec<Effect> {
        if self.jobs.active() == 0 && (self.modal.is_some() || shows_elsewhere) {
            self.open(Modal::Confirm(Confirm::install_downloaded(file)));
            return Vec::new();
        }
        self.ask_before_update(UpdateStep::Install(file))
    }

    /// 설치하고 다시 시작 of the window that asks again ([`Confirm::install_downloaded`]): the
    /// installer starts, after the question before the app ends when jobs run by now.
    pub(super) fn install_downloaded_accepted(&mut self, file: PathBuf) -> Vec<Effect> {
        self.ask_before_update(UpdateStep::Install(file))
    }

    /// The installer at `file` is about to start: the window is the closing note and takes no
    /// click or key, as when the app ends ([`AppState::hold_for_install`]).
    fn begin_install(&mut self, file: PathBuf) -> Vec<Effect> {
        if !self.hold_for_install() {
            return Vec::new();
        }
        vec![Effect::Update(UpdateWork::Install(file))]
    }

    /// Another window starts the installer of a new version: this one takes no more work
    /// meanwhile, as at the app's end, and shows the same closing note. What it showed comes back
    /// if the installer does not start ([`AppState::install_released`]).
    pub fn install_elsewhere(&mut self) -> Vec<Effect> {
        self.hold_for_install();
        Vec::new()
    }

    /// The window waits for the installer to start: it is the closing note and takes no click or
    /// key, as when the app ends. What showed and what waited to show are kept aside, not
    /// answered or dropped, apart from this update's own questions: the installer may not start.
    /// `false` when the app ends already.
    fn hold_for_install(&mut self) -> bool {
        if self.quitting {
            return false;
        }
        // The questions of this update go: they are answered.
        let of_this_update = |modal: &Modal| {
            matches!(
                modal,
                Modal::Confirm(confirm)
                    if matches!(
                        confirm.purpose,
                        ConfirmPurpose::NewVersion(_)
                            | ConfirmPurpose::QuitToUpdate(_)
                            | ConfirmPurpose::InstallDownloaded(_)
                    )
            )
        };
        self.install_stash = self
            .modal
            .take()
            .into_iter()
            .chain(self.later.drain(..))
            .filter(|modal| !of_this_update(modal))
            .collect();
        // The toast stays: a click on it does nothing while the app seems to end.
        self.quitting = true;
        self.installing = true;
        true
    }

    /// Whether the window waits for the installer to start: it shows the closing note.
    pub fn installing(&self) -> bool {
        self.installing
    }

    /// The installer has started: the app ends the way it always does ([`AppState::begin_quit`]),
    /// so that the settings are written and the lock is let go before the installer replaces
    /// the app's files.
    pub fn install_started(&mut self) -> Vec<Effect> {
        if !self.installing {
            return Vec::new();
        }
        self.installing = false;
        self.install_stash.clear();
        self.quitting = false;
        self.begin_quit()
    }

    /// The installer did not start, for `reason`: the window is the window again, with what it
    /// showed, and a notice says so. The app goes on.
    pub fn install_failed(&mut self, reason: &str) -> Vec<Effect> {
        if !self.release_install() {
            return Vec::new();
        }
        vec![Effect::Notice(words::update_installer_failed(reason))]
    }

    /// The installer that another window started has started or not: this window is the window
    /// again, with what it showed. Should the app end now, it closes for the end as every window
    /// does ([`AppState::app_ends`]).
    pub fn install_released(&mut self) -> Vec<Effect> {
        self.release_install();
        Vec::new()
    }

    /// The wait for the installer is over: what was kept aside shows again, in its order, and
    /// the window takes work. `false` when it did not wait.
    fn release_install(&mut self) -> bool {
        if !self.installing {
            return false;
        }
        self.installing = false;
        self.quitting = false;
        for modal in std::mem::take(&mut self.install_stash) {
            self.open(modal);
        }
        true
    }
}
