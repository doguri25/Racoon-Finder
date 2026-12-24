//! How the [`Controller`] turns the resident mode on and off (WINX-04, MACX-06): the item 로그인할
//! 때 시작하고 트레이에 남기 (메뉴 막대에 남기 on macOS) of 보기 ▸ 설정, and the check at the start.
//!
//! It goes as the File Explorer replacement does ([`super::winx`]): what the start found and
//! whether a change is under way are the app's, the start at sign-in is made or put back on a
//! worker thread through the ledger ([`resident::settle`]), its answer goes to the app, and the
//! setting is saved only once the change has succeeded. Every window's state learns of the mode
//! with it ([`Controller::follow_resident`]): the tray icon shows, and the last window hides
//! behind it as it closes.
//!
//! While the mode is on, macOS does not start the app by itself at sign-in too, as one that ran as
//! the user signed out ([`follow_restart`]): that start would show the windows.
//!
//! At the start ([`at_start`]) a setting that is on has the start at sign-in made again when it
//! is not the one in place (the app moved), and a setting that is off has what the ledger still
//! holds of one put back, quietly.
//!
//! The start at sign-in itself (`--resident`) makes the windows without showing them
//! ([`hide_start`]): they wait behind the tray icon, and show together the first time one of
//! them does ([`show_start`], module [`super::tray`]).

use std::cell::RefCell;
use std::rc::Rc;

use super::Controller;
use super::winx::write_now;
use crate::config_file::Saver;
use crate::registration::RegistrationError;
use crate::resident::{self, Offer, ResidentError};
use crate::settings::Settings;
use crate::state::view_menu::ResidentFacts;
use crate::{windows, words};

thread_local! {
    /// The app's resident mode as the windows of this (the UI) thread see it.
    static RUN: RefCell<Run> = RefCell::new(Run::default());
}

/// What the start found, whether a change is under way, and where its answer saves the setting.
#[derive(Debug, Default)]
struct Run {
    /// `None` where the system does not offer the mode.
    offer: Option<Offer>,
    busy: bool,
    /// The windows' settings and their saver: an answer that finds no window still saves.
    keep: Option<(Rc<RefCell<Settings>>, Saver)>,
    /// The windows the start made have not shown yet.
    hidden: bool,
    /// They show now, and go where they were as the event loop makes them.
    to_place: bool,
}

/// Why the start at sign-in changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Why {
    /// The item was chosen.
    Asked,
    /// The start makes the one of a setting that is on again: only a failure is told.
    Remake,
    /// The start puts back what the ledger holds of one the setting does not ask for: nothing
    /// is told.
    Tidy,
}

/// What the app's start does about the start at sign-in, from whether the setting is on
/// (`asked`) and what it found: whether it is to be there, and why; `None` for nothing (the system
/// does not offer it or not to this copy of the app, or settings that could not be read, `asked`
/// being `None`: they do not tell what the user wants, and what is in place stays).
fn at_start(asked: Option<bool>, offer: Option<&Offer>) -> Option<(bool, Why)> {
    match (offer?, asked?) {
        (Offer::Blocked, _) => None,
        (Offer::Ready(_), true) => Some((true, Why::Remake)),
        (Offer::Ready(_), false) => Some((false, Why::Tidy)),
    }
}

/// What the answer of a change to `want` does: the setting it keeps, if any, and the notice it
/// gives, if any. A change that failed leaves the setting as it is, to try again.
fn answer(want: bool, why: Why, result: Result<(), String>) -> (Option<bool>, Option<String>) {
    match (result, why) {
        (Ok(()), Why::Asked) => {
            let text = if want {
                words::resident_on()
            } else {
                words::resident_off()
            };
            (Some(want), Some(text.to_owned()))
        }
        (Err(text), Why::Asked | Why::Remake) => (None, Some(text)),
        (Ok(()), Why::Remake | Why::Tidy) | (Err(_), Why::Tidy) => (None, None),
    }
}

/// What the start found of the mode ([`resident::detect`]), and the windows' `settings` with
/// their `saver`, for every window.
pub(super) fn set_run(offer: Option<Offer>, settings: Rc<RefCell<Settings>>, saver: Saver) {
    RUN.with(|run| {
        let mut run = run.borrow_mut();
        run.offer = offer;
        run.keep = Some((settings, saver));
    });
}

