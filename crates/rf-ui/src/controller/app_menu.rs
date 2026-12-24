//! The app's menu in the menu bar of macOS and its end from there (INST-05): what
//! [`rf_platform::desktop::AppMenu`] says in the language of the run, what its own items do, and
//! whether ⌘Q, 종료 of that menu and of the Dock and another program's "quit" end the app at once.
//!
//! Slint makes a menu bar for each window, with a menu in English alone, and puts it up as that
//! window becomes the active one. The app's own takes its place at the next turn of the event loop
//! ([`follow_app_menu`]).

use std::cell::RefCell;

use rf_platform::desktop::{AppMenu, AppMenuItem, AppMenuWords};

use super::beside::ready_window;
use super::{Controller, with};
use crate::i18n::{self, Lang};
use crate::removal::Offer;
use crate::state::AppState;
use crate::{windows, words};

thread_local! {
    /// The menu, and the language it speaks. It stays for the app's life.
    static MENU: RefCell<Option<(Lang, AppMenu)>> = const { RefCell::new(None) };
}

/// The menu bar holds the app's menu, in the language of the run: at every turn of the event loop,
/// before the windows are drawn. Does nothing where there is no menu bar.
pub fn follow_app_menu() {
    if !cfg!(target_os = "macos") {
        return;
    }
    let lang = i18n::lang();
    MENU.with(|kept| {
        let mut kept = kept.borrow_mut();
        if kept.as_ref().is_none_or(|(of, _)| *of != lang) {
            let words = windows::with_active(Controller::app_menu_words);
            let made = words.and_then(|words| {
                AppMenu::new(&words, |item| {
                    // Posted: the menu still shows while the item tells of itself.
                    windows::post_active(move |c| c.app_menu_chosen(item));
                })
            });
            if let Some(menu) = made {
                // Up before the one it replaces goes.
                menu.put();
                *kept = Some((lang, menu));
            }
        }
        if let Some((_, menu)) = kept.as_ref() {
            menu.put();
        }
    });
}

/// Whether the app may end at once, as the system asks it to: not while jobs run, for which the
/// window active last asks first, as at 끝내기 ([`Controller::quit_app`]). The system waits for the
/// answer, so the question comes at the next turn of the event loop.
pub(super) fn may_end() -> bool {
    windows::with_active(Controller::may_end).unwrap_or(true)
}

impl Controller {
    fn app_menu_words(&self) -> AppMenuWords {
        let removes = self.removal.borrow().as_ref().and_then(|c| c.offer);
        words::app_menu(
            self.update_facts().is_some(),
            removes == Some(Offer::DeleteCompletely),
        )
    }

    /// An item of the app's menu, over whichever window of the app is in front, a viewer's too: the
    /// main window active last comes in front with what the item shows there.
    fn app_menu_chosen(&self, item: AppMenuItem) {
        self.show_asked();
        match item {
            AppMenuItem::Updates => self.update_chosen("now"),
            AppMenuItem::Remove => self.update(AppState::removal_asked),
        }
    }

    fn may_end(&self) -> bool {
        // A window that does not show its folders yet knows of no jobs.
        if !self.has_state()
            && let Some(id) = ready_window()
        {
            return with(id, Controller::may_end).unwrap_or(true);
        }
        // Held while the state works on something that has the system run the event loop: the
        // question can wait until that is done.
        let asks = self.state.try_borrow().map_or(true, |state| {
            state.as_ref().is_some_and(AppState::asks_before_end)
        });
        if asks {
            super::post(self.id, Controller::quit_app);
        }
        !asks
    }
}

#[cfg(test)]
mod tests {
    use super::super::testkit::Bench;
    use super::*;

    #[test]
    fn the_menu_says_what_the_app_offers() {
        let all = words::app_menu(true, true);
        let name = rf_core::identity::DISPLAY_NAME;
        for said in [&all.about, &all.hide, &all.quit] {
            assert!(said.contains(name), "{said}");
        }
        assert!(all.remove.is_some_and(|remove| remove.contains(name)));
        assert!(all.updates.is_some());
        let few = words::app_menu(false, false);
        assert_eq!((few.updates, few.remove), (None, None));
        assert_eq!(few.quit, all.quit);
    }

    #[test]
    fn the_system_s_quit_waits_for_the_question_while_a_job_runs() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a temporary folder");
        let (left, right) = (dir.path().join("left"), dir.path().join("right"));
        for folder in [&left, &right] {
            std::fs::create_dir(folder).expect("a folder");
        }
        let bench = Bench::new(dir.path(), &left, &right, &[], (1280.0, 800.0));
        assert!(bench.controller().may_end(), "no job runs");
        bench.copy_runs("a.txt");
        assert!(!bench.controller().may_end());
        // What the posted work does.
        bench.controller().quit_app();
        assert!(bench.asks() && !bench.quitting());
        assert!(!bench.controller().may_end(), "the question still shows");
        bench.finish();
    }

    #[test]
    fn nothing_open_ends_at_once() {
        windows::clear();
        assert!(may_end());
    }
}
