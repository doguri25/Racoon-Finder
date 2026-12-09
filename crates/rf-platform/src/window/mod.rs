//! One window that belongs to another (LAY-09): the job panel's own window is the main
//! window's, so that it stays above the main window and goes with it when it is minimized
//! ([`set_owner`]). The app hands over both windows as winit gives them (raw-window-handle 0.6,
//! borrowed from the live windows).
//!
//! - **Windows:** an owned top-level window, `SetWindowLongPtrW(child, GWLP_HWNDPARENT, owner)`.
//!   The change neither shows, hides nor activates the window, and its taskbar button stays (a
//!   window with `WS_EX_APPWINDOW`, as winit makes them, keeps its own: the app takes it off
//!   by winit's own call). A window owned by that owner already is left alone; a child window
//!   (`WS_CHILD`), which has a parent and no owner, is refused.
//! - **macOS:** a child window, `[owner addChildWindow:child ordered:NSWindowAbove]`, the windows
//!   being those of the `NSView`s the handles name. Only on the main thread, where the windows
//!   live. A child window moves with its parent, and `AppKit` lets it go when it is ordered
//!   out (hidden): the app calls this again at each show.
//! - **X11:** `WM_TRANSIENT_FOR` on the child, naming the owner, which window managers read as
//!   "keep it above that window, and minimize it with it". The window is mapped already, so the
//!   hint comes after its first map, which the major window managers (Mutter, `KWin`, xfwm4,
//!   Openbox) take as it changes. It is written on an X connection of its own (x11rb's, in pure
//!   Rust), by one worker thread that keeps that connection: making one reads the X authority
//!   file, which the UI thread never does, and the server's answer comes when it comes. So the
//!   answer is told later, on the worker ([`set_owner_then`]); once told, the server has the
//!   property.
//! - **Wayland**, a window of another kind (the web), or two windows of different kinds:
//!   [`WindowError::Unsupported`], and nothing changes: the window stands on its own.
//!
//! The calls are the UI thread's (the windows' own). [`set_owner_then`] never waits: on Windows
//! and macOS it tells its answer before it returns, on X11 the worker tells it.

use std::fmt;
use std::io;
use std::sync::mpsc;

use raw_window_handle::{HandleError, HasWindowHandle, RawWindowHandle};

#[cfg(not(any(windows, target_os = "macos")))]
use self::linux as imp;
#[cfg(target_os = "macos")]
use self::macos as imp;
#[cfg(windows)]
use self::windows as imp;

#[cfg(not(any(windows, target_os = "macos")))]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

/// Why a window could not be made another's.
#[derive(Debug)]
#[non_exhaustive]
pub enum WindowError {
    /// The system, or the kind of the windows, has no way (Wayland, the web, two windows of
    /// different kinds).
    Unsupported,
    /// A window has no handle: not made yet, or gone.
    NoHandle,
    /// macOS: not called on the main thread, where the windows live.
    NotMainThread,
    /// The system refused, or a window was asked to belong to itself.
    Failed(io::Error),
}

impl fmt::Display for WindowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WindowError::Unsupported => f.write_str("windows of this kind cannot belong to others"),
            WindowError::NoHandle => f.write_str("the window has no handle"),
            WindowError::NotMainThread => f.write_str("the windows are the main thread's"),
            WindowError::Failed(error) => write!(f, "the window system refused: {error}"),
        }
    }
}

impl std::error::Error for WindowError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            WindowError::Failed(error) => Some(error),
            _ => None,
        }
    }
}

impl From<HandleError> for WindowError {
    fn from(error: HandleError) -> WindowError {
        match error {
            HandleError::NotSupported => WindowError::Unsupported,
            _ => WindowError::NoHandle,
        }
    }
}

/// Whom [`set_owner_then`] tells its answer: at once, on the calling thread, or later, on
/// another (X11's worker).
pub type Told = Box<dyn FnOnce(Result<(), WindowError>) + Send>;

/// The way one window is made another's, by the kind of both windows' handles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    /// Two Windows windows (`HWND`): an owned window.
    Owned,
    /// Two macOS windows (the `NSView`s of their content): a child window.
    Child,
    /// Two X11 windows (Xlib's or XCB's names for them): a transient window.
    Transient,
}

/// The way a window of `child`'s kind is made one of `owner`'s kind's, whatever the system:
/// `None` for none (Wayland, the web, two kinds of windows, an X11 handle that names no window).
fn way(child: RawWindowHandle, owner: RawWindowHandle) -> Option<Way> {
    let x11 = |handle: RawWindowHandle| match handle {
        RawWindowHandle::Xlib(xlib) => xlib.window != 0,
        RawWindowHandle::Xcb(_) => true,
        _ => false,
    };
    match (child, owner) {
        (RawWindowHandle::Win32(_), RawWindowHandle::Win32(_)) => Some(Way::Owned),
        (RawWindowHandle::AppKit(_), RawWindowHandle::AppKit(_)) => Some(Way::Child),
        (child, owner) if x11(child) && x11(owner) => Some(Way::Transient),
        _ => None,
    }
}

