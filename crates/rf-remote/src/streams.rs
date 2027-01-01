//! Files on their way from a server and to it.
//!
//! What ends early must not look like a file that is whole. So a reader is at the end only when the server
//! has said that this was all, and no byte is missing of what it had promised. And a file that was
//! written is there only when the server, asked anew, says that it has as many bytes as went there.

use std::cell::Cell;
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError, Weak};
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

use rf_core::{RemoteProblem, VPath};
use rf_vfs::{ReadStream, WriteStream};

use crate::answers::Fault;
use crate::pool::{Call, Lease, Pool, Way, lock};
use crate::server::Use;
use crate::session::{At, Download, Put, Upload, size_of};
use crate::stop::{Stop, Why};
use crate::wait::{COMMAND, Flow, whole_file};
use crate::work::is_full;

/// For how long a reader was not read that another thread may take for one that rests: whoever reads it
/// waits for something else, or shows what it has.
const RESTS: Duration = Duration::from_secs(2);

/// How much is fetched out of the way at a time.
const PIECE: usize = 256 * 1024;

/// A file of a server that somebody reads. It is connected to when the first byte is wanted, and gives its
/// connection back after the last.
///
/// A reader in the middle of its file holds a connection that others may wait for, maybe on the very
/// thread it is to be read on next: a copy within one server reads and writes, and a check after it reads
/// both. So whoever waits may have it [`step_aside`](Self::step_aside).
pub(crate) struct Reader {
    pool: Arc<Pool>,
    path: VPath,
    way: Way,
    place: Mutex<Place>,
    /// Ends what its connection waits for, while it has one.
    stop: Mutex<Option<Stop>>,
    is_closed: AtomicBool,
}

/// Where a reader is.
struct Place {
    at: u64,
    /// What was fetched out of the way.
    kept: Option<Kept>,
    coming: Option<Coming>,
    /// How long the file was when somebody last asked. None where the server does not tell.
    size: Option<u64>,
    /// Where the file ends, once all of it has come.
    end: Option<u64>,
    /// The thread that has used it last, and when.
    user: ThreadId,
    used: Instant,
}

/// A part of the file in a file of this computer that has no name.
struct Kept {
    file: File,
    from: u64,
    to: u64,
}

/// The file on its way.
struct Coming {
    lease: Lease,
    download: Box<dyn Download>,
    /// The byte that comes next.
    at: u64,
    flow: Flow,
}

impl fmt::Debug for Reader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Reader")
    }
}

impl Reader {
    /// A reader of the file `path`, which is `way` to the server, of `size` bytes where that is known.
    pub(crate) fn open(
        pool: &Arc<Pool>,
        call: &Call,
        path: &VPath,
        way: Way,
        size: Option<u64>,
    ) -> Reading {
        let reader = Arc::new(Reader {
            pool: Arc::clone(pool),
            path: path.clone(),
            way,
            place: Mutex::new(Place {
                at: 0,
                kept: None,
                coming: None,
                size,
                end: None,
                user: thread::current().id(),
                used: pool.clock.now(),
            }),
            stop: Mutex::new(None),
            is_closed: AtomicBool::new(false),
        });
        pool.add_reader(&call.id, &Arc::downgrade(&reader));
        Reading(reader)
    }

    /// Waits for whoever has it in hand now: only one fetches it out of the way, and may take long.
    fn place(&self, call: &Call) -> Result<MutexGuard<'_, Place>, Fault> {
        loop {
            if let Some(place) = self.try_place() {
                return Ok(place);
            }
            call.check()?;
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn try_place(&self) -> Option<MutexGuard<'_, Place>> {
        match self.place.try_lock() {
            Ok(place) => Some(place),
            Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        }
    }

