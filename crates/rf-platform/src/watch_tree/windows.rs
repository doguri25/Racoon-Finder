#![allow(unsafe_code, reason = "ReadDirectoryChangesW FFI")]

//! A watch over a tree on Windows: one `ReadDirectoryChangesW` after the other on a thread of its own, as
//! for one folder ([`crate::watch`]), with all that is below.
//!
//! The thread waits for the call and for the word to stop, and takes the call back itself: nobody waits
//! for it, also when the disk does not answer. What has the folder open alone is the thread too. Only what
//! ejects the disk, or gives a folder above another name, waits for it to let go, and not for ever.

use std::ffi::{OsString, c_void};
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Condvar, Mutex, PoisonError, Weak};
use std::time::Duration;

use rf_core::VPath;
use windows::Win32::Foundation::{ERROR_NOTIFY_ENUM_DIR, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_NOTIFY_CHANGE, FILE_NOTIFY_CHANGE_DIR_NAME,
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
    GetFileAttributesW, INVALID_FILE_ATTRIBUTES, ReadDirectoryChangesW,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{INFINITE, WaitForMultipleObjects};
use windows::core::PCWSTR;

use super::route::Route;
use super::teller::{Teller, lock};
use super::{Tell, TreeEvent, TreeMark};
use crate::watch::{Event, Holds, know, open_to_watch, parse_notify_records};
use crate::win_util::wide;

/// Size of the buffer of a call, and of the one in which the system keeps what changes between two: 1 MiB,
/// some thousand changes. More than 64 KiB fails only on a server, and no server is watched so. It is `u32`
/// elements because the records need 4-byte alignment.
const BUFFER_BYTES: u32 = 1 << 20;
const BUFFER_WORDS: usize = 1 << 18;

/// Names, and what is kept of a file: its size and when it was written to.
const FILTER: FILE_NOTIFY_CHANGE = FILE_NOTIFY_CHANGE(
    FILE_NOTIFY_CHANGE_FILE_NAME.0
        | FILE_NOTIFY_CHANGE_DIR_NAME.0
        | FILE_NOTIFY_CHANGE_SIZE.0
        | FILE_NOTIFY_CHANGE_LAST_WRITE.0,
);

/// How long changes gather in the system between two calls: a disk that is written to all the time does
/// not wake the thread for each of them.
const GATHER: Duration = Duration::from_millis(100);

/// How long an eject waits for the folder to be closed. A thread that looks at a disk which does not answer
/// takes longer, and the eject fails then as with the open file of another program.
const PATIENCE: Duration = Duration::from_secs(3);

/// A watch, which ends when this is dropped.
pub(super) struct Watch {
    held: Arc<Held>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.held.teller.end();
        self.held.stop.set();
    }
}

/// What the watch, its thread, and who wants the folder closed have in common.
#[derive(Debug)]
struct Held {
    /// By its long path.
    folder: PathBuf,
    /// The word to stop.
    stop: Event,
    teller: Teller,
    /// The thread has closed the folder, or never opens it.
    closed: Mutex<bool>,
    closes: Condvar,
}

impl Holds for Held {
    fn folder(&self) -> &Path {
        &self.folder
    }

    /// The watch is over with that: it has missed too much to go on, and its disk is to go.
    fn let_go(&self) -> bool {
        let closed = lock(&self.closed);
        if *closed {
            return false;
        }
        self.stop.set();
        let waited = self
            .closes
            .wait_timeout_while(closed, PATIENCE, |closed| !*closed);
        *waited.unwrap_or_else(PoisonError::into_inner).0
    }

    fn take_up(&self) {}
}

/// Says that the folder is closed as it is dropped, however the thread ends.
struct Closing(Arc<Held>);

impl Drop for Closing {
    fn drop(&mut self) {
        *lock(&self.0.closed) = true;
        self.0.closes.notify_all();
    }
}

/// Returns once the first call watches the folder. There is no history to go on from.
pub(super) fn start(
    root: &Path,
    leave_out: Vec<PathBuf>,
    _since: Option<TreeMark>,
    tell: Tell,
) -> io::Result<Watch> {
    let folder = VPath::local(root)
        .ok()
        .and_then(|root| root.to_extended_length())
        .ok_or(io::ErrorKind::InvalidInput)?;
    let held = Arc::new(Held {
        folder,
        stop: Event::new()?,
        teller: Teller::new(tell, false, None),
        closed: Mutex::new(false),
        closes: Condvar::new(),
    });
    // It is known before its folder is open: what the folder is in the way of then closes it.
    let known: Weak<Held> = Arc::downgrade(&held);
    know(known);
    let route = Route::new(root.to_path_buf(), root, leave_out);
    let closing = Closing(Arc::clone(&held));
    // Dropped for an error below, it stops the thread.
    let watch = Watch { held };
    let (armed, first) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("rf-watch-tree".into())
        .spawn(move || {
            let held = Arc::clone(&closing.0);
            let has_watched = follow(&held, &route, &armed);
            // Closed first: an eject waits for that, and not for the one who is told.
            drop(closing);
            if has_watched {
                held.teller.tell(vec![TreeEvent::Ended], None);
            }
        })?;
    // A thread that ended without a word (a panic) watches nothing.
    first
        .recv()
        .unwrap_or_else(|_| Err(io::Error::other("the watch thread ended before it watched")))?;
    watch.held.teller.begin();
    Ok(watch)
}

