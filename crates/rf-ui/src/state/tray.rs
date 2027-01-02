//! The jobs going on behind the tray icon while the window is hidden (XFER-15). A child of
//! [`state`](super), so these methods see the fields of [`AppState`].
//!
//! Where the system has a tray ([`rf_platform::desktop::TRAY`]: the notification area on
//! Windows, the menu bar on macOS), the question before the window closes while jobs run also
//! offers 트레이에서 계속 (메뉴 막대에서 계속), as its main answer, when nothing else waits for
//! the user. Then the window hides ([`Effect::ToTray`]) and the tray icon shows how far the jobs
//! have got ([`AppState::tray_view`]), with a menu of 창 열기, 탐색기 열기 (home in the system's
//! own file manager), 모두 일시정지 (or 모두 계속) and 끝내기 ([`TrayCommand`]). The settings are saved as before meanwhile.
//!
//! The window is never left hidden with nothing to show it again: it comes back
//! ([`Effect::FromTray`]) whenever something waits for the user (a question of a job, a window
//! a job's end opens, a look at copies that may end in one, [`AppState::follow_background`]),
//! when every job left is paused or waits behind a paused one (nothing would end them), and
//! when the last job has ended but one that ended out of sight did not do it all, so that 최근
//! 완료 and its 자세히 show. Only when the last job has ended with everything done does a
//! notification say so and the app end the way it always does ([`AppState::begin_quit`]: the
//! settings are written, the engine shuts down, then the questions are released). Nor is the
//! tray offered while every job is paused or waits behind a paused one, or while something
//! waits for the user. 끝내기 while jobs run brings the window back with the question before the
//! app ends, without the tray this time. macOS's ⌘Q and the Dock's 종료 ask the same way
//! (`controller::app_menu`); only the end of the user's session ends the app without the question
//! (`controller::end_at_exit`), so that the jobs stop and the next start offers them again. A
//! second start of the app shows the
//! window too ([`AppState::show_asked`], module `instance`), and so does a tray icon the window
//! could not make ([`AppState::tray_unavailable`]), which the window then never hides behind.
//!
//! A resident app (WINX-04, [`AppState::set_resident`]) keeps its icon while its windows show
//! too, and stays when they do not: its last window hides at its close button, with or without
//! jobs, without a question ([`AppState::request_close`]), and at a start at sign-in the windows
//! do not show at all ([`AppState::start_hidden`]). The end of the last job does not end it, and
//! jobs that are paused wait behind the icon, whose menu goes on with them; what waits for the
//! user still brings the window back. Two things wait for the next time the window shows
//! instead: a newer version found meanwhile, which a notification tells of, and the offer of the
//! jobs the last run left, when the user closed the window over it. 끝내기 ends the app.
//!
//! The folders of a resident app's hidden window rest ([`AppState::folders_rest`]): a folder that
//! is watched is in use, and its drive could not be taken out for as long as the app waits, days
//! perhaps. The window lists them again as it shows; one that is gone by then is left for the
//! nearest folder above it, as if the watch had told. A window hidden only while jobs run keeps
//! its watches: it is there for the jobs' time.

use rf_core::Os;
use rf_jobs::{JobId, JobReport, JobState};

use super::jobs::top_level_count;
use super::shell::ShellWork;
use super::{AppState, Effect};
use crate::dialogs::{ConfirmPurpose, Modal};
use crate::jobs::JobEffect;
use crate::notify::{Notice, TrayView};
use crate::pane::{Pane, Tab};
use crate::words::{self, JobWork};

/// An item of the tray icon's menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrayCommand {
    /// 창 열기 (and a click on the icon, on Windows): the window shows again.
    Open,
    /// 탐색기 열기 (Finder 열기): home in the system's own file manager (WINX-08).
    SystemFiles,
    /// 모두 일시정지.
    PauseAll,
    /// 모두 계속.
    ResumeAll,
    /// 끝내기.
    Quit,
}

impl AppState {
    /// Takes whether the system has a tray the jobs can go on behind.
    pub fn set_tray(&mut self, supported: bool) {
        self.tray = supported;
    }

    /// Whether the window is hidden, and the jobs go on behind the tray icon.
    pub fn background(&self) -> bool {
        self.background
    }

    /// Takes whether the app is resident (WINX-04): it stays behind its tray icon when its last
    /// window closes.
    pub fn set_resident(&mut self, resident: bool) {
        self.resident = resident;
    }

