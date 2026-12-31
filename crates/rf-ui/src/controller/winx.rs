//! How the [`Controller`] puts the app in File Explorer's place and takes it out (WINX-01,
//! Windows only): the group 탐색기 대체 (실험적) of 보기 ▸ 설정, and the check at the start.
//!
//! The registration is the app's, not a window's: what the start found ([`set_run`]: the
//! launcher beside the app, or why there is none), whether a change is under way, and the
//! windows' settings with their saver live on the UI thread, for every window. The settings say
//! what the registration should be; they are the windows' shared ones
//! ([`Controller::settings`](super::Controller)).
//!
//! A change runs on a worker thread ([`winx::settle`]): it opens the ledger, makes or puts back
//! the registration, and tells the shell when the ledger's group changed. Its answer goes to the
//! app, not to the window that asked ([`windows::post_app`]): the change is no longer under way,
//! the setting is saved only when the change succeeded, and a notice in the window active then
//! says how it went; with no window left, the setting is still saved. A failed turn-on leaves
//! the setting off; a failed turn-off leaves it on, to try again; a failed change of the options
//! leaves it off only when nothing of a registration is left in place. Turning off needs no
//! launcher.
//!
//! 기본 탐색기를 Windows 탐색기로 되돌리기 ([`Controller::system_explorer_chosen`]) turns it off
//! whatever the setting says: also a registration that the settings know nothing of (they could not
//! be read, or the app's data was deleted).
//!
//! At the start ([`at_start`]): a setting that is on has the registration made again when it is
//! not the one in place (the app moved, or the options differ), and only a failure is told; a
//! setting that is on with no launcher beside the app has the registration put back and the
//! setting turned off, and says why; a setting that is off has whatever the ledger still holds
//! of a registration put back, quietly (a change cut short by a crash or by the app's end).

use std::cell::RefCell;
use std::rc::Rc;

use super::Controller;
use crate::config_file::Saver;
use crate::settings::{EscapeKey, Settings, WinEOpens};
use crate::state::view_menu::WinxFacts;
use crate::winx::{self, Offer, Options, WinxError};
use crate::{windows, words};

thread_local! {
    /// The app's registration as the windows of this (the UI) thread see it.
    static RUN: RefCell<Run> = RefCell::new(Run::default());
}

/// What the start found, whether a change is under way, and where its answer saves the setting.
#[derive(Debug, Default)]
struct Run {
    /// `None` where the system does not offer the replacement.
    offer: Option<Offer>,
    busy: bool,
    /// The windows' settings and their saver: an answer that finds no window still saves.
    keep: Option<(Rc<RefCell<Settings>>, Saver)>,
}

/// The registration as asked for: on or off, with its options.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Want {
    on: bool,
    win_e: bool,
    escape: EscapeKey,
}

/// Why the registration changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Why {
    /// An item of the group was chosen.
    Asked,
    /// The item that makes File Explorer the default again was chosen.
    Back,
    /// So it was, and the app had nothing in place to put back.
    BackAlready,
    /// The start makes the registration of a setting that is on again: only a failure is told.
    Remake,
    /// The start puts back what the ledger holds of a registration the setting does not ask
    /// for: nothing is told.
    Tidy,
    /// The start puts back the registration of a setting that is on, whose launcher is gone:
    /// the setting turns off, and the notice says why.
    NoLauncher,
}

/// What the start does about the registration, from whether the setting is on (`asked`) and what
/// the start found ([`winx::detect`]): whether the registration is to be on, and why; `None` for
/// nothing (the system does not offer it, a portable copy, which never changes the system, or
/// settings that could not be read, `asked` being `None`: they do not tell what the user wants,
/// and what is in place stays).
fn at_start(asked: Option<bool>, offer: Option<&Offer>) -> Option<(bool, Why)> {
    match (offer?, asked?) {
        (Offer::Portable, _) => None,
        (Offer::Ready(_), true) => Some((true, Why::Remake)),
        (Offer::NoLauncher, true) => Some((false, Why::NoLauncher)),
        (Offer::Ready(_) | Offer::NoLauncher, false) => Some((false, Why::Tidy)),
    }
}

