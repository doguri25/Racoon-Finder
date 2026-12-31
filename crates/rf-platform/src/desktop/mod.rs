//! What the app shows of itself outside its window: the system's notifications (PRD XFER-14,
//! "끝나면 OS 알림을 보낸다"), and whether the app can keep working behind an icon of the system's
//! tray while its window is hidden (XFER-15).
//!
//! - **Windows:** a toast (the Windows Runtime's `ToastNotificationManager`, through `notify-rust`). Windows shows
//!   a toast only for an app id that a shortcut in the Start menu names. The installer's
//!   shortcut carries the app's `AppUserModelID` (`identity::AUMID`), and an installed app sends
//!   its toasts under it ([`notification_app_id`]), so they show its name and icon. A portable
//!   app has no shortcut, so its toasts go under the id of Windows PowerShell, which every
//!   Windows has: they show "Windows PowerShell" as their app. The tray icon is the
//!   notification area's (`Shell_NotifyIconW`).
//! - **macOS:** the User Notifications framework (`UNUserNotificationCenter`), which asks the user
//!   once whether the app may notify. A delegate of the app's has each notification shown as a
//!   banner and in the list even while the app is in front, with another of its windows, say. Only an app bundle may use it (outside one it raises an
//!   Objective-C exception, which would end the app), so a program run outside a bundle, as by
//!   `cargo run`, gets `io::ErrorKind::Unsupported` and nothing is asked. The tray icon is an icon
//!   of the menu bar (`NSStatusItem`).
//! - **Elsewhere** (Linux, which is for development): the desktop's notification service over
//!   D-Bus (`org.freedesktop.Notifications`, through `notify-rust` and its pure-Rust `zbus`).
//!   There is no [`TRAY`]: a tray icon there needs a desktop that hosts `StatusNotifierItem`s,
//!   and an app cannot tell whether its icon showed, so a hidden window could not be found again.
//!
//! [`notify()`] blocks while the system takes the notification (on macOS also while the user
//! answers the first question, [`ASK_WAIT`] at most): call it from a worker thread, never from
//! the UI thread. A failure only means that nothing showed; callers log it and go on.
//!
//! The tray icon itself is Slint's (`rf-ui`). What Slint cannot tell of it on Windows is here:
//! whether the notification area took it ([`tray_icon_there`]), and that a new taskbar has lost
//! it ([`watch_taskbar`]).
//!
//! [`high_contrast()`] tells whether the system asks apps for high contrast colors (THEME-01): on
//! Windows a contrast theme (`SystemParametersInfoW(SPI_GETHIGHCONTRAST)`), on macOS
//! 대비 증가 (`NSWorkspace.accessibilityDisplayShouldIncreaseContrast`), elsewhere a GTK theme
//! of high contrast named by `GTK_THEME` (GNOME's own switch is a dconf setting, which takes
//! D-Bus or a file to read: not looked at). It reads a setting and returns at once: the UI thread
//! may call it, as the window starts and as the system's colors change, never per frame.
//!
//! What the light behind the panes and the accent color follow is the system's too:
//!
//! - [`reduced_motion()`], whether it asks apps to move less: on Windows 애니메이션 효과 turned off
//!   (`SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION)`), on macOS 동작 줄이기
//!   (`NSWorkspace.accessibilityDisplayShouldReduceMotion`), on Linux the settings portal
//!   (`org.freedesktop.appearance` `reduced-motion` on, or GNOME's `enable-animations` off);
//! - [`saves_power()`], whether it saves power now: Windows' battery saver
//!   (`GetSystemPowerStatus`), macOS' 저전력 모드 (`NSProcessInfo.isLowPowerModeEnabled`), on Linux
//!   the `power-saver` profile of the daemon of the power profiles;
//! - [`accent_color()`]: on Windows `AccentColor` of the user's `DWM` key in the registry, on macOS
//!   `NSColor.controlAccentColor`, on Linux the portal's `accent-color`.
//!
//! On Windows and macOS these read a setting and return at once. **On Linux they ask over D-Bus and
//! may wait, each a second at most**, so they are for a worker thread on every system, never for the
//! UI thread: as the window starts and as it comes to the front. When there is no answer in that
//! time they give the last one there was, so that a busy desktop changes nothing of what the window
//! shows. Before the first answer that is `false` or `None`, and nothing tells it from a real one.
//! The desktop may need longer than a second to answer at first, right after sign-in above all: who
//! asks as the app starts should ask once more some seconds later.
//!
//! The other way round, [`color_title_bar()`] has the system draw a window's title bar in the
//! theme's colors (Windows 11).
//!
//! On macOS the app has a menu bar too, whose first menu is the app's ([`AppMenu`]): what it says of
//! itself, the services, hiding and quitting. The menu that Slint makes for each window has these in
//! English alone. And the system asks an app to quit in one way for ⌘Q, that menu, the Dock and
//! other programs: [`ask_before_ending`] has the app answer.

