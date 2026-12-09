#![allow(
    unsafe_code,
    reason = "the windows of the `NSView`s raw-window-handle names, and `addChildWindow:ordered:`"
)]

//! A child window on macOS: `[owner addChildWindow:child ordered:NSWindowAbove]`, the windows
//! being those of the views of their content that the handles name (winit's). A child window
//! stays above its parent, moves with it, and is hidden with it while the parent is minimized.
//! `AppKit` lets a child go from its parent when the child is ordered out (hidden), so
//! the app makes it a child again at each show; a window that is a child of that parent already
//! is left alone. Only on the main thread, where the windows live.

use std::ffi::c_void;
use std::ptr::NonNull;

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSView, NSWindow, NSWindowOrderingMode};
use raw_window_handle::{RawWindowHandle, WindowHandle};

use super::{Told, Way, WindowError};

/// The way of this system.
pub(super) const WAY: Way = Way::Child;

/// The `NSView` of `handle`'s window content; `None` for a handle of another kind.
fn view_of(handle: WindowHandle<'_>) -> Option<NonNull<c_void>> {
    match handle.as_raw() {
        RawWindowHandle::AppKit(appkit) => Some(appkit.ns_view),
        _ => None,
    }
}

/// The window whose content is the view `view`, on the main thread (`_mtm`).
fn window_of(view: NonNull<c_void>, _mtm: MainThreadMarker) -> Option<Retained<NSWindow>> {
    // SAFETY: `view` is the `NSView` of a live window's content, as the `WindowHandle` the caller
    // borrowed from that window names it, and this is the main thread, where the view lives
    // (`_mtm`); it is retained for as long as it is used here.
    let view = unsafe { Retained::retain(view.as_ptr().cast::<NSView>()) }?;
    view.window()
}

/// The answer comes before this returns.
pub(super) fn set_owner_then(child: WindowHandle<'_>, owner: WindowHandle<'_>, told: Told) {
    told(set_owner(child, owner));
}

fn set_owner(
    child: WindowHandle<'_>,
    owner: WindowHandle<'_>,
) -> Result<(), WindowError> {
    let (Some(child), Some(owner)) = (view_of(child), view_of(owner)) else {
        return Err(WindowError::Unsupported);
    };
    // Off the main thread nothing of the windows is touched.
    let mtm = MainThreadMarker::new().ok_or(WindowError::NotMainThread)?;
    let (Some(child), Some(owner)) = (window_of(child, mtm), window_of(owner, mtm)) else {
        return Err(WindowError::NoHandle);
    };
    if Retained::as_ptr(&child) == Retained::as_ptr(&owner) {
        return Err(WindowError::Failed(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "a window cannot belong to itself",
        )));
    }
    if child
        .parentWindow()
        .is_some_and(|parent| Retained::as_ptr(&parent) == Retained::as_ptr(&owner))
    {
        return Ok(());
    }
    // SAFETY: both are live windows of this process, retained here, on the main thread; the
    // child is another window than its parent, and goes above it.
    unsafe { owner.addChildWindow_ordered(&child, NSWindowOrderingMode::Above) };
    Ok(())
}

#[cfg(test)]
mod tests {
    use raw_window_handle::{AppKitWindowHandle, HandleError, HasWindowHandle};

    use super::*;

    /// A handle that names, at the address it holds, a view that is not there: it is never
    /// looked at.
    struct Unlooked(usize);

    impl HasWindowHandle for Unlooked {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            let view = NonNull::new(std::ptr::without_provenance_mut::<c_void>(self.0))
                .ok_or(HandleError::Unavailable)?;
            // SAFETY: the view is never used: off the main thread (a test's thread),
            // `set_owner` refuses before it looks at a view.
            Ok(unsafe { WindowHandle::borrow_raw(AppKitWindowHandle::new(view).into()) })
        }
    }

    #[test]
    fn off_the_main_thread_no_window_is_touched() {
        // A test runs on a thread of its own, never the main one.
        assert!(MainThreadMarker::new().is_none());
        assert!(matches!(
            super::super::set_owner(&Unlooked(0x1000), &Unlooked(0x2000)),
            Err(WindowError::NotMainThread)
        ));
    }
}