/// What the answer of a change from `now` to `want` does: the settings it keeps, if any, and
/// the notice it gives, if any. `result` is the change's, with its words; `held` says that the
/// ledger's group still has entries afterwards.
fn answer(
    now: Want,
    want: Want,
    why: Why,
    result: Result<(), String>,
    held: bool,
) -> (Option<Want>, Option<String>) {
    match (result, why) {
        (Ok(()), Why::Asked) => {
            let text = if !want.on {
                words::winx_off()
            } else if now.on {
                words::winx_updated()
            } else {
                words::winx_on()
            };
            (Some(want), Some(text.to_owned()))
        }
        (Ok(()), Why::Back | Why::BackAlready) => (
            Some(want),
            Some(words::system_explorer(why == Why::Back).to_owned()),
        ),
        (Ok(()), Why::NoLauncher) => (Some(want), Some(words::winx_no_launcher_off().to_owned())),
        (Ok(()), Why::Remake | Why::Tidy) | (Err(_), Why::Tidy) => (None, None),
        // A turn-on, or a change of the options, that failed and left nothing in place: the
        // setting is off. Otherwise it stays, to try again.
        (Err(text), Why::Asked) => (
            (want.on && !held).then_some(Want { on: false, ..want }),
            Some(text),
        ),
        // The setting stays: the start tries again, or the user does.
        (Err(text), Why::Remake | Why::NoLauncher | Why::Back | Why::BackAlready) => {
            (None, Some(text))
        }
    }
}

/// What the start found of the replacement ([`winx::detect`]), and the windows' `settings` with
/// their `saver`, for every window.
pub(super) fn set_run(offer: Option<Offer>, settings: Rc<RefCell<Settings>>, saver: Saver) {
    RUN.with(|run| {
        let mut run = run.borrow_mut();
        run.offer = offer;
        run.keep = Some((settings, saver));
    });
}

fn set_busy(busy: bool) {
    RUN.with(|run| run.borrow_mut().busy = busy);
}

/// Puts `want` in `settings`.
fn put(settings: &RefCell<Settings>, want: Want) {
    let mut settings = settings.borrow_mut();
    settings.replace_explorer = want.on;
    settings.win_e = want.win_e;
    settings.escape_key = want.escape;
}

/// Writes `settings` at once, on a worker: no window plans the save any more (the app ends).
pub(super) fn write_now(settings: &RefCell<Settings>, saver: &Saver) {
    if let Ok(text) = settings.borrow().to_text() {
        let _ = saver.save_in_background(text, |_| {});
    }
}

/// Posts the answer of a change from `now` to `want` to the app ([`answered`]), from the worker.
fn post_answer(now: Want, want: Want, why: Why, result: Result<(), String>, held: bool) {
    windows::post_app(move || answered(now, want, why, result, held));
}