/// Makes `child` a window of `owner`'s (LAY-09): on Windows an owned window, on macOS a child
/// window, on X11 a transient one (the module's notes say how). It stays above `owner` and goes
/// with it when `owner` is minimized; it is neither shown nor given the keyboard here. The answer
/// goes to `told`: before this returns on Windows and macOS and for every refusal here, later and
/// on X11's worker thread otherwise. Never waits.
///
/// [`WindowError::Unsupported`] where the system has no way (Wayland) or the windows are of
/// different kinds; [`WindowError::NoHandle`] for a window without a handle; a window asked to
/// belong to itself fails. On the UI thread, while both windows live.
pub fn set_owner_then(
    child: &impl HasWindowHandle,
    owner: &impl HasWindowHandle,
    told: impl FnOnce(Result<(), WindowError>) + Send + 'static,
) {
    let handles = child
        .window_handle()
        .and_then(|child| Ok((child, owner.window_handle()?)));
    let (child, owner) = match handles {
        Ok(handles) => handles,
        Err(error) => return told(Err(error.into())),
    };
    if way(child.as_raw(), owner.as_raw()) != Some(imp::WAY) {
        return told(Err(WindowError::Unsupported));
    }
    if child.as_raw() == owner.as_raw() {
        return told(Err(WindowError::Failed(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a window cannot belong to itself",
        ))));
    }
    imp::set_owner_then(child, owner, Box::new(told));
}

/// [`set_owner_then`], waiting for its answer: at once on Windows and macOS, for X11's worker
/// (and the X server) on X11. Not for the UI thread on X11.
pub fn set_owner(
    child: &impl HasWindowHandle,
    owner: &impl HasWindowHandle,
) -> Result<(), WindowError> {
    let (tell, answer) = mpsc::channel();
    set_owner_then(child, owner, move |told| {
        let _ = tell.send(told);
    });
    answer
        .recv()
        .unwrap_or_else(|_| Err(WindowError::Failed(io::Error::other("no answer came"))))
}

#[cfg(test)]
mod tests {
    use std::ffi::c_ulong;
    use std::num::{NonZeroIsize, NonZeroU32};
    use std::ptr::NonNull;

    use raw_window_handle::{
        AppKitWindowHandle, WaylandWindowHandle, WebWindowHandle, Win32WindowHandle, WindowHandle,
        XcbWindowHandle, XlibWindowHandle,
    };

    use super::*;

    fn win32(hwnd: isize) -> RawWindowHandle {
        Win32WindowHandle::new(NonZeroIsize::new(hwnd).expect("not zero")).into()
    }

    fn appkit() -> RawWindowHandle {
        AppKitWindowHandle::new(NonNull::dangling()).into()
    }

    fn xlib(window: c_ulong) -> RawWindowHandle {
        XlibWindowHandle::new(window).into()
    }

    fn xcb(window: u32) -> RawWindowHandle {
        XcbWindowHandle::new(NonZeroU32::new(window).expect("not zero")).into()
    }

    fn wayland() -> RawWindowHandle {
        WaylandWindowHandle::new(NonNull::dangling()).into()
    }

    #[test]
    fn each_kind_of_window_has_its_way_and_wayland_none() {
        assert_eq!(way(win32(1), win32(2)), Some(Way::Owned));
        assert_eq!(way(appkit(), appkit()), Some(Way::Child));
        // Xlib and XCB name the same X11 windows.
        assert_eq!(way(xlib(0x40_0001), xlib(0x40_0002)), Some(Way::Transient));
        assert_eq!(way(xcb(0x40_0001), xlib(0x40_0002)), Some(Way::Transient));
        assert_eq!(way(xlib(0x40_0001), xcb(0x40_0002)), Some(Way::Transient));
        // No way on Wayland, on the web, between two kinds of windows, or for an Xlib handle
        // that names no window.
        assert_eq!(way(wayland(), wayland()), None);
        assert_eq!(way(WebWindowHandle::new(1).into(), win32(2)), None);
        assert_eq!(way(win32(1), appkit()), None);
        assert_eq!(way(appkit(), xlib(7)), None);
        assert_eq!(way(xlib(7), wayland()), None);
        assert_eq!(way(xlib(0), xlib(7)), None);
        // Each system has its own.
        let here = if cfg!(windows) {
            Way::Owned
        } else if cfg!(target_os = "macos") {
            Way::Child
        } else {
            Way::Transient
        };
        assert_eq!(imp::WAY, here);
    }

    #[test]
    fn a_window_without_a_handle_belongs_to_no_other() {
        /// A window not made yet.
        struct NotMade;

        impl HasWindowHandle for NotMade {
            fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
                Err(HandleError::Unavailable)
            }
        }

        /// A window whose system raw-window-handle cannot name.
        struct Unnamed;

        impl HasWindowHandle for Unnamed {
            fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
                Err(HandleError::NotSupported)
            }
        }

        assert!(matches!(
            set_owner(&NotMade, &NotMade),
            Err(WindowError::NoHandle)
        ));
        assert!(matches!(
            set_owner(&Unnamed, &NotMade),
            Err(WindowError::Unsupported)
        ));
        assert!(matches!(
            set_owner(&NotMade, &Unnamed),
            Err(WindowError::NoHandle)
        ));
        // A refusal is told before the call returns, on the calling thread.
        let (tell, answer) = mpsc::channel();
        let here = std::thread::current().id();
        set_owner_then(&Unnamed, &Unnamed, move |told| {
            let _ = tell.send((told, std::thread::current().id()));
        });
        let (told, on) = answer.try_recv().expect("told already");
        assert!(matches!(told, Err(WindowError::Unsupported)));
        assert_eq!(on, here);
        // What each says.
        assert!(WindowError::Unsupported.to_string().contains("cannot"));
        let failed = WindowError::Failed(io::Error::other("no"));
        assert!(failed.to_string().ends_with("no"), "{failed}");
        assert!(std::error::Error::source(&failed).is_some());
    }
}
