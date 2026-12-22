//! The system's notifications and the tray icon, as the window uses them (XFER-14, XFER-15).
//!
//! The state decides what to tell and when ([`Effect::Notify`](crate::state::Effect::Notify),
//! and the tray icon's view while the window is hidden); this module carries it out behind two
//! traits, so that the code that does can be tested with fakes:
//!
//! - [`Notifier`] shows a [`Notice`]. [`OsNotifier`] hands each one to a worker thread of its
//!   own, which calls the system ([`rf_platform::desktop::notify`]); a notification the system
//!   does not show is only logged, and the app goes on. The app's end waits a little for the
//!   ones on their way ([`Notifier::wait_idle`]), so that the last one is not cut off.
//! - [`TrayHost`] shows the tray icon with a [`TrayView`], or takes it away; [`Tray`] tells it
//!   only of a change, so that a redraw does not rebuild the system's menu each time.
//!   [`SlintTray`] is the window's own: Slint's `SystemTrayIcon` (`ui/tray.slint`).

use std::cell::{Cell, RefCell};
use std::fmt;
use std::io;
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

use crate::JobTray;
use crate::state::TrayCommand;
use crate::ui_bridge;

/// A job that took longer than this is told of by a notification when it ends while the window
/// is not in front, or hidden behind the tray icon.
pub const NOTIFY_AFTER: Duration = Duration::from_secs(10);

/// How long after the tray icon was asked for the app looks whether it is there ([`Tray::look`]).
pub const ICON_LOOK: Duration = Duration::from_secs(3);

/// How many times in a row an icon that is not there is made again: with [`ICON_LOOK`], half a
/// minute, which a taskbar that starts at sign-in has.
pub const ICON_TRIES: u32 = 10;

/// How long the app's end waits for the notifications still on their way to the system.
pub const NOTICE_WAIT: Duration = Duration::from_secs(2);

/// What a notification says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub body: String,
}

/// What shows notifications: the system ([`OsNotifier`]), or a fake in tests.
pub trait Notifier {
    /// Shows `notice` without waiting for it.
    fn notify(&self, notice: Notice);

    /// Waits up to `timeout` for the notifications on their way; `true` once none is left.
    fn wait_idle(&self, timeout: Duration) -> bool;
}

/// The system's own call: shows a notification with a title and a body, blocking.
type SystemCall = dyn Fn(&str, &str) -> io::Result<()> + Send + Sync;

/// Shows notifications through `send` ([`rf_platform::desktop::notify`] in the app), each on a
/// worker thread of its own. Clones share the count of those on their way.
#[derive(Clone)]
pub struct OsNotifier {
    send: Arc<SystemCall>,
    /// The notifications on their way, and the signal of one that is done.
    pending: Arc<(Mutex<usize>, Condvar)>,
}

impl fmt::Debug for OsNotifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OsNotifier").finish_non_exhaustive()
    }
}

impl OsNotifier {
    pub fn new(send: impl Fn(&str, &str) -> io::Result<()> + Send + Sync + 'static) -> OsNotifier {
        OsNotifier {
            send: Arc::new(send),
            pending: Arc::new((Mutex::new(0), Condvar::new())),
        }
    }

    /// The system's notifications ([`rf_platform::desktop::notify`]), under `app_id` on Windows
    /// ([`rf_platform::desktop::notification_app_id`]).
    pub fn system(app_id: Option<&'static str>) -> OsNotifier {
        OsNotifier::new(move |title, body| rf_platform::desktop::notify(app_id, title, body))
    }

    /// One more notification on its way (`1`), or one less (`-1`).
    fn count(&self, step: isize) {
        let (count, done) = &*self.pending;
        let mut count = count.lock().unwrap_or_else(PoisonError::into_inner);
        *count = count.saturating_add_signed(step);
        if *count == 0 {
            done.notify_all();
        }
    }
}

impl Notifier for OsNotifier {
    fn notify(&self, notice: Notice) {
        self.count(1);
        let worker = self.clone();
        let started = std::thread::Builder::new()
            .name("rf-ui-notice".to_owned())
            .spawn(move || {
                if let Err(error) = (worker.send)(&notice.title, &notice.body) {
                    log_failure(&error);
                }
                worker.count(-1);
            });
        if let Err(error) = started {
            log_failure(&error);
            self.count(-1);
        }
    }

