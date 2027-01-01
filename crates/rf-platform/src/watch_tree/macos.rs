#![allow(unsafe_code, reason = "FSEvents FFI")]
#![allow(
    non_upper_case_globals,
    reason = "the names that Apple gave its constants"
)]

//! A watch over a tree on macOS: a stream of `FSEvents`, told on a queue of its own.
//!
//! `FSEvents` keeps what happened on a volume, each with a number that only grows, and a stream can begin
//! at such a number. One that begins at the last number that was given misses nothing of what comes after,
//! however long it takes to start. One that goes on from an older number asks for the full history, for the
//! same: see [`Marks::flags`].
//!
//! The stream is stopped on its queue: no call of it runs then, and none comes after. What it is told with
//! is looked up by a number, so that a call which should come nevertheless finds nothing.

use std::collections::BTreeMap;
use std::ffi::{CStr, OsStr, c_char, c_void};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use dispatch2::{DispatchQueue, DispatchQueueAttr, DispatchRetained};
use objc2_core_foundation::{CFArray, CFRetained, CFString, CFUUIDBytes};
use objc2_core_services::{
    ConstFSEventStreamRef, FSEventStreamContext, FSEventStreamCreate, FSEventStreamInvalidate,
    FSEventStreamRef, FSEventStreamRelease, FSEventStreamSetDispatchQueue,
    FSEventStreamSetExclusionPaths, FSEventStreamStart, FSEventStreamStop,
    FSEventsCopyUUIDForDevice, FSEventsGetCurrentEventId,
};
use rustix::fs::{FileType, Stat};

use super::route::{Marks, Route, Told};
use super::teller::{Teller, lock};
use super::{Tell, TreeMark};

/// How long changes gather before they are told, in seconds.
const LATENCY: f64 = 0.5;

/// How many folders a stream leaves out by itself. Those after them are left out here.
const MOST_LEFT_OUT: usize = 8;

/// The streams that are told of, by the number that each was made with.
static STREAMS: Mutex<BTreeMap<usize, Arc<Shared>>> = Mutex::new(BTreeMap::new());

/// What a stream is told with.
struct Shared {
    route: Route,
    /// The device that the watched folder is on.
    device: libc::dev_t,
    marks: Mutex<Marks>,
    teller: Teller,
}

impl Shared {
    /// Takes in what came in one call, and tells it in one.
    fn take(&self, told: &[Told]) {
        let (before, now) = {
            let mut marks = lock(&self.marks);
            let before = marks.now();
            marks.take(told);
            (before, marks.now())
        };
        let events = self.route.of_stream(told, &mut || self.is_there());
        if !events.is_empty() || now != before {
            self.teller.tell(events, now);
        }
    }

    /// Whether the folder is where it was, and the volume too.
    fn is_there(&self) -> bool {
        rustix::fs::stat(self.route.real()).is_ok_and(|found| found.st_dev == self.device)
    }
}

/// A watch, which ends when this is dropped.
pub(super) struct Watch {
    number: usize,
    shared: Arc<Shared>,
    stream: Stream,
    queue: DispatchRetained<DispatchQueue>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.shared.teller.end();
        lock(&STREAMS).remove(&self.number);
        let stream = Stream(self.stream.0);
        // The system keeps the queue until this has run.
        self.queue.exec_async(move || stream.end());
    }
}

/// A stream that is told on a queue.
struct Stream(FSEventStreamRef);

// SAFETY: a stream belongs to no thread. It is used by one at a time: the one that makes it, and after that
// its queue alone.
unsafe impl Send for Stream {}

impl Stream {
    /// For a stream that was started, on its queue.
    fn end(self) {
        // SAFETY: the stream is there until it is released below, which is done once: a `Watch` ends its
        // stream as it is dropped.
        unsafe { FSEventStreamStop(self.0) };
        self.let_go();
    }

    /// For one that has a queue, and does not run.
    fn let_go(self) {
        // SAFETY: as above. Nothing of the stream is called once it is invalid.
        unsafe {
            FSEventStreamInvalidate(self.0);
            FSEventStreamRelease(self.0);
        }
    }
}

