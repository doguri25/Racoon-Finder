#![allow(unsafe_code, reason = "ReadDirectoryChangesW FFI")]

//! Directory watching on Windows: a thread that calls `ReadDirectoryChangesW` in a loop.
//!
//! Each call is overlapped: it returns once the kernel watches the folder, and the thread then
//! waits for it to complete. [`start`] returns only once the first call is in place, so a
//! change made after it returns is never missed: from that first call on, the kernel keeps what
//! changes between two calls on the folder's handle. Dropping the watch cancels the pending call
//! from outside with `CancelIoEx`.
//!
//! Windows renames no folder while something in it is open, and a watch keeps its folder open. So that
//! the watches of this program are not in its own way, what renames or recycles a folder lets go of
//! those below it for as long as that takes ([`let_go_below`]). In the same way a disk is not ejected
//! while a folder of it is open ([`let_go_of`]).

use std::ffi::{OsString, c_void};
use std::fmt;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::thread::JoinHandle;
use std::time::Duration;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_NOTIFY_ENUM_DIR, ERROR_OPERATION_ABORTED, HANDLE, WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE,
    FILE_NOTIFY_CHANGE_ATTRIBUTES, FILE_NOTIFY_CHANGE_CREATION, FILE_NOTIFY_CHANGE_DIR_NAME,
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, ReadDirectoryChangesW,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject};
use windows::core::PCWSTR;

use super::records::{pair_renames, parse_notify_records};
use super::{DirEvent, DirEventHandler};

/// Size of the buffer that `ReadDirectoryChangesW` fills: 64 KiB, the most that works on a
/// network share. The buffer is `u32` elements because the records need 4-byte alignment.
const BUFFER_BYTES: u32 = 65_536;
const BUFFER_WORDS: usize = 16_384;

/// Names being created, renamed or deleted, and attributes, size, write time and creation time
/// changing. Reading a file (`LAST_ACCESS`) and security descriptors are not changes to show.
const FILTER: FILE_NOTIFY_CHANGE = FILE_NOTIFY_CHANGE(
    FILE_NOTIFY_CHANGE_FILE_NAME.0
        | FILE_NOTIFY_CHANGE_DIR_NAME.0
        | FILE_NOTIFY_CHANGE_ATTRIBUTES.0
        | FILE_NOTIFY_CHANGE_SIZE.0
        | FILE_NOTIFY_CHANGE_LAST_WRITE.0
        | FILE_NOTIFY_CHANGE_CREATION.0,
);

/// The watches of this program, those that are over among them until the next one starts.
static WATCHES: Mutex<Vec<Weak<dyn Holds>>> = Mutex::new(Vec::new());

/// What keeps a folder open to watch it, and can close it.
pub(crate) trait Holds: fmt::Debug + Send + Sync {
    /// By its long path.
    fn folder(&self) -> &Path;

    /// Closes the folder until [`Holds::take_up`]; `false` for a watch that is over.
    fn let_go(&self) -> bool;

    /// Opens the folder again once every rename that it was closed for is done.
    fn take_up(&self);
}

/// From now on `watch` lets go of its folder for what [`let_go_below`] and [`let_go_of`] are for.
pub(crate) fn know(watch: Weak<dyn Holds>) {
    let mut watches = lock(&WATCHES);
    watches.retain(|watch| watch.strong_count() > 0);
    watches.push(watch);
}

/// A watch, which ends when this is dropped.
#[derive(Debug)]
pub(super) struct Watcher {
    watch: Arc<Watch>,
}

/// A watched folder, and what watches it.
#[derive(Debug)]
struct Watch {
    folder: PathBuf,
    state: Mutex<State>,
}

enum State {
    Running(Running),
    /// The folder is not open for the moment, for as many renames as the number says. The handler of its
    /// events waits here.
    LetGo(DirEventHandler, usize),
    Over,
}

/// The open folder and the thread that reads its changes.
struct Running {
    /// The folder, opened for listing. Shared with the thread, so that the handle outlives
    /// every call the thread makes with it.
    folder: Arc<File>,
    stop: Arc<AtomicBool>,
    /// It gives the handler back when it was stopped.
    thread: JoinHandle<Option<DirEventHandler>>,
}

