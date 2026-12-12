//! The transport on Unix: a Unix domain socket.
//!
//! The server binds the socket in a new folder beside its path that only the user may enter
//! (0700), makes it the user's alone there (0600), and only then links it into its place with a
//! hard link, which fails when anything is there and never replaces it: no other user can reach
//! it at any moment, whatever the umask and whoever may enter the data folder. A file left by an
//! app that ended without removing it is removed first, unless a server still answers on it.
//!
//! The server accepts on one thread, one connection at a time. A connection does not block:
//! before every read and every write it waits with `poll` for the time that is left of the
//! connection's timeout, so a client that is silent, sends its line slowly or takes its reply a
//! byte at a time is dropped once the timeout has passed. A timed read or write alone would not
//! do: on macOS its time starts again whenever the socket wakes it, so a client that writes
//! nothing over and over, or reads a byte at a time, would hold it without end. And no timeout
//! is set on the socket at all: macOS refuses to set one (`EINVAL`) once the other end has
//! closed, which a server does as soon as it has written its reply. Making a connection
//! non-blocking is an ioctl (`FIONBIO`), not a socket option, and has no such check.
//!
//! The thread waits in `accept`, which nothing but a connection ends: dropping the [`Server`]
//! shuts the connection it serves down, then connects once to wake the thread, which sees that
//! it is stopped and ends. Then the socket file goes, if it is still the one the server made.
//!
//! The client sends its line and waits for the reply the same way, with `poll` before every write
//! and read, so a server that writes nothing over and over, or reads a byte at a time, cannot
//! hold it past its wait.
//!
//! A known limit: the client does not ask who listens on the socket. Whoever may write the data
//! folder, or a folder above it, may replace `open.sock` (or the folder) with a socket of their
//! own. Only the user may write them as the app makes them, but under a umask of 002 they are the
//! user's group's too, and a member of that group could then take the requests.

use std::collections::hash_map::RandomState;
use std::fs::{self, DirBuilder, Permissions};
use std::hash::BuildHasher;
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rf_core::AppPaths;
use rf_core::identity::DATA_DIR_NAME;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;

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
    let (listener, file) = bind_private(path)?;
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

/// Binds a socket at `path` that no other user can reach, not even for a moment. Binding at
/// `path` and then changing the mode would leave the socket, in between, with the mode the umask
/// gives, which may let others connect; and a connection made then outlives the change. So the
/// socket is bound in a new folder beside `path` that only the user may enter, made 0600 there,
/// and linked into place. Returns the listener and the device and inode of the socket file.
fn bind_private(path: &Path) -> io::Result<(UnixListener, (u64, u64))> {
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "a socket path needs a folder")
    })?;
    let folder = private_folder(parent)?;
    let inner = folder.join("s");
    let bound = bind_and_move(&inner, path);
    // Linked into its place or not, the socket file's name in the folder goes, and the folder.
    let _ = fs::remove_file(&inner);
    let _ = fs::remove_dir(&folder);
    bound
}

/// Binds the socket at `inner`, in a folder only the user may enter, makes it the user's alone
/// and links it to `path`, as `bind` at `path` would: refused when any file is there.
fn bind_and_move(inner: &Path, path: &Path) -> io::Result<(UnixListener, (u64, u64))> {
    let listener = UnixListener::bind(inner)?;
    #[cfg(test)]
    ON_BIND.with_borrow_mut(|hook| {
        if let Some(hook) = hook {
            hook(inner);
        }
    });
    fs::set_permissions(inner, Permissions::from_mode(0o600))?;
    let meta = fs::symlink_metadata(inner)?;
    // `bind` refused a path where any file is, at once: so does `link`, which never replaces
    // a file, where a check before a `rename` would leave a moment for one to come.
    fs::hard_link(inner, path).map_err(|error| {
        if error.kind() == io::ErrorKind::AlreadyExists {
            io::Error::new(io::ErrorKind::AddrInUse, "a file is where the socket goes")
        } else {
            error
        }
    })?;
    Ok((listener, (meta.dev(), meta.ino())))
}