    /// Whether the app stays behind its tray icon when its last window closes: the setting is
    /// on, and there is a tray to stay in.
    pub fn resident(&self) -> bool {
        self.resident && self.tray
    }

    /// The setting went on or off while the app runs. A window that hid behind the icon before
    /// the setting went off has nothing to wait for any more: the app ends as it does at the
    /// close button of one that is not resident. Jobs go on behind the icon first, and paused
    /// ones, which nothing there would end, bring the window back.
    pub fn resident_changed(&mut self, resident: bool) -> Vec<Effect> {
        self.set_resident(resident);
        if resident || !self.background || self.quitting || self.jobs_go_on() {
            return Vec::new();
        }
        if self.jobs.active() == 0 {
            self.begin_quit()
        } else {
            self.come_back()
        }
    }

    /// Whether the tabs' folders are neither listed nor watched: the window waits behind a
    /// resident app's icon.
    pub fn folders_rest(&self) -> bool {
        self.folders_rest
    }

    /// The start at sign-in (`--resident`): the window, which has not shown, waits behind the
    /// tray icon. It shows after all when something waits for the user already, or when the app
    /// is not resident.
    pub fn start_hidden(&mut self) -> Vec<Effect> {
        if self.quitting {
            return Vec::new();
        }
        if !self.resident() || self.waits_for_user() {
            return self.come_back();
        }
        self.background = true;
        self.folders_rest = true;
        vec![Effect::ToTray]
    }

    /// The close button of a resident app's last window: it hides behind the tray icon, and what
    /// showed over it closes as it does at the app's end. The offer of the jobs the last run left
    /// comes again when the window does.
    pub(super) fn wait_in_tray(&mut self) -> Vec<Effect> {
        if self.background {
            return Vec::new();
        }
        // Nobody waits for the check of a key any more: it would go on unseen.
        let mut effects = self.ai_closing();
        let over = self.modal.take().into_iter().chain(self.later.drain(..));
        self.behind
            .extend(over.filter(|modal| matches!(modal, Modal::Recovery(_))));
        self.drop_closed_picker();
        self.drop_closed_pattern();
        self.drop_empty_ask();
        self.background = true;
        self.folders_rest = true;
        effects.push(Effect::ToTray);
        effects
    }

    /// Whether the last window hides at its close button instead of ending the app: in a
    /// resident app, unless a job's question shows or waits, which hiding would leave
    /// unanswered.
    pub(super) fn closes_to_tray(&self) -> bool {
        let asks = |modal: &Modal| modal.question().is_some();
        self.resident() && !self.quitting && !self.modal.iter().chain(&self.later).any(asks)
    }

    /// `modal` waits for the next time the window shows, without bringing it back, in place of
    /// one that waits for the same reason: a newer version found while a resident app's windows
    /// are hidden. `false` when that very one waits already.
    pub(super) fn wait_behind(&mut self, modal: Modal) -> bool {
        if self.behind.contains(&modal) {
            return false;
        }
        let newer = |modal: &Modal| {
            matches!(
                modal,
                Modal::Confirm(confirm) if matches!(confirm.purpose, ConfirmPurpose::NewVersion(_))
            )
        };
        if newer(&modal) {
            self.behind.retain(|waits| !newer(waits));
        }
        self.behind.push(modal);
        true
    }

    /// What the tray icon shows, `app` first in its tooltip: while the window is hidden, how far
    /// each job has got; while a resident app's windows show, whose job panels tell that, the app
    /// alone. `None` while the window of an app that is not resident shows, and as the app ends.
    pub fn tray_view(&self, app: &str) -> Option<TrayView> {
        if self.quitting || !(self.background || self.resident()) {
            return None;
        }
        let states = self.jobs.states();
        if !self.background || (states.is_empty() && self.resident()) {
            return Some(TrayView::of_app(app));
        }
        // The jobs a worker has taken up; the first one's line counts those that wait.
        let mut rows = self.jobs.rows();
        rows.retain(|row| row.queued.is_none());
        Some(TrayView {
            status: words::tray_status(app, &rows),
            label: rows
                .first()
                .map(|row| words::percent(row.fraction))
                .unwrap_or_default(),
            jobs: true,
            all_paused: !states.is_empty()
                && states.iter().all(|(_, state)| *state == JobState::Paused),
        })
    }