    fn read(self: &Arc<Self>, buffer: &mut [u8]) -> Result<usize, Fault> {
        if buffer.is_empty() {
            return Ok(0);
        }
        let call = self.pool.call_for_piece(&self.path)?;
        let mut place = self.place(&call)?;
        place.is_used(&self.pool);
        loop {
            if place.end.is_some_and(|end| place.at >= end) {
                return Ok(0);
            }
            let at = place.at;
            if let Some(kept) = place.kept.as_mut().filter(|kept| kept.has(at)) {
                let read = kept.read(at, buffer);
                let read = read.map_err(|error| Fault::Item(error.kind()))?;
                place.at += read as u64;
                return Ok(read);
            }
            if place.coming.as_ref().is_none_or(|coming| coming.at != at)
                && !self.connect(&call, &mut place)?
            {
                return Ok(0);
            }
            let read = self.receive(&call, &mut place, buffer)?;
            if read > 0 {
                place.at += read as u64;
                place.used = self.pool.clock.now();
                return Ok(read);
            }
        }
    }

    /// Has the file sent from where it is read next. `false` when there is nothing more of it.
    fn connect(self: &Arc<Self>, call: &Call, place: &mut Place) -> Result<bool, Fault> {
        self.let_go(place);
        let at = place.at;
        let is_behind = |size: Option<u64>| size.is_some_and(|size| at >= size);
        if at > 0 && is_behind(place.size) {
            // It may have grown. To begin behind the end of a file is an error to some servers.
            let there = self.pool.ask(call, COMMAND, &Cell::new(true), |session| {
                session.stat_following(At(&self.way))
            })?;
            place.size = size_of(&there);
            if is_behind(place.size) {
                return Ok(false);
            }
        }
        let mut is_fresh = false;
        loop {
            let mut lease = self.pool.lease(call, Use::File, is_fresh)?;
            let begun = lease.begin(call, |session| session.read(At(&self.way), at));
            match begun {
                Ok(download) => {
                    *lock(&self.stop) = Some(lease.stop());
                    self.pool.add_reader(&call.id, &Arc::downgrade(self));
                    place.coming = Some(Coming {
                        lease,
                        download,
                        at,
                        flow: Flow::default(),
                    });
                    return Ok(true);
                }
                Err(Fault::Server(RemoteProblem::Lost)) if lease.was_idle() && !is_fresh => {
                    lease.was_stale();
                    is_fresh = true;
                }
                Err(fault) => {
                    lease.done();
                    return Err(fault);
                }
            }
        }
    }

    /// Takes what has come. Nothing, when that was all of the file.
    fn receive(&self, call: &Call, place: &mut Place, buffer: &mut [u8]) -> Result<usize, Fault> {
        let Some(coming) = &mut place.coming else {
            return Err(RemoteProblem::Lost.into());
        };
        let Coming {
            lease,
            download,
            at,
            flow,
        } = coming;
        let read = loop {
            let (took, came) = lease.run_on(call, flow.left(), || match download.skip()? {
                0 => Ok((0, download.read(buffer)?)),
                skipped => Ok((skipped, 0)),
            });
            match came {
                Ok((0, 0)) => break Ok(0),
                Ok((skipped, read)) if !flow.passed(took, skipped + read as u64) => {
                    lease.is_not_used_again(RemoteProblem::Slow);
                    break Err(RemoteProblem::Slow.into());
                }
                Ok((0, read)) => break Ok(read),
                Ok(_) => self.pool.moved(&call.id),
                Err(fault) => break Err(fault),
            }
        };
        match read {
            Ok(0) => self.complete(call, place).map(|()| 0),
            Ok(read) => {
                *at += read as u64;
                self.pool.moved(&call.id);
                Ok(read)
            }
            Err(fault) => {
                self.let_go(place);
                Err(fault)
            }
        }
    }

