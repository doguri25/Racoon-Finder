//! The tray icon as the windows use it (XFER-15, WINX-04): the items of its menu, the windows a
//! start at sign-in leaves behind it, and the looks whether it is there.
//!
//! A start at sign-in ([`resident::hide_start`]) makes the windows of the last run and shows
//! none: the icon shows from the first moment ([`wait_in_tray`]), and each window waits behind
//! it once its folders are found (`AppState::start_hidden`). They show together, the one active
//! last in front, the first time one of them is to ([`Controller::show_in_front`]): the user opens
//! the app, another program asks it for a place, or something waits for the user. They are
//! placed then, on the screens there are then ([`place_shown`]): at sign-in the screens may not
//! all be there yet.
//!
//! An app with no window on the screen is in the menu bar of macOS alone, not in the Dock
//! ([`follow_dock`], MACX-06): it is there again as a window shows ([`super::window_shown`]). A
//! window in the full screen of macOS leaves that before it hides ([`Controller::hide_behind`]).
//!
//! No window stays behind an icon that is not there. The system may refuse one, at sign-in above
//! all, and a taskbar made anew has none of the icons the one before had ([`watch_taskbar`]):
//! the app looks whether it is there a little after the windows hide and after a taskbar was
//! made ([`Tray::look`]), makes it again when it is not, and shows the windows when it does not
//! come.
//!
//! [`Tray::look`]: crate::notify::Tray::look

use std::io;
use std::time::Duration;

use rf_platform::desktop::{FullScreenEnd, TaskbarWatch};
use slint::ComponentHandle;
use slint::winit_030::WinitWindowAccessor;

use super::{Controller, resident, show_other_windows, window_shown, with};
use crate::MainWindow;
use crate::notify::{IconLook, TrayView};
use crate::state::{AppState, TrayCommand};
use crate::windows::{self, WindowId};

/// How long a window that leaves the full screen of macOS is waited for before it hides all the
/// same: the animation takes under a second.
const FULL_SCREEN_WAIT: Duration = Duration::from_secs(3);

/// A window that hides once it has left the full screen ([`Controller::hide_behind`]).
pub(super) struct Hiding {
    _end: FullScreenEnd,
    _wait: slint::Timer,
}

/// Hears of a taskbar made anew for as long as the watch lives: the icon it lost comes back.
pub fn watch_taskbar() -> io::Result<TaskbarWatch> {
    rf_platform::desktop::watch_taskbar(|| windows::post_active(Controller::look_at_icon))
}

/// The windows [`super::begin`] opened show, the one that was active last, `id` (`window`), in
/// front of the others (LAY-07), unless the start leaves them behind the tray icon.
pub fn show_at_start(window: &MainWindow, id: WindowId) -> Result<(), slint::PlatformError> {
    if resident::start_hidden() {
        return Ok(());
    }
    show_other_windows(id);
    window.show()?;
    window_shown(window, id);
    Ok(())
}

/// The windows a start at sign-in left hidden show, before the window system makes them: they go
/// where the settings say they were ([`super::place_window`]). Nothing at any other turn of the
/// event loop.
pub fn place_shown(event_loop: &slint::winit_030::winit::event_loop::ActiveEventLoop) {
    if resident::take_to_place() {
        super::place_window(event_loop);
    }
}

/// The app is in the Dock while a window of it shows, a minimized one too, and in the menu bar alone
/// while they all hide (macOS): after a window hides.
pub(super) fn follow_dock() {
    let mut shown = false;
    windows::for_each(|c| {
        let window = c.window.upgrade();
        shown |= window.is_some_and(|window| window.window().is_visible());
    });
    rf_platform::desktop::show_in_dock(shown);
}

impl Controller {
    /// The start leaves its windows hidden: the icon shows from now on, before any window's
    /// folders are found, which a drive that is not there yet may hold up. Without an icon the
    /// windows show after all.
    pub(super) fn wait_in_tray(&self) {
        resident::hide_start();
        let view = TrayView::of_app(rf_core::identity::DISPLAY_NAME);
        if self.tray.follow(Some(view)) {
            self.look_later();
        } else {
            resident::show_start();
        }
    }

    /// The close button of a resident app's last window before its folders are found: it hides
    /// behind the tray icon, and waits there once they are, as after a start at sign-in. `false`
    /// when there is no icon to hide behind, or the app is not resident, or ends already.
    pub(super) fn close_to_tray(&self) -> bool {
        if !resident::is_on(&self.settings.borrow())
            || !self.tray.offered()
            || self.quitting.borrow().is_some()
        {
            return false;
        }
        self.wait_in_tray();
        let hides = resident::start_hidden();
        if hides {
            self.hide_behind();
        }
        hides
    }