/// Opens `dir` and starts the thread that reports its changes to `handler`. Returns once the
/// thread's first `ReadDirectoryChangesW` watches the folder; a first call that fails (a file
/// system without change notifications) fails the start with its error.
pub(super) fn start(dir: &Path, handler: DirEventHandler) -> io::Result<Watcher> {
    let watch = Arc::new(Watch {
        folder: dir.to_path_buf(),
        state: Mutex::new(State::Over),
    });
    // It is known before its folder is open, and locked until it watches: a rename that the folder is
    // in the way of waits for that, and closes it then.
    let mut state = lock(&watch.state);
    let known: Weak<Watch> = Arc::downgrade(&watch);
    know(known);
    let (armed, first) = mpsc::sync_channel(1);
    let running = Running::start(open(dir)?, handler, Start::Tells(armed))?;
    // A thread that ended without a word (a panic) watches nothing.
    let first = first
        .recv()
        .unwrap_or_else(|_| Err(io::Error::other("the watch thread ended before it watched")));
    if let Err(error) = first {
        running.stop();
        return Err(error);
    }
    *state = State::Running(running);
    drop(state);
    Ok(Watcher { watch })
}

/// Opens the folder `dir` to watch it.
pub(crate) fn open(dir: &Path) -> io::Result<File> {
    // Backup semantics let a folder open; full sharing keeps other programs from being blocked
    // by the watch, deleting the folder included. Overlapped calls return once they watch.
    OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY.0)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OVERLAPPED.0)
        .open(dir)
}

/// What is locked; a thread that panicked does not make it unusable.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The watches that let go of their folders. Dropping this takes them up again: one whose folder is
/// where it was tells [`DirEvent::Overflow`], for what it has missed, and the others
/// [`DirEvent::Ended`]. A watch over a tree is over, and stays so.
#[derive(Debug)]
pub(crate) struct LetGo(Vec<Arc<dyn Holds>>);

/// Closes the folders below `dir` that this program watches, not `dir` itself: that one can be open
/// while it gets another name. Blocks until that is done, 10 ms or more for each.
pub(crate) fn let_go_below(dir: &Path) -> LetGo {
    let_go_where(|folder| is_below(folder, dir))
}

/// The same for `dir` too: nothing of a disk may be open when it goes, its top folder neither.
pub(crate) fn let_go_of(dir: &Path) -> LetGo {
    let_go_where(|folder| is_below(folder, dir) || is_same(folder, dir))
}

fn let_go_where(is_meant: impl Fn(&Path) -> bool) -> LetGo {
    let watches: Vec<Arc<dyn Holds>> = lock(&WATCHES).iter().filter_map(Weak::upgrade).collect();
    let meant = watches.into_iter().filter(|watch| is_meant(watch.folder()));
    LetGo(meant.filter(|watch| watch.let_go()).collect())
}

/// Whether `path` is in `dir`, at any depth. Of two spellings of a name that are one to Windows it says
/// yes, and at worst it does of two that are not.
fn is_below(path: &Path, dir: &Path) -> bool {
    let (path, dir) = (folded(path), folded(dir));
    path.strip_prefix(dir.trim_end_matches('\\'))
        .is_some_and(|rest| rest.len() > 1 && rest.starts_with('\\'))
}

/// Whether both are one folder, as [`is_below`] tells names apart.
fn is_same(path: &Path, dir: &Path) -> bool {
    let (path, dir) = (folded(path), folded(dir));
    path.trim_end_matches('\\') == dir.trim_end_matches('\\')
}

fn folded(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

impl LetGo {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Drop for LetGo {
    fn drop(&mut self) {
        for watch in &self.0 {
            watch.take_up();
        }
    }
}

impl Holds for Watch {
    fn folder(&self) -> &Path {
        &self.folder
    }

    fn let_go(&self) -> bool {
        let mut state = lock(&self.state);
        *state = match std::mem::replace(&mut *state, State::Over) {
            // `None` when it had ended by itself, and has told so.
            State::Running(running) => running
                .stop()
                .map_or(State::Over, |handler| State::LetGo(handler, 1)),
            State::LetGo(handler, renames) => State::LetGo(handler, renames + 1),
            State::Over => State::Over,
        };
        matches!(*state, State::LetGo(..))
    }

    fn take_up(&self) {
        let mut state = lock(&self.state);
        *state = match std::mem::replace(&mut *state, State::Over) {
            State::LetGo(mut handler, 1) => {
                if let Ok(folder) = open(&self.folder) {
                    // Without a thread the handler is gone, which tells its receiver as much as an event.
                    Running::start(folder, handler, Start::Again)
                        .map_or(State::Over, State::Running)
                } else {
                    handler(DirEvent::Ended);
                    State::Over
                }
            }
            State::LetGo(handler, renames) => State::LetGo(handler, renames - 1),
            // It was dropped in the meantime.
            other => other,
        };
    }
}

impl fmt::Debug for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            State::Running(_) => "Running",
            State::LetGo(..) => "LetGo",
            State::Over => "Over",
        })
    }
}

