//! A transient window on X11: `WM_TRANSIENT_FOR` on the child, naming the owner (ICCCM 4.1.2.6),
//! which window managers read as "keep it above that window, and minimize it with it". winit
//! 0.30 has no call for it on a window that is made already, so the property is written on an X
//! connection of this module's own: x11rb's, in pure Rust, which winit has in the lock file
//! already. A window's id names it on the X server for every client.
//!
//! Making a connection reads the X authority file, which the UI thread never does: the write is
//! a worker thread's, whose answer the caller waits for, [`ANSWER_WAIT`] at most. So the server
//! has the property before the caller goes on (and, say, brings the owner forward: the window
//! manager then knows to keep the child above it), and a failure is told. Wayland has no such
//! way here: [`WindowError::Unsupported`].

use std::io;
use std::sync::mpsc;
use std::time::Duration;

use raw_window_handle::{RawWindowHandle, WindowHandle};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, PropMode};
use x11rb::wrapper::ConnectionExt;

use super::{Way, WindowError};

/// The way of this system.
pub(super) const WAY: Way = Way::Transient;

/// How long the caller waits for the worker's answer. A local X server answers in a few
/// milliseconds; past this the window is told to stand on its own (the property may still be
/// written later, which only keeps it above its owner).
const ANSWER_WAIT: Duration = Duration::from_millis(250);

/// The X11 id of `handle`'s window; `None` for a handle of another kind (Wayland's) or an id
/// that is none.
fn window_of(handle: WindowHandle<'_>) -> Option<u32> {
    match handle.as_raw() {
        RawWindowHandle::Xlib(xlib) => u32::try_from(xlib.window).ok().filter(|id| *id != 0),
        RawWindowHandle::Xcb(xcb) => Some(xcb.window.get()),
        _ => None,
    }
}

pub(super) fn set_owner(
    child: WindowHandle<'_>,
    owner: WindowHandle<'_>,
) -> Result<(), WindowError> {
    let (Some(child), Some(owner)) = (window_of(child), window_of(owner)) else {
        return Err(WindowError::Unsupported);
    };
    transient_in_time(child, owner)
}

/// [`transient_for`] on a worker thread, whose answer this waits for, [`ANSWER_WAIT`] at most.
fn transient_in_time(child: u32, owner: u32) -> Result<(), WindowError> {
    let (tell, answer) = mpsc::channel();
    std::thread::Builder::new()
        .name("rf-platform-owner".to_owned())
        .spawn(move || {
            let _ = tell.send(transient_for(child, owner));
        })
        .map_err(WindowError::Failed)?;
    answer.recv_timeout(ANSWER_WAIT).unwrap_or_else(|_| {
        Err(WindowError::Failed(io::Error::new(
            io::ErrorKind::TimedOut,
            "the X server did not answer in time",
        )))
    })
}

/// Writes `WM_TRANSIENT_FOR` = `owner` on the X11 window `child`, on a connection of its own to
/// the display `$DISPLAY` names, and waits for the server's answer. Blocks: a worker thread's.
fn transient_for(child: u32, owner: u32) -> Result<(), WindowError> {
    let failed =
        |error: &dyn std::fmt::Display| WindowError::Failed(io::Error::other(error.to_string()));
    let (connection, _) = x11rb::connect(None).map_err(|error| failed(&error))?;
    connection
        .change_property32(
            PropMode::REPLACE,
            child,
            AtomEnum::WM_TRANSIENT_FOR,
            AtomEnum::WINDOW,
            &[owner],
        )
        .map_err(|error| failed(&error))?
        .check()
        .map_err(|error| failed(&error))?;
    connection.flush().map_err(|error| failed(&error))
}

#[cfg(test)]
mod tests {
    use x11rb::COPY_DEPTH_FROM_PARENT;
    use x11rb::protocol::xproto::{ConnectionExt as _, CreateWindowAux, WindowClass};

    use super::*;

    #[test]
    fn a_window_that_is_none_belongs_to_no_other() {
        // With a display or without (no X server to reach): window 0 is no window.
        assert!(matches!(transient_for(0, 0), Err(WindowError::Failed(_))));
    }

    #[test]
    fn a_window_the_server_does_not_have_belongs_to_no_other_and_the_caller_hears_so() {
        // Without a display the worker cannot connect; with one, the server has no such
        // windows. Either way the answer comes back, within the wait.
        let started = std::time::Instant::now();
        let told = transient_in_time(0x7fff_fff0, 0x7fff_fff1);
        assert!(matches!(told, Err(WindowError::Failed(_))), "{told:?}");
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    #[ignore = "needs an interactive session"]
    fn a_window_is_transient_for_its_owner() {
        let (connection, screen) = x11rb::connect(None).expect("an X display ($DISPLAY)");
        let root = connection.setup().roots[screen].root;
        let make = || {
            let id = connection.generate_id().expect("an id");
            connection
                .create_window(
                    COPY_DEPTH_FROM_PARENT,
                    id,
                    root,
                    0,
                    0,
                    200,
                    100,
                    0,
                    WindowClass::INPUT_OUTPUT,
                    x11rb::COPY_FROM_PARENT,
                    &CreateWindowAux::new(),
                )
                .expect("sent")
                .check()
                .expect("a window");
            id
        };
        let (main, own) = (make(), make());

        transient_for(own, main).expect("written");

        let read = connection
            .get_property(
                false,
                own,
                AtomEnum::WM_TRANSIENT_FOR,
                AtomEnum::WINDOW,
                0,
                1,
            )
            .expect("sent")
            .reply()
            .expect("read");
        assert_eq!(
            read.value32().and_then(|mut values| values.next()),
            Some(main)
        );
        // A window that is not there: the server says so.
        assert!(transient_for(own.wrapping_add(1000), main).is_err());
    }
}