use std::io;
use std::time::Duration;

use rf_core::InstallMode;
use rf_core::identity::AUMID;

use crate::shell::Owner;

#[cfg(target_os = "macos")]
use self::macos as imp;
#[cfg(not(target_os = "macos"))]
use self::xdg_or_toast as imp;

#[cfg(target_os = "macos")]
mod app_menu;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
mod signals;
#[cfg(windows)]
mod taskbar;
#[cfg(windows)]
mod windows;
#[cfg(not(target_os = "macos"))]
mod xdg_or_toast;

/// Whether the app offers to keep working behind a tray icon while its window is hidden:
/// Windows (the notification area) and macOS (the menu bar), not Linux (see the module).
pub const TRAY: bool = imp::TRAY;

/// Whether the app offers to stand in for the system's file manager for folders, Win+E with it
/// (WINX-01, WINX-07): Windows alone, whose shell takes the classes of folders from the current
/// user's registry. Elsewhere the settings do not show it.
pub const REPLACE_EXPLORER: bool = cfg!(windows);

/// Whether the system has a file viewer to choose, which the other programs show files in
/// (MACX-01): macOS, whose `NSFileViewer` names it. Elsewhere the settings do not show it.
pub const FILE_VIEWER: bool = cfg!(target_os = "macos");

/// Whether the app offers to start at sign-in and wait behind its tray icon (WINX-04, MACX-06):
/// where there is one ([`TRAY`]). Elsewhere the settings do not show it.
pub const RESIDENT: bool = TRAY;

/// Has the app be in the Dock and in ⌘Tab, with its own menu bar (`shown`), or in none of them
/// while its windows wait behind its menu bar icon (macOS, MACX-06): the app used before comes in
/// front then. To be called on the thread of the event loop, before a window shows and after the
/// last one hides. Nothing elsewhere: a window that is hidden is in no taskbar.
pub fn show_in_dock(shown: bool) {
    #[cfg(target_os = "macos")]
    imp::show_in_dock(shown);
    #[cfg(not(target_os = "macos"))]
    let _ = shown;
}

/// Brings the app in front of the others, with its windows that ⌘H had hidden (macOS). To be called
/// on the thread of the event loop, before a window shows for something the user chose: the system
/// brings no window of a hidden app in front, and a click on the app's own menu bar icon does not
/// make it the active one. Nothing elsewhere: there a window comes in front by itself.
pub fn come_forward() {
    #[cfg(target_os = "macos")]
    imp::come_forward();
}

/// Whether a window of the app is on the screen, not minimized and not hidden, on macOS: a click on
/// the app's icon in the Dock then brings all of them back as they were, by itself. `false`
/// elsewhere. For the thread of the event loop.
pub fn any_window_in_sight() -> bool {
    #[cfg(target_os = "macos")]
    let sees = imp::any_window_in_sight();
    #[cfg(not(target_os = "macos"))]
    let sees = false;
    sees
}

/// Whether the system may start the app again by itself at the next sign-in, as one that ran as the
/// user signed out ("로그인할 때 윈도우 다시 열기", macOS): not while the app starts then in
/// another way ([`RESIDENT`]), which would show the windows that are to wait. For the thread of the
/// event loop, once that has begun. Nothing elsewhere.
pub fn may_start_again_at_login(may: bool) {
    #[cfg(target_os = "macos")]
    imp::may_start_again_at_login(may);
    #[cfg(not(target_os = "macos"))]
    let _ = may;
}

