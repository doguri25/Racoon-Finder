//! The transport on Unix: a Unix domain socket.
//!
//! The server binds the socket file, makes it the user's alone (0600) and accepts on one thread,
//! one connection at a time; a file left by an app that ended without removing it is removed
//! first, unless a server still answers on it. Every read of a connection has the time that is
//! left of the connection's timeout, so a client that is silent, or sends its line slowly, is
//! dropped once the timeout has passed.
//!
//! The thread waits in `accept`, which nothing but a connection ends: dropping the [`Server`]
//! shuts the connection it serves down, then connects once to wake the thread, which sees that
//! it is stopped and ends. Then the socket file goes, if it is still the one the server made.

use std::fs::{self, Permissions};
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rf_core::AppPaths;
use rf_core::identity::DATA_DIR_NAME;

use crate::{
    DecodeError, Handler, Line, LineReader, Reply, SOCKET_FILE, SendError, answer, closed, left,
    reply_of,
};

/// A socket's path.
pub(crate) type Address = PathBuf;

/// The size of `sockaddr_un::sun_path`, which holds a socket's path and its NUL.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) const SUN_PATH: usize = 108;
#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub(crate) const SUN_PATH: usize = 104;

pub(crate) fn app_address(paths: &AppPaths) -> Option<PathBuf> {
    let path = paths.data_dir().join(SOCKET_FILE);
    fits(&path).then_some(path)
}

pub(crate) fn named_address(test_name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("{DATA_DIR_NAME}-{test_name}.sock"))
}

/// Whether `path` and its NUL fit in `sun_path`.
pub(crate) fn fits(path: &Path) -> bool {
    path.as_os_str().len() < SUN_PATH
}

/// The serving thread and the socket file it serves.
#[derive(Debug)]
pub(crate) struct Server {
    path: PathBuf,
    /// The device and inode of the socket file this server made: dropping the server removes
    /// that file and no other.
    file: (u64, u64),
    state: Arc<Mutex<State>>,
    thread: Option<JoinHandle<()>>,
}

/// What the thread and [`Server::drop`] share.
#[derive(Debug, Default)]
struct State {
    /// Set by the drop: the thread takes no connection from then on.
    stop: bool,
    /// A handle of the connection being served, which the drop shuts down.
    current: Option<UnixStream>,
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn serve(path: &Path, handler: Handler, timeout: Duration) -> io::Result<Server> {
    remove_stale(path)?;
    let listener = UnixListener::bind(path)?;
    let made = fs::symlink_metadata(path).and_then(|meta| {
        fs::set_permissions(path, Permissions::from_mode(0o600))?;
        Ok((meta.dev(), meta.ino()))
    });
    let file = match made {
        Ok(file) => file,
        Err(error) => {
            let _ = fs::remove_file(path);
            return Err(error);
        }
    };
    let state = Arc::new(Mutex::new(State::default()));
    let thread = std::thread::Builder::new()
        .name("rf-ipc-server".to_owned())
        .spawn({
            let state = Arc::clone(&state);
            move || run(&listener, &state, handler, timeout)
        });
    match thread {
        Ok(thread) => Ok(Server {
            path: path.to_path_buf(),
            file,
            state,
            thread: Some(thread),
        }),
        Err(error) => {
            let _ = fs::remove_file(path);
            Err(error)
        }
    }
}

/// Removes a socket file that no server answers on. A file that is not a socket is left to
/// `bind`, which refuses it.
fn remove_stale(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_socket() => {
            if UnixStream::connect(path).is_ok() {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    "a server answers on the socket",
                ));
            }
            fs::remove_file(path)
        }
        _ => Ok(()),
    }
}

