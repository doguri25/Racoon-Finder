//! The windows beside each other (LAY-07): 새 창 opens one, 창 닫기 or a window's close button
//! closes one while others stay, and what one window changes that every window shares reaches
//! the others at once: the settings, the jobs it starts, and the job panel's own window, of which
//! the app has one.

use std::rc::Rc;

use rf_core::VPath;
use slint::ComponentHandle;

use super::persist::{self, logical, shared_text};
use super::{
    Controller, Early, dress_window, find_folders, find_places, watch_winit_events, window_shown,
    with,
};
use crate::dialogs::Modal;
use crate::jobs::Started;
use crate::resolver::Question;
use crate::settings::{Look, Session, SessionPane, Settings, WindowSession};
use crate::state::windows::cascade;
use crate::state::{AppState, LEFT, SavedPlace};
use crate::windows::{self, CloseOutcome, WindowId};
use crate::{ui_bridge, words};

/// What a window that closes hands to the one that stays (LAY-07): its jobs, which that window
/// tells of from now on, their questions, which it asks, and the passwords it has forgotten.
#[derive(Debug, Default)]
pub(super) struct Inheritance {
    jobs: Vec<rf_jobs::JobId>,
    questions: Vec<Modal>,
    /// The questions that came before the window's state did.
    early: Vec<Question>,
    /// The archives whose passwords were given with 기억 off.
    lent: Vec<VPath>,
}

impl Inheritance {
    /// `state` takes what the window that closed left: its jobs first, whose ends `state`'s
    /// window tells of from now on, then their questions.
    pub(super) fn hand_to(self, state: &mut AppState) -> Vec<super::Effect> {
        let Inheritance {
            jobs,
            questions,
            early,
            lent,
        } = self;
        state.adopt_jobs(&jobs);
        state.inherit_lent(lent);
        let mut effects = state.adopt_questions(questions);
        for question in early {
            effects.extend(state.question(question));
        }
        effects
    }

    /// What a window that closed before this one's state came left to it, which this one
    /// hands on now in its turn.
    fn take(&mut self, earlier: Inheritance) {
        self.jobs.extend(earlier.jobs);
        self.questions.extend(earlier.questions);
        self.early.extend(earlier.early);
        self.lent.extend(earlier.lent);
    }
}

impl Controller {
    /// 새 창: another main window opens beside this one (LAY-07), a step down and right of it,
    /// at this window's size, on the same screen ([`cascade`]); with this window's layout,
    /// hidden items and extensions, its left pane at the folder of this window's active pane
    /// and its right pane at the other pane's ([`AppState::window_session`]). Its job panel shows
    /// the jobs under way and 최근 완료 as this one does. From then on each window keeps its own
    /// tabs, layout and place, and shares the rest.
    pub(super) fn open_beside(&self) {
        let Some((id, session)) = self.show_beside() else {
            return;
        };
        with(id, |c| {
            find_folders(id, c.loader.clone(), session, None);
            if c.places.borrow().is_empty() {
                find_places(id);
            }
        });
    }

    /// The new window of [`Controller::open_beside`], made, in the list and shown: its id, and
    /// the session its panes are to show once their folders have been looked at (a worker does
    /// that, and the state comes then).
    pub(super) fn show_beside(&self) -> Option<(WindowId, Session)> {
        self.show_beside_at(None)
    }

