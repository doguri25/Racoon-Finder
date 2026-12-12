//! Requests to open a folder, sent from one process of the app to the one that runs (PRD
//! WINX-03, WINX-05): a second start of the app, or the launcher the shell runs, hands the folder
//! over instead of opening a window of its own.
//!
//! A request is one line of JSON and its reply one line of text ([`encode`], [`decode`],
//! [`Reply::line`], [`Reply::parse`]). They travel over an [`Endpoint`]:
//! - on Windows, the named pipe `\\.\pipe\<DATA_DIR_NAME>-open-<session>`, one per user
//!   session, which refuses clients from other machines and other users: its DACL admits the
//!   user alone, and a client sends nothing unless the pipe's owner is its user and the process
//!   that serves it runs as its user;
//! - elsewhere, the Unix domain socket `open.sock` in the app's data folder, which only the user
//!   may use. A known limit there: the client does not ask who listens on the socket, so whoever
//!   may write the data folder, or a folder above it, could put a socket of their own in its
//!   place and take the requests (a member of the user's group, under a umask of 002).
//!
//! An elevated app (run as administrator) is out of reach of a launcher or a second start that is
//! not elevated: the client cannot open the elevated process's token, or the pipe at all, and
//! takes it as [`SendError::NoServer`]. Nothing is sent.
//!
//! The app [`serve`]s its endpoint on a thread of its own; another process [`send`]s it one
//! request and waits a bounded time for the reply. A connection carries one request: the server
//! reads one line, answers it and closes. A connection that sends no line within a few seconds,
//! or a line longer than [`MAX_LINE`], is dropped, so it cannot hold up the next one.
//!
//! The launcher links this crate, so it depends on nothing but `rf-core`, serde and, on Windows,
//! the `windows` crate (elsewhere, `rustix` for `poll`).

mod request;

#[cfg(windows)]
mod pipe_windows;
#[cfg(unix)]
mod socket_unix;

#[cfg(windows)]
use pipe_windows as imp;
#[cfg(unix)]
use socket_unix as imp;

#[cfg(not(any(unix, windows)))]
compile_error!("rf-ipc carries requests over named pipes (Windows) and Unix sockets only");

#[cfg(test)]
mod tests;

use std::fmt;
use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::time::{Duration, Instant};

use rf_core::AppPaths;
use rf_core::identity::DATA_DIR_NAME;

pub use request::{
    DecodeError, EncodeError, FORMAT_VERSION, MAX_LINE, OpenRequest, OpenTarget, Reply, Request,
    Source, decode, encode,
};

/// The name of the app's socket in its data folder (not Windows).
pub const SOCKET_FILE: &str = "open.sock";

/// How long the server gives a connection in all: to send its line, take the reply and (on
/// Windows) close its end. The time the handler takes is not counted. A connection that takes
/// longer is dropped, so it holds up the next one for no longer than this.
const READ_TIMEOUT: Duration = Duration::from_secs(2);

/// Where requests go: the app's pipe or socket ([`Endpoint::for_app`]), or one that a test
/// names ([`Endpoint::named`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint(imp::Address);

impl Endpoint {
    /// The endpoint of the app whose folders are `paths`. On Windows, the pipe of this user
    /// session (`None` when the session cannot be told). Elsewhere, the socket in the data
    /// folder: `None` when its path is too long for a socket (`sun_path` holds 108 bytes on
    /// Linux and 104 on macOS, its NUL included); the app then goes without one.
    pub fn for_app(paths: &AppPaths) -> Option<Endpoint> {
        imp::app_address(paths).map(Endpoint)
    }

    /// An endpoint of its own for `test_name`, never the app's: on Windows the pipe
    /// `\\.\pipe\<DATA_DIR_NAME>-<test_name>`, elsewhere the socket
    /// `<temp>/<DATA_DIR_NAME>-<test_name>.sock`. The name is used as it is: give a short one
    /// of letters, digits and `-`, unique to the test (with the process id and a counter, say).
    pub fn named(test_name: &str) -> Endpoint {
        Endpoint(imp::named_address(test_name))
    }
}

impl fmt::Display for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        #[cfg(unix)]
        let shown = self.0.display();
        #[cfg(windows)]
        let shown = &self.0;
        write!(f, "{shown}")
    }
}

/// A running server ([`serve`]). Dropping it stops its thread and waits for it: at once, unless
/// the handler is running, which it lets finish. On Unix it then removes the socket.
#[derive(Debug)]
pub struct Server {
    inner: imp::Server,
}

impl Server {
    /// Whether the server's thread still serves. It ends early only when the endpoint fails in a
    /// way it cannot go on from (a pipe that takes no clients any more, on Windows); a handler
    /// that panics does not end it (see [`serve`]). A server that has ended can be dropped and
    /// the endpoint served again.
    pub fn is_running(&self) -> bool {
        self.inner.is_running()
    }
}