    /// The third answer of the question that shows, 트레이에서 계속: the window hides, and the
    /// jobs go on behind the tray icon. If the jobs have ended meanwhile, the app ends; if
    /// something else came to ask the user meanwhile, it shows and the window stays. The window
    /// of a newer version has 설치하고 다시 시작 there instead (module `update`).
    pub fn confirm_alternative(&mut self) -> Vec<Effect> {
        let Some(Modal::Confirm(confirm)) = &self.modal else {
            return Vec::new();
        };
        if confirm.alt.is_empty() {
            return Vec::new();
        }
        match &confirm.purpose {
            ConfirmPurpose::Quit => {}
            ConfirmPurpose::NewVersion(new) => {
                let new = new.clone();
                self.close();
                return self.install_asked(new);
            }
            _ => return Vec::new(),
        }
        self.close();
        if self.jobs.active() == 0 {
            return self.begin_quit();
        }
        if self.waits_for_user() {
            return Vec::new();
        }
        self.background = true;
        vec![Effect::ToTray]
    }

    /// An item of the tray icon's menu. A resident app's icon takes them while its windows show
    /// too.
    pub fn tray_command(&mut self, command: TrayCommand) -> Vec<Effect> {
        if self.quitting || !(self.background || self.resident()) {
            return Vec::new();
        }
        let states = self.jobs.states();
        let control = |paused: bool, effect: fn(JobId) -> JobEffect| -> Vec<Effect> {
            states
                .iter()
                .filter(|(_, state)| (*state == JobState::Paused) == paused)
                .map(|(id, _)| Effect::Job(effect(*id)))
                .collect()
        };
        match command {
            TrayCommand::PauseAll => control(false, JobEffect::Pause),
            TrayCommand::ResumeAll => control(true, JobEffect::Resume),
            TrayCommand::Open => self.come_back(),
            TrayCommand::SystemFiles => self
                .home
                .iter()
                .map(|home| Effect::Shell(ShellWork::SystemFiles(home.clone())))
                .collect(),
            // With the question while jobs run, without the tray this time.
            TrayCommand::Quit => self.quit_asked(false),
        }
    }

    /// The system the question before the app ends offers the tray on: this one, where it has a
    /// tray, while the window shows, nothing else waits for the user (a window, or a look at
    /// copies that may end in one, which would bring the window straight back), and a job goes
    /// on (not when every job is paused, or waits behind a paused one, which nothing behind the
    /// tray would end). Never in a resident app: its close button is the way there, and 끝내기
    /// means the end.
    pub(super) fn tray_offer(&self) -> Option<Os> {
        (self.tray
            && !self.resident()
            && !self.background
            && !self.waits_for_user()
            && self.jobs_go_on())
        .then_some(Os::CURRENT)
    }

    /// Whether a job is under way that will end by itself: one that is not paused, and not
    /// queued in a lane whose job under way is paused ([`JobRows::going_on`]).
    ///
    /// [`JobRows::going_on`]: crate::jobs::JobRows::going_on
    fn jobs_go_on(&self) -> bool {
        self.jobs.going_on()
    }

    /// Whether something waits for the user: a window over the main window, or one waiting to
    /// show, or a look at copies an undo could not trash, which may end in a question (a resident
    /// app waits for that end first: nothing ends it meanwhile).
    fn waits_for_user(&self) -> bool {
        self.modal.is_some()
            || !self.later.is_empty()
            || (self.checking_copies() && !self.resident())
    }

    /// The window comes back from behind the tray icon, if it is there, when something waits
    /// for the user: called after every change of the state, so that no question and no
    /// confirmation is ever left behind a hidden window.
    pub fn follow_background(&mut self) -> Vec<Effect> {
        if self.background && self.waits_for_user() {
            return self.come_back();
        }
        Vec::new()
    }

    /// A second start of the app asked this one to show its window (module `instance`): it
    /// comes back from behind the tray icon, or to the front.
    pub fn show_asked(&mut self) -> Vec<Effect> {
        self.come_back()
    }

    /// Whether the app is not to end at once: jobs run, for which it asks first
    /// ([`AppState::quit_asked`]), or it removes itself, and ends when that is done.
    pub fn asks_before_end(&self) -> bool {
        self.removing || (!self.quitting && self.jobs.active() > 0)
    }

