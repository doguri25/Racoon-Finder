//! A transient window on X11: `WM_TRANSIENT_FOR` on the child, naming the owner (ICCCM 4.1.2.6),
//! which window managers read as "keep it above that window, and minimize it with it". winit
//! 0.30 has no call for it on a window that is made already, so the property is written on an X
//! connection of this module's own: x11rb's, in pure Rust, which winit has in the lock file
//! already. A window's id names it on the X server for every client.
//!
//! The window is mapped by then (winit makes and shows it before the app hands it over), so the
//! hint comes after the first map: Mutter, `KWin`, xfwm4 and Openbox read it again as it changes.
//!
//! Making a connection reads the X authority file, which the UI thread never does, and an answer
//! of the server can take long: one worker thread, made at the first request, writes every
//! property on one connection of its own, made again when it breaks, and tells each answer to the
//! caller's `told`, on the worker. The caller never waits. Wayland has no such way here:
//! [`WindowError::Unsupported`].

use std::io;
use std::sync::mpsc::{self, Receiver, SendError, Sender};
use std::sync::{Mutex, PoisonError};

use raw_window_handle::{RawWindowHandle, WindowHandle};
use x11rb::errors::ReplyError;
use x11rb::protocol::xproto::{AtomEnum, PropMode};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt;

use super::{Told, Way, WindowError};

/// The way of this system.
pub(super) const WAY: Way = Way::Transient;

/// One property to write: `WM_TRANSIENT_FOR` = `owner` on `child`, and whom to tell.
struct Request {
    child: u32,
    owner: u32,
    told: Told,
}

/// The worker's queue, once it was made; made again when the worker is gone.
static WORKER: Mutex<Option<Sender<Request>>> = Mutex::new(None);

/// The X11 id of `handle`'s window; `None` for a handle of another kind (Wayland's) or an id
/// that is none.
fn window_of(handle: WindowHandle<'_>) -> Option<u32> {
    match handle.as_raw() {
        RawWindowHandle::Xlib(xlib) => u32::try_from(xlib.window).ok().filter(|id| *id != 0),
        RawWindowHandle::Xcb(xcb) => Some(xcb.window.get()),
        _ => None,
    }
}

pub(super) fn set_owner_then(child: WindowHandle<'_>, owner: WindowHandle<'_>, told: Told) {
    let (Some(child), Some(owner)) = (window_of(child), window_of(owner)) else {
        told(Err(WindowError::Unsupported));
        return;
    };
    ask(Request { child, owner, told });
}

/// Hands `request` to the worker, made first when there is none (or it is gone); a worker that
/// cannot be made answers at once.
fn ask(request: Request) {
    let mut worker = WORKER.lock().unwrap_or_else(PoisonError::into_inner);
    let request = match worker.as_ref() {
        Some(queue) => match queue.send(request) {
            Ok(()) => return,
            // The worker is gone: a new one takes the request.
            Err(SendError(request)) => request,
        },
        None => request,
    };
    let (queue, requests) = mpsc::channel();
    let made = std::thread::Builder::new()
        .name("rf-platform-owner".to_owned())
        .spawn(move || serve(&requests, connect, write));
    match made {
        Ok(_) => {
            // The worker holds the other end until its queue is dropped: this cannot fail.
            let _ = queue.send(request);
            *worker = Some(queue);
        }
        Err(error) => (request.told)(Err(WindowError::Failed(error))),
    }
}

/// How a write went wrong.
#[derive(Debug)]
enum Failure {
    /// The connection broke: it is made again.
    Broken(WindowError),
    /// The server refused (a window that is not there): the connection is fine.
    Refused(WindowError),
}

/// The worker: each request in turn, on the connection there is (`connect` makes one when there
/// is none), told to its caller. Until the queue is dropped.
fn serve<C>(
    requests: &Receiver<Request>,
    mut connect: impl FnMut() -> Result<C, WindowError>,
    mut write: impl FnMut(&C, u32, u32) -> Result<(), Failure>,
) {
    let mut connection = None;
    for Request { child, owner, told } in requests {
        told(answer(
            &mut connection,
            &mut connect,
            &mut write,
            child,
            owner,
        ));
    }
}

/// Writes `owner` on `child` on `connection`, made first when there is none; one that breaks is
/// made again, once, and the write tried again on it.
fn answer<C>(
    connection: &mut Option<C>,
    connect: &mut impl FnMut() -> Result<C, WindowError>,
    write: &mut impl FnMut(&C, u32, u32) -> Result<(), Failure>,
    child: u32,
    owner: u32,
) -> Result<(), WindowError> {
    let mut tried = false;
    loop {
        let made = match connection.take() {
            Some(made) => made,
            None => connect()?,
        };
        match write(&made, child, owner) {
            Ok(()) => {
                *connection = Some(made);
                return Ok(());
            }
            Err(Failure::Refused(error)) => {
                *connection = Some(made);
                return Err(error);
            }
            Err(Failure::Broken(error)) if tried => return Err(error),
            Err(Failure::Broken(_)) => tried = true,
        }
    }
}

/// A connection to the display `$DISPLAY` names. Reads the X authority file: the worker's.
fn connect() -> Result<RustConnection, WindowError> {
    x11rb::connect(None)
        .map(|(connection, _)| connection)
        .map_err(|error| failed(&error))
}

