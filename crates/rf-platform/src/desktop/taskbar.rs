#![allow(
    unsafe_code,
    reason = "the window that hears of a new taskbar, and the question to the notification area \
              whether it has the app's icon"
)]

//! The taskbar, whose notification area holds the app's tray icon: when it is made anew
//! ([`TaskbarWatch`]), and whether it has the icon ([`tray_icon_there`]).
//!
//! The taskbar is made anew when File Explorer starts again (after a crash, or with the DPI of
//! the main screen), without the icons it had. It then sends every top-level window the message
//! `TaskbarCreated`, for each app to add its icon again. The window of Slint's tray icon is a
//! message-only one, which such a message never reaches, and the app's own windows may not be
//! there yet at a start without them: hence a window of the watch's own, top-level and never
//! shown.

use std::cell::RefCell;
use std::io;
use std::rc::Rc;
use std::sync::OnceLock;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Shell::{
    NIF_STATE, NIM_MODIFY, NIS_HIDDEN, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowExW,
    GetWindowThreadProcessId, HWND_MESSAGE, MSGFLT_ALLOW, RegisterClassExW, RegisterWindowMessageW,
    WM_CLOSE, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{PCWSTR, w};

/// The class of the watch's window.
const CLASS: PCWSTR = w!("RfTaskbarWatch");

/// The class of the message-only window Slint makes for a tray icon, and the icon's number in it
/// (`TRAY_UID`): `i-slint-core`'s `items/system_tray/windows.rs`, in the version the test
/// `the_tray_icon_s_window_is_that_of_the_slint_in_use` names.
const SLINT_CLASS: PCWSTR = w!("SlintSystemTrayWindow");
const SLINT_ICON: u32 = 1;

thread_local! {
    /// What the watch of this thread calls.
    static ON_MADE: RefCell<Option<Rc<dyn Fn()>>> = const { RefCell::new(None) };
}

/// The number of the message `TaskbarCreated`, the same in the whole session; 0 when the system
/// is out of numbers.
fn taskbar_created() -> u32 {
    static MESSAGE: OnceLock<u32> = OnceLock::new();
    // SAFETY: registers the name of a message, a constant that ends in a NUL.
    *MESSAGE.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}

/// The watch's window, gone with it.
#[derive(Debug)]
pub struct TaskbarWatch(HWND);

impl TaskbarWatch {
    /// Watches from this thread, which must pump messages. One watch per thread: a new one takes
    /// the place of the one before.
    pub fn new(on_made: impl Fn() + 'static) -> io::Result<TaskbarWatch> {
        // SAFETY: the handle of the program itself, which stays loaded.
        let program = unsafe { GetModuleHandleW(None) }?;
        let class = WNDCLASSEXW {
            cbSize: u32::try_from(size_of::<WNDCLASSEXW>()).unwrap_or(0),
            lpfnWndProc: Some(watch_proc),
            hInstance: program.into(),
            lpszClassName: CLASS,
            ..WNDCLASSEXW::default()
        };
        // Once registered, the class stays: a second try fails, and the window is made of it.
        // SAFETY: the class names a procedure of this program and a constant, both of which
        // outlive it.
        unsafe { RegisterClassExW(&raw const class) };
        // SAFETY: a window of the class above, which this thread owns; the call keeps nothing.
        let window = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                CLASS,
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(program.into()),
                None,
            )
        }?;
        // File Explorer's message reaches an app run as an administrator too, which the system
        // keeps the messages of the others from. One that stays shut out hears of no taskbar.
        // SAFETY: the window made above, and no answer asked for.
        let _ =
            unsafe { ChangeWindowMessageFilterEx(window, taskbar_created(), MSGFLT_ALLOW, None) };
        ON_MADE.set(Some(Rc::new(on_made)));
        Ok(TaskbarWatch(window))
    }
}

impl Drop for TaskbarWatch {
    fn drop(&mut self) {
        let _ = ON_MADE.try_with(RefCell::take);
        // SAFETY: the window this watch made on this thread (an `HWND` is not `Send`).
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

/// The procedure of the watch's window.
unsafe extern "system" fn watch_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message != 0 && message == taskbar_created() {
        // Nothing is borrowed while the callback runs; none as the thread ends.
        let on_made = ON_MADE
            .try_with(|on_made| on_made.try_borrow().ok().and_then(|held| held.clone()))
            .ok()
            .flatten();
        if let Some(on_made) = on_made {
            on_made();
        }
        return LRESULT(0);
    }
    // A program that asks every window to close (the system's `taskkill`) asks the app's own;
    // the default handling would destroy this one, and end the watch.
    if message == WM_CLOSE {
        return LRESULT(0);
    }
    // SAFETY: the message as the system gave it, to its default handling.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

/// Whether the notification area has the tray icon Slint made on this thread: it takes a change
/// that changes nothing (the icon is shown, as it is).
pub fn tray_icon_there() -> bool {
    let mut after = None;
    loop {
        // SAFETY: looks for a message-only window by the name of its class, after one found the
        // same way (one gone since makes the call fail, and the loop ends).
        let found =
            unsafe { FindWindowExW(Some(HWND_MESSAGE), after, SLINT_CLASS, PCWSTR::null()) };
        let Ok(window) = found else {
            return false;
        };
        after = Some(window);
        // SAFETY: only reads whose window it is.
        let owner = unsafe { GetWindowThreadProcessId(window, None) };
        // SAFETY: only reads the number of this thread.
        if owner != unsafe { GetCurrentThreadId() } {
            continue;
        }
        let icon = NOTIFYICONDATAW {
            cbSize: u32::try_from(size_of::<NOTIFYICONDATAW>()).unwrap_or(0),
            hWnd: window,
            uID: SLINT_ICON,
            uFlags: NIF_STATE,
            dwStateMask: NIS_HIDDEN,
            ..NOTIFYICONDATAW::default()
        };
        // SAFETY: names the icon by its window and number, and reads no other field than the
        // state.
        return unsafe { Shell_NotifyIconW(NIM_MODIFY, &raw const icon) }.as_bool();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_NULL};

    use super::*;

    #[test]
    fn the_watch_hears_of_a_new_taskbar() {
        let made = Rc::new(Cell::new(0));
        let count = Rc::clone(&made);
        let watch = TaskbarWatch::new(move || count.set(count.get() + 1)).expect("a watch");
        let tell = |message: u32| {
            // SAFETY: a message without parameters to the watch's window, of this thread.
            unsafe { SendMessageW(watch.0, message, None, None) };
        };
        tell(WM_NULL);
        assert_eq!(made.get(), 0);
        tell(WM_CLOSE);
        tell(taskbar_created());
        assert_eq!(made.get(), 1);
        // A watch can be made again.
        drop(watch);
        let watch = TaskbarWatch::new(|| {}).expect("another watch");
        drop(watch);
    }

    #[test]
    fn no_icon_is_there_without_one() {
        assert!(!tray_icon_there());
    }
}