    fn wait_idle(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let (count, done) = &*self.pending;
        let mut count = count.lock().unwrap_or_else(PoisonError::into_inner);
        while *count > 0 {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            count = done
                .wait_timeout(count, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        true
    }
}

/// Notes that a notification did not show. Nothing else is to be done about it: the job panel's
/// 최근 완료 tells the same.
#[expect(
    clippy::print_stderr,
    reason = "the app has no log of its own yet; Slint's own messages go to the same place"
)]
fn log_failure(error: &io::Error) {
    if error.kind() != io::ErrorKind::Unsupported {
        eprintln!("notification not shown: {error}");
    }
}

/// What the tray icon shows while the window is hidden and its jobs go on, and while a resident
/// app runs (WINX-04).
#[derive(Clone, Debug, PartialEq)]
pub struct TrayView {
    /// The tooltip: the app, and how far the jobs have got ([`crate::words::tray_status`]).
    pub status: String,
    /// The text beside the icon in the macOS menu bar: the first job's percent.
    pub label: String,
    /// Jobs go on behind the icon: the menu offers to pause them, or to go on.
    pub jobs: bool,
    /// Every job is paused: the menu offers 모두 계속 instead of 모두 일시정지.
    pub all_paused: bool,
}

impl TrayView {
    /// The app `name` alone, without a job behind the icon.
    pub fn of_app(name: &str) -> TrayView {
        TrayView {
            status: name.to_owned(),
            label: String::new(),
            jobs: false,
            all_paused: false,
        }
    }
}

/// What a look at the tray icon found ([`Tray::look`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconLook {
    /// It is there, or none is to show, or the system does not tell.
    Settled,
    /// It was not there, and was made again: to be looked at again.
    MadeAgain,
    /// It does not come, however often it is made.
    Lost,
}

/// What shows the tray icon: the window's tray component, or a fake in tests.
pub trait TrayHost {
    /// Shows the icon with `view`, or shows `view` on the icon that shows; `false` when it
    /// could not be made, so that the window does not hide behind no icon.
    fn show(&self, view: &TrayView) -> bool;

    /// Takes the icon away.
    fn hide(&self);

    /// The language changed (I18N-01): the icon's menu takes its words in the new one.
    fn reword(&self) {}

    /// Whether the system has a tray at all.
    fn offered(&self) -> bool {
        rf_platform::desktop::TRAY
    }

    /// Whether the system has the icon that shows; `None` where it does not tell.
    fn there(&self) -> Option<bool> {
        None
    }
}

/// A host the window shares with its tests.
impl<T: TrayHost + ?Sized> TrayHost for Rc<T> {
    fn show(&self, view: &TrayView) -> bool {
        (**self).show(view)
    }

    fn hide(&self) {
        (**self).hide();
    }

    fn reword(&self) {
        (**self).reword();
    }

    fn offered(&self) -> bool {
        (**self).offered()
    }

    fn there(&self) -> Option<bool> {
        (**self).there()
    }
}

/// Keeps the tray icon as the state wants it ([`Tray::follow`]), telling its host only of what
/// changed.
pub struct Tray {
    host: Box<dyn TrayHost>,
    shown: RefCell<Option<TrayView>>,
    /// How many times in a row the icon was made again ([`Tray::look`]).
    tries: Cell<u32>,
    /// The next look at it.
    timer: slint::Timer,
}

impl fmt::Debug for Tray {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tray")
            .field("shown", &self.shown)
            .finish_non_exhaustive()
    }
}

impl Tray {
    pub fn new(host: Box<dyn TrayHost>) -> Tray {
        Tray {
            host,
            shown: RefCell::new(None),
            tries: Cell::new(0),
            timer: slint::Timer::default(),
        }
    }

    /// Whether the system has a tray at all.
    pub fn offered(&self) -> bool {
        self.host.offered()
    }