/// A new, empty folder in `parent` that only the user may enter (0700, less what the umask
/// takes). Its name, `.` and six hex digits, keeps the socket's path in it, `<folder>/s`, as
/// long as [`SOCKET_FILE`]'s: it fits in `sun_path` whenever the app's socket path does.
fn private_folder(parent: &Path) -> io::Result<PathBuf> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut tries = 0;
    loop {
        // A name no other server, in this process or another, is likely to pick at the same
        // time; making the folder fails if one did, and another name is tried.
        let name = RandomState::new().hash_one(NEXT.fetch_add(1, Ordering::Relaxed)) & 0xFF_FFFF;
        let folder = parent.join(format!(".{name:06x}"));
        match DirBuilder::new().mode(0o700).create(&folder) {
            Ok(()) => return Ok(folder),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && tries < 16 => {
                tries += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

/// What the tests see of a socket just bound: called with the path it is bound at, before its
/// mode is changed or it is linked into place.
#[cfg(test)]
pub(crate) type BindHook = Box<dyn FnMut(&Path)>;

#[cfg(test)]
thread_local! {
    pub(crate) static ON_BIND: std::cell::RefCell<Option<BindHook>> =
        const { std::cell::RefCell::new(None) };
}

/// Removes a socket file that no server answers on. A file that is not a socket is left in
/// place, and [`bind_private`] refuses it.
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
    // An ioctl (`FIONBIO`), not a socket option: macOS checks the state of the connection for a
    // socket option, which then fails once the client has closed (`EINVAL`), but not for this.
    // Keep it so. A connection that cannot be made so is dropped all the same.
    if stream.set_nonblocking(true).is_err() {
        return;
    }
    let mut reader = LineReader::default();
    let mut chunk = [0_u8; 4096];
    let reply = loop {
        let Some(left) = left(deadline) else {
            return;
        };
        match wait_for(stream, PollFlags::IN, left) {
            Ok(true) => {}
            // The time is up, or a signal cut the wait short: the top of the loop tells which.
            Ok(false) => continue,
            Err(_) => return,
        }
        match stream.read(&mut chunk) {
            Ok(0) => return,
            Ok(read) => match reader.push(&chunk[..read]) {
                Line::More => {}
                Line::Whole(line) => break answer(&line, handler, &mut deadline),
                Line::TooLong => break Reply::Refused(DecodeError::TooLong.to_string()),
            },
            // A wakeup with nothing to read after all, or a signal: wait again.
            Err(error) if again(&error) => {}
            // Shut down by the drop, or gone.
            Err(_) => return,
        }
    };
    // The write has what is left of the connection's time.
    let line = reply.line();
    let mut rest = line.as_bytes();
    while !rest.is_empty() {
        let Some(left) = left(deadline) else {
            return;
        };
        match wait_for(stream, PollFlags::OUT, left) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(_) => return,
        }
        match stream.write(rest) {
            Ok(0) => return,
            Ok(written) => rest = &rest[written..],
            Err(error) if again(&error) => {}
            Err(_) => return,
        }
    }
}

/// The longest one `poll` waits, a day: macOS refuses a wait of more than `i32::MAX`
/// milliseconds (`EINVAL`). The callers wait again for whatever time is left.
const LONGEST_POLL: Duration = Duration::from_hours(24);

/// Waits up to `left` (a day at most, [`LONGEST_POLL`]) for `stream` to be ready for `flags`:
/// [`PollFlags::IN`], something to read (data, its end: the other side closed, or the drop shut
/// it down), or [`PollFlags::OUT`], room to write; or for an error. `true` once it is; `false`
/// when the wait ended without (the time is up, or a signal cut it short). The wait is `left`
/// rounded up to a whole millisecond, so it never ends before the time is up; `poll`'s own clock
/// goes on through any wakeup that brings nothing, where a timed read's or write's starts again
/// (macOS).
fn wait_for(stream: &UnixStream, flags: PollFlags, left: Duration) -> io::Result<bool> {
    let left = left.min(LONGEST_POLL);
    let millis = u64::try_from(left.as_nanos().div_ceil(1_000_000)).unwrap_or(u64::MAX);
    let wait = Timespec::try_from(Duration::from_millis(millis))
        .map_err(|_| io::ErrorKind::InvalidInput)?;
    let mut fds = [PollFd::new(stream, flags)];
    match poll(&mut fds, Some(&wait)) {
        Ok(ready) => Ok(ready > 0),
        Err(Errno::INTR) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Whether a read or write of a connection that does not block failed only for now: there was
/// nothing to read or no room to write after all, or a signal cut it short. The caller waits
/// with [`wait_for`] again, for the time that is left.
fn again(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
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
    // As in `exchange`: an ioctl, which does not fail when the server has closed already.
    stream.set_nonblocking(true)?;
    let mut rest = line;
    while !rest.is_empty() {
        let left = left(deadline).ok_or(SendError::TimedOut)?;
        // As in `exchange`: a write alone could outlast the wait on macOS.
        if !wait_for(&stream, PollFlags::OUT, left)? {
            // The time is up, or a signal cut the wait short: the top of the loop tells which.
            continue;
        }
        match stream.write(rest) {
            Ok(0) => return Err(closed()),
            Ok(written) => rest = &rest[written..],
            Err(error) => failed(error)?,
        }
    }
    let mut reader = LineReader::default();
    let mut chunk = [0_u8; 512];
    loop {
        let left = left(deadline).ok_or(SendError::TimedOut)?;
        // As in `exchange`: a read alone could outlast the wait on macOS.
        if !wait_for(&stream, PollFlags::IN, left)? {
            continue;
        }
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

/// What a failed read or write of [`send`] means: nothing (wait and try again) when it failed
/// only for now ([`again`]), [`SendError::Io`] otherwise.
fn failed(error: io::Error) -> Result<(), SendError> {
    if again(&error) {
        Ok(())
    } else {
        Err(SendError::Io(error))
    }
}
