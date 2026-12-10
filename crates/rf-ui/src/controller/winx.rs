//! How the [`Controller`] puts the app in File Explorer's place and takes it out (WINX-01,
//! Windows only): the group 탐색기 대체 (실험적) of 보기 ▸ 설정, and the check at the start.
//!
//! The registration is the app's, not a window's: what the start found ([`set_offer`]: the
//! launcher beside the app, or why there is none) and whether a change is under way live on
//! the UI thread, for every window. The settings say what the registration should be; they are
//! the windows' shared ones ([`Controller::settings`](super::Controller)).
//!
//! A change runs on a worker thread ([`winx::settle`]): it opens the ledger, makes or puts back
//! the registration, and tells the shell when the ledger's group changed. Its answer comes back
//! by [`post`]: the setting is saved only when the change succeeded, and a notice says how it
//! went. A failed turn-on leaves the setting off; a failed turn-off leaves it on, to try again.
//! At the start, a setting that is on has the registration made again when it is not the one in
//! place (the app moved, or the options differ), and only a failure is told.

use std::cell::RefCell;

use super::Controller;
use crate::settings::{EscapeKey, WinEOpens};
use crate::state::view_menu::WinxFacts;
use crate::ui_bridge::post;
use crate::winx::{self, Offer, Options, WinxError};
use crate::words;

thread_local! {
    /// The app's registration as the windows of this (the UI) thread see it.
    static RUN: RefCell<Run> = RefCell::new(Run::default());
}

/// What the start found, and whether a change is under way.
#[derive(Debug, Default)]
struct Run {
    /// `None` where the system does not offer the replacement.
    offer: Option<Offer>,
    busy: bool,
}

/// The registration as asked for: on or off, with its options.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Want {
    on: bool,
    win_e: bool,
    escape: EscapeKey,
}

/// What the start found of the replacement ([`winx::detect`]), for every window.
pub(super) fn set_offer(offer: Option<Offer>) {
    RUN.with(|run| run.borrow_mut().offer = offer);
}

fn set_busy(busy: bool) {
    RUN.with(|run| run.borrow_mut().busy = busy);
}

/// The number of the item of 탈출 키 ▸ that `key` is: 0 Shift, 1 Ctrl, 2 Alt, 3 none.
fn escape_number(key: EscapeKey) -> i32 {
    match key {
        EscapeKey::Shift => 0,
        EscapeKey::Ctrl => 1,
        EscapeKey::Alt => 2,
        EscapeKey::None => 3,
    }
}

/// The key whose item is number `number` ([`escape_number`]); `None` for no item.
fn escape_of(number: i32) -> Option<EscapeKey> {
    [
        EscapeKey::Shift,
        EscapeKey::Ctrl,
        EscapeKey::Alt,
        EscapeKey::None,
    ]
    .into_iter()
    .find(|&key| escape_number(key) == number)
}

/// The number of the item of Win+E로 열 곳 ▸ that `opens` is: 0 home, 1 내 PC, 2 the last folder.
fn win_e_opens_number(opens: WinEOpens) -> i32 {
    match opens {
        WinEOpens::Home => 0,
        WinEOpens::ThisPc => 1,
        WinEOpens::Last => 2,
    }
}

/// The place whose item is number `number` ([`win_e_opens_number`]); `None` for no item.
fn win_e_opens_of(number: i32) -> Option<WinEOpens> {
    [WinEOpens::Home, WinEOpens::ThisPc, WinEOpens::Last]
        .into_iter()
        .find(|&opens| win_e_opens_number(opens) == number)
}

impl Controller {
    /// What the group 탐색기 대체 (실험적) shows now; `None` where the system does not offer it.
    pub(super) fn winx_facts(&self) -> Option<WinxFacts> {
        let (blocked, busy) = RUN.with(|run| {
            let run = run.borrow();
            (run.offer.as_ref().map(Offer::blocked), run.busy)
        });
        let settings = self.settings.borrow();
        Some(WinxFacts {
            blocked: blocked?,
            busy,
            on: settings.replace_explorer,
            win_e: settings.win_e,
            escape: escape_number(settings.escape_key),
            win_e_opens: win_e_opens_number(settings.win_e_opens),
        })
    }