/// The worker changed the registration from `now` to `want`, or failed with the words of
/// `result`, on the UI thread: whatever window asked may have closed since. The change is no
/// longer under way, the setting is kept as [`answer`] says, through the window active now or,
/// with none left, at once, and the notice goes to that window.
fn answered(now: Want, want: Want, why: Why, result: Result<(), String>, held: bool) {
    set_busy(false);
    let (keep, notice) = answer(now, want, why, result, held);
    let told = windows::with_active(|c| {
        if let Some(keep) = keep {
            c.keep_winx(keep);
        }
        if let Some(text) = &notice {
            c.notice(text);
        }
    });
    if told.is_none()
        && let Some(keep) = keep
    {
        RUN.with(|run| {
            if let Some((settings, saver)) = &run.borrow().keep {
                put(settings, keep);
                write_now(settings, saver);
            }
        });
    }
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
        self.turn_winx(now, want, Why::Asked);
    }

    /// 기본 탐색기를 Windows 탐색기로 되돌리기 (Finder로 on macOS) was chosen: whatever the app put in
    /// the place of the system's own goes back.
    pub(super) fn system_explorer_chosen(&self) {
        if RUN.with(|run| run.borrow().busy) {
            return;
        }
        if RUN.with(|run| run.borrow().offer.is_none()) {
            return self.viewer_back();
        }
        let now = self.winx_want();
        self.turn_winx(now, Want { on: false, ..now }, Why::Back);
    }

    /// At the start ([`at_start`]): the registration the setting asks for is made again on a
    /// worker when it is not the one in place, or put back when the setting is off or the
    /// launcher is gone.
    pub(super) fn check_winx_at_start(&self) {
        let now = self.winx_want();
        let offer = RUN.with(|run| run.borrow().offer.clone());
        if let Some((on, why)) = at_start(self.saver.writable().then_some(now.on), offer.as_ref()) {
            self.turn_winx(now, Want { on, ..now }, why);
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

    /// Saves `want` as the settings: with the windows' next save, or at once once they plan
    /// none any more (the app ends).
    fn keep_winx(&self, want: Want) {
        put(&self.settings, want);
        if self.ledger.borrow().closed() {
            write_now(&self.settings, &self.saver);
        } else {
            self.plan_save();
        }
    }

    /// Changes the registration from `now` to `want` on a worker. Turning on needs the launcher
    /// beside the app; turning off does not.
    fn turn_winx(&self, now: Want, want: Want, why: Why) {
        let offer = RUN.with(|run| run.borrow().offer.clone());
        let launcher = match offer {
            Some(Offer::Ready(launcher)) => Some(launcher),
            Some(Offer::NoLauncher) if !want.on => None,
            // The menu does not offer it then.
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
        let options = launcher
            .filter(|_| want.on)
            .map(|launcher| Options::new(launcher, want.win_e, want.escape));
        set_busy(true);
        // The worker is not waited for. Should the app end while it runs, the process may end
        // with the registration part-way: the ledger records each entry before it writes it,
        // and the next start puts back, or makes again, what the setting does not say
        // ([`at_start`]).
        let started = std::thread::Builder::new()
            .name("rf-ui-winx".to_owned())
            .spawn(move || {
                let settled = winx::settle(&paths, rf_ledger::os_backend(), options.as_ref());
                if settled.changed {
                    winx::associations_changed();
                }
                let result = settled.result.map_err(|error| match error {
                    WinxError::Portable => words::winx_portable().to_owned(),
                    WinxError::NoLauncher(_) => words::winx_no_launcher().to_owned(),
                    other => words::winx_failed(&other.to_string()),
                });
                let why = if why == Why::Back && !settled.changed {
                    Why::BackAlready
                } else {
                    why
                };
                post_answer(now, want, why, result, settled.held);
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

    const OFF: Want = Want {
        on: false,
        win_e: false,
        escape: EscapeKey::Shift,
    };
    const ON: Want = Want { on: true, ..OFF };

    #[test]
    fn the_start_puts_back_what_the_setting_does_not_ask_for() {
        let ready = Offer::Ready(PathBuf::from("rf-open.exe"));
        assert_eq!(
            at_start(Some(true), Some(&ready)),
            Some((true, Why::Remake))
        );
        // On with the launcher gone: put back, and the setting turns off.
        assert_eq!(
            at_start(Some(true), Some(&Offer::NoLauncher)),
            Some((false, Why::NoLauncher))
        );
        // Off: whatever the ledger still holds goes back, quietly, launcher or not.
        assert_eq!(
            at_start(Some(false), Some(&ready)),
            Some((false, Why::Tidy))
        );
        assert_eq!(
            at_start(Some(false), Some(&Offer::NoLauncher)),
            Some((false, Why::Tidy))
        );
        assert_eq!(at_start(Some(true), Some(&Offer::Portable)), None);
        assert_eq!(at_start(Some(true), None), None);
    }

    /// Settings that could not be read are the defaults for this run: they say nothing of what
    /// the user wants, and what is in place stays, there to be put back by the next start.
    #[test]
    fn the_start_leaves_the_registration_when_the_settings_cannot_be_read() {
        let ready = Offer::Ready(PathBuf::from("rf-open.exe"));
        for offer in [&ready, &Offer::NoLauncher, &Offer::Portable] {
            assert_eq!(at_start(None, Some(offer)), None);
        }
    }

    #[test]
    fn an_answer_keeps_the_setting_only_where_the_registration_is() {
        let failed = || Err("failed".to_owned());
        let some = |text: &str| Some(text.to_owned());
        assert_eq!(
            answer(OFF, ON, Why::Asked, Ok(()), true),
            (Some(ON), some(words::winx_on()))
        );
        assert_eq!(
            answer(ON, OFF, Why::Asked, Ok(()), false),
            (Some(OFF), some(words::winx_off()))
        );
        let win_e = Want { win_e: true, ..ON };
        assert_eq!(
            answer(ON, win_e, Why::Asked, Ok(()), true),
            (Some(win_e), some(words::winx_updated()))
        );
        // A failed turn-on, or change of the options, leaves the setting off only when nothing
        // of a registration is left in place.
        assert_eq!(
            answer(OFF, ON, Why::Asked, failed(), false),
            (Some(OFF), some("failed"))
        );
        assert_eq!(
            answer(ON, win_e, Why::Asked, failed(), false),
            (Some(Want { on: false, ..win_e }), some("failed"))
        );
        assert_eq!(
            answer(ON, win_e, Why::Asked, failed(), true),
            (None, some("failed"))
        );
        // A failed turn-off leaves it on, to try again.
        assert_eq!(
            answer(ON, OFF, Why::Asked, failed(), true),
            (None, some("failed"))
        );
        // The start tells only a failure, and a launcher that is gone.
        assert_eq!(answer(ON, ON, Why::Remake, Ok(()), true), (None, None));
        assert_eq!(
            answer(ON, ON, Why::Remake, failed(), true),
            (None, some("failed"))
        );
        assert_eq!(
            answer(ON, OFF, Why::NoLauncher, Ok(()), false),
            (Some(OFF), some(words::winx_no_launcher_off()))
        );
        assert_eq!(
            answer(ON, OFF, Why::NoLauncher, failed(), true),
            (None, some("failed"))
        );
        // The way back turns the setting off and says so, or that there was nothing to put back.
        assert_eq!(
            answer(ON, OFF, Why::Back, Ok(()), false),
            (Some(OFF), some(words::system_explorer(true)))
        );
        assert_eq!(
            answer(OFF, OFF, Why::BackAlready, Ok(()), false),
            (Some(OFF), some(words::system_explorer(false)))
        );
        assert_eq!(
            answer(ON, OFF, Why::Back, failed(), true),
            (None, some("failed"))
        );
        assert_eq!(answer(OFF, OFF, Why::Tidy, Ok(()), false), (None, None));
        assert_eq!(answer(OFF, OFF, Why::Tidy, failed(), true), (None, None));
    }

    /// The window that asked has closed, and no other is open, when the worker's answer runs:
    /// the change is no longer under way, and the setting is saved all the same. (The worker
    /// itself, with the system's registry, is not run here: [`winx::settle`] has its tests.)
    #[test]
    fn an_answer_whose_window_has_closed_still_ends_the_change_and_saves() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let settings = Rc::new(RefCell::new(Settings::default()));
        let saver = Saver::new(dir.path().to_owned(), true);
        set_run(Some(Offer::NoLauncher), Rc::clone(&settings), saver);
        assert!(windows::active().is_none());
        set_busy(true);

        post_answer(OFF, ON, Why::Asked, Ok(()), true);
        assert!(RUN.with(|run| run.borrow().busy), "not run yet");
        windows::run_posted();
        assert!(!RUN.with(|run| run.borrow().busy));
        assert!(settings.borrow().replace_explorer);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !settings::load(dir.path()).settings.replace_explorer {
            if Instant::now() > deadline {
                std::panic::resume_unwind(Box::new("the setting was not written"));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        set_run(
            None,
            Rc::new(RefCell::new(Settings::default())),
            Saver::new(PathBuf::new(), false),
        );
    }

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
