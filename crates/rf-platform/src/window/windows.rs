#![allow(
    unsafe_code,
    reason = "Win32 calls on the windows' handles: their owner, their visibility"
)]

//! An owned window on Windows: `SetWindowLongPtrW(child, GWLP_HWNDPARENT, owner)`, which for a
//! top-level window sets its owner (not its parent: it stays a window of its own, with its own
//! title bar). An owned window stays above its owner, is hidden while its owner is minimized,
//! and has no taskbar button of its own. The shell decides about the button only as a window
//! shows, so a window that shows already is hidden first and shown again after the change,
//! without being activated (`SW_SHOWNA`): the keyboard stays where it was, or goes to the owner
//! (a window that is hidden hands its activation on to its owner).

use std::ffi::c_void;
use std::io;
use std::num::NonZeroIsize;

use raw_window_handle::{RawWindowHandle, WindowHandle};
use windows::Win32::Foundation::{GetLastError, HWND, SetLastError, WIN32_ERROR};
use windows::Win32::UI::WindowsAndMessaging::{
    GW_OWNER, GWLP_HWNDPARENT, GetWindow, IsWindowVisible, SW_HIDE, SW_SHOWNA, SetWindowLongPtrW,
    ShowWindow,
};

use super::{Way, WindowError};

/// The way of this system.
pub(super) const WAY: Way = Way::Owned;

/// The window `hwnd` names. A handle is a number that names a window, not memory to read.
fn window(hwnd: NonZeroIsize) -> HWND {
    HWND(std::ptr::without_provenance_mut::<c_void>(
        hwnd.get().cast_unsigned(),
    ))
}

/// The `HWND` of `handle`; `None` for a handle of another kind.
fn hwnd_of(handle: WindowHandle<'_>) -> Option<NonZeroIsize> {
    match handle.as_raw() {
        RawWindowHandle::Win32(win32) => Some(win32.hwnd),
        _ => None,
    }
}

pub(super) fn set_owner(
    child: WindowHandle<'_>,
    owner: WindowHandle<'_>,
) -> Result<(), WindowError> {
    let (Some(child), Some(owner_number)) = (hwnd_of(child), hwnd_of(owner)) else {
        return Err(WindowError::Unsupported);
    };
    let (child, owner) = (window(child), window(owner_number));
    // SAFETY: both handles name live windows (the caller borrowed them from the windows, which
    // outlive the call); asking for a window's owner reads nothing but the window's record. A
    // window without an owner answers an error, which is no owner here.
    let current = unsafe { GetWindow(child, GW_OWNER) }.ok();
    if current == Some(owner) {
        return Ok(());
    }
    // SAFETY: as above; this only reads whether the window shows.
    let shown = unsafe { IsWindowVisible(child) }.as_bool();
    if shown {
        // SAFETY: as above. The window hides, to show again below: the shell takes its taskbar
        // button away as it hides, and gives none back to an owned window.
        let _ = unsafe { ShowWindow(child, SW_HIDE) };
    }
    // SAFETY: as above. `GWLP_HWNDPARENT` of a top-level window is its owner, which a live
    // window may be; `SetWindowLongPtrW` answers the owner before, 0 for none, and the last
    // error, cleared first, tells a failure from no owner before.
    let error = unsafe {
        SetLastError(WIN32_ERROR(0));
        let before = SetWindowLongPtrW(child, GWLP_HWNDPARENT, owner_number.get());
        (before == 0 && GetLastError() != WIN32_ERROR(0)).then(io::Error::last_os_error)
    };
    if shown {
        // SAFETY: as above; the window shows again where it was, not activated.
        let _ = unsafe { ShowWindow(child, SW_SHOWNA) };
    }
    error.map_or(Ok(()), |error| Err(WindowError::Failed(error)))
}

#[cfg(test)]
mod tests {
    use raw_window_handle::{HandleError, HasWindowHandle, Win32WindowHandle};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW,
    };
    use windows::core::w;

    use super::*;

    /// A window of the test: a hidden top-level window of the system's `STATIC` class, made on
    /// the test's thread and destroyed with it.
    struct Made(HWND);

    impl Made {
        fn new() -> Made {
            // SAFETY: a window of a class the system registers, hidden, with no parent, menu or
            // creation data; it is destroyed when dropped, on this thread.
            let hwnd = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("STATIC"),
                    w!("rf-platform test window"),
                    WS_OVERLAPPEDWINDOW,
                    0,
                    0,
                    200,
                    100,
                    None,
                    None,
                    None,
                    None,
                )
            }
            .expect("a hidden window");
            Made(hwnd)
        }

        fn owner(&self) -> Option<HWND> {
            // SAFETY: the window lives until this is dropped.
            unsafe { GetWindow(self.0, GW_OWNER) }.ok()
        }
    }

    impl HasWindowHandle for Made {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            let number = NonZeroIsize::new(self.0.0.addr().cast_signed()).expect("a window");
            // SAFETY: the window lives until this is dropped, after every borrow of its handle.
            Ok(unsafe { WindowHandle::borrow_raw(Win32WindowHandle::new(number).into()) })
        }
    }

    impl Drop for Made {
        fn drop(&mut self) {
            // SAFETY: the window this made, on this thread.
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }

    #[test]
    fn a_window_belongs_to_its_owner_and_stays_as_it_was() {
        let (main, own, other) = (Made::new(), Made::new(), Made::new());
        assert_eq!(own.owner(), None);

        set_owner(
            own.window_handle().expect("a handle"),
            main.window_handle().expect("a handle"),
        )
        .expect("owned");
        assert_eq!(own.owner(), Some(main.0));
        // A window hidden stays hidden: it is not shown by the change.
        // SAFETY: the window lives until the end of the test.
        assert!(!unsafe { IsWindowVisible(own.0) }.as_bool());
        // Again: nothing to do. Another owner takes it over.
        super::super::set_owner(&own, &main).expect("owned still");
        assert_eq!(own.owner(), Some(main.0));
        super::super::set_owner(&own, &other).expect("owned by the other");
        assert_eq!(own.owner(), Some(other.0));
        // A window cannot belong to itself.
        assert!(matches!(
            super::super::set_owner(&main, &main),
            Err(WindowError::Failed(_))
        ));
        assert_eq!(main.owner(), None);
    }
}