/// Returns once the system tells of the folder, from `since` on, or from before this was called.
pub(super) fn start(
    root: &Path,
    leave_out: Vec<PathBuf>,
    since: Option<TreeMark>,
    tell: Tell,
) -> io::Result<Watch> {
    static LAST: AtomicUsize = AtomicUsize::new(0);

    if !root.is_absolute() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // `FSEvents` tells of a folder by its real path, and of no other.
    let real = root.canonicalize()?;
    let Stat {
        st_dev: device,
        st_mode: mode,
        ..
    } = rustix::fs::stat(&real)?;
    if !FileType::from_raw_mode(mode).is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    // SAFETY: it only asks for a number.
    let now = unsafe { FSEventsGetCurrentEventId() };
    let (marks, lost) = Marks::new(since, journal_of(device), now);
    let (from, flags) = (marks.from(), marks.flags());
    let shared = Arc::new(Shared {
        route: Route::new(root.to_path_buf(), &real, leave_out),
        device,
        teller: Teller::new(tell, lost, marks.now()),
        marks: Mutex::new(marks),
    });
    let number = LAST.fetch_add(1, Ordering::Relaxed) + 1;
    let stream = made(&shared.route, number, from, flags)?;
    let queue = DispatchQueue::new("rf-watch-tree", DispatchQueueAttr::SERIAL);
    lock(&STREAMS).insert(number, Arc::clone(&shared));
    // SAFETY: the stream was just made, and is not started.
    let started = unsafe {
        FSEventStreamSetDispatchQueue(stream.0, Some(&queue));
        FSEventStreamStart(stream.0)
    };
    if !started {
        lock(&STREAMS).remove(&number);
        stream.let_go();
        return Err(io::Error::other("FSEvents did not start"));
    }
    shared.teller.begin();
    Ok(Watch {
        number,
        shared,
        stream,
        queue,
    })
}

/// The stream with this `number` for the folder of the `route`, which tells what came after the event
/// `from`, as the `flags` ask for it.
fn made(route: &Route, number: usize, from: u64, flags: u32) -> io::Result<Stream> {
    let mut context = FSEventStreamContext {
        version: 0,
        // No pointer: see `STREAMS`.
        info: ptr::without_provenance_mut(number),
        retain: None,
        release: None,
        copyDescription: None,
    };
    let folder = paths(std::iter::once(route.real().to_path_buf()))?;
    // SAFETY: `heard` is a callback of this form, which takes the paths as C strings: none of `Marks::flags`
    // asks for another form.
    // The context is read before the call returns, and nothing is done with its number but to hand it on.
    // The array holds strings, and the stream keeps it.
    let stream = unsafe {
        FSEventStreamCreate(
            None,
            Some(heard),
            &raw mut context,
            folder.as_opaque(),
            from,
            LATENCY,
            flags,
        )
    };
    if stream.is_null() {
        return Err(io::Error::other("FSEvents has no stream for the folder"));
    }
    let stream = Stream(stream);
    // The folder itself cannot be one of them.
    let left_out = route
        .left_out()
        .iter()
        .filter(|folder| !folder.below.as_os_str().is_empty());
    let left_out = left_out.map(|folder| route.real().join(&folder.below));
    if let Ok(left_out) = paths(left_out.take(MOST_LEFT_OUT))
        && !left_out.is_empty()
    {
        // Where the system does not leave them out, they are here: it only saves the calls.
        // SAFETY: the stream was just made, and is not started; the array holds strings.
        let _ = unsafe { FSEventStreamSetExclusionPaths(stream.0, left_out.as_opaque()) };
    }
    Ok(stream)
}

fn paths(paths: impl Iterator<Item = PathBuf>) -> io::Result<CFRetained<CFArray<CFString>>> {
    let texts = paths.map(|path| path.to_str().map(CFString::from_str));
    let texts: Option<Vec<_>> = texts.collect();
    // The disks of a Mac have no other names.
    let texts = texts.ok_or(io::ErrorKind::InvalidInput)?;
    Ok(CFArray::from_retained_objects(&texts))
}

/// The UUID of the history of a volume. `None` when it keeps none, as one that cannot be written to.
fn journal_of(device: libc::dev_t) -> Option<[u8; 16]> {
    // SAFETY: a number goes in, and the object that comes out is ours.
    let uuid = unsafe { FSEventsCopyUUIDForDevice(device) }?;
    let CFUUIDBytes {
        byte0,
        byte1,
        byte2,
        byte3,
        byte4,
        byte5,
        byte6,
        byte7,
        byte8,
        byte9,
        byte10,
        byte11,
        byte12,
        byte13,
        byte14,
        byte15,
    } = uuid.uuid_bytes();
    Some([
        byte0, byte1, byte2, byte3, byte4, byte5, byte6, byte7, byte8, byte9, byte10, byte11,
        byte12, byte13, byte14, byte15,
    ])
}