/// The system starts the app again at the next sign-in only while the app does not do so itself.
pub(super) fn follow_restart(settings: &Settings) {
    rf_platform::desktop::may_start_again_at_login(!is_on(settings));
}

fn set_busy(busy: bool) {
    RUN.with(|run| run.borrow_mut().busy = busy);
}

/// Whether the app is resident with `settings`: they say so, and this copy of the app can start
/// at sign-in (a portable copy, or one on a disk image, with the settings of an installed one
/// cannot).
pub(super) fn is_on(settings: &Settings) -> bool {
    settings.resident && RUN.with(|run| matches!(run.borrow().offer, Some(Offer::Ready(_))))
}

/// The start leaves its windows hidden behind the tray icon.
pub(super) fn hide_start() {
    RUN.with(|run| run.borrow_mut().hidden = true);
}

/// Whether the windows the start made have not shown yet.
pub(super) fn start_hidden() -> bool {
    RUN.with(|run| run.borrow().hidden)
}

/// The windows the start left hidden are to show: `true` once, for the one that shows the others.
pub(super) fn show_start() -> bool {
    RUN.with(|run| {
        let mut run = run.borrow_mut();
        let hidden = std::mem::take(&mut run.hidden);
        run.to_place |= hidden;
        hidden
    })
}

/// Whether windows the start left hidden show since the last call, and are to be placed.
pub(super) fn take_to_place() -> bool {
    RUN.with(|run| std::mem::take(&mut run.borrow_mut().to_place))
}

/// The worker made the start at sign-in be there (`want`) or not, or failed with the words of
/// `result`, on the UI thread: whatever window asked may have closed since.
fn answered(want: bool, why: Why, result: Result<(), String>) {
    set_busy(false);
    let (keep, notice) = answer(want, why, result);
    if let Some(on) = keep {
        RUN.with(|run| {
            if let Some((settings, _)) = &run.borrow().keep {
                settings.borrow_mut().resident = on;
            }
        });
        windows::for_each(Controller::follow_resident);
    }
    let told = windows::with_active(|c| {
        if keep.is_some() {
            c.save_resident();
        }
        if let Some(text) = &notice {
            c.notice(text);
        }
    });
    if told.is_none() && keep.is_some() {
        RUN.with(|run| {
            if let Some((settings, saver)) = &run.borrow().keep {
                write_now(settings, saver);
            }
        });
    }
}

/// The answer of a worker that turned the mode off, for the tests of the windows.
#[cfg(test)]
pub(super) fn turned_off() {
    answered(false, Why::Asked, Ok(()));
}

impl Controller {
    /// What the item shows now; `None` where the system does not offer the mode.
    pub(super) fn resident_facts(&self) -> Option<ResidentFacts> {
        let (offer, busy) = RUN.with(|run| {
            let run = run.borrow();
            (run.offer.clone(), run.busy)
        });
        Some(ResidentFacts {
            blocked: offer? == Offer::Blocked,
            busy,
            on: self.settings.borrow().resident,
        })
    }

    /// The item was chosen: the mode turns on, or off.
    pub(super) fn resident_chosen(&self) {
        if RUN.with(|run| run.borrow().busy) {
            return;
        }
        let on = self.settings.borrow().resident;
        self.turn_resident(!on, Why::Asked);
    }

    /// At the start ([`at_start`]).
    pub(super) fn check_resident_at_start(&self) {
        let asked = self
            .saver
            .writable()
            .then_some(self.settings.borrow().resident);
        let offer = RUN.with(|run| run.borrow().offer.clone());
        if let Some((want, why)) = at_start(asked, offer.as_ref()) {
            self.turn_resident(want, why);
        }
    }

    /// The window's state learns whether the app is resident ([`is_on`]).
    pub(super) fn follow_resident(&self) {
        let on = is_on(&self.settings.borrow());
        follow_restart(&self.settings.borrow());
        if self.state.borrow().is_some() {
            self.update(|state| state.resident_changed(on));
        }
    }