    /// An item of the tray icon's menu, chosen while this window was the one active last. 끝내기
    /// ends the app with every window ([`Controller::quit_app`]): a resident app has its icon
    /// while several show.
    pub(super) fn tray_chosen(&self, command: TrayCommand) {
        match command {
            TrayCommand::Quit => self.quit_app(),
            TrayCommand::Open if !self.has_state() => self.show_asked(),
            // Nothing happens before the window's folders are found: neither home nor a job is
            // known yet.
            TrayCommand::Open
            | TrayCommand::SystemFiles
            | TrayCommand::PauseAll
            | TrayCommand::ResumeAll => {
                self.update(|state| state.tray_command(command));
            }
        }
    }

    /// A second start of the app asked for its window ([`super::show_requested`]): this one, the
    /// one active last, shows in front, from behind the tray icon too, and before its folders
    /// are found.
    pub(super) fn show_asked(&self) {
        if self.has_state() {
            self.update(AppState::show_asked);
        } else {
            self.show_in_front();
        }
    }

    /// The window hides behind the tray icon (`Effect::ToTray`), only behind one that shows:
    /// one that could not be made leaves it shown, and the tray is not offered again.
    pub(super) fn hide_in_tray(&self) {
        let view = self
            .state
            .borrow()
            .as_ref()
            .and_then(|state| state.tray_view(rf_core::identity::DISPLAY_NAME));
        if !view.is_some_and(|view| self.tray.follow(Some(view))) {
            super::post(self.id, |c| c.update(AppState::tray_unavailable));
            return;
        }
        self.hide_behind();
        self.look_later();
    }

    /// The window hides behind the icon, which shows. One in the full screen of macOS, a Space of
    /// its own that would stay behind black and empty, leaves that first and hides once it has.
    fn hide_behind(&self) {
        let leaves = cfg!(target_os = "macos")
            && self.window.upgrade().is_some_and(|window| {
                let left = window.window().with_winit_window(|winit| {
                    let full = winit.fullscreen().is_some();
                    if full {
                        winit.set_fullscreen(None);
                    }
                    full
                });
                left == Some(true)
            });
        if !leaves {
            self.hide_window();
            return;
        }
        let id = self.id;
        // Posted: the notification comes from within the window's own work.
        let hide = move || {
            super::post(id, |c| {
                // Once, and not when the window was asked for meanwhile.
                if c.hiding.take().is_some() && (c.behind_tray() || resident::start_hidden()) {
                    c.hide_window();
                }
            });
        };
        let wait = slint::Timer::default();
        wait.start(slint::TimerMode::SingleShot, FULL_SCREEN_WAIT, hide);
        *self.hiding.borrow_mut() = Some(Hiding {
            _end: rf_platform::desktop::after_full_screen(hide),
            _wait: wait,
        });
    }

    /// The window shows, in front (`Effect::FromTray`). The first of those a start at sign-in
    /// left hidden has the others show too, before it.
    pub(super) fn show_in_front(&self) {
        if resident::show_start() {
            for other in windows::in_order() {
                if other != self.id {
                    with(other, Controller::show_asked);
                }
            }
        }
        let Some(window) = self.window.upgrade() else {
            return;
        };
        self.hiding.take();
        // Before it comes in front, which an app that is not in the Dock does without its menu bar,
        // and one that ⌘H hid not at all.
        rf_platform::desktop::show_in_dock(true);
        rf_platform::desktop::come_forward();
        let _ = window.show();
        window.window().with_winit_window(|winit| {
            winit.set_minimized(false);
            winit.focus_window();
        });
        window_shown(&window, self.id);
    }

    /// Looks at the icon in a while ([`Controller::look_at_icon`]), from the window active then.
    fn look_later(&self) {
        self.tray.look_later(|| {
            windows::with_active(Controller::look_at_icon);
        });
    }

    /// Looks whether the icon is there: one that is not is made again, and looked at again; one
    /// that does not come is given up, and the windows behind it show.
    pub(super) fn look_at_icon(&self) {
        match self.tray.look() {
            IconLook::Settled => {}
            IconLook::MadeAgain => self.look_later(),
            IconLook::Lost => {
                let mut waiting = resident::start_hidden();
                windows::for_each(|c| waiting |= c.behind_tray());
                if waiting {
                    windows::for_each(Controller::icon_lost);
                }
            }
        }
    }