    /// [`Controller::show_beside`], with the new window's left pane at `left` when it is given
    /// (a place another program asked the app to open), in place of this window's active
    /// pane's folder.
    pub(super) fn show_beside_at(&self, left: Option<VPath>) -> Option<(WindowId, Session)> {
        let (Some((settings, _)), Some(main)) = (self.snapshot(), self.window.upgrade()) else {
            return None;
        };
        let (mut session, seed) = {
            let state = self.state.borrow();
            let state = state.as_ref()?;
            (state.window_session(), state.job_seed())
        };
        if let Some(folder) = left {
            session.panes[LEFT] = SessionPane {
                tabs: vec![folder],
                active: 0,
                pinned: Vec::new(),
            };
        }
        // The new window's state starts from what this one shows now, not from the last save.
        *self.settings.borrow_mut() = settings.clone();
        self.shared_sent.replace(shared_text(&settings));
        let kept = *self.window_kept.borrow();
        let screens = persist::screens_of(&main)
            .or_else(|| self.panel.screens.borrow().clone())
            .unwrap_or_default();
        let placed = cascade(
            SavedPlace {
                // A window the user has not moved yet is where the system put it.
                position: kept.position().or_else(|| persist::outer_position(&main)),
                size: kept.size(),
                maximized: kept.maximized(),
            },
            &screens,
        );
        let mut part = WindowSession {
            window: placed.size.or(self.own_part.borrow().window),
            window_at: placed.position,
            ..WindowSession::default()
        };
        part.set_session(&session);
        let Ok(window) = ui_bridge::new_main_window() else {
            self.notice(words::background_failed());
            return None;
        };
        window.set_app_title(rf_core::identity::DISPLAY_NAME.into());
        let offer = self
            .removal
            .borrow()
            .as_ref()
            .and_then(|context| context.offer);
        dress_window(&window, &settings, &part, offer);
        let id = windows::reserve();
        let controller = Rc::new(Controller::with_shared(&window, id, &part, self.shared()));
        controller
            .early
            .borrow_mut()
            .push(Early::Seed(Box::new(seed)));
        controller.places.replace(self.places.borrow().clone());
        controller.converts_media.set(self.converts_media.get());
        windows::insert(id, Some(&window), Rc::clone(&controller));
        super::connect(&window, id);
        window.invoke_show_theme();
        watch_winit_events(&window, id);
        if !screens.is_empty() {
            controller.place_window(&screens);
        } else if let Some((width, height)) = placed.size {
            window
                .window()
                .set_size(slint::LogicalSize::new(logical(width), logical(height)));
        }
        if window.show().is_err() {
            // A window that cannot show is none: it leaves the list, and the window that was
            // active before it is again.
            windows::close(id);
            self.notice(words::background_failed());
            return None;
        }
        window_shown(&window, id);
        Some((id, session))
    }

    /// 창 닫기 from the window's key or menu: the window closes on the next turn of the event
    /// loop, as by its close button, once the change that asked for it has been carried out.
    /// Closed in the middle of that change, the rest of it would run for a window that has
    /// gone: its redraw would show its job window again, with no window to belong to.
    pub(super) fn close_later(&self) {
        let id = self.id;
        slint::Timer::single_shot(std::time::Duration::ZERO, move || {
            with(id, Controller::close_requested);
        });
    }

    /// 끝내기 from the window's key or menu: the app ends with every window on the next turn of
    /// the event loop ([`Controller::quit_app`]), once the change that asked for it has been
    /// carried out, as [`Controller::close_later`] closes a window.
    pub(super) fn quit_later(&self) {
        let id = self.id;
        slint::Timer::single_shot(std::time::Duration::ZERO, move || {
            with(id, Controller::quit_app);
        });
    }

    /// The app is asked to end with every window, in this window: 끝내기, or the clean
    /// removal's request ([`super::quit_requested`]). With no job running it ends at once; else
    /// this window asks first, as the last window's close button does, and offers the tray only
    /// when it is the last window open ([`AppState::quit_asked`]). The end keeps every window
    /// open then ([`Controller::final_settings`], LAY-07), where closing them one by one keeps
    /// only the last.
    ///
    /// A window that does not show its folders yet cannot ask: one that does asks in its place,
    /// and with none nothing can be under way, so the app ends.
    pub(super) fn quit_app(&self) {
        if !self.has_state() {
            match ready_window() {
                Some(id) => {
                    with(id, Controller::quit_app);
                }
                None => self.quit(),
            }
            return;
        }
        let alone = windows::count() <= 1;
        self.update(|state| state.quit_asked(alone));
    }

    /// 창 닫기, and the window's close button. With other windows open, only this one closes
    /// ([`Controller::close_beside`]); the last one ends the app as the close button always has:
    /// it asks first while jobs run, and offers the tray where it may. A resident app's hides.
    pub(super) fn close_requested(&self) {
        if windows::count() > 1 && windows::others(self.id).len() + 1 == windows::count() {
            self.close_beside();
            return;
        }
        if self.state.borrow().is_none() {
            // Nothing shows yet, so nothing can be under way.
            if !self.close_to_tray() {
                self.quit();
            }
            return;
        }
        self.update(AppState::request_close);
    }