/// Asks `may_end` when the system wants the app to quit (macOS): ⌘Q, 종료 of the app's menu and of the
/// Dock, another program. With `false` the app goes on, and `may_end` has seen to what comes next. A
/// user who signs out, restarts or shuts down is not held up: the app ends then without being asked.
/// To be called once, on the thread of the event loop, before that runs and after it is made. Nothing
/// elsewhere, where nothing but the app itself ends it that way.
pub fn ask_before_ending(may_end: impl Fn() -> bool + 'static) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    let asks = app_menu::ask_before_ending(std::rc::Rc::new(may_end));
    #[cfg(not(target_os = "macos"))]
    let asks = {
        let _ = may_end;
        Ok(())
    };
    asks
}

/// What the items of the app's menu say ([`AppMenu`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppMenuWords {
    /// Opens the system's panel with the app's name, version and copyright.
    pub about: String,
    /// [`AppMenuItem::Updates`], where the app looks for newer versions.
    pub updates: Option<String>,
    /// The services other programs offer.
    pub services: String,
    pub hide: String,
    pub hide_others: String,
    pub show_all: String,
    /// [`AppMenuItem::Remove`], where the app can remove itself.
    pub remove: Option<String>,
    pub quit: String,
}

/// An item of the app's menu that the app carries out; the system does the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppMenuItem {
    /// Looks for a newer version now.
    Updates,
    /// Removes the app and what it wrote.
    Remove,
}

/// The app's menu in the menu bar of macOS. Elsewhere there is none.
#[derive(Debug)]
pub struct AppMenu {
    #[cfg(target_os = "macos")]
    menu: app_menu::AppMenu,
}

impl AppMenu {
    /// The menu with `words`, which does not show yet; `on_chosen` hears of the app's own items, on
    /// this thread, the event loop's. `None` on another system, and off that thread.
    pub fn new(words: &AppMenuWords, on_chosen: impl Fn(AppMenuItem) + 'static) -> Option<AppMenu> {
        #[cfg(target_os = "macos")]
        let menu = app_menu::AppMenu::new(words, Box::new(on_chosen)).map(|menu| AppMenu { menu });
        #[cfg(not(target_os = "macos"))]
        let menu = {
            let _ = (words, on_chosen);
            None
        };
        menu
    }

    /// Has the menu be the menu bar's, unless it is: each window of Slint's puts one of its own there
    /// as it becomes the active one. Cheap enough for every turn of the event loop.
    pub fn put(&self) {
        #[cfg(target_os = "macos")]
        self.menu.put();
    }
}

/// Hears of a window that has left the full screen, until it is dropped ([`after_full_screen`]).
#[derive(Debug)]
pub struct FullScreenEnd {
    #[cfg(target_os = "macos")]
    _end: imp::FullScreenEnd,
}