    /// Nothing more comes. Whether that is all of it, the server has to say and its length. Where there is no
    /// length, it has to have said where the end is: what only stops may have broken off, each time.
    fn complete(&self, call: &Call, place: &mut Place) -> Result<(), Fault> {
        let Some(Coming {
            mut lease,
            download,
            at,
            ..
        }) = place.coming.take()
        else {
            return Err(RemoteProblem::Lost.into());
        };
        let len = download.len().or(place.size);
        let has_an_end = download.has_an_end();
        let (_, finished) = lease.run_on(call, COMMAND, || download.finish());
        // From here on it may be somebody else's.
        *lock(&self.stop) = None;
        lease.take_back(finished?);
        let problem = match len {
            Some(len) => (at < len).then_some(RemoteProblem::Lost),
            None => (!has_an_end).then_some(RemoteProblem::Odd),
        };
        match problem {
            Some(problem) => lease.is_not_used_again(problem),
            None => place.end = Some(at),
        }
        lease.done();
        problem.map_or(Ok(()), |problem| Err(problem.into()))
    }

    /// Lets go of the connection, in the middle of the file.
    fn let_go(&self, place: &mut Place) {
        let coming = place.coming.take();
        if coming.is_some() {
            *lock(&self.stop) = None;
        }
        if let Some(Coming {
            lease, download, ..
        }) = coming
        {
            // No goodbye is waited for.
            lease.stop().pull(Why::Ended);
            drop(download);
            lease.done();
        }
    }

    /// Connects, when that was not done yet and somebody is to write on this thread: what is written keeps
    /// its connection until it is all there, and there may be no second one.
    pub(crate) fn come_first(self: &Arc<Self>, call: &Call) -> Result<(), Fault> {
        let Some(mut place) = self.try_place() else {
            return Ok(());
        };
        let is_waiting = place.coming.is_none() && place.kept.is_none() && place.end.is_none();
        if !is_waiting || place.user != thread::current().id() {
            return Ok(());
        }
        match self.connect(call, &mut place) {
            Err(Fault::Cancelled) => Err(Fault::Cancelled),
            // Whoever reads it will hear of that.
            _ => Ok(()),
        }
    }

    /// Fetches the rest of the file out of the way when nobody reads it just now, and gives the connection
    /// to who waits for one. `true` when there is one now.
    pub(crate) fn step_aside(self: &Arc<Self>, call: &Call) -> Result<bool, Fault> {
        let Some(mut place) = self.try_place() else {
            return Ok(false);
        };
        if place.coming.is_none() || !place.rests(&self.pool) {
            return Ok(false);
        }
        let mut buffer = vec![0; PIECE];
        while let Some(at) = place.coming.as_ref().map(|coming| coming.at) {
            if self.is_closed.load(Ordering::Acquire) {
                self.let_go(&mut place);
                break;
            }
            call.check()?;
            let read = match self.receive(call, &mut place, &mut buffer) {
                Ok(read) => read,
                Err(Fault::Cancelled) => return Err(Fault::Cancelled),
                // Whoever reads it will hear of that, and there is a place now.
                Err(_) => break,
            };
            let kept = Kept::append(&mut place.kept, at, &buffer[..read]);
            kept.map_err(|error| Fault::Item(error.kind()))?;
        }
        Ok(true)
    }

    fn close(&self) {
        self.is_closed.store(true, Ordering::Release);
        // Somebody may be fetching it: that ends now. The lock is held meanwhile, so that it is still the
        // connection of this.
        let stop = lock(&self.stop);
        if let Some(stop) = &*stop {
            stop.pull(Why::Ended);
        }
        drop(stop);
        if let Some(mut place) = self.try_place() {
            self.let_go(&mut place);
        }
    }
}

impl Place {
    fn is_used(&mut self, pool: &Pool) {
        self.user = thread::current().id();
        self.used = pool.clock.now();
    }

    /// Whether nobody reads it just now: its thread is the one that asks, or does something else.
    fn rests(&self, pool: &Pool) -> bool {
        self.user == thread::current().id() || pool.clock.now() >= self.used + RESTS
    }
}

impl Kept {
    fn has(&self, at: u64) -> bool {
        (self.from..self.to).contains(&at)
    }