/// The body of the serving thread: one connection after another, until stopped.
fn run(listener: &UnixListener, state: &Mutex<State>, mut handler: Handler, timeout: Duration) {
    loop {
        let accepted = listener.accept();
        let mut shared = lock(state);
        if shared.stop {
            return;
        }
        let Ok((stream, _)) = accepted else {
            drop(shared);
            // Out of file handles, say: give the system a moment rather than spin.
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        shared.current = stream.try_clone().ok();
        drop(shared);
        exchange(&stream, &mut handler, timeout);
        lock(state).current = None;
    }
}

/// Serves one connection: reads its line, answers it and closes, all within `timeout` (the
/// handler's time aside). The reply, once written, reaches the client even though the server
/// closes at once.
fn exchange(mut stream: &UnixStream, handler: &mut Handler, timeout: Duration) {
    let mut deadline = Instant::now() + timeout;
    let mut reader = LineReader::default();
    let mut chunk = [0_u8; 4096];
    let reply = loop {
        let Some(left) = left(deadline) else {
            return;
        };
        if stream.set_read_timeout(Some(left)).is_err() {
            return;
        }
        match stream.read(&mut chunk) {
            Ok(0) => return,
            Ok(read) => match reader.push(&chunk[..read]) {
                Line::More => {}
                Line::Whole(line) => break answer(&line, handler, &mut deadline),
                Line::TooLong => break Reply::Refused(DecodeError::TooLong.to_string()),
            },
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            // Timed out, shut down by the drop, or gone.
            Err(_) => return,
        }
    };
    // The write has what is left of the connection's time.
    if let Some(left) = left(deadline)
        && stream.set_write_timeout(Some(left)).is_ok()
    {
        let _ = stream.write_all(reply.line().as_bytes());
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        {
            let mut shared = lock(&self.state);
            shared.stop = true;
            if let Some(current) = shared.current.take() {
                let _ = current.shutdown(Shutdown::Both);
            }
        }
        let ours = self.is_ours();
        // A connection wakes the thread from `accept`.
        let woke = ours && UnixStream::connect(&self.path).is_ok();
        if let Some(thread) = self.thread.take()
            && (woke || thread.is_finished())
        {
            let _ = thread.join();
        }
        // Otherwise the file is gone or another's, and nothing can wake the thread: it is left
        // to end at its next connection, which may never come.
        if ours {
            let _ = fs::remove_file(&self.path);
        }
    }
}

impl Server {
    pub(crate) fn is_running(&self) -> bool {
        self.thread
            .as_ref()
            .is_some_and(|thread| !thread.is_finished())
    }

    /// Whether the socket file is still the one this server made.
    fn is_ours(&self) -> bool {
        fs::symlink_metadata(&self.path).is_ok_and(|meta| (meta.dev(), meta.ino()) == self.file)
    }
}

pub(crate) fn send(path: &Path, line: &[u8], wait: Duration) -> Result<Reply, SendError> {
    let deadline = Instant::now() + wait;
    let mut stream = match UnixStream::connect(path) {
        Ok(stream) => stream,
        // No file, or a file nobody listens on.
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Err(SendError::NoServer);
        }
        Err(error) => return Err(SendError::Io(error)),
    };
    let mut rest = line;
    while !rest.is_empty() {
        stream.set_write_timeout(Some(left(deadline).ok_or(SendError::TimedOut)?))?;
        match stream.write(rest) {
            Ok(0) => return Err(closed()),
            Ok(written) => rest = &rest[written..],
            Err(error) => failed(error)?,
        }
    }
    let mut reader = LineReader::default();
    let mut chunk = [0_u8; 512];
    loop {
        stream.set_read_timeout(Some(left(deadline).ok_or(SendError::TimedOut)?))?;
        match stream.read(&mut chunk) {
            Ok(0) => return Err(closed()),
            Ok(read) => match reader.push(&chunk[..read]) {
                Line::More => {}
                Line::Whole(line) => return reply_of(&line),
                Line::TooLong => return reply_of(b""),
            },
            Err(error) => failed(error)?,
        }
    }
}

/// What a failed read or write of [`send`] means: nothing (try again) when a signal cut it
/// short, [`SendError::TimedOut`] when its time ran out.
fn failed(error: io::Error) -> Result<(), SendError> {
    match error.kind() {
        io::ErrorKind::Interrupted => Ok(()),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => Err(SendError::TimedOut),
        _ => Err(SendError::Io(error)),
    }
}