    /// An item of the group was chosen: `toggle` (켜기), `win-e` (Win+E도), `escape` with the
    /// number of its key, or `win-e-opens` with the number of its place.
    pub(super) fn winx_chosen(&self, what: &str, number: i32) {
        let now = self.winx_want();
        let want = match what {
            "toggle" => Want { on: !now.on, ..now },
            "win-e" => Want {
                win_e: !now.win_e,
                ..now
            },
            "escape" => match escape_of(number) {
                Some(escape) => Want { escape, ..now },
                None => return,
            },
            "win-e-opens" => {
                // The app's own choice: the registration does not change.
                if let Some(opens) = win_e_opens_of(number) {
                    self.settings.borrow_mut().win_e_opens = opens;
                    self.plan_save();
                }
                return;
            }
            _ => return,
        };
        if want == now || RUN.with(|run| run.borrow().busy) {
            return;
        }
        if !now.on && !want.on {
            // Options of a registration that is off: only the setting changes.
            self.keep_winx(want);
            return;
        }
        self.turn_winx(now, want, false);
    }

    /// At the start: a setting that is on has the registration made again on a worker when it
    /// is not the one in place. Only a failure is told.
    pub(super) fn check_winx_at_start(&self) {
        let now = self.winx_want();
        if now.on {
            self.turn_winx(now, now, true);
        }
    }

    fn winx_want(&self) -> Want {
        let settings = self.settings.borrow();
        Want {
            on: settings.replace_explorer,
            win_e: settings.win_e,
            escape: settings.escape_key,
        }
    }

    /// Saves `want` as the settings.
    fn keep_winx(&self, want: Want) {
        {
            let mut settings = self.settings.borrow_mut();
            settings.replace_explorer = want.on;
            settings.win_e = want.win_e;
            settings.escape_key = want.escape;
        }
        self.plan_save();
    }

    /// Changes the registration from `now` to `want` on a worker.
    fn turn_winx(&self, now: Want, want: Want, at_start: bool) {
        let offer = RUN.with(|run| run.borrow().offer.clone());
        let launcher = match offer {
            Some(Offer::Ready(launcher)) => launcher,
            // The menu offers nothing then; at the start, a copy without its launcher says so.
            Some(Offer::NoLauncher) => return self.notice(words::winx_no_launcher()),
            Some(Offer::Portable) | None => return,
        };
        let paths = self
            .removal
            .borrow()
            .as_ref()
            .map(|context| context.paths.clone());
        let Some(paths) = paths else {
            return;
        };
        let id = self.id;
        let options = want
            .on
            .then(|| Options::new(launcher, want.win_e, want.escape));
        set_busy(true);
        let started = std::thread::Builder::new()
            .name("rf-ui-winx".to_owned())
            .spawn(move || {
                let (result, changed) =
                    winx::settle(&paths, rf_ledger::os_backend(), options.as_ref());
                if changed {
                    winx::associations_changed();
                }
                let result = result.map_err(|error| match error {
                    WinxError::Portable => words::winx_portable().to_owned(),
                    other => words::winx_failed(&other.to_string()),
                });
                post(id, move |c| c.winx_done(now, want, at_start, result));
            });
        if started.is_err() {
            set_busy(false);
            self.notice(words::background_failed());
        }
    }

    /// The worker changed the registration from `now` to `want`, or failed with the words of
    /// `result`.
    fn winx_done(&self, now: Want, want: Want, at_start: bool, result: Result<(), String>) {
        set_busy(false);
        match result {
            Ok(()) => {
                self.keep_winx(want);
                if !at_start {
                    self.notice(if !want.on {
                        words::winx_off()
                    } else if now.on {
                        words::winx_updated()
                    } else {
                        words::winx_on()
                    });
                }
            }
            Err(text) => {
                // A turn-on that failed put back what it made: the setting is off. At the start
                // the setting stays, to try again at the next.
                if want.on && !at_start {
                    self.keep_winx(Want { on: false, ..want });
                }
                self.notice(&text);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_items_numbers_name_the_keys_and_the_places() {
        for key in [
            EscapeKey::Shift,
            EscapeKey::Ctrl,
            EscapeKey::Alt,
            EscapeKey::None,
        ] {
            assert_eq!(escape_of(escape_number(key)), Some(key));
        }
        // The order of 탈출 키 ▸: Shift, Ctrl, Alt, 없음.
        assert_eq!(escape_number(EscapeKey::Shift), 0);
        assert_eq!(escape_number(EscapeKey::None), 3);
        assert_eq!(escape_of(4), None);
        for opens in [WinEOpens::Home, WinEOpens::ThisPc, WinEOpens::Last] {
            assert_eq!(win_e_opens_of(win_e_opens_number(opens)), Some(opens));
        }
        assert_eq!(win_e_opens_number(WinEOpens::ThisPc), 1);
        assert_eq!(win_e_opens_of(-1), None);
    }
}