    fn read(&mut self, at: u64, buffer: &mut [u8]) -> io::Result<usize> {
        let most = usize::try_from(self.to - at).unwrap_or(usize::MAX);
        let most = most.min(buffer.len());
        self.file.seek(SeekFrom::Start(at - self.from))?;
        let read = self.file.read(&mut buffer[..most])?;
        if read == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(read)
    }

    /// Keeps `bytes`, which are at `at` in the file, after what is there of it, or instead.
    fn append(kept: &mut Option<Kept>, at: u64, bytes: &[u8]) -> io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        let kept = match kept {
            Some(kept) if kept.to == at => kept,
            _ => kept.insert(Kept {
                file: tempfile::tempfile()?,
                from: at,
                to: at,
            }),
        };
        kept.file.seek(SeekFrom::Start(at - kept.from))?;
        kept.file.write_all(bytes)?;
        kept.to += bytes.len() as u64;
        Ok(())
    }
}

/// A [`Reader`] in the hands of who opened it.
pub(crate) struct Reading(Arc<Reader>);

impl fmt::Debug for Reading {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl Drop for Reading {
    fn drop(&mut self) {
        self.0.close();
    }
}

impl Read for Reading {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0.read(buffer).map_err(Fault::into_io)
    }
}

impl Seek for Reading {
    /// Only takes note of the place: what is read next is fetched from there.
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let call = self.0.pool.call_for_piece(&self.0.path);
        let call = call.map_err(Fault::into_io)?;
        let mut place = self.0.place(&call).map_err(Fault::into_io)?;
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::Current(by) => place.at.checked_add_signed(by),
            SeekFrom::End(by) => {
                let end = place.end.or(place.size);
                end.ok_or(io::ErrorKind::Unsupported)?
                    .checked_add_signed(by)
            }
        };
        place.at = at.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(place.at)
    }
}

impl ReadStream for Reading {}

/// A file that somebody writes on a server.
pub(crate) struct Writer {
    pool: Arc<Pool>,
    path: VPath,
    way: Way,
    /// None once it has failed.
    going: Option<Going>,
    /// How long the file is with what has gone.
    len: u64,
}

struct Going {
    lease: Lease,
    upload: Box<dyn Upload>,
    flow: Flow,
}

impl Going {
    /// Repeats `step`, which says how much it has moved, until that is nothing. Each has the time of a piece:
    /// all of them may take longer than any one answer.
    fn move_all(
        &mut self,
        pool: &Pool,
        call: &Call,
        step: impl Fn(&mut dyn Upload) -> io::Result<u64>,
    ) -> Result<(), Fault> {
        let Going {
            lease,
            upload,
            flow,
        } = self;
        loop {
            let (took, moved) = lease.run_on(call, flow.left(), || step(&mut **upload));
            match moved? {
                0 => return Ok(()),
                moved if flow.passed(took, moved) => pool.moved(&call.id),
                _ => return Err(RemoteProblem::Slow.into()),
            }
        }
    }
}

impl fmt::Debug for Writer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Writer")
    }
}

impl Writer {
    /// Writes the file `path`, which is `way` to the server. `len` is how long it will be, where that is
    /// known.
    pub(crate) fn open(
        pool: &Arc<Pool>,
        call: &Call,
        path: &VPath,
        way: Way,
        how: Put,
        len: Option<u64>,
    ) -> Result<Writer, Fault> {
        for reader in pool.readers(&call.id) {
            reader.come_first(call)?;
        }
        let mut lease = pool.lease(call, Use::File, false)?;
        let begun = lease.begin(call, |session| session.write(At(&way), how, len));
        let upload = match begun {
            Ok(upload) => upload,
            Err(fault) => {
                lease.done();
                return Err(fault);
            }
        };
        Ok(Writer {
            pool: Arc::clone(pool),
            path: path.clone(),
            way,
            going: Some(Going {
                lease,
                upload,
                flow: Flow::default(),
            }),
            len: match how {
                Put::From(from) => from,
                Put::New | Put::Empty => 0,
            },
        })
    }

