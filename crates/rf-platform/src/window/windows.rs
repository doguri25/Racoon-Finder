#![allow(
    unsafe_code,
    reason = "Win32 calls on the windows' handles: their owner"
)]

//! An owned window on Windows: `SetWindowLongPtrW(child, GWLP_HWNDPARENT, owner)`, which for a
//! top-level window sets its owner (not its parent: it stays a window of its own, with its own
//! title bar). An owned window stays above its owner and is hidden while its owner is
//! minimized. The change neither shows, hides nor activates the window, and leaves its taskbar
//! button as it was (a window with `WS_EX_APPWINDOW`, as winit makes them, keeps its own).

use std::ffi::c_void;
use std::io;
use std::num::NonZeroIsize;

use raw_window_handle::{RawWindowHandle, WindowHandle};
use windows::Win32::Foundation::{GetLastError, HWND, SetLastError, WIN32_ERROR};
use windows::Win32::UI::WindowsAndMessaging::{
    GW_OWNER, GWL_STYLE, GWLP_HWNDPARENT, GetWindow, GetWindowLongW, SetWindowLongPtrW, WS_CHILD,
};

use super::{Told, Way, WindowError};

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

/// The answer comes before this returns.
pub(super) fn set_owner_then(child: WindowHandle<'_>, owner: WindowHandle<'_>, told: Told) {
    told(set_owner(child, owner));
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
    // outlive the call); reading a window's style reads nothing but the window's record.
    let style = unsafe { GetWindowLongW(child, GWL_STYLE) }.cast_unsigned();
    if style & WS_CHILD.0 != 0 {
        // A child window's `GWLP_HWNDPARENT` is its parent, which the change would replace.
        return Err(WindowError::Failed(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a child window has a parent, not an owner",
        )));
    }
    // SAFETY: as above; asking for a window's owner reads nothing but the window's record. A
    // window without an owner answers an error, which is no owner here.
    let current = unsafe { GetWindow(child, GW_OWNER) }.ok();
    if current == Some(owner) {
        return Ok(());
    }
    // SAFETY: as above. `child` is a top-level window (not `WS_CHILD`, checked above), whose
    // `GWLP_HWNDPARENT` is its owner, which a live window may be; `SetWindowLongPtrW` answers
    // the owner before, 0 for none, and the last error, cleared first, tells a failure from no
    // owner before.
    let error = unsafe {
        SetLastError(WIN32_ERROR(0));
        let before = SetWindowLongPtrW(child, GWLP_HWNDPARENT, owner_number.get());
        (before == 0 && GetLastError() != WIN32_ERROR(0)).then(io::Error::last_os_error)
    };
    error.map_or(Ok(()), |error| Err(WindowError::Failed(error)))
}

#[cfg(test)]
mod tests {
    use raw_window_handle::{HandleError, HasWindowHandle, Win32WindowHandle};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GetParent, IsWindowVisible, WINDOW_EX_STYLE,
        WS_OVERLAPPEDWINDOW,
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

        /// A child window (`WS_CHILD`) of `parent`, hidden.
        fn child_of(parent: &Made) -> Made {
            // SAFETY: as in `new`, with a live parent of this thread; the child is destroyed
            // with its parent or when dropped, whichever comes first.
            let hwnd = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("STATIC"),
                    w!("rf-platform test child window"),
                    WS_CHILD,
                    0,
                    0,
                    20,
                    10,
                    Some(parent.0),
                    None,
                    None,
                    None,
                )
            }
            .expect("a hidden child window");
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
        // A child window has a parent, which stays: refused.
        let inner = Made::child_of(&own);
        assert!(matches!(
            super::super::set_owner(&inner, &main),
            Err(WindowError::Failed(_))
        ));
        // SAFETY: both windows live until the end of the test.
        assert_eq!(unsafe { GetParent(inner.0) }.ok(), Some(own.0));
        // The answer comes before `set_owner_then` returns.
        let (tell, answer) = std::sync::mpsc::channel();
        super::super::set_owner_then(&own, &main, move |told| {
            let _ = tell.send(told);
        });
        assert!(matches!(answer.try_recv(), Ok(Ok(()))));
        assert_eq!(own.owner(), Some(main.0));
    }
}
