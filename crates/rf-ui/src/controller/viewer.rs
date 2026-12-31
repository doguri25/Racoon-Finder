//! How the [`Controller`] makes the app the file viewer of macOS and gives the place back
//! (MACX-01): the item 다른 앱의 'Finder에서 보기'를 여기서 열기 of 보기 ▸ 설정, the item 기본 탐색기를
//! Finder로 되돌리기 there, which gives the place back whatever the setting says, and the check at
//! the start.
//!
//! It goes as the start at sign-in does ([`super::resident`]): what the start found and whether a
//! change is under way are the app's, the change is made or put back on a worker thread through the
//! ledger ([`viewer::settle`]), and the setting is saved only once the ledger has it. The start
//! never makes it: a setting that is on while another program has taken the place turns off,
//! quietly.

use std::cell::RefCell;
use std::rc::Rc;

use super::Controller;
use super::winx::write_now;
use crate::config_file::Saver;
use crate::settings::Settings;
use crate::state::view_menu::ViewerFacts;
use crate::viewer::{self, By, Offer};
use crate::{windows, words};

thread_local! {
    /// The file viewer as the windows of this (the UI) thread see it.
    static RUN: RefCell<Run> = RefCell::new(Run::default());
}

/// What the start found, whether a change is under way, and where its answer saves the setting.
#[derive(Debug, Default)]
struct Run {
    /// `None` where the system has no file viewer to choose.
    offer: Option<Offer>,
    busy: bool,
    /// The windows' settings and their saver: an answer that finds no window still saves.
    keep: Option<(Rc<RefCell<Settings>>, Saver)>,
}

/// What the start found ([`viewer::detect`]), and the windows' `settings` with their `saver`, for
/// every window.
pub(super) fn set_run(offer: Option<Offer>, settings: Rc<RefCell<Settings>>, saver: Saver) {
    RUN.with(|run| {
        *run.borrow_mut() = Run {
            offer,
            busy: false,
            keep: Some((settings, saver)),
        };
    });
}

fn set_busy(busy: bool) {
    RUN.with(|run| run.borrow_mut().busy = busy);
}

/// The notice after a change `by` someone, `on` or off or failed with the words of `result`: the
/// start gives none. `changed` says that there was something to put back.
fn notice_of(by: By, result: &Result<bool, String>, changed: bool) -> Option<String> {
    match (by, result) {
        (By::Start, _) => None,
        (By::User, Ok(true)) => Some(words::viewer_on().to_owned()),
        (By::User, Ok(false)) => Some(words::viewer_off().to_owned()),
        (By::Back, Ok(_)) => Some(words::system_explorer(changed).to_owned()),
        (By::User | By::Back, Err(text)) => Some(text.clone()),
    }
}

/// The worker is done, on the UI thread: the app is the file viewer or not (`result`), or the
/// change failed, with its words. Whatever window asked may have closed since. A change that
/// failed leaves the setting as it is.
fn answered(by: By, result: &Result<bool, String>, changed: bool) {
    set_busy(false);
    let keep = RUN.with(|run| run.borrow().keep.clone());
    if let (Ok(on), Some((settings, saver))) = (result, keep)
        && std::mem::replace(&mut settings.borrow_mut().file_viewer, *on) != *on
        && windows::with_active(Controller::save_viewer).is_none()
    {
        write_now(&settings, &saver);
    }
    if let Some(text) = notice_of(by, result, changed) {
        windows::with_active(|c| c.notice(&text));
    }
}

impl Controller {
    /// What the item shows now; `None` where the system has no file viewer to choose.
    pub(super) fn viewer_facts(&self) -> Option<ViewerFacts> {
        let (offer, busy) = RUN.with(|run| {
            let run = run.borrow();
            (run.offer, run.busy)
        });
        Some(ViewerFacts {
            blocked: offer? == Offer::NotInstalled,
            busy,
            on: self.settings.borrow().file_viewer,
        })
    }

    /// The item was chosen: the app becomes the file viewer, or gives the place back.
    pub(super) fn viewer_chosen(&self) {
        let on = self.settings.borrow().file_viewer;
        self.turn_viewer(!on, By::User);
    }

    /// 기본 탐색기를 Finder로 되돌리기 was chosen: the place is given back.
    pub(super) fn viewer_back(&self) {
        self.turn_viewer(false, By::Back);
    }

    /// At the start: what the setting says is set right. Settings that could not be read do not
    /// tell what the user wants, and what is in place stays.
    pub(super) fn check_viewer_at_start(&self) {
        if self.saver.writable() {
            let on = self.settings.borrow().file_viewer;
            self.turn_viewer(on, By::Start);
        }
    }

    /// Saves the settings with the windows' next save, or at once once they plan none any more
    /// (the app ends).
    fn save_viewer(&self) {
        if self.ledger.borrow().closed() {
            write_now(&self.settings, &self.saver);
        } else {
            self.plan_save();
        }
    }

    /// Makes the app the file viewer (`want`), or no more, on a worker. It is not waited for: an
    /// app that ends meanwhile leaves the ledger to the next start.
    fn turn_viewer(&self, want: bool, by: By) {
        // An app that the system would not find again may still give back what it took.
        let free = RUN.with(|run| {
            let run = run.borrow();
            !run.busy && (run.offer == Some(Offer::Ready) || by == By::Back && run.offer.is_some())
        });
        if !free {
            return;
        }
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
            .name("rf-ui-viewer".to_owned())
            .spawn(move || {
                let settled = viewer::settle(&paths, rf_ledger::os_backend(), want, by);
                let changed = settled.changed;
                let result = settled
                    .result
                    .map(|()| settled.held)
                    .map_err(|error| words::viewer_failed(&error.to_string()));
                windows::post_app(move || answered(by, &result, changed));
            });
        if started.is_err() {
            set_busy(false);
            self.notice(words::background_failed());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::settings;

    #[test]
    fn the_start_says_nothing_and_a_click_says_what_came_of_it() {
        let failed = Err("failed".to_owned());
        for result in [&Ok(true), &Ok(false), &failed] {
            assert_eq!(notice_of(By::Start, result, true), None);
        }
        assert_eq!(
            notice_of(By::User, &Ok(true), true).as_deref(),
            Some(words::viewer_on())
        );
        assert_eq!(
            notice_of(By::User, &Ok(false), true).as_deref(),
            Some(words::viewer_off())
        );
        assert_eq!(
            notice_of(By::User, &failed, false).as_deref(),
            Some("failed")
        );
        // The way back says whether there was anything to put back.
        for changed in [true, false] {
            assert_eq!(
                notice_of(By::Back, &Ok(false), changed).as_deref(),
                Some(words::system_explorer(changed))
            );
        }
        assert_eq!(
            notice_of(By::Back, &failed, true).as_deref(),
            Some("failed")
        );
    }

    /// With no window left the answer still ends the change, and what it changed is saved; one
    /// that failed changes nothing.
    #[test]
    fn an_answer_whose_window_has_closed_saves_what_changed() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let kept = Rc::new(RefCell::new(Settings::default()));
        let saver = Saver::new(dir.path().to_owned(), true);
        set_run(Some(Offer::Ready), Rc::clone(&kept), saver);
        assert!(windows::active().is_none());
        set_busy(true);
        answered(By::User, &Err("failed".to_owned()), false);
        assert!(!RUN.with(|run| run.borrow().busy));
        assert!(!kept.borrow().file_viewer);
        answered(By::User, &Ok(true), true);
        assert!(kept.borrow().file_viewer);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !settings::load(dir.path()).settings.file_viewer {
            assert!(Instant::now() < deadline, "the setting was not written");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