impl Drop for Watcher {
    /// Blocks until the watch thread is gone: one 10 ms pause or more while it still runs; see
    /// `DirWatch`. A rename that the folder is in the way of waits for that too.
    fn drop(&mut self) {
        let mut state = lock(&self.watch.state);
        if let State::Running(running) = std::mem::replace(&mut *state, State::Over) {
            running.stop();
        }
    }
}

/// How the thread of a watch says that its first call is in place.
enum Start {
    /// To the one who starts the watch, with the error when it is not.
    Tells(SyncSender<io::Result<()>>),
    /// The folder was watched before: with [`DirEvent::Overflow`], for what has changed since.
    Again,
}

impl Running {
    /// Starts the thread that reports the changes of `folder` to `handler`.
    fn start(folder: File, handler: DirEventHandler, how: Start) -> io::Result<Running> {
        let folder = Arc::new(folder);
        let stop = Arc::new(AtomicBool::new(false));
        let thread = std::thread::Builder::new().name("rf-watch".into()).spawn({
            let (folder, stop) = (Arc::clone(&folder), Arc::clone(&stop));
            move || run(&folder, &stop, handler, how)
        })?;
        Ok(Running {
            folder,
            stop,
            thread,
        })
    }

    /// Stops the thread and closes the folder, and gives the handler back; `None` when the watch had
    /// ended by itself.
    fn stop(self) -> Option<DirEventHandler> {
        let Running {
            folder,
            stop,
            thread,
        } = self;
        stop.store(true, Ordering::SeqCst);
        let handle = HANDLE(folder.as_raw_handle());
        // One cancel is not enough: if the thread has looked at `stop` but not yet put its next
        // `ReadDirectoryChangesW` in place, nothing is pending to cancel, and the thread then
        // waits in `GetOverlappedResult` for good. So cancel until the thread is gone: a cancel
        // completes the pending call, which ends that wait.
        while !thread.is_finished() {
            // SAFETY: `handle` belongs to `folder`, which is open until this function is left.
            // `CancelIoEx` without an `OVERLAPPED` cancels every pending call on the handle (the
            // thread's own `OVERLAPPED` stays alive until its wait has seen the call end). It
            // fails when none is pending, which is fine, so the result is ignored.
            let _ = unsafe { CancelIoEx(handle, None) };
            std::thread::sleep(Duration::from_millis(10));
        }
        thread.join().ok().flatten()
    }
}

/// The body of the watch thread: puts a call in place, waits for it to complete and hands its
/// changes over, until told to stop, or until the folder or the call is gone. How the first
/// call went is told as `how` says as soon as it is in place (or failed); a first call that fails
/// ends the thread with nothing else told. Once `stop` is set, `handler` is not called again, and is
/// given back.
fn run(
    folder: &File,
    stop: &AtomicBool,
    mut handler: DirEventHandler,
    how: Start,
) -> Option<DirEventHandler> {
    let handle = HANDLE(folder.as_raw_handle());
    let mut buffer = vec![0_u32; BUFFER_WORDS];
    let done = match Event::new() {
        Ok(done) => done,
        Err(error) => {
            match how {
                Start::Tells(armed) => {
                    let _ = armed.send(Err(error));
                }
                Start::Again => handler(DirEvent::Ended),
            }
            return None;
        }
    };
    let mut how = Some(how);
    while !stop.load(Ordering::SeqCst) {
        let mut overlapped = OVERLAPPED {
            hEvent: done.handle(),
            ..OVERLAPPED::default()
        };
        // SAFETY: `handle` belongs to `folder`, which is open for the call and was opened for
        // overlapped calls. `buffer` holds `BUFFER_BYTES` writable bytes and `overlapped` is a
        // writable `OVERLAPPED` whose event `done` is open; the kernel may use all three until
        // the call completes, and nothing touches, moves or frees them before
        // `GetOverlappedResult` below has waited for that. No completion routine is given.
        let issued = unsafe {
            ReadDirectoryChangesW(
                handle,
                buffer.as_mut_ptr().cast::<c_void>(),
                BUFFER_BYTES,
                false,
                FILTER,
                None,
                Some(&raw mut overlapped),
                None,
            )
        };
        match how.take() {
            Some(Start::Tells(armed)) => {
                let first = issued.clone().map_err(io::Error::from);
                let _ = armed.send(first);
                if issued.is_err() {
                    return None;
                }
            }
            Some(Start::Again) if issued.is_ok() => handler(DirEvent::Overflow),
            Some(Start::Again) | None => {}
        }
        if issued.is_err() {
            // The folder cannot be watched again: the watch is dead.
            if stop.load(Ordering::SeqCst) {
                return Some(handler);
            }
            handler(DirEvent::Ended);
            return None;
        }
        let mut returned = 0_u32;
        // SAFETY: `overlapped` is the one of the call above, which is in place, and `returned`
        // is writable. With `bwait` the function returns only once the call has completed
        // (`CancelIoEx` completes it too), so the kernel is done with `buffer` and
        // `overlapped` when it returns.
        let result =
            unsafe { GetOverlappedResult(handle, &raw const overlapped, &raw mut returned, true) };
        if stop.load(Ordering::SeqCst) {
            return Some(handler);
        }
        match result {
            // A success with no data means that more changed than the buffer holds.
            Ok(()) if returned == 0 => handler(DirEvent::Overflow),
            Ok(()) => {
                for event in events(&buffer, returned) {
                    if stop.load(Ordering::SeqCst) {
                        return Some(handler);
                    }
                    handler(event);
                }
            }
            Err(e) if e.code() == ERROR_OPERATION_ABORTED.to_hresult() => return None,
            Err(e) if e.code() == ERROR_NOTIFY_ENUM_DIR.to_hresult() => {
                handler(DirEvent::Overflow);
            }
            // Deleting the watched folder permanently fails the call with `ERROR_ACCESS_DENIED`;
            // any other failure means that the watch is dead as well, though the folder may
            // still be there (a network share that dropped). `Ended` does not tell the two
            // apart; the receiver looks. A move or rename of the folder does not fail the call:
            // the handle follows the folder.
            Err(_) => {
                handler(DirEvent::Ended);
                return None;
            }
        }
    }
    Some(handler)
}