    /// Looks whether the icon that shows is there, [`ICON_LOOK`] after it was asked for: the
    /// system may not have taken it (at sign-in, before the taskbar is ready), or have lost it
    /// (File Explorer started again). One that is not there is made again, [`ICON_TRIES`] times
    /// in a row at most.
    pub fn look(&self) -> IconLook {
        if !self.showing() || self.host.there() != Some(false) {
            self.tries.set(0);
            return IconLook::Settled;
        }
        if self.tries.get() >= ICON_TRIES {
            self.tries.set(0);
            return IconLook::Lost;
        }
        self.tries.set(self.tries.get() + 1);
        self.remake();
        IconLook::MadeAgain
    }

    /// Makes the icon that shows again; `false` when it could not be, or when none shows.
    pub fn remake(&self) -> bool {
        let Some(view) = self.shown.borrow().clone() else {
            return false;
        };
        self.host.hide();
        self.host.show(&view)
    }

    /// Calls `look` in [`ICON_LOOK`]'s time, in place of any call still to come.
    pub fn look_later(&self, look: impl FnMut() + 'static) {
        self.timer
            .start(slint::TimerMode::SingleShot, ICON_LOOK, look);
    }

    /// Shows the icon with `view`, or with `None` takes it away; nothing when that is what
    /// shows already. `false` when the icon could not be shown: nothing is noted then, and the
    /// next call tries again.
    pub fn follow(&self, view: Option<TrayView>) -> bool {
        let mut shown = self.shown.borrow_mut();
        if *shown == view {
            return true;
        }
        let done = if let Some(view) = &view {
            self.host.show(view)
        } else {
            self.host.hide();
            true
        };
        if done {
            *shown = view;
        }
        done
    }

    /// Whether the icon shows.
    pub fn showing(&self) -> bool {
        self.shown.borrow().is_some()
    }

    /// The language changed (I18N-01): the icon's menu, while it shows, takes its words in the
    /// new one. Its view, made in it at the next [`Tray::follow`], is another (its tooltip
    /// names the jobs' work), and is given then.
    pub fn reword(&self) {
        self.host.reword();
    }
}

/// The tray icon of the window's own component ([`JobTray`]): made as the window hides, and
/// dropped, which takes the icon away, as it shows again. Its menu's choices go to `on_command`,
/// later in the event loop: never while the menu is being handled, during which the icon must
/// stay.
pub struct SlintTray {
    tray: RefCell<Option<JobTray>>,
    on_command: Rc<dyn Fn(TrayCommand)>,
    /// The icon goes to the system's tray: the component has its picture and shows. Without,
    /// the component is made and given its words and its view, and the system is told nothing.
    system: bool,
}

impl fmt::Debug for SlintTray {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SlintTray").finish_non_exhaustive()
    }
}

impl SlintTray {
    pub fn new(on_command: impl Fn(TrayCommand) + 'static) -> SlintTray {
        SlintTray {
            tray: RefCell::new(None),
            on_command: Rc::new(on_command),
            system: true,
        }
    }

    /// [`SlintTray::new`] that tells the system nothing: the component is made, without its
    /// picture, and never shown. For the tests, which must not let Slint's change handlers run
    /// while it is there: they would make the system's icon, which only the main thread may
    /// make on macOS.
    #[cfg(test)]
    fn without_system(on_command: impl Fn(TrayCommand) + 'static) -> SlintTray {
        SlintTray {
            system: false,
            ..SlintTray::new(on_command)
        }
    }

    /// The component, made with its picture and its menu's callbacks.
    fn make(&self) -> Result<JobTray, slint::PlatformError> {
        let tray = ui_bridge::new_job_tray()?;
        if self.system {
            tray.set_picture(tray_icon());
        }
        let later = |command: TrayCommand| {
            let on_command = Rc::clone(&self.on_command);
            move || {
                let on_command = Rc::clone(&on_command);
                slint::Timer::single_shot(Duration::ZERO, move || on_command(command));
            }
        };
        tray.set_system_files(rf_platform::shell::SYSTEM_FILES);
        tray.on_open_window(later(TrayCommand::Open));
        tray.on_open_system_files(later(TrayCommand::SystemFiles));
        tray.on_pause_all(later(TrayCommand::PauseAll));
        tray.on_resume_all(later(TrayCommand::ResumeAll));
        tray.on_quit(later(TrayCommand::Quit));
        Ok(tray)
    }
}