    /// This window closes while others stay (LAY-07). Its jobs go on: the window that was
    /// active last of the others that show their folders takes them ([`ready_window`]), tells
    /// of their ends and asks their questions, with undo there as here; the job panel's own
    /// window, if this window showed it, opens there where it was, if that window's layout has
    /// it. No question about the running jobs: the app goes on. What this window showed (its
    /// tabs, layout and place) goes with it: the settings keep the windows open at the app's
    /// end.
    fn close_beside(&self) {
        let mut inheritance = Inheritance::default();
        // The places other programs asked this window to open before it showed its folders:
        // the heir opens them.
        let mut asked = Vec::new();
        let mut left_out = Vec::new();
        for early in self.early.take() {
            match early {
                Early::Question(question) => inheritance.early.push(question),
                Early::Inherit(earlier) => inheritance.take(*earlier),
                Early::Asked { request, among, .. } => asked.push((request, among)),
                Early::LeftOut(left) => left_out.push(left),
                Early::Event(_) | Early::Seed(_) | Early::Started(_) | Early::Select(_) => {}
            }
        }
        if let Some(state) = self.state.borrow_mut().as_mut() {
            inheritance.jobs.extend(state.own_jobs());
            inheritance.questions.extend(state.take_questions());
            inheritance.lent.extend(state.take_lent());
        }
        let had_job_window = self.shows_job_window();
        self.hide_job_window();
        self.hide_window();
        let CloseOutcome::Others { next } = windows::close(self.id) else {
            return;
        };
        // The heir's change saves the settings without this window.
        let ready = ready_window();
        with(ready.unwrap_or(next), |heir| {
            heir.inherit(inheritance);
            for (request, among) in asked {
                heir.open_request_as(request, among);
            }
            for left in left_out {
                heir.tell_left_out(left);
            }
        });
        if ready.is_none() {
            // No window left shows its folders to make that change: the heir plans the save
            // all the same, with what the windows shared last.
            with(next, Controller::plan_save_unshown);
        }
        if had_job_window {
            pass_job_window();
        }
    }

    /// Whether the window shows its folders: its state has come.
    pub(super) fn has_state(&self) -> bool {
        self.state.borrow().is_some()
    }

    /// The jobs and questions of a window that closed are this window's now ([`Inheritance`]).
    /// Before this window's state has come they wait, all of them, with the engine's other
    /// early news, and the state takes them as it comes ([`Controller::open`]).
    fn inherit(&self, inheritance: Inheritance) {
        if !self.has_state() {
            self.early
                .borrow_mut()
                .push(Early::Inherit(Box::new(inheritance)));
            return;
        }
        self.update(|state| inheritance.hand_to(state));
    }

    /// This window started the job `started`: the other windows show its row too, and leave its
    /// end to this one.
    pub(super) fn tell_started(&self, started: &Started) {
        for other in windows::others(self.id) {
            with(other, |c| c.started_elsewhere(started.clone()));
        }
    }

    /// Another window started the job `started`.
    fn started_elsewhere(&self, started: Started) {
        if self.state.borrow().is_none() {
            self.early.borrow_mut().push(Early::Started(started));
            return;
        }
        self.light_started(&started, false);
        if let Some(state) = self.state.borrow_mut().as_mut() {
            state.track_other(started);
        }
        self.redraw_jobs(false);
    }

    /// Whether this window shows the job panel's own window now.
    pub(super) fn shows_job_window(&self) -> bool {
        self.panel
            .window
            .borrow()
            .as_ref()
            .is_some_and(|own| own.window().is_visible())
    }

    /// The job panel's own window hides, as its window closes.
    fn hide_job_window(&self) {
        if let Some(own) = self.panel.window.borrow().as_ref() {
            let _ = own.hide();
        }
        self.panel.owned.set(false);
        self.panel.hand_back.set(None);
    }

    /// What this window's change left of the settings, `settings`: when what the windows share
    /// of them changed, every other window takes it at once ([`Controller::take_shared`]), so
    /// that no window saves an old copy of it over a newer one. The settings the windows keep
    /// in common are this window's from now on. Nothing with one window, and nothing while
    /// another window's change is being taken.
    pub(super) fn share_settings(&self, settings: &Settings) {
        if windows::count() < 2 || SHARING.with(std::cell::Cell::get) {
            return;
        }
        let Some(text) = shared_text(settings) else {
            return;
        };
        if self.shared_sent.borrow().as_deref() == Some(text.as_str()) {
            return;
        }
        self.shared_sent.replace(Some(text.clone()));
        *self.settings.borrow_mut() = settings.clone();
        SHARING.with(|sharing| sharing.set(true));
        for other in windows::others(self.id) {
            with(other, |c| c.take_shared(settings, &text));
        }
        SHARING.with(|sharing| sharing.set(false));
    }