/// Why [`send`] did not get a reply.
#[derive(Debug, thiserror::Error)]
pub enum SendError {
    /// Nothing of the user's serves the endpoint: no app runs, it runs without a server, or
    /// what holds the name is not the user's (another user's pipe, or an elevated app's when
    /// this process is not elevated). Nothing was sent.
    #[error("nothing serves the endpoint")]
    NoServer,
    /// The server did not take the request, or did not answer it, within the wait.
    #[error("no reply came in time")]
    TimedOut,
    /// The request cannot be put on a line (a path that is not Unicode, or too long a line):
    /// nothing was sent.
    #[error(transparent)]
    Encode(#[from] EncodeError),
    /// The connection failed, or brought something that is not a reply.
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// What a server does with each request; called on the server's thread.
type Handler = Box<dyn FnMut(Request) -> Reply + Send>;

/// Serves `endpoint` on a thread of its own until the [`Server`] is dropped: each request a
/// client sends is handed to `handler`, one at a time, and its [`Reply`] goes back. A line that
/// is not a request gets [`Reply::Refused`] without the handler. A handler that panics answers
/// `NO internal` for that request, and the server goes on with the next one, to the same
/// handler: one request that trips a fault does not end the server. Fails when the endpoint
/// cannot be served, among others when another server serves it.
pub fn serve(
    endpoint: &Endpoint,
    handler: impl FnMut(Request) -> Reply + Send + 'static,
) -> io::Result<Server> {
    serve_with(endpoint, Box::new(handler), READ_TIMEOUT)
}

/// [`serve`] with `timeout` in place of [`READ_TIMEOUT`].
fn serve_with(endpoint: &Endpoint, handler: Handler, timeout: Duration) -> io::Result<Server> {
    imp::serve(&endpoint.0, handler, timeout).map(|inner| Server { inner })
}

/// Sends `request` to the server of `endpoint` and returns its reply. Everything (waiting for a
/// busy server, sending, the reply) happens within `wait`; with no server it returns at once.
pub fn send(endpoint: &Endpoint, request: &Request, wait: Duration) -> Result<Reply, SendError> {
    let line = encode(request)?;
    imp::send(&endpoint.0, line.as_bytes(), wait)
}

/// The name of the app's pipe in the Windows session `session`.
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "used on Windows; tested on every OS")
)]
fn app_pipe_name(session: u32) -> String {
    format!(r"\\.\pipe\{DATA_DIR_NAME}-open-{session}")
}

/// The name of the Windows pipe of [`Endpoint::named`].
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "used on Windows; tested on every OS")
)]
fn named_pipe_name(test_name: &str) -> String {
    format!(r"\\.\pipe\{DATA_DIR_NAME}-{test_name}")
}

/// The time left until `deadline`, or `None` once it has passed.
fn left(deadline: Instant) -> Option<Duration> {
    let left = deadline.saturating_duration_since(Instant::now());
    (!left.is_zero()).then_some(left)
}

/// Gathers the bytes of one line as they come in chunks, never more than [`MAX_LINE`].
#[derive(Debug, Default)]
struct LineReader {
    bytes: Vec<u8>,
}

/// Where a [`LineReader`] stands after a chunk.
#[derive(Debug, PartialEq, Eq)]
enum Line {
    /// No `\n` yet: more is needed.
    More,
    /// The line, without its `\n`; what came after it is dropped.
    Whole(Vec<u8>),
    /// The line is longer than [`MAX_LINE`]; nothing more should be read.
    TooLong,
}

impl LineReader {
    fn push(&mut self, chunk: &[u8]) -> Line {
        let searched = self.bytes.len();
        self.bytes.extend_from_slice(chunk);
        let end = self.bytes[searched..]
            .iter()
            .position(|&b| b == b'\n')
            .map(|at| searched + at);
        match end {
            // The line and its `\n` fit in `MAX_LINE`.
            Some(end) if end < MAX_LINE => {
                self.bytes.truncate(end);
                Line::Whole(std::mem::take(&mut self.bytes))
            }
            Some(_) => Line::TooLong,
            // A `\n` still to come would make the line too long.
            None if self.bytes.len() >= MAX_LINE => Line::TooLong,
            None => Line::More,
        }
    }
}

/// The server's reply to `line` (without its `\n`): the handler's, when it is a request, or
/// `NO internal` when the handler panics. The time the handler takes is added to `deadline`, the
/// connection's: the client is not charged for it, so a slow handler does not cost it its reply.
fn answer(line: &[u8], handler: &mut Handler, deadline: &mut Instant) -> Reply {
    match std::str::from_utf8(line) {
        Ok(text) => match decode(text) {
            Ok(request) => {
                let handling = Instant::now();
                let reply = panic::catch_unwind(AssertUnwindSafe(|| handler(request)))
                    .unwrap_or_else(|_| Reply::Refused("internal".to_owned()));
                *deadline += handling.elapsed();
                reply
            }
            Err(error) => Reply::Refused(error.to_string()),
        },
        Err(_) => Reply::Refused("the line is not UTF-8".to_owned()),
    }
}

/// The reply in `line` (without its `\n`), as [`send`] returns it.
fn reply_of(line: &[u8]) -> Result<Reply, SendError> {
    std::str::from_utf8(line)
        .ok()
        .and_then(|text| Reply::parse(text).ok())
        .ok_or_else(|| {
            SendError::Io(io::Error::new(
                io::ErrorKind::InvalidData,
                "the reply is not one of the format",
            ))
        })
}

/// The server closed the connection before its reply was whole.
fn closed() -> SendError {
    SendError::Io(io::Error::new(
        io::ErrorKind::UnexpectedEof,
        "the server closed the connection without a reply",
    ))
}
