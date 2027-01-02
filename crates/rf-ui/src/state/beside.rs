//! What a window's state gives and takes when the app has more than one window (LAY-07): the
//! session a new window opens with, the settings every window shares, the jobs another window
//! started, and what a window that closes hands to the one that stays.

use std::collections::VecDeque;

use rf_jobs::{JobId, JobReport};

use super::{AppState, Effect, LEFT, RIGHT, ViewStore};
use crate::dialogs::Modal;
use crate::jobs::{JobRows, RecentJobs, Started};
use crate::pane::Pane;
use crate::settings::{Session, SessionPane, Settings};

/// What a new window's job panel starts with: the jobs that have not ended, all of them another
/// window's there, and 최근 완료.
#[derive(Clone, Debug)]
pub struct JobSeed {
    rows: JobRows,
    recent: RecentJobs,
}

impl AppState {
    /// The session a new window opens with (새 창): its left pane at the folder of this window's
    /// active pane and its right pane at the other pane's, one tab each, the left one active;
    /// the layout, the hidden items and the extensions as this window has them. The new window
    /// keeps them as its own from then on.
    pub fn window_session(&self) -> Session {
        let folder = |side: usize| SessionPane {
            tabs: vec![
                self.tab(side)
                    .stands_in_for()
                    .unwrap_or(self.tab(side).location())
                    .clone(),
            ],
            active: 0,
            pinned: Vec::new(),
        };
        let active = self.active;
        Session {
            panes: [folder(active), folder(RIGHT - active)],
            active_pane: LEFT,
            show_hidden: self.show_hidden,
            hide_extensions: !self.show_extensions,
            layout: self.layout,
        }
    }

    /// What every window shares of `settings`, which another window changed: the recent
    /// targets, the sidebar's favorites and recent folders (what differs only:
    /// [`AppState::take_shared_sidebar`]), the folders' views and the choices of 보기 ▸ 설정.
    /// The look and the language are the window's ([`crate::controller`]); the tabs, the layout
    /// and the place are this window's own and stay.
    pub fn take_shared(&mut self, settings: &Settings) -> Vec<Effect> {
        self.set_recent_targets(settings.recent());
        let mut effects = self.take_shared_sidebar(settings);
        self.take_views(settings.views());
        self.set_drag_default(settings.drag_default);
        self.set_move_undo_toast(settings.move_undo_toast);
        self.set_on_error(settings.on_error);
        // The engine is one for every window: the one that changed them told it.
        self.set_transfer_settings(settings.transfers);
        self.set_rename_settings(settings.rename.clone());
        self.set_pick_start(settings.pick_start);
        self.set_open_in(settings.open_in);
        self.set_system_menu_first(settings.system_menu_first);
        self.set_show_thumbnails(settings.show_thumbnails);
        self.set_system_icons(settings.system_icons);
        self.set_long_press(settings.long_press);
        self.set_long_press_ms(settings.long_press_ms);
        self.set_checkbox_select(settings.checkbox_select);
        self.set_mark_split_names(settings.mark_split_names);
        self.set_filter_by(settings.filter_by);
        self.set_flat(settings.flat_view);
        self.set_photo_settings(settings.photos);
        self.set_text_settings(settings.text);
        self.set_pdf_settings(settings.pdf);
        effects.extend(self.set_ai_settings(settings.ai.clone()));
        effects.extend(self.set_media_settings(settings.media));
        effects.extend(self.change_archive_settings(settings.archives));
        effects
    }

    /// The views remembered per folder as another window left them, `views`: a tab whose
    /// folder's view changed there shows it at once, as the tabs of that window at the folder
    /// do; [`AppState::settle_views`], after the change, gives it the view.
    fn take_views(&mut self, views: ViewStore) {
        for tab in self.panes.iter_mut().flat_map(Pane::tabs_mut) {
            if self.views.view_seen(tab.location()) != views.view_seen(tab.location()) {
                tab.unsettle_view();
            }
        }
        self.set_views(views);
    }

    /// The job panel of a new window: the jobs under way and 최근 완료 as this window has them.
    pub fn job_seed(&self) -> JobSeed {
        JobSeed {
            rows: self.jobs.for_other_window(),
            recent: self.recent_jobs.clone(),
        }
    }

    /// Takes `seed` as this new window's job panel ([`AppState::job_seed`]), before any event
    /// of the engine. The rows run in the lanes of the same engine.
    pub fn seed_jobs(&mut self, seed: JobSeed) {
        self.jobs = seed.rows;
        self.recent_jobs = seed.recent;
    }

    /// The jobs under way, for the light of a window that opens while they run
    /// ([`JobRows::under_way`](crate::jobs::JobRows::under_way)).
    pub fn jobs_under_way(&self) -> Vec<(Started, bool)> {
        self.jobs.under_way()
    }

    /// Another window started the job `started`: its row shows here too, and that window tells
    /// of its end.
    pub fn track_other(&mut self, started: Started) {
        self.jobs.track_other(started);
    }

    /// The jobs this window started (or took over), which have not ended: a window that closes
    /// hands them to the one that stays ([`AppState::adopt_jobs`]).
    pub fn own_jobs(&self) -> Vec<JobId> {
        self.jobs.own()
    }

    /// The jobs `ids` of a window that closed are this window's now: it tells of their ends.
    pub fn adopt_jobs(&mut self, ids: &[JobId]) {
        self.jobs.adopt(ids);
    }

    /// The questions of the jobs that this window shows or keeps for later, and the offer of the
    /// jobs the last run left, which a window that closes hands to the one that stays
    /// ([`AppState::adopt_questions`]): unanswered, a job would wait for ever.
    pub fn take_questions(&mut self) -> Vec<Modal> {
        let asks =
            |modal: &Modal| modal.question().is_some() || matches!(modal, Modal::Recovery(_));
        let (asked, kept): (Vec<Modal>, Vec<Modal>) = std::mem::take(&mut self.later)
            .into_iter()
            .partition(|modal| asks(modal));
        self.later = VecDeque::from(kept);
        let mut taken = Vec::new();
        if self.modal.as_ref().is_some_and(asks) {
            taken.extend(self.modal.take());
            // What waited behind it shows now, as after an answer.
            self.modal = self.later.pop_front();
        }
        taken.extend(asked);
        taken
    }

    /// The questions a window that closed left ([`AppState::take_questions`]): each shows here
    /// once the windows before it have closed.
    pub fn adopt_questions(&mut self, modals: Vec<Modal>) -> Vec<Effect> {
        if modals.is_empty() || (self.quitting && !self.removing) {
            return Vec::new();
        }
        for modal in modals {
            self.open(modal);
        }
        self.follow_background()
    }

    /// A job another window started ended: this window's lists of the folders it touched show
    /// what it did, and the room left is read again. The window that started it tells of it
    /// (the toast, the selection, the notification).
    pub(super) fn other_job_ended(&mut self, report: &JobReport) -> Vec<Effect> {
        self.waiting_follow(report);
        let mut effects = self.follow_renames(report, true);
        let touched = super::jobs::touched_folders(report);
        effects.extend(self.folders_changed(&touched));
        effects.extend(self.items_changed(report, &[]));
        effects.extend(self.archives_changed(report));
        effects.extend(self.trash_changed(report));
        if !self.quitting {
            effects.push(self.space_to_read(&touched));
        }
        effects
    }
}
