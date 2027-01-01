#![allow(
    unsafe_code,
    reason = "the key, and the window that hears of it, need FFI"
)]

//! A key for every program on Windows: `RegisterHotKey`, whose message goes to a window of the thread that
//! asked. That window is a message-only one of the claim's own, as the app's may not be there yet, or go.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_MESSAGE, RegisterClassExW,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_HOTKEY, WNDCLASSEXW,
};
use windows::core::{PCWSTR, w};

use super::{Code, HotKey, HotKeyError, Keys, Taken, code_of_windows, error_of_windows};
use crate::win_util::to_io;

/// The class of the window.
const CLASS: PCWSTR = w!("RfHotKey");

/// The number of the key in its window, which has no other.
const ID: i32 = 1;

thread_local! {
    /// What each window of this thread calls, by its handle.
    static PRESSED: RefCell<BTreeMap<usize, Rc<dyn Fn()>>> =
        const { RefCell::new(BTreeMap::new()) };
}

/// The key goes back before the window that hears of it is gone: fields are dropped in order.
pub(super) struct Claim {
    _taken: Taken<OfWindow>,
    _window: Window,
}

pub(super) fn claim(keys: HotKey, pressed: Box<dyn Fn()>) -> Result<Claim, HotKeyError> {
    let window = Window::new(pressed)?;
    let taken = Taken::new(OfWindow(window.0), code_of_windows(keys))?;
    Ok(Claim {
        _taken: taken,
        _window: window,
    })
}

/// The key of a window.
struct OfWindow(HWND);

impl Keys for OfWindow {
    fn take(&mut self, code: Code) -> Result<(), HotKeyError> {
        // SAFETY: the window is one of this thread (an `HWND` is not `Send`), as it must be.
        unsafe { RegisterHotKey(Some(self.0), ID, HOT_KEY_MODIFIERS(code.held), code.key) }
            .map_err(|error| error_of_windows(to_io(&error)))
    }

    fn give_back(&mut self) {
        // SAFETY: as above, and the window is there still.
        let _ = unsafe { UnregisterHotKey(Some(self.0), ID) };
    }
}

/// A window that is never shown and calls what it was made with for each `WM_HOTKEY`; gone when dropped.
struct Window(HWND);

impl Window {
    fn new(pressed: Box<dyn Fn()>) -> Result<Window, HotKeyError> {
        let fail = |error: windows::core::Error| HotKeyError::Os(to_io(&error));
        // SAFETY: the handle of the program itself, which stays loaded.
        let program = unsafe { GetModuleHandleW(None) }.map_err(fail)?;
        let class = WNDCLASSEXW {
            cbSize: u32::try_from(size_of::<WNDCLASSEXW>()).unwrap_or(0),
            lpfnWndProc: Some(window_proc),
            hInstance: program.into(),
            lpszClassName: CLASS,
            ..WNDCLASSEXW::default()
        };
        // Once registered, the class stays: a second try fails, and the window is made of it.
        // SAFETY: the class names a procedure of this program and a constant, both of which outlive it.
        unsafe { RegisterClassExW(&raw const class) };
        // SAFETY: a window of the class above, which this thread owns; the call keeps nothing.
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                CLASS,
                PCWSTR::null(),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(program.into()),
                None,
            )
        }
        .map_err(fail)?;
        PRESSED.with_borrow_mut(|all| all.insert(window.0.addr(), Rc::from(pressed)));
        Ok(Window(window))
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // None as the thread ends.
        let pressed = PRESSED.try_with(|all| all.borrow_mut().remove(&self.0.0.addr()));
        // SAFETY: the window that was made on this thread.
        let _ = unsafe { DestroyWindow(self.0) };
        // Not while the list is borrowed: it may hold anything.
        drop(pressed);
    }
}

/// The procedure of the window.
unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_HOTKEY {
        // Nothing is borrowed while it is called: it may drop the claim, or make another one.
        let pressed = PRESSED.try_with(|all| all.borrow().get(&hwnd.0.addr()).cloned());
        if let Ok(Some(pressed)) = pressed {
            pressed();
        }
        return LRESULT(0);
    }
    // The default handling would destroy the window, and the key with it.
    if message == WM_CLOSE {
        return LRESULT(0);
    }
    // SAFETY: the message as the system gave it, to its default handling.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_NULL};

    use super::*;

    fn send(window: HWND, message: u32) {
        let id = WPARAM(ID.unsigned_abs() as usize);
        // SAFETY: a message with numbers alone, to a window of this thread.
        unsafe { SendMessageW(window, message, Some(id), None) };
    }

    /// The message that the system would send: no key is taken.
    #[test]
    fn a_press_calls_once() {
        let pressed = Rc::new(Cell::new(0));
        let count = Rc::clone(&pressed);
        let window = Window::new(Box::new(move || count.set(count.get() + 1))).unwrap();
        // Another claim hears of its own key alone.
        let other = Window::new(Box::new(|| panic!("not its key"))).unwrap();
        send(window.0, WM_NULL);
        assert_eq!(pressed.get(), 0);
        send(window.0, WM_CLOSE);
        send(window.0, WM_HOTKEY);
        assert_eq!(pressed.get(), 1);
        send(window.0, WM_HOTKEY);
        assert_eq!(pressed.get(), 2);
        drop(other);
        drop(window);
        // What was called is gone with the window.
        assert_eq!(Rc::strong_count(&pressed), 1);
    }

    #[test]
    fn a_press_may_drop_the_claim() {
        let held: Rc<RefCell<Option<Window>>> = Rc::default();
        let known = Rc::clone(&held);
        let window = Window::new(Box::new(move || drop(known.take()))).unwrap();
        let handle = window.0;
        held.replace(Some(window));
        send(handle, WM_HOTKEY);
        assert!(held.borrow().is_none());
        assert!(PRESSED.with_borrow(BTreeMap::is_empty));
    }
}