    /// The app is asked to end with every window: 끝내기 (Ctrl+Q, 보기 ▸ 배치 ▸ 끝내기) or the
    /// clean removal (module `instance`). As the last window's close button does, it ends at
    /// once when no job runs, and asks first when jobs do, for which the window comes back from
    /// behind the tray icon, or to the front. The tray is offered only when the window is
    /// `alone`, the last one open: only the last window hides behind it (LAY-07).
    pub fn quit_asked(&mut self, alone: bool) -> Vec<Effect> {
        if self.quitting {
            return Vec::new();
        }
        let mut effects = self.ask_to_end(alone);
        if !self.quitting {
            effects.extend(self.come_back());
        }
        effects
    }

    /// The window could not make the tray icon: it stays shown, and the tray is not offered
    /// any more. The window of a resident app, which may not have shown yet
    /// ([`AppState::start_hidden`]), shows.
    pub fn tray_unavailable(&mut self) -> Vec<Effect> {
        let resident = self.resident();
        self.tray = false;
        self.background = false;
        self.background_failed = false;
        let mut effects = Vec::new();
        if resident {
            effects.extend(self.come_back());
        }
        effects.push(Effect::Notice(words::tray_unavailable().to_owned()));
        effects
    }

    /// The folders of the tabs, which rested while the window was hidden
    /// ([`AppState::folders_rest`]), are listed and watched again; the rows stay until the new
    /// listings come. A list of what is below a folder has no watch to have missed anything: one
    /// whose walk the rest cut off is walked again, and another, whole or stopped by the user,
    /// is looked at where jobs touched it.
    pub(super) fn wake_folders(&mut self) -> Vec<Effect> {
        if !std::mem::take(&mut self.folders_rest) {
            return Vec::new();
        }
        let kept = |tab: &Tab| tab.deep().is_some() && !tab.walking();
        let mut effects = self.relist(|tab| !kept(tab));
        for tab in self.panes.iter_mut().flat_map(Pane::tabs_mut) {
            if kept(tab) {
                effects.extend(tab.look_anew().map(Effect::Recheck));
            } else {
                tab.leave_when_gone();
            }
        }
        effects.extend(self.folder_preview_wakes());
        effects
    }

    /// The window shows again, from behind the tray icon or to the front, and so does what
    /// waited for that ([`AppState::wait_behind`]).
    pub(super) fn come_back(&mut self) -> Vec<Effect> {
        self.background = false;
        self.background_failed = false;
        for modal in std::mem::take(&mut self.behind) {
            self.open(modal);
        }
        let mut effects = vec![Effect::FromTray];
        effects.extend(self.wake_folders());
        effects
    }

    /// After a job ended as `work` with `report`, of which `notice` tells, if anything: while
    /// the window shows, only the notice. Behind the tray icon the jobs go on hidden while one
    /// that is not paused is left and nothing waits for the user; otherwise the window comes
    /// back. Once the last job has ended, one notification tells of it, whatever time it took,
    /// and the app ends, unless a job that ended out of sight left items it could not process:
    /// then the window comes back to show them. A resident app stays: paused jobs wait behind the
    /// icon too, and the last one that did all of it is told of as any other.
    pub(super) fn after_job(
        &mut self,
        work: JobWork,
        report: &JobReport,
        notice: Option<Notice>,
    ) -> Vec<Effect> {
        let mut effects: Vec<Effect> = Vec::new();
        if !self.background || self.quitting {
            effects.extend(notice.map(Effect::Notify));
            return effects;
        }
        if !report.failures.is_empty() {
            self.background_failed = true;
        }
        let ended = self.jobs.active() == 0;
        let stays = self.resident();
        if !ended || self.waits_for_user() {
            effects.extend(notice.map(Effect::Notify));
            if self.waits_for_user() || !(stays || self.jobs_go_on()) {
                effects.extend(self.come_back());
            }
            return effects;
        }
        if stays && !self.background_failed {
            effects.extend(notice.map(Effect::Notify));
            return effects;
        }
        let title = words::job_notice(
            work,
            report.outcome,
            top_level_count(&report.spec),
            report.failures.len(),
        )
        .unwrap_or_else(|| words::outcome(report.outcome, work));
        let detail = words::job_detail(&report.spec);
        let last = if self.background_failed {
            words::all_jobs_done_with_failures()
        } else {
            words::all_jobs_done()
        };
        let body = if detail.is_empty() {
            last.to_owned()
        } else {
            format!("{detail}\n{last}")
        };
        effects.push(Effect::Notify(Notice { title, body }));
        if self.background_failed {
            effects.extend(self.come_back());
        } else {
            effects.extend(self.begin_quit());
        }
        effects
    }
}