/// What a stream calls for each batch, on its queue.
unsafe extern "C-unwind" fn heard(
    _stream: ConstFSEventStreamRef,
    number: *mut c_void,
    count: usize,
    paths: NonNull<c_void>,
    flags: NonNull<u32>,
    ids: NonNull<u64>,
) {
    // Nothing is locked while it is told.
    let shared = lock(&STREAMS).get(&number.addr()).cloned();
    let Some(shared) = shared else {
        return;
    };
    // SAFETY: each is an array with `count` elements, which are there until this returns. The paths are C
    // strings, as no flag asks for another form.
    let (paths, flags, ids) = unsafe {
        (
            std::slice::from_raw_parts(paths.cast::<*const c_char>().as_ptr(), count),
            std::slice::from_raw_parts(flags.as_ptr(), count),
            std::slice::from_raw_parts(ids.as_ptr(), count),
        )
    };
    let told = paths.iter().zip(flags).zip(ids);
    let told = told.map(|((&path, &flags), &id)| {
        // SAFETY: a string that ends in NUL and is there until this returns.
        let path = unsafe { CStr::from_ptr(path) };
        let path = PathBuf::from(OsStr::from_bytes(path.to_bytes()));
        Told { path, flags, id }
    });
    let told: Vec<Told> = told.collect();
    shared.take(&told);
}

/// The numbers that are kept for the tests of every system are those of this one.
const _: () = {
    use objc2_core_services::{
        kFSEventStreamCreateFlagFileEvents, kFSEventStreamCreateFlagFullHistory,
        kFSEventStreamCreateFlagWatchRoot, kFSEventStreamEventFlagEventIdsWrapped,
        kFSEventStreamEventFlagHistoryDone, kFSEventStreamEventFlagItemChangeOwner,
        kFSEventStreamEventFlagItemCloned, kFSEventStreamEventFlagItemCreated,
        kFSEventStreamEventFlagItemFinderInfoMod, kFSEventStreamEventFlagItemInodeMetaMod,
        kFSEventStreamEventFlagItemIsDir, kFSEventStreamEventFlagItemModified,
        kFSEventStreamEventFlagItemRemoved, kFSEventStreamEventFlagItemRenamed,
        kFSEventStreamEventFlagItemXattrMod, kFSEventStreamEventFlagKernelDropped,
        kFSEventStreamEventFlagMount, kFSEventStreamEventFlagMustScanSubDirs,
        kFSEventStreamEventFlagRootChanged, kFSEventStreamEventFlagUnmount,
        kFSEventStreamEventFlagUserDropped,
    };

    use super::route::{asked, flag};

    assert!(asked::WATCH_ROOT == kFSEventStreamCreateFlagWatchRoot);
    assert!(asked::FILE_EVENTS == kFSEventStreamCreateFlagFileEvents);
    assert!(asked::FULL_HISTORY == kFSEventStreamCreateFlagFullHistory);
    assert!(flag::MUST_SCAN_BELOW == kFSEventStreamEventFlagMustScanSubDirs);
    assert!(flag::USER_DROPPED == kFSEventStreamEventFlagUserDropped);
    assert!(flag::KERNEL_DROPPED == kFSEventStreamEventFlagKernelDropped);
    assert!(flag::IDS_WRAPPED == kFSEventStreamEventFlagEventIdsWrapped);
    assert!(flag::HISTORY_DONE == kFSEventStreamEventFlagHistoryDone);
    assert!(flag::ROOT_CHANGED == kFSEventStreamEventFlagRootChanged);
    assert!(flag::MOUNT == kFSEventStreamEventFlagMount);
    assert!(flag::UNMOUNT == kFSEventStreamEventFlagUnmount);
    assert!(flag::RENAMED == kFSEventStreamEventFlagItemRenamed);
    assert!(flag::CLONED == kFSEventStreamEventFlagItemCloned);
    assert!(flag::IS_FOLDER == kFSEventStreamEventFlagItemIsDir);
    assert!(
        flag::ITEM
            == kFSEventStreamEventFlagItemCreated
                | kFSEventStreamEventFlagItemRemoved
                | kFSEventStreamEventFlagItemInodeMetaMod
                | kFSEventStreamEventFlagItemRenamed
                | kFSEventStreamEventFlagItemModified
                | kFSEventStreamEventFlagItemFinderInfoMod
                | kFSEventStreamEventFlagItemChangeOwner
                | kFSEventStreamEventFlagItemXattrMod
                | kFSEventStreamEventFlagItemCloned
    );
};