impl TrayHost for SlintTray {
    fn show(&self, view: &TrayView) -> bool {
        let mut tray = self.tray.borrow_mut();
        if tray.is_none() {
            match self.make() {
                Ok(made) => *tray = Some(made),
                Err(error) => {
                    log_failure(&io::Error::other(error.to_string()));
                    return false;
                }
            }
        }
        let Some(shown) = tray.as_ref() else {
            return false;
        };
        shown.set_status(view.status.as_str().into());
        shown.set_label(view.label.as_str().into());
        shown.set_jobs(view.jobs);
        shown.set_all_paused(view.all_paused);
        let shown_there = if self.system { shown.show() } else { Ok(()) };
        if let Err(error) = shown_there {
            log_failure(&io::Error::other(error.to_string()));
            // Made again at the next try.
            *tray = None;
            return false;
        }
        true
    }

    fn hide(&self) {
        // Dropping it takes the icon away.
        if let Some(tray) = self.tray.borrow_mut().take()
            && self.system
        {
            let _ = tray.hide();
        }
    }

    fn reword(&self) {
        if let Some(tray) = self.tray.borrow().as_ref() {
            ui_bridge::speak(tray);
        }
    }

    fn there(&self) -> Option<bool> {
        if !self.system {
            return None;
        }
        rf_platform::desktop::tray_icon_there()
    }
}

/// The picture of the tray icon: the app's icon (drawn by `scripts/make-icons.py`), 64 pixels a
/// side, which the system scales to its tray's size. An empty image, which shows no icon, if
/// it could not be read.
pub fn tray_icon() -> Image {
    image::load_from_memory_with_format(TRAY_ICON, image::ImageFormat::Png)
        .map(|picture| {
            let rgba = picture.to_rgba8();
            let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                rgba.as_raw(),
                rgba.width(),
                rgba.height(),
            );
            Image::from_rgba8(buffer)
        })
        .unwrap_or_default()
}