    fn send(&mut self, bytes: &[u8]) -> Result<usize, Fault> {
        if bytes.is_empty() {
            return Ok(0);
        }
        let call = self.pool.call_for_piece(&self.path)?;
        let going = self.going.as_mut().ok_or(RemoteProblem::Lost)?;
        let Going {
            lease,
            upload,
            flow,
        } = going;
        let (took, sent) = lease.run_on(&call, flow.left(), || upload.write(bytes));
        let fault = match sent {
            Ok(0) => Fault::from(RemoteProblem::Odd),
            Ok(sent) if flow.passed(took, sent as u64) => {
                self.len += sent as u64;
                self.pool.moved(&call.id);
                return Ok(sent);
            }
            Ok(_) => RemoteProblem::Slow.into(),
            Err(fault) => fault,
        };
        self.give_up();
        Err(self.explained(&call, fault))
    }

    /// A server that only says that it did not work may be full.
    fn explained(&self, call: &Call, fault: Fault) -> Fault {
        if fault.says_nothing() && is_full(&self.pool, call, &self.way) {
            return io::ErrorKind::StorageFull.into();
        }
        fault
    }

    /// Closes the connection: what was written is not all there, and that must not look like the end of it.
    fn give_up(&mut self) {
        if let Some(Going { lease, upload, .. }) = self.going.take() {
            lease.stop().pull(Why::Ended);
            drop(upload);
            lease.done();
            self.has_changed();
        }
    }

    fn has_changed(&self) {
        lock(&self.pool.seen).changed(&self.path);
    }

    /// Whether the server has all that was written.
    fn ask_how_far(&mut self) -> Result<bool, Fault> {
        let call = self.pool.call_for_piece(&self.path)?;
        let going = self.going.as_mut().ok_or(RemoteProblem::Lost)?;
        let settled = going.move_all(&self.pool, &call, |upload| upload.settle());
        let Going { lease, upload, .. } = going;
        let done = settled.and_then(|()| lease.run_on(&call, COMMAND, || upload.checkpoint()).1);
        done.inspect_err(|_| self.give_up())
    }

    fn complete(&mut self) -> Result<(), Fault> {
        let call = self.pool.call_for_piece(&self.path)?;
        let mut going = self.going.take().ok_or(RemoteProblem::Lost)?;
        let pushed = going.move_all(&self.pool, &call, |upload| upload.push());
        let Going {
            mut lease, upload, ..
        } = going;
        let finished = match pushed {
            Ok(()) => {
                lease.is_silent_for_long();
                let time = whole_file(self.len);
                lease.run_on(&call, time, || upload.finish()).1
            }
            Err(fault) => {
                // No goodbye is waited for.
                lease.stop().pull(Why::Ended);
                drop(upload);
                Err(fault)
            }
        };
        self.has_changed();
        let session = match finished {
            Ok(session) => session,
            Err(fault) => {
                drop(lease);
                return Err(self.explained(&call, fault));
            }
        };
        lease.take_back(session);
        let there = lease.run(&call, COMMAND, |session| {
            session.stat_following(At(&self.way))
        });
        lease.done();
        // A disk that was full, or a connection that broke and looked like the end.
        if size_of(&there?).unwrap_or(0) != self.len {
            return Err(RemoteProblem::Lost.into());
        }
        Ok(())
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.give_up();
    }
}

impl Write for Writer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.send(bytes).map_err(Fault::into_io)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl WriteStream for Writer {
    fn finish(mut self: Box<Self>) -> rf_core::Result<()> {
        self.complete()
            .map_err(|fault| fault.into_error("write", &self.path))
    }

    fn checkpoint(&mut self) -> rf_core::Result<bool> {
        self.ask_how_far()
            .map_err(|fault| fault.into_error("write", &self.path))
    }
}

/// So that no test forgets it: a reader is shared with who waits for its connection.
const _: fn() = || {
    fn shared<T: Send + Sync>() {}
    shared::<Weak<Reader>>();
};