/// A manual-reset event that a pending call signals when it completes, or that says to stop; closed when
/// dropped.
#[derive(Debug)]
pub(crate) struct Event(HANDLE);

// SAFETY: the handle of an event is the process's, for any of its threads to use, at the same time too.
unsafe impl Send for Event {}
// SAFETY: as above.
unsafe impl Sync for Event {}

impl Event {
    pub(crate) fn new() -> io::Result<Event> {
        // SAFETY: no security attributes and no name: a new unnamed event of this process,
        // manual-reset and not signalled. The call resets it each time a call starts.
        let handle = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }?;
        Ok(Event(handle))
    }

    /// Open as long as the event is there.
    pub(crate) fn handle(&self) -> HANDLE {
        self.0
    }

    pub(crate) fn set(&self) {
        // SAFETY: the handle is this event's own, open until it is dropped.
        let _ = unsafe { SetEvent(self.0) };
    }

    /// Whether it is set, or is before the `time` is over.
    pub(crate) fn is_set_within(&self, time: Duration) -> bool {
        let time = u32::try_from(time.as_millis()).unwrap_or(u32::MAX);
        // SAFETY: as above.
        unsafe { WaitForSingleObject(self.0, time) == WAIT_OBJECT_0 }
    }
}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: the handle is this event's own, open until now, and no call that signals it
        // is pending: `run` drops it only after the last call has completed.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// The events in the first `returned` bytes of `buffer`.
fn events(buffer: &[u32], returned: u32) -> Vec<DirEvent> {
    let filled = usize::try_from(returned).unwrap_or(usize::MAX);
    let bytes: Vec<u8> = buffer
        .iter()
        .flat_map(|word| word.to_ne_bytes())
        .take(filled)
        .collect();
    pair_renames(
        parse_notify_records(&bytes)
            .into_iter()
            .map(|(action, name)| (action, OsString::from_wide(&name)))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{is_below, is_same};

    #[test]
    fn what_is_in_a_folder_is_below_it() {
        let below = |path: &str, dir: &str| is_below(Path::new(path), Path::new(dir));
        assert!(below(r"\\?\C:\a\b", r"\\?\C:\a"));
        assert!(below(r"\\?\C:\A\b\c", r"\\?\c:\a\"));
        assert!(below(r"\\?\C:\a", r"\\?\C:\"));
        assert!(!below(r"\\?\C:\a", r"\\?\C:\a"));
        assert!(!below(r"\\?\C:\a\", r"\\?\C:\a"));
        assert!(!below(r"\\?\C:\ab", r"\\?\C:\a"));
        assert!(!below(r"\\?\C:\a", r"\\?\C:\a\b"));
    }

    #[test]
    fn a_folder_is_itself_however_it_is_written() {
        let same = |path: &str, dir: &str| is_same(Path::new(path), Path::new(dir));
        assert!(same(r"\\?\E:\", r"\\?\e:"));
        assert!(same(r"\\?\E:\a", r"\\?\E:\A\"));
        assert!(!same(r"\\?\E:\a", r"\\?\E:\"));
        assert!(!same(r"\\?\E:\", r"\\?\F:\"));
    }
}