/// The PNG of [`tray_icon`].
const TRAY_ICON: &[u8] = include_bytes!("../ui/tray-icon.png");

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::sync::mpsc;

    use super::*;

    fn notice(title: &str) -> Notice {
        Notice {
            title: title.to_owned(),
            body: "assets → 백업".to_owned(),
        }
    }

    #[test]
    fn notifications_go_to_the_system_off_the_calling_thread() {
        let (shown, seen) = mpsc::channel();
        let shown = Mutex::new(shown);
        let caller = std::thread::current().id();
        let notifier = OsNotifier::new(move |title, body| {
            let on_caller = std::thread::current().id() == caller;
            let _ = shown.lock().unwrap_or_else(PoisonError::into_inner).send((
                title.to_owned(),
                body.to_owned(),
                on_caller,
            ));
            Ok(())
        });
        notifier.notify(notice("복사를 마쳤습니다 · 항목 3개"));
        assert!(notifier.wait_idle(Duration::from_secs(10)));
        let (title, body, on_caller) = seen.recv().expect("sent");
        assert_eq!(title, "복사를 마쳤습니다 · 항목 3개");
        assert_eq!(body, "assets → 백업");
        assert!(!on_caller);
    }

    #[test]
    fn a_notification_the_system_refuses_is_only_logged() {
        let notifier = OsNotifier::new(|_, _| Err(io::Error::other("no notification service")));
        notifier.notify(notice("이동을 마쳤습니다 · 항목 1개"));
        notifier.notify(notice("이동을 마쳤습니다 · 항목 2개"));
        // Nothing waits for an answer, and nothing is left on its way.
        assert!(notifier.wait_idle(Duration::from_secs(10)));
    }

    #[test]
    fn the_end_waits_a_little_for_a_notification_on_its_way() {
        let (release, released) = mpsc::channel::<()>();
        let released = Mutex::new(released);
        let notifier = OsNotifier::new(move |_, _| {
            let _ = released
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .recv_timeout(Duration::from_secs(10));
            Ok(())
        });
        notifier.notify(notice("복사를 마쳤습니다 · 항목 3개"));
        // The system takes its time: the wait gives up.
        assert!(!notifier.wait_idle(Duration::from_millis(50)));
        let _ = release.send(());
        assert!(notifier.wait_idle(Duration::from_secs(10)));
        // Nothing on its way: no wait at all.
        assert!(notifier.wait_idle(Duration::ZERO));
    }

    /// Records what the tray was told; its icon can be made while `.1` says so.
    struct Recorder(Rc<RefCell<Vec<String>>>, Rc<Cell<bool>>);

    impl TrayHost for Recorder {
        fn show(&self, view: &TrayView) -> bool {
            let made = self.1.get();
            let call = if made { "show" } else { "failed" };
            self.0.borrow_mut().push(format!("{call} {}", view.label));
            made
        }

        fn hide(&self) {
            self.0.borrow_mut().push("hide".to_owned());
        }
    }

    /// The icon that shows takes its words again as the language changes: its menu's words
    /// (`Tr`) in the language of the moment, and its view at the next follow, made anew.
    #[test]
    fn the_tray_icon_takes_its_words_again() {
        use crate::i18n::{Lang, Localizer, speaking};

        i_slint_backend_testing::init_no_event_loop();
        let host = Rc::new(SlintTray::without_system(|_| {}));
        let tray = Tray::new(Box::new(Rc::clone(&host)));
        let view = TrayView {
            status: "앱\n복사 중 25%".to_owned(),
            label: "25%".to_owned(),
            jobs: true,
            all_paused: false,
        };
        assert!(tray.follow(Some(view)));
        let words = |key: &str| {
            let made = host.tray.borrow();
            let shown = ui_bridge::spoken(made.as_ref().expect("the icon's component"));
            shown
                .into_iter()
                .find(|(shown, _)| *shown == key)
                .map(|(_, text)| text.to_string())
        };
        let english = Localizer::new(Lang::En);
        assert_eq!(words("tray-open-window").as_deref(), Some("창 열기"));
        speaking(Lang::En, || tray.reword());
        for key in ui_bridge::tr_keys() {
            assert_eq!(words(key), Some(english.text(key, &[])), "{key}");
        }
        assert!(tray.showing());
        tray.reword();
        assert_eq!(words("tray-open-window").as_deref(), Some("창 열기"));
        // Gone without a turn of Slint's change handlers: see `without_system`.
        tray.follow(None);
        assert!(host.tray.borrow().is_none());
    }

    #[test]
    fn the_tray_icon_has_its_picture() {
        let icon = tray_icon();
        assert_eq!((icon.size().width, icon.size().height), (64, 64));
        assert!(icon.to_rgba8().is_some());
    }

    #[test]
    fn the_tray_host_hears_only_of_changes() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let tray = Tray::new(Box::new(Recorder(
            Rc::clone(&calls),
            Rc::new(Cell::new(true)),
        )));
        let view = |label: &str| TrayView {
            status: "앱\n복사 중 25%".to_owned(),
            label: label.to_owned(),
            jobs: true,
            all_paused: false,
        };
        tray.follow(None);
        assert!(!tray.showing());
        tray.follow(Some(view("25%")));
        tray.follow(Some(view("25%")));
        tray.follow(Some(view("26%")));
        assert!(tray.showing());
        tray.follow(None);
        tray.follow(None);
        assert_eq!(calls.take(), ["show 25%", "show 26%", "hide"]);
    }

    #[test]
    fn an_icon_that_could_not_be_made_is_tried_again() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let made = Rc::new(Cell::new(false));
        let tray = Tray::new(Box::new(Recorder(Rc::clone(&calls), Rc::clone(&made))));
        let view = TrayView {
            status: "앱\n복사 중 25%".to_owned(),
            label: "25%".to_owned(),
            jobs: true,
            all_paused: false,
        };
        // Not made: the caller hears it, nothing is noted, and the next call tries again.
        assert!(!tray.follow(Some(view.clone())));
        assert!(!tray.showing());
        made.set(true);
        assert!(tray.follow(Some(view.clone())));
        assert!(tray.showing());
        // What shows is not told again.
        assert!(tray.follow(Some(view)));
        assert_eq!(calls.take(), ["failed 25%", "show 25%"]);
    }
}