    /// Saves the settings with the windows' next save, or at once once they plan none any more
    /// (the app ends).
    fn save_resident(&self) {
        if self.ledger.borrow().closed() {
            write_now(&self.settings, &self.saver);
        } else {
            self.plan_save();
        }
    }

    /// Has the app start at sign-in (`want`), or no more, on a worker. It is not waited for: an
    /// app that ends meanwhile leaves the ledger to the next start ([`at_start`]).
    fn turn_resident(&self, want: bool, why: Why) {
        let Some(Offer::Ready(exe)) = RUN.with(|run| run.borrow().offer.clone()) else {
            return;
        };
        let paths = self
            .removal
            .borrow()
            .as_ref()
            .map(|context| context.paths.clone());
        let Some(paths) = paths else {
            return;
        };
        set_busy(true);
        let started = std::thread::Builder::new()
            .name("rf-ui-resident".to_owned())
            .spawn(move || {
                let exe = want.then_some(exe.as_path());
                let settled = resident::settle(&paths, rf_ledger::os_backend(), exe);
                let result = settled.result.map_err(|error| match error {
                    ResidentError::Registration(RegistrationError::Portable) => {
                        words::resident_blocked().to_owned()
                    }
                    other => words::resident_failed(&other.to_string()),
                });
                windows::post_app(move || answered(want, why, result));
            });
        if started.is_err() {
            set_busy(false);
            self.notice(words::background_failed());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::settings;

    #[test]
    fn the_start_makes_or_puts_back_what_the_setting_says() {
        let ready = Offer::Ready(PathBuf::from("app.exe"));
        assert_eq!(
            at_start(Some(true), Some(&ready)),
            Some((true, Why::Remake))
        );
        assert_eq!(
            at_start(Some(false), Some(&ready)),
            Some((false, Why::Tidy))
        );
        for asked in [Some(true), Some(false), None] {
            assert_eq!(at_start(asked, Some(&Offer::Blocked)), None);
            assert_eq!(at_start(asked, None), None);
        }
        // Settings that could not be read ask for nothing, and change nothing.
        assert_eq!(at_start(None, Some(&ready)), None);
    }

    #[test]
    fn an_answer_keeps_the_setting_only_when_the_change_was_made() {
        let failed = || Err("failed".to_owned());
        let some = |text: &str| Some(text.to_owned());
        assert_eq!(
            answer(true, Why::Asked, Ok(())),
            (Some(true), some(words::resident_on()))
        );
        assert_eq!(
            answer(false, Why::Asked, Ok(())),
            (Some(false), some(words::resident_off()))
        );
        for want in [true, false] {
            assert_eq!(answer(want, Why::Asked, failed()), (None, some("failed")));
        }
        // The start tells only that it could not make the one the setting asks for.
        assert_eq!(answer(true, Why::Remake, Ok(())), (None, None));
        assert_eq!(answer(true, Why::Remake, failed()), (None, some("failed")));
        assert_eq!(answer(false, Why::Tidy, Ok(())), (None, None));
        assert_eq!(answer(false, Why::Tidy, failed()), (None, None));
    }

    /// The window that asked has closed, and no other is open, when the worker's answer runs:
    /// the change is no longer under way, and the setting is saved all the same.
    #[test]
    fn an_answer_whose_window_has_closed_still_ends_the_change_and_saves() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let kept = Rc::new(RefCell::new(Settings::default()));
        let saver = Saver::new(dir.path().to_owned(), true);
        set_run(
            Some(Offer::Ready(PathBuf::from("app.exe"))),
            Rc::clone(&kept),
            saver,
        );
        assert!(windows::active().is_none());
        set_busy(true);
        answered(true, Why::Asked, Ok(()));
        assert!(!RUN.with(|run| run.borrow().busy));
        assert!(is_on(&kept.borrow()));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !settings::load(dir.path()).settings.resident {
            if Instant::now() > deadline {
                std::panic::resume_unwind(Box::new("the setting was not written"));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        // A copy that cannot start at sign-in is not resident with those settings.
        let saver = Saver::new(PathBuf::new(), false);
        set_run(Some(Offer::Blocked), Rc::clone(&kept), saver.clone());
        assert!(!is_on(&kept.borrow()));
        set_run(None, Rc::new(RefCell::new(Settings::default())), saver);
    }
}