/// What came of a call.
enum Came {
    /// So many bytes of records.
    Bytes(u32),
    /// More changed than the buffer holds.
    TooMuch,
    /// The word to stop, or the folder cannot be watched any more.
    Over,
}

/// The body of the thread: watches the folder until it is told to stop, or cannot go on, and has closed it
/// then. `armed` is told how the first call went; `false` when that failed.
fn follow(held: &Held, route: &Route, armed: &SyncSender<io::Result<()>>) -> bool {
    let opened = open(&held.folder).and_then(|folder| Ok((folder, Event::new()?)));
    let (folder, done) = match opened {
        Ok(opened) => opened,
        Err(error) => {
            let _ = armed.send(Err(error));
            return false;
        }
    };
    let mut buffer = vec![0_u32; BUFFER_WORDS];
    let mut armed = Some(armed);
    let mut is_folder = |name: &Path| is_folder(&held.folder.join(name));
    loop {
        let events = match next(&folder, &mut buffer, &done, &held.stop, armed.take()) {
            Ok(Came::Bytes(returned)) => {
                route.of_records(records(&buffer, returned), &mut is_folder)
            }
            Ok(Came::TooMuch) => vec![TreeEvent::Lost],
            Ok(Came::Over) => return true,
            Err(NeverWatched) => return false,
        };
        if !events.is_empty() {
            held.teller.tell(events, None);
        }
        if held.stop.is_set_within(GATHER) {
            return true;
        }
    }
}

/// Opens `folder`, which is to be one.
fn open(folder: &Path) -> io::Result<File> {
    if !std::fs::metadata(folder)?.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    open_to_watch(folder)
}

/// The first call failed, and the one who starts the watch knows why.
struct NeverWatched;

/// Makes one call and waits for it, or for `stop`. Once it returns the system is done with `buffer`. The
/// first call comes with `armed`, which is told whether the folder is watched.
fn next(
    folder: &File,
    buffer: &mut [u32],
    done: &Event,
    stop: &Event,
    armed: Option<&SyncSender<io::Result<()>>>,
) -> Result<Came, NeverWatched> {
    let handle = HANDLE(folder.as_raw_handle());
    let mut overlapped = OVERLAPPED {
        hEvent: done.handle(),
        ..OVERLAPPED::default()
    };
    debug_assert_eq!(size_of_val(buffer), BUFFER_BYTES as usize);
    // SAFETY: `handle` belongs to `folder`, which is open for as long as this runs and was opened for
    // overlapped calls. `buffer` holds `BUFFER_BYTES` writable bytes and `overlapped` is a writable
    // `OVERLAPPED` whose event `done` is open; the kernel may use all three until the call completes. They
    // stay where they are and nothing touches them until `GetOverlappedResult` below has waited for that:
    // what runs in between does not unwind. No completion routine is given.
    let issued = unsafe {
        ReadDirectoryChangesW(
            handle,
            buffer.as_mut_ptr().cast::<c_void>(),
            BUFFER_BYTES,
            true,
            FILTER,
            None,
            Some(&raw mut overlapped),
            None,
        )
    };
    if let Some(armed) = armed {
        let first = issued
            .clone()
            .map_err(|error| crate::win_util::to_io(&error));
        let _ = armed.send(first);
        if issued.is_err() {
            return Err(NeverWatched);
        }
    }
    if issued.is_err() {
        return Ok(Came::Over);
    }
    // SAFETY: two events that are open for as long as this runs. Of both the first one counts.
    let woken_by =
        unsafe { WaitForMultipleObjects(&[stop.handle(), done.handle()], false, INFINITE) };
    let is_over = woken_by.0 != WAIT_OBJECT_0.0 + 1;
    if is_over {
        // SAFETY: the call made above on the same open handle, whose `OVERLAPPED` is still there. It fails
        // for a call that has completed, which is as good.
        let _ = unsafe { CancelIoEx(handle, Some(&raw const overlapped)) };
    }
    let mut returned = 0_u32;
    // SAFETY: `overlapped` is that of the call above, and `returned` is writable. With `bwait` it returns
    // only once the call has completed, which the cancel makes it do.
    let result =
        unsafe { GetOverlappedResult(handle, &raw const overlapped, &raw mut returned, true) };
    Ok(match result {
        _ if is_over => Came::Over,
        // A success with no data.
        Ok(()) if returned == 0 => Came::TooMuch,
        Ok(()) => Came::Bytes(returned),
        Err(error) if error.code() == ERROR_NOTIFY_ENUM_DIR.to_hresult() => Came::TooMuch,
        // The folder was deleted, or its volume went.
        Err(_) => Came::Over,
    })
}