/// Writes `WM_TRANSIENT_FOR` = `owner` on the X11 window `child`, and waits for the server's
/// answer. Blocks: the worker's.
fn write(connection: &RustConnection, child: u32, owner: u32) -> Result<(), Failure> {
    let sent = connection
        .change_property32(
            PropMode::REPLACE,
            child,
            AtomEnum::WM_TRANSIENT_FOR,
            AtomEnum::WINDOW,
            &[owner],
        )
        .map_err(|error| Failure::Broken(failed(&error)))?;
    sent.check().map_err(|error| match error {
        ReplyError::X11Error(_) => Failure::Refused(failed(&error)),
        ReplyError::ConnectionError(_) => Failure::Broken(failed(&error)),
    })
}

fn failed(error: &dyn std::fmt::Display) -> WindowError {
    WindowError::Failed(io::Error::other(error.to_string()))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::collections::VecDeque;

    use x11rb::COPY_DEPTH_FROM_PARENT;
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ConnectionExt as _, CreateWindowAux, WindowClass};

    use super::*;

    /// A stand-in for the X server: each connection made is numbered, and the writes go as
    /// `writes` says, in turn.
    struct Server {
        made: Cell<u32>,
        writes: std::cell::RefCell<VecDeque<Result<(), Failure>>>,
        /// The connections the writes were made on.
        on: std::cell::RefCell<Vec<u32>>,
    }

    impl Server {
        fn new(writes: impl IntoIterator<Item = Result<(), Failure>>) -> Server {
            Server {
                made: Cell::new(0),
                writes: std::cell::RefCell::new(writes.into_iter().collect()),
                on: std::cell::RefCell::new(Vec::new()),
            }
        }

        fn answer(&self, connection: &mut Option<u32>) -> Result<(), WindowError> {
            answer(
                connection,
                &mut || {
                    self.made.set(self.made.get() + 1);
                    Ok(self.made.get())
                },
                &mut |made: &u32, _, _| {
                    self.on.borrow_mut().push(*made);
                    self.writes
                        .borrow_mut()
                        .pop_front()
                        .expect("a write planned")
                },
                2,
                1,
            )
        }
    }

    fn broken() -> Failure {
        Failure::Broken(WindowError::Failed(io::Error::other("broken")))
    }

    fn refused() -> Failure {
        Failure::Refused(WindowError::Failed(io::Error::other("BadWindow")))
    }

    #[test]
    fn the_worker_keeps_one_connection_and_makes_it_again_when_it_breaks() {
        let server = Server::new([
            Ok(()),
            Ok(()),
            Err(broken()),
            Ok(()),
            Err(refused()),
            Ok(()),
        ]);
        let mut connection = None;
        // Made at the first write, kept for the next.
        assert!(server.answer(&mut connection).is_ok());
        assert!(server.answer(&mut connection).is_ok());
        // It broke: made again, and the write goes through on the new one.
        assert!(server.answer(&mut connection).is_ok());
        // The server refuses a window: told, and the connection stays.
        assert!(matches!(
            server.answer(&mut connection),
            Err(WindowError::Failed(_))
        ));
        assert!(server.answer(&mut connection).is_ok());
        assert_eq!(*server.on.borrow(), [1, 1, 1, 2, 2, 2]);
        assert_eq!(server.made.get(), 2);
    }

    #[test]
    fn a_connection_that_breaks_again_is_told_and_made_at_the_next_request() {
        let server = Server::new([Err(broken()), Err(broken()), Ok(())]);
        let mut connection = None;
        assert!(matches!(
            server.answer(&mut connection),
            Err(WindowError::Failed(_))
        ));
        assert_eq!(connection, None);
        assert!(server.answer(&mut connection).is_ok());
        assert_eq!(*server.on.borrow(), [1, 2, 3]);
    }

    #[test]
    fn without_a_connection_each_request_is_told_so() {
        let mut tries = 0;
        let mut connection: Option<u32> = None;
        for _ in 0..2 {
            let told = answer(
                &mut connection,
                &mut || {
                    tries += 1;
                    Err(WindowError::Failed(io::Error::other("no display")))
                },
                &mut |_: &u32, _, _| unreachable!("no connection, no write"),
                2,
                1,
            );
            assert!(matches!(told, Err(WindowError::Failed(_))));
        }
        assert_eq!(tries, 2, "a connection is tried again at each request");
    }

    #[test]
    fn a_window_the_server_does_not_have_belongs_to_no_other_and_the_caller_hears_so() {
        // Without a display the worker cannot connect; with one, the server has no such
        // windows. Either way the worker answers, on its own thread.
        let (tell, answered) = mpsc::channel();
        ask(Request {
            child: 0x7fff_fff0,
            owner: 0x7fff_fff1,
            told: Box::new(move |told| {
                let _ = tell.send((told, std::thread::current().name().map(str::to_owned)));
            }),
        });
        let (told, on) = answered.recv().expect("an answer");
        assert!(matches!(told, Err(WindowError::Failed(_))), "{told:?}");
        assert_eq!(on.as_deref(), Some("rf-platform-owner"));
    }

    #[test]
    fn a_window_that_is_none_belongs_to_no_other() {
        // With a display or without (no X server to reach): window 0 is no window.
        let told = answer(&mut None, &mut connect, &mut write, 0, 0);
        assert!(matches!(told, Err(WindowError::Failed(_))), "{told:?}");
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

        // Through the worker, as the app asks.
        let (tell, answered) = mpsc::channel();
        ask(Request {
            child: own,
            owner: main,
            told: Box::new(move |told| {
                let _ = tell.send(told);
            }),
        });
        answered.recv().expect("an answer").expect("written");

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
        // A window that is not there: the server says so, and the connection stays.
        let mut kept = Some(connect().expect("a connection"));
        assert!(
            answer(
                &mut kept,
                &mut connect,
                &mut write,
                own.wrapping_add(1000),
                main
            )
            .is_err()
        );
        assert!(kept.is_some());
    }
}