    /// Another window changed what the windows share of the settings, to `settings` (`text`):
    /// this window shows it at once, its look and its choices, and keeps its own tabs, layout
    /// and place. Its language is not among them: the window that chose it gives it to every
    /// window itself, words and all ([`Controller::choose_language`]).
    fn take_shared(&self, settings: &Settings, text: &str) {
        self.shared_sent.replace(Some(text.to_owned()));
        self.show_look(settings.look());
        if self.state.borrow().is_some() {
            self.update(|state| state.take_shared(settings));
        }
    }

    /// The window and the job panel's own window show `look`, chosen in another window.
    fn show_look(&self, look: Look) {
        if self.look.get() == look {
            return;
        }
        let moves_so = self.look.replace(look).motion == look.motion;
        let theme = persist::theme_number(look.theme);
        let density = persist::density_number(look.density);
        let percent = i32::from(look.font_scale.percent());
        if let Some(window) = self.window.upgrade() {
            window.set_theme_choice(theme);
            window.set_light_motion(persist::motion_number(look.motion));
            window.set_density(density);
            window.set_font_scale(percent);
        }
        if !moves_so {
            self.light_motion_chosen();
        }
        if let Some(own) = self.panel.window.borrow().as_ref() {
            own.set_theme_choice(theme);
            own.set_density(density);
            own.set_font_scale(percent);
        }
        if let Some(own) = self.photos.window() {
            own.set_theme_choice(theme);
            own.set_density(density);
            own.set_font_scale(percent);
        }
        if let Some(own) = self.text.window() {
            own.set_theme_choice(theme);
            own.set_density(density);
            own.set_font_scale(percent);
        }
        if let Some(own) = self.pdf.window() {
            own.set_theme_choice(theme);
            own.set_density(density);
            own.set_font_scale(percent);
        }
        if let Some(own) = self.compare.window() {
            own.set_theme_choice(theme);
            own.set_density(density);
            own.set_font_scale(percent);
        }
        if let Some(own) = self.dups.window() {
            own.set_theme_choice(theme);
            own.set_density(density);
            own.set_font_scale(percent);
        }
        if let Some(own) = self.usage.window() {
            own.set_theme_choice(theme);
            own.set_density(density);
            own.set_font_scale(percent);
        }
    }

    /// Whether this window's layout asks for the job panel's own window now.
    fn wants_job_window(&self) -> bool {
        self.state.borrow().as_ref().is_some_and(|state| {
            state.layout().jobs_window && !state.background() && !state.quitting()
        })
    }
}

thread_local! {
    /// A window's change of the shared settings is being taken by the others
    /// ([`Controller::share_settings`]): they do not tell it on.
    static SHARING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The window that was active last of those that show their folders (their state has come);
/// `None` while none does. A window still looking at its folders can show no question yet: one
/// that shows its folders asks at once, and a job waits for no worker that may be slow to
/// answer. A closing window's jobs and questions go to it ([`Controller::close_requested`]), as
/// a job's question does ([`super::ask_question`]), and it makes the saves of the settings,
/// whose shared part it shows.
pub(super) fn ready_window() -> Option<WindowId> {
    windows::by_activity()
        .into_iter()
        .find(|id| with(*id, Controller::has_state).unwrap_or(false))
}

/// Whether a window other than `id` shows the job panel's own window: the app has one.
pub(super) fn job_window_elsewhere(id: WindowId) -> bool {
    windows::others(id)
        .into_iter()
        .any(|other| with(other, Controller::shows_job_window).unwrap_or(false))
}

/// The job panel's own window went with the window that showed it (it closed, or its layout
/// put the panel back under its panes): the window active last of those whose layout has one
/// opens it, where it was.
pub(super) fn pass_job_window() {
    for id in windows::by_activity() {
        let taken = with(id, |c| {
            if c.wants_job_window() && !c.shows_job_window() {
                c.place_job_panel();
            }
            c.shows_job_window()
        })
        .unwrap_or(false);
        if taken {
            return;
        }
    }
}

#[cfg(test)]
mod tests;