    fn behind_tray(&self) -> bool {
        self.state
            .borrow()
            .as_ref()
            .is_some_and(AppState::background)
    }

    /// The icon does not come: the window shows and hides behind none any more, or, before its
    /// folders are found, only shows.
    fn icon_lost(&self) {
        if self.has_state() {
            self.update(AppState::tray_unavailable);
        } else {
            self.show_in_front();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::rc::Rc;

    use rf_core::VPath;
    use rf_ipc::{OpenRequest, OpenTarget, Source};

    use super::super::testkit::TrayRecord;
    use super::super::{Shared, open_windows, quit_requested};
    use super::*;
    use crate::config_file::Saver;
    use crate::jobs::Jobs;
    use crate::notify::{ICON_TRIES, Tray};
    use crate::resident::Offer;
    use crate::settings::{Session, Settings, WindowSession};
    use crate::ui_bridge;

    /// A start at sign-in with two windows, the second active last, over a tray icon that only
    /// records: made, and not shown.
    struct Start {
        window: MainWindow,
        active: WindowId,
        other: WindowId,
        sessions: Vec<(WindowId, Session)>,
        tray: Rc<TrayRecord>,
        jobs: Jobs,
        folder: VPath,
        _dir: tempfile::TempDir,
    }

    impl Start {
        fn new() -> Start {
            windows::clear();
            let dir = tempfile::tempdir().expect("a temporary folder");
            let root = dir.path().canonicalize().expect("the folder's real path");
            let jobs = Jobs::start(
                rf_vfs::Vfs::with_local_and_shell(),
                &root.join("journal"),
                |_| {},
                |_| false,
            )
            .expect("the job engine");
            let settings = Settings {
                windows: vec![WindowSession::default(), WindowSession::default()],
                active_window: 1,
                resident: true,
                ..Settings::default()
            };
            let saver = Saver::new(root.join("config"), true);
            let files = crate::files::Files::new(&root.join("inside"));
            let mut shared = Shared::new(jobs.clone(), files, settings.clone(), saver.clone());
            let tray = Rc::new(TrayRecord::default());
            tray.offered.set(true);
            shared.tray = Rc::new(Tray::new(Box::new(Rc::clone(&tray))));
            resident::set_run(
                Some(Offer::Ready(PathBuf::from("app.exe"))),
                Rc::clone(&shared.settings),
                saver,
            );
            let window = ui_bridge::new_main_window().expect("the window");
            let (active, opened) = open_windows(&window, &settings, &shared, None);
            let sessions: Vec<(WindowId, Session)> = opened
                .into_iter()
                .map(|(id, _, session)| (id, session))
                .collect();
            let other = sessions
                .iter()
                .map(|(id, _)| *id)
                .find(|id| *id != active)
                .expect("the other window");
            with(active, Controller::wait_in_tray);
            show_at_start(&window, active).expect("nothing to show");
            Start {
                window,
                active,
                other,
                sessions,
                tray,
                jobs,
                folder: VPath::local(&root).expect("a local path"),
                _dir: dir,
            }
        }

        /// The folders of every window are found.
        fn find_folders(&self) {
            for (id, session) in &self.sessions {
                let (left, right) = (self.folder.clone(), self.folder.clone());
                with(*id, |c| {
                    let utc = jiff::tz::TimeZone::UTC;
                    c.open(left, right, session.clone(), &[], None, &utc);
                });
            }
        }

        /// Whether the active window and the other one show.
        fn shown(&self) -> (bool, bool) {
            let shows = |id| {
                with(id, |c| c.window.upgrade())
                    .flatten()
                    .is_some_and(|window| window.window().is_visible())
            };
            (shows(self.active), shows(self.other))
        }

        fn end(self) {
            windows::clear();
            resident::set_run(
                None,
                Rc::new(RefCell::new(Settings::default())),
                Saver::new(PathBuf::new(), false),
            );
            drop(self.window);
            let grace = Duration::from_secs(5);
            assert!(self.jobs.close_down_with_grace(grace, grace));
        }
    }

    #[test]
    fn the_windows_of_a_hidden_start_show_together() {
        i_slint_backend_testing::init_no_event_loop();
        let start = Start::new();
        // The icon shows before any folder is found, and no window does.
        assert_eq!(
            start.tray.shown.borrow().as_ref(),
            Some(&TrayView::of_app(rf_core::identity::DISPLAY_NAME))
        );
        assert_eq!(start.shown(), (false, false));
        start.find_folders();
        assert_eq!(start.shown(), (false, false));
        for id in [start.active, start.other] {
            assert_eq!(with(id, Controller::behind_tray), Some(true));
        }
        assert_eq!(start.tray.made.get(), 1);
        assert!(!resident::take_to_place());

        // The user opens the app: both show, and both are placed as they do.
        with(start.active, |c| c.tray_chosen(TrayCommand::Open));
        assert_eq!(start.shown(), (true, true));
        for id in [start.active, start.other] {
            assert_eq!(with(id, Controller::behind_tray), Some(false));
        }
        assert_eq!(windows::active(), Some(start.active));
        assert!(resident::take_to_place());
        assert!(!resident::take_to_place());
        assert!(start.tray.shown.borrow().is_some(), "a resident app's icon");
        start.end();
    }

    /// What asks for the app before the windows' folders are found (a slow drive) shows it at
    /// once, and the windows do not hide again as their folders come.
    #[test]
    fn a_hidden_start_shows_before_its_folders_are_found() {
        let asks: [fn(&Controller); 3] = [
            Controller::show_asked,
            |c| c.tray_chosen(TrayCommand::Open),
            |c| {
                c.open_request(OpenRequest {
                    target: OpenTarget::Home,
                    select: Vec::new(),
                    source: Source::WinE,
                });
            },
        ];
        i_slint_backend_testing::init_no_event_loop();
        for ask in asks {
            let start = Start::new();
            with(start.active, ask);
            assert_eq!(start.shown(), (true, true));
            start.find_folders();
            assert_eq!(start.shown(), (true, true));
            assert_eq!(with(start.other, Controller::behind_tray), Some(false));
            start.end();
        }
    }

    #[test]
    fn an_icon_that_did_not_come_is_made_again_and_then_the_window_shows() {
        i_slint_backend_testing::init_no_event_loop();
        let start = Start::new();
        start.find_folders();
        let look = || {
            with(start.active, Controller::look_at_icon);
        };
        // It comes at the third look: nothing more is made.
        start.tray.there.set(Some(false));
        look();
        look();
        assert_eq!(start.tray.made.get(), 3);
        start.tray.there.set(Some(true));
        look();
        look();
        assert_eq!(start.tray.made.get(), 3);
        assert_eq!(start.shown(), (false, false));

        // A new taskbar has lost it, and it does not come again: it is made ten times more, and
        // then the windows show.
        start.tray.there.set(Some(false));
        for made in 1..=ICON_TRIES as usize {
            look();
            assert_eq!(start.tray.made.get(), 3 + made);
            assert_eq!(start.shown(), (false, false));
        }
        look();
        assert_eq!(start.tray.made.get(), 3 + ICON_TRIES as usize);
        assert_eq!(start.shown(), (true, true));
        // They hide behind no icon any more.
        with(start.active, |c| {
            let state = c.state.borrow();
            assert!(!state.as_ref().expect("its state").resident());
        });
        start.end();
    }

    #[test]
    fn an_icon_that_does_not_come_shows_the_windows_before_their_folders_too() {
        i_slint_backend_testing::init_no_event_loop();
        let start = Start::new();
        start.tray.there.set(Some(false));
        for _ in 0..=ICON_TRIES {
            with(start.active, Controller::look_at_icon);
        }
        assert_eq!(start.shown(), (true, true));
        start.end();
    }

    /// The tabs that show in the panes of window `id` with a load, and so a watch of the
    /// folder, under way.
    fn held(id: WindowId) -> usize {
        with(id, |c| {
            let state = c.state.borrow();
            let state = state.as_ref().expect("its state");
            let tickets = c.tickets.borrow();
            [0, 1]
                .iter()
                .filter(|side| tickets.contains_key(&state.tab(**side).generation()))
                .count()
        })
        .expect("the window")
    }

    /// A folder that is watched is in use: a drive could not be taken out while its app only
    /// waits behind the tray icon.
    #[test]
    fn a_window_behind_the_icon_holds_none_of_its_folders() {
        i_slint_backend_testing::init_no_event_loop();
        let start = Start::new();
        start.find_folders();
        assert_eq!((held(start.active), held(start.other)), (0, 0));
        with(start.active, |c| c.tray_chosen(TrayCommand::Open));
        assert_eq!((held(start.active), held(start.other)), (2, 2));

        with(start.other, Controller::close_requested);
        with(start.active, Controller::close_requested);
        assert_eq!(with(start.active, Controller::behind_tray), Some(true));
        assert_eq!(held(start.active), 0);
        with(start.active, Controller::show_asked);
        assert_eq!(held(start.active), 2);
        start.end();
    }

    #[test]
    fn the_last_window_closed_before_its_folders_are_found_waits_behind_the_icon() {
        i_slint_backend_testing::init_no_event_loop();
        let start = Start::new();
        with(start.active, |c| c.tray_chosen(TrayCommand::Open));
        with(start.other, Controller::close_requested);
        assert_eq!(windows::count(), 1);
        with(start.active, Controller::close_requested);
        assert!(!is_ending(start.active));
        assert!(!start.shown().0);
        // It stays there as its folders are found, until the user opens it.
        start.find_folders();
        assert!(!start.shown().0);
        assert_eq!(with(start.active, Controller::behind_tray), Some(true));
        with(start.active, |c| c.tray_chosen(TrayCommand::Open));
        assert!(start.shown().0);
        start.end();
    }

    /// The change of the setting comes back from its worker after the window has closed.
    #[test]
    fn a_window_that_hid_as_the_mode_went_off_ends_the_app() {
        i_slint_backend_testing::init_no_event_loop();
        let start = Start::new();
        start.find_folders();
        with(start.active, |c| c.tray_chosen(TrayCommand::Open));
        with(start.other, Controller::close_requested);
        with(start.active, Controller::close_requested);
        assert_eq!(with(start.active, Controller::behind_tray), Some(true));
        resident::turned_off();
        assert!(is_ending(start.active));
        assert_eq!(*start.tray.shown.borrow(), None);
        let worker = with(start.active, |c| c.quitting.borrow_mut().take()).flatten();
        worker.expect("the app ends").join().expect("its end");
        start.end();
    }

    /// With 밖에서 연 폴더 at 새 창, the window a start at sign-in left hidden is the new one,
    /// whether its folders were found before the request or not.
    #[test]
    fn a_place_asked_of_a_hidden_start_opens_in_its_window() {
        i_slint_backend_testing::init_no_event_loop();
        for early in [false, true] {
            let start = Start::new();
            let ask = || {
                with(start.active, |c| {
                    c.open_request(OpenRequest {
                        target: OpenTarget::ThisPc,
                        select: Vec::new(),
                        source: Source::Launcher,
                    });
                });
            };
            with(start.active, |c| {
                c.settings.borrow_mut().open_in = crate::settings::OpenIn::Window;
            });
            if early {
                ask();
                start.find_folders();
            } else {
                start.find_folders();
                ask();
            }
            windows::run_posted();
            assert_eq!(windows::count(), 2, "asked before the folders: {early}");
            assert_eq!(start.shown(), (true, true));
            // The next one opens as the setting says.
            ask();
            windows::run_posted();
            assert_eq!(windows::count(), 3, "asked before the folders: {early}");
            start.end();
        }
    }

    /// The places of one ask that do not open are told of, also when the ask is what started the
    /// app, before its window has its folders.
    #[test]
    fn places_beyond_the_most_are_told_of_at_the_start_too() {
        i_slint_backend_testing::init_no_event_loop();
        for early in [false, true] {
            let start = Start::new();
            let folder = start.folder.as_local().expect("a local path");
            let requests = (0..25)
                .map(|n| OpenRequest {
                    target: OpenTarget::Path(folder.join(format!("gone{n}"))),
                    select: Vec::new(),
                    source: Source::Start,
                })
                .collect();
            if !early {
                start.find_folders();
            }
            with(start.active, |c| c.open_requests(requests));
            if early {
                start.find_folders();
            }
            let told = crate::words::places_left_out(super::super::MOST_PLACES, 5);
            let shown = i_slint_backend_testing::ElementHandle::find_by_accessible_label(
                &start.window,
                &told,
            )
            .count();
            assert_ne!(shown, 0, "early: {early}");
            start.end();
        }
    }

    fn is_ending(id: WindowId) -> bool {
        with(id, |c| c.quitting.borrow().is_some()).expect("the window")
    }

    /// The installer's request to end finds an app whose windows have no folders yet.
    #[test]
    fn a_quit_request_before_the_folders_show_ends_the_app() {
        i_slint_backend_testing::init_no_event_loop();
        let start = Start::new();
        quit_requested();
        windows::run_posted();
        let worker = with(start.active, |c| c.quitting.borrow_mut().take()).flatten();
        worker.expect("the app ends").join().expect("its end");
        assert!(start.jobs.is_closed());
        start.end();
    }
}