/// Calls `on_left`, on this thread, each time a window of the app has left the full screen of macOS
/// for good, its animation included. A window that hides before then leaves an empty, black Space
/// behind. Never calls elsewhere, where a full screen is a size of the window like any other.
pub fn after_full_screen(on_left: impl Fn() + 'static) -> FullScreenEnd {
    #[cfg(target_os = "macos")]
    {
        FullScreenEnd {
            _end: imp::FullScreenEnd::new(on_left),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = on_left;
        FullScreenEnd {}
    }
}

/// Hears of a taskbar made anew, until it is dropped ([`watch_taskbar`]).
#[derive(Debug)]
pub struct TaskbarWatch {
    #[cfg(windows)]
    _watch: taskbar::TaskbarWatch,
}

/// Calls `on_made`, on this thread, which must pump the system's messages, each time the system
/// makes a taskbar, without the tray icons the one before had: as File Explorer starts (at
/// sign-in, or again after a crash). `on_made` runs inside the system's call: it should only
/// post its work. One watch per thread. Windows alone: elsewhere it never calls, the menu bar
/// keeping its icons.
pub fn watch_taskbar(on_made: impl Fn() + 'static) -> io::Result<TaskbarWatch> {
    #[cfg(windows)]
    {
        Ok(TaskbarWatch {
            _watch: taskbar::TaskbarWatch::new(on_made)?,
        })
    }
    #[cfg(not(windows))]
    {
        let _ = on_made;
        Ok(TaskbarWatch {})
    }
}

/// Whether the system shows the tray icon the app made on this thread; `None` where it cannot
/// be told (all but Windows). The notification area may refuse an icon, at sign-in above all,
/// and lose it as the taskbar is made anew ([`watch_taskbar`]).
pub fn tray_icon_there() -> Option<bool> {
    #[cfg(windows)]
    {
        Some(taskbar::tray_icon_there())
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// How long [`notify()`] waits on macOS for the user's answer to whether the app may notify, the
/// first time it asks, and then for the system to take the notification. Past it nothing shows.
pub const ASK_WAIT: Duration = Duration::from_secs(60);

/// The app id the notifications go out under for an app installed as `mode` (Windows reads
/// it; the other systems name the app by its bundle or its D-Bus name): the app's
/// `AppUserModelID` for an installed app, whose Start menu shortcut carries it; none for a
/// portable one, which has no shortcut and so no id Windows would show a toast for.
pub fn notification_app_id(mode: InstallMode) -> Option<&'static str> {
    match mode {
        InstallMode::Installed => Some(AUMID),
        InstallMode::Portable => None,
    }
}

/// Shows a notification with `title` and `body`, in the system's own place for them, under
/// `app_id` on Windows ([`notification_app_id`]; the default one when `None`, and ignored
/// elsewhere). Blocks; `Unsupported` where the system offers none to this program (macOS
/// outside an app bundle), `PermissionDenied` when the user said no to them, and any other error
/// the system gave.
pub fn notify(app_id: Option<&str>, title: &str, body: &str) -> io::Result<()> {
    imp::notify(app_id, title, body)
}

/// Whether the system asks apps for high contrast colors now (see the module). `false` where
/// it cannot tell.
pub fn high_contrast() -> bool {
    #[cfg(windows)]
    {
        windows::high_contrast()
    }
    #[cfg(target_os = "macos")]
    {
        macos::high_contrast()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        std::env::var("GTK_THEME").is_ok_and(|theme| names_high_contrast(&theme))
    }
}

/// Whether the system asks apps to move less (see the module). `false` where it cannot tell. For a
/// worker thread: on Linux it waits for the desktop's answer, a second at most, and gives the last
/// one when that is not enough.
pub fn reduced_motion() -> bool {
    #[cfg(windows)]
    {
        windows::reduced_motion()
    }
    #[cfg(target_os = "macos")]
    {
        macos::reduced_motion()
    }
    #[cfg(target_os = "linux")]
    {
        linux::reduced_motion()
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        false
    }
}

/// Whether the system saves power now, as the user or a low battery has it do (see the module):
/// not whether it runs on its battery. `false` where it cannot tell. For a worker thread, as
/// [`reduced_motion()`].
pub fn saves_power() -> bool {
    #[cfg(windows)]
    {
        windows::saves_power()
    }
    #[cfg(target_os = "macos")]
    {
        macos::saves_power()
    }
    #[cfg(target_os = "linux")]
    {
        linux::saves_power()
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        false
    }
}

/// The system's accent color, as the red, green and blue of sRGB; `None` where it has none or
/// cannot tell.
///
/// For a worker thread, as [`reduced_motion()`]. Any thread may ask on macOS too: `NSColor` is not
/// bound to the main one. Its accent color has a shade for light windows and one for dark ones,
/// and gives that of the appearance the asking thread draws in, which on a worker need not be the
/// window's: the caller sees to the contrast in any case.
pub fn accent_color() -> Option<[u8; 3]> {
    #[cfg(windows)]
    {
        windows::accent_color()
    }
    #[cfg(target_os = "macos")]
    {
        macos::accent_color()
    }
    #[cfg(target_os = "linux")]
    {
        linux::accent_color()
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        None
    }
}

/// Has the system draw the title bar of `window` on `background` and its title in `text`, each the
/// red, green and blue of sRGB; `None` gives that one back to the system. It stays so until the
/// next call, for as long as the window lives.
///
/// Windows 11 alone. An older Windows has no such colors and leaves the title bar as it is, and so
/// does every other system; no window ([`Owner::NONE`]) is none to color. Quick, and for the thread
/// of the window.
pub fn color_title_bar(window: Owner, background: Option<[u8; 3]>, text: Option<[u8; 3]>) {
    #[cfg(windows)]
    windows::color_title_bar(window, background, text);
    #[cfg(not(windows))]
    let _ = (window, background, text);
}

/// Whether the GTK theme `theme` (as `GTK_THEME` gives it, perhaps with `:dark` after it) is
/// one of high contrast: GTK's `HighContrast` and `HighContrastInverse`, libadwaita's
/// `Adwaita-hc`, and the like.
#[cfg_attr(
    any(windows, target_os = "macos"),
    allow(dead_code, reason = "read on Linux; tested on every system")
)]
fn names_high_contrast(theme: &str) -> bool {
    let name = theme
        .split(':')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    name.contains("highcontrast") || name.ends_with("-hc")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_installed_app_notifies_under_its_own_id_and_a_portable_one_under_none() {
        assert_eq!(notification_app_id(InstallMode::Installed), Some(AUMID));
        assert_eq!(notification_app_id(InstallMode::Portable), None);
    }

    #[test]
    fn gtk_themes_of_high_contrast_are_told_from_the_others() {
        for theme in [
            "HighContrast",
            "HighContrastInverse",
            "highcontrast:dark",
            "Adwaita-hc",
            "Adwaita-hc:light",
        ] {
            assert!(names_high_contrast(theme), "{theme}");
        }
        for theme in ["", "Adwaita", "Adwaita:dark", "Yaru-dark", "hc", "Contrast"] {
            assert!(!names_high_contrast(theme), "{theme}");
        }
    }

    #[test]
    fn the_high_contrast_setting_can_be_read() {
        // What it says depends on the system's setting (the runner's is off); it answers at
        // once, without panicking, and the same twice while nothing changes it. Linux answers
        // from `GTK_THEME` as `names_high_contrast` reads it.
        let first = high_contrast();
        assert_eq!(high_contrast(), first);
        #[cfg(not(any(windows, target_os = "macos")))]
        assert_eq!(
            first,
            std::env::var("GTK_THEME").is_ok_and(|theme| names_high_contrast(&theme))
        );
    }

    #[test]
    fn the_signals_for_the_light_can_be_read() {
        // What they say depends on the system (the runner's desktop, or none at all on Linux);
        // they answer without panicking, and the same twice while nothing changes them. Not so
        // the desktop of Linux, whose first answer may come too late for who asked first.
        let first = (reduced_motion(), saves_power(), accent_color());
        let again = (reduced_motion(), saves_power(), accent_color());
        assert!(cfg!(target_os = "linux") || first == again, "{first:?}");
    }

    #[test]
    fn no_window_has_no_title_bar_to_color() {
        color_title_bar(Owner::NONE, Some([1, 2, 3]), None);
        color_title_bar(Owner::NONE, None, None);
    }

    /// The version of Slint whose tray icon the Windows code (`taskbar.rs`) knows.
    const SLINT_SEEN: &str = "1.18.1";

    /// The Windows code finds the tray icon by the class Slint gives its window, which no API
    /// promises: with another version of Slint, look at `i-slint-core`'s
    /// `items/system_tray/windows.rs` (`CLASS_NAME`, `TRAY_UID`) and move [`SLINT_SEEN`] on.
    #[test]
    fn the_tray_icon_s_window_is_that_of_the_slint_in_use() {
        let lock = include_str!("../../../../Cargo.lock");
        let used = lock
            .split("[[package]]")
            .find(|package| package.contains("name = \"i-slint-core\"\n"))
            .expect("Slint is in Cargo.lock");
        assert!(
            used.contains(&format!("version = \"{SLINT_SEEN}\"")),
            "{used}"
        );
    }

    #[test]
    fn the_tray_is_offered_on_windows_and_macos_only() {
        assert_eq!(TRAY, cfg!(any(windows, target_os = "macos")));
    }
}