/// The records in the first `returned` bytes of `buffer`.
fn records(buffer: &[u32], returned: u32) -> Vec<(u32, PathBuf)> {
    let filled = usize::try_from(returned).unwrap_or(usize::MAX);
    let bytes: Vec<u8> = buffer
        .iter()
        .flat_map(|word| word.to_ne_bytes())
        .take(filled)
        .collect();
    let records = parse_notify_records(&bytes).into_iter();
    records
        .map(|(action, name)| (action, PathBuf::from(OsString::from_wide(&name))))
        .collect()
}

/// Whether there is a folder at `path`. It opens nothing that would keep the folder above from getting
/// another name, and a file that is only online stays there.
fn is_folder(path: &Path) -> bool {
    let path = wide(path.as_os_str());
    // SAFETY: a name that ends in NUL and outlives the call.
    let attributes = unsafe { GetFileAttributesW(PCWSTR(path.as_ptr())) };
    attributes != INVALID_FILE_ATTRIBUTES && attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0
}

/// The numbers that are kept for the tests of every system are those of this one.
const _: () = {
    use windows::Win32::Storage::FileSystem::{
        FILE_ACTION_ADDED, FILE_ACTION_RENAMED_NEW_NAME, FILE_ACTION_RENAMED_OLD_NAME,
    };

    use super::route::action;

    assert!(action::ADDED == FILE_ACTION_ADDED.0);
    assert!(action::OLD_NAME == FILE_ACTION_RENAMED_OLD_NAME.0);
    assert!(action::NEW_NAME == FILE_ACTION_RENAMED_NEW_NAME.0);
};

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;

    use super::*;
    use crate::watch::let_go_of;

    fn watched(root: &Path) -> (Watch, Receiver<Vec<TreeEvent>>) {
        let (calls, told) = mpsc::channel();
        let tell = Box::new(move |events, _| {
            let _ = calls.send(events);
        });
        (start(root, Vec::new(), None, tell).unwrap(), told)
    }

    /// As before the disk is ejected.
    #[test]
    fn letting_go_ends_the_watch() {
        let t = tempfile::tempdir().unwrap();
        let (old, new) = (t.path().join("old"), t.path().join("new"));
        let top = old.join("top");
        std::fs::create_dir_all(&top).unwrap();
        let (_watch, told) = watched(&top);
        let (_other, other_told) = watched(t.path());
        // The folder is open: the one above keeps its name.
        std::fs::rename(&old, &new).unwrap_err();

        let extended = |path: &Path| VPath::local(path).unwrap().to_extended_length().unwrap();
        let let_go = let_go_of(&extended(&top));
        assert!(!let_go.is_empty());
        let mut last = Vec::new();
        while last != [TreeEvent::Ended] {
            last = told.recv_timeout(Duration::from_secs(60)).unwrap();
        }
        // A scanner may have it open for a moment.
        let mut renamed = std::fs::rename(&old, &new);
        for _ in 0..200 {
            if renamed.is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
            renamed = std::fs::rename(&old, &new);
        }
        renamed.unwrap();
        // It is over, and not taken up again.
        drop(let_go);
        assert!(let_go_of(&extended(&top)).is_empty());
        assert!(told.recv_timeout(Duration::from_secs(60)).is_err());
        // Nobody has asked for the other one.
        assert!(
            other_told
                .try_iter()
                .all(|events| !events.contains(&TreeEvent::Ended))
        );
    }

    #[test]
    fn a_watch_that_is_dropped_closes_its_folder_by_itself() {
        let t = tempfile::tempdir().unwrap();
        let (watch, told) = watched(t.path());
        let held = Arc::clone(&watch.held);
        drop(watch);
        assert!(told.iter().all(|events| events.is_empty()));
        let closed = lock(&held.closed);
        let waited = held
            .closes
            .wait_timeout_while(closed, Duration::from_secs(60), |closed| !*closed);
        assert!(*waited.unwrap().0);
    }
}
