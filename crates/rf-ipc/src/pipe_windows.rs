#![allow(unsafe_code, reason = "named pipe FFI")]

//! The transport on Windows: a named pipe of the user's session.
//!
//! The server makes one instance of the pipe, with `FILE_FLAG_FIRST_PIPE_INSTANCE` (so it fails
//! when any process already has a pipe of that name, rather than share it), a limit of one
//! instance (so no other can be added beside it), `PIPE_REJECT_REMOTE_CLIENTS` and the default
//! security, which lets only the user, the system and administrators write to it. Its thread then
//! serves one client after another on that same instance: it waits for a client
//! (`ConnectNamedPipe`), reads one line, calls the handler, writes the reply, waits for the
//! client to close its end, and disconnects (`DisconnectNamedPipe`) to wait for the next. The
//! instance lives as long as the server, so its name never goes away between two clients: a
//! client that comes while another is served gets `ERROR_PIPE_BUSY` and waits, where it would
//! get `ERROR_FILE_NOT_FOUND`, "no app", if each client had an instance made for it. The wait for
//! the client to close matters: disconnecting throws away what the client has not read yet.
//!
//! Every call on the pipe is overlapped and waited for with `WaitForMultipleObjects`, together
//! with a stop event on the server: a read that the client keeps waiting ends at its timeout,
//! and dropping the [`Server`] sets the event, which ends any wait at once. A call that a
//! timeout or the stop ends is cancelled with `CancelIoEx`, and `GetOverlappedResult` waits for
//! it to be over before its `OVERLAPPED` and buffer go.
//!
//! The client opens the pipe with `CreateFileW`: `ERROR_FILE_NOT_FOUND` is
//! [`SendError::NoServer`] at once, and `ERROR_PIPE_BUSY` waits with `WaitNamedPipeW` for the
//! time that is left. It opens with `SECURITY_IDENTIFICATION`, so the server may learn who the
//! user is but cannot act as the user. Its write and read are overlapped too, each waited for
//! with the time that is left of the whole wait, and cancelled when it runs out.

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rf_core::AppPaths;
use windows::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND, ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, ERROR_NO_DATA,
    ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED, ERROR_SEM_TIMEOUT,
    GENERIC_READ, GENERIC_WRITE, HANDLE, WAIT_EVENT, WAIT_OBJECT_0, WAIT_TIMEOUT, WIN32_ERROR,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE,
    OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
    WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT, WaitNamedPipeW,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcessId, INFINITE, ResetEvent, SetEvent, WaitForMultipleObjects,
};
use windows::core::PCWSTR;

use crate::{
    DecodeError, Handler, Line, LineReader, Reply, SendError, answer, app_pipe_name, closed,
    named_pipe_name, reply_of,
};

/// A pipe's name, `\\.\pipe\…`.
pub(crate) type Address = String;

/// The size the pipe's buffers are made with, each way: a request takes a few reads.
const BUFFER: u32 = 4096;

pub(crate) fn app_address(_paths: &AppPaths) -> Option<String> {
    session_id().map(app_pipe_name)
}

pub(crate) fn named_address(test_name: &str) -> String {
    named_pipe_name(test_name)
}

/// The Remote Desktop session this process runs in.
pub(crate) fn session_id() -> Option<u32> {
    let mut session = 0_u32;
    // SAFETY: `GetCurrentProcessId` has no preconditions; `session` is a writable `u32` that the
    // call fills.
    unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &raw mut session) }.ok()?;
    Some(session)
}

/// `name` as NUL-terminated UTF-16, ready for a `PCWSTR` parameter.
fn wide(name: &str) -> Vec<u16> {
    name.encode_utf16().chain(std::iter::once(0)).collect()
}

fn is(error: &windows::core::Error, code: WIN32_ERROR) -> bool {
    error.code() == code.to_hresult()
}

/// `error` as an `io::Error` that std can classify: the Win32 code inside an `HRESULT_FROM_WIN32`
/// becomes the raw OS error (`io::Error::from` would keep the whole HRESULT).
fn to_io(error: &windows::core::Error) -> io::Error {
    let hresult = u32::from_ne_bytes(error.code().0.to_ne_bytes());
    if hresult & 0xFFFF_0000 == 0x8007_0000 {
        io::Error::from_raw_os_error(i32::try_from(hresult & 0xFFFF).unwrap_or_default())
    } else {
        io::Error::other(error.message())
    }
}

/// A manual-reset event, closed when dropped.
#[derive(Debug)]
struct Event(OwnedHandle);

impl Event {
    fn new() -> io::Result<Event> {
        // SAFETY: no security attributes and no name: a new unnamed event of this process,
        // manual-reset and not set.
        let event =
            unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.map_err(|e| to_io(&e))?;
        // SAFETY: `event` is a new, open handle that nothing else owns.
        Ok(Event(unsafe { OwnedHandle::from_raw_handle(event.0) }))
    }

    fn raw(&self) -> HANDLE {
        HANDLE(self.0.as_raw_handle())
    }
}

/// How an overlapped call ended.
#[derive(Debug)]
enum Ended {
    /// It completed, moving this many bytes.
    Moved(u32),
    /// Its deadline passed first; it was cancelled.
    TimedOut,
    /// The server was stopped first; the call was cancelled.
    Stopped,
    /// It failed.
    Failed(windows::core::Error),
}

/// Overlapped calls on one end of a pipe. Each is waited for until it completes, its deadline
/// passes or `stop` is set, and has ended when its method returns.
struct Calls<'a> {
    pipe: HANDLE,
    /// The event the calls set when they complete, one call at a time.
    done: &'a Event,
    stop: Option<&'a Event>,
}

impl Calls<'_> {
    /// A new `OVERLAPPED` for the next call, its event cleared.
    fn overlapped(&self) -> OVERLAPPED {
        // SAFETY: the event is open while `self` lives, and no call that sets it is pending: the
        // last one has ended. The calls clear it as they begin as well; this makes sure.
        let _ = unsafe { ResetEvent(self.done.raw()) };
        OVERLAPPED {
            hEvent: self.done.raw(),
            ..OVERLAPPED::default()
        }
    }

    /// Waits for a client to connect to the server end `self.pipe`.
    fn connect(&self) -> Ended {
        let mut overlapped = self.overlapped();
        // SAFETY: `self.pipe` is the server end of a pipe made for overlapped calls, open while
        // `self` lives. `overlapped` is a writable `OVERLAPPED` whose event is open; it stays in
        // place until `finish` has seen the call end.
        let started = unsafe { ConnectNamedPipe(self.pipe, Some(&raw mut overlapped)) };
        match started {
            // A client came between the pipe's making (or its last disconnect) and this call: it
            // is connected, and nothing is pending.
            Err(error) if is(&error, ERROR_PIPE_CONNECTED) => Ended::Moved(0),
            started => self.finish(&overlapped, started, None),
        }
    }

    /// Reads what has come, up to `buffer.len()` bytes.
    fn read(&self, buffer: &mut [u8], deadline: Instant) -> Ended {
        let mut overlapped = self.overlapped();
        // SAFETY: `self.pipe` is an end of a pipe opened for overlapped calls, open while `self`
        // lives. `buffer` is writable for its whole length and `overlapped` is a writable
        // `OVERLAPPED` whose event is open; both stay in place until `finish` has seen the call
        // end. No byte count is asked for, as an overlapped call should.
        let started = unsafe { ReadFile(self.pipe, Some(buffer), None, Some(&raw mut overlapped)) };
        self.finish(&overlapped, started, Some(deadline))
    }

    /// Writes some of `bytes`.
    fn write(&self, bytes: &[u8], deadline: Instant) -> Ended {
        let mut overlapped = self.overlapped();
        // SAFETY: as in `read`; `bytes` is readable for its whole length and stays in place
        // until `finish` has seen the call end.
        let started = unsafe { WriteFile(self.pipe, Some(bytes), None, Some(&raw mut overlapped)) };
        self.finish(&overlapped, started, Some(deadline))
    }

    /// Waits for the call with `overlapped`, which `started` tells how it began, to end, and
    /// returns only once it has: the kernel is then done with its `OVERLAPPED` and buffer.
    fn finish(
        &self,
        overlapped: &OVERLAPPED,
        started: windows::core::Result<()>,
        deadline: Option<Instant>,
    ) -> Ended {
        let mut moved = 0_u32;
        match started {
            Ok(()) => {
                // It completed at once, as it may; the `OVERLAPPED` holds its result.
                // SAFETY: `overlapped` is the call's, which has completed; `moved` is writable.
                match unsafe { GetOverlappedResult(self.pipe, overlapped, &raw mut moved, false) } {
                    Ok(()) => return Ended::Moved(moved),
                    Err(error) if is(&error, ERROR_IO_INCOMPLETE) => {}
                    Err(error) => return Ended::Failed(error),
                }
            }
            Err(error) if is(&error, ERROR_IO_PENDING) => {}
            // It failed at once: nothing is pending.
            Err(error) => return Ended::Failed(error),
        }
        let mut events = vec![self.done.raw()];
        events.extend(self.stop.map(Event::raw));
        let woke = loop {
            let millis = deadline.map_or(INFINITE, millis_until);
            // SAFETY: both handles are events, open while `self` lives.
            let woke = unsafe { WaitForMultipleObjects(&events, false, millis) };
            // Windows ends a timed wait at a tick of its clock, which can come a few
            // milliseconds before the deadline as `Instant` reads it: wait out the rest.
            if woke == WAIT_TIMEOUT && deadline.and_then(crate::left).is_some() {
                continue;
            }
            break woke;
        };
        if woke == WAIT_OBJECT_0 {
            // SAFETY: `overlapped` is the call's, whose event is set: it has completed.
            return match unsafe {
                GetOverlappedResult(self.pipe, overlapped, &raw mut moved, false)
            } {
                Ok(()) => Ended::Moved(moved),
                Err(error) => Ended::Failed(error),
            };
        }
        // The deadline passed, the server stopped, or the wait failed: cancel the call.
        // SAFETY: cancels only the call with `overlapped`, which is in place; when that call has
        // already ended it fails, which is fine.
        let _ = unsafe { CancelIoEx(self.pipe, Some(overlapped)) };
        // SAFETY: as above; with `bwait` it returns only once the call has ended, cancelled or
        // completed.
        let ended = unsafe { GetOverlappedResult(self.pipe, overlapped, &raw mut moved, true) };
        if woke == WAIT_EVENT(WAIT_OBJECT_0.0 + 1) {
            return Ended::Stopped;
        }
        match ended {
            // It completed before the cancel took.
            Ok(()) => Ended::Moved(moved),
            Err(_) if woke == WAIT_TIMEOUT => Ended::TimedOut,
            Err(error) => Ended::Failed(error),
        }
    }
}

/// The milliseconds until `deadline`, rounded up so that a wait never ends before it, and short
/// of `INFINITE`.
fn millis_until(deadline: Instant) -> u32 {
    let left = deadline.saturating_duration_since(Instant::now());
    u32::try_from(left.as_nanos().div_ceil(1_000_000))
        .unwrap_or(INFINITE)
        .min(INFINITE - 1)
}

fn bytes(moved: u32) -> usize {
    usize::try_from(moved).unwrap_or(usize::MAX)
}

/// The serving thread and its stop event.
#[derive(Debug)]
pub(crate) struct Server {
    stop: Arc<Event>,
    thread: Option<JoinHandle<()>>,
}

pub(crate) fn serve(name: &str, handler: Handler, timeout: Duration) -> io::Result<Server> {
    let name = wide(name);
    // SAFETY: `name` is NUL-terminated and outlives the call. No security attributes: the
    // default security of a pipe gives the user, the system and administrators full control and
    // everyone else only reading, so no other user can send a request.
    let pipe = unsafe {
        CreateNamedPipeW(
            PCWSTR(name.as_ptr()),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            BUFFER,
            BUFFER,
            0,
            None,
        )
    };
    if pipe.is_invalid() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `pipe` is a new, open handle that nothing else owns.
    let pipe = unsafe { OwnedHandle::from_raw_handle(pipe.0) };
    let done = Event::new()?;
    let stop = Arc::new(Event::new()?);
    let thread = std::thread::Builder::new()
        .name("rf-ipc-server".to_owned())
        .spawn({
            let stop = Arc::clone(&stop);
            move || run(&pipe, &done, &stop, handler, timeout)
        })?;
    Ok(Server {
        stop,
        thread: Some(thread),
    })
}

impl Drop for Server {
    fn drop(&mut self) {
        // SAFETY: the event is the server's own, open while `self.stop` lives.
        let _ = unsafe { SetEvent(self.stop.raw()) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The body of the serving thread: one client after another on the pipe's one instance, until
/// stopped. The pipe closes when the thread ends, with no call pending.
fn run(pipe: &OwnedHandle, done: &Event, stop: &Event, mut handler: Handler, timeout: Duration) {
    let calls = Calls {
        pipe: HANDLE(pipe.as_raw_handle()),
        done,
        stop: Some(stop),
    };
    loop {
        match calls.connect() {
            Ended::Moved(_) => {
                if !exchange(&calls, &mut handler, timeout) {
                    return;
                }
            }
            // The client came and went before the call: disconnect it below.
            Ended::Failed(error) if is(&error, ERROR_NO_DATA) => {}
            // Stopped, or the pipe cannot take clients any more.
            Ended::Stopped | Ended::TimedOut | Ended::Failed(_) => return,
        }
        // SAFETY: `calls.pipe` is the server end, open, with no call pending on it.
        if unsafe { DisconnectNamedPipe(calls.pipe) }.is_err() {
            return;
        }
    }
}

/// Serves the connected client: reads its line within `timeout`, answers it, and gives it
/// `timeout` to close its end. Returns `false` once the server is stopped.
fn exchange(calls: &Calls<'_>, handler: &mut Handler, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    let mut reader = LineReader::default();
    let mut chunk = [0_u8; BUFFER as usize];
    let reply = loop {
        match calls.read(&mut chunk, deadline) {
            Ended::Moved(read) => match reader.push(&chunk[..bytes(read)]) {
                Line::More => {}
                Line::Whole(line) => break answer(&line, handler),
                Line::TooLong => break Reply::Refused(DecodeError::TooLong.to_string()),
            },
            Ended::Stopped => return false,
            // Silent too long, or gone.
            Ended::TimedOut | Ended::Failed(_) => return true,
        }
    };
    let line = reply.line();
    let mut rest = line.as_bytes();
    let deadline = Instant::now() + timeout;
    while !rest.is_empty() {
        match calls.write(rest, deadline) {
            Ended::Moved(written) if written > 0 => {
                rest = rest.get(bytes(written)..).unwrap_or(&[]);
            }
            Ended::Stopped => return false,
            _ => return true,
        }
    }
    // The client closes once it has the reply: its end closing fails this read.
    !matches!(
        calls.read(&mut chunk[..1], Instant::now() + timeout),
        Ended::Stopped
    )
}

pub(crate) fn send(name: &str, line: &[u8], wait: Duration) -> Result<Reply, SendError> {
    let deadline = Instant::now() + wait;
    let pipe = open(&wide(name), deadline)?;
    let done = Event::new()?;
    let calls = Calls {
        pipe: HANDLE(pipe.as_raw_handle()),
        done: &done,
        stop: None,
    };
    let mut rest = line;
    while !rest.is_empty() {
        match calls.write(rest, deadline) {
            Ended::Moved(0) => return Err(closed()),
            Ended::Moved(written) => rest = rest.get(bytes(written)..).unwrap_or(&[]),
            Ended::TimedOut | Ended::Stopped => return Err(SendError::TimedOut),
            Ended::Failed(error) => return Err(gone(&error)),
        }
    }
    let mut reader = LineReader::default();
    let mut chunk = [0_u8; 512];
    loop {
        match calls.read(&mut chunk, deadline) {
            Ended::Moved(read) => match reader.push(&chunk[..bytes(read)]) {
                Line::More => {}
                Line::Whole(line) => return reply_of(&line),
                Line::TooLong => return reply_of(b""),
            },
            Ended::TimedOut | Ended::Stopped => return Err(SendError::TimedOut),
            Ended::Failed(error) => return Err(gone(&error)),
        }
    }
}

/// Opens the client end of the pipe `name` (NUL-terminated), waiting within `deadline` while
/// the server is busy with another client.
fn open(name: &[u16], deadline: Instant) -> Result<OwnedHandle, SendError> {
    loop {
        // SAFETY: `name` is NUL-terminated and outlives the call; no security attributes and no
        // template. `SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION`: the server may identify
        // the user but not act as the user.
        let opened = unsafe {
            CreateFileW(
                PCWSTR(name.as_ptr()),
                GENERIC_READ.0 | GENERIC_WRITE.0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                None,
            )
        };
        let error = match opened {
            // SAFETY: `pipe` is a new, open handle that nothing else owns.
            Ok(pipe) => return Ok(unsafe { OwnedHandle::from_raw_handle(pipe.0) }),
            Err(error) => error,
        };
        if is(&error, ERROR_FILE_NOT_FOUND) {
            return Err(SendError::NoServer);
        }
        if !is(&error, ERROR_PIPE_BUSY) {
            return Err(SendError::Io(to_io(&error)));
        }
        // The server is busy with another client: wait for it to listen again.
        if crate::left(deadline).is_none() {
            return Err(SendError::TimedOut);
        }
        // SAFETY: `name` is NUL-terminated and outlives the call. The wait is never 0, which
        // would mean the pipe's default.
        let ready = unsafe { WaitNamedPipeW(PCWSTR(name.as_ptr()), millis_until(deadline).max(1)) };
        match ready.ok() {
            Ok(()) => {}
            // The wait may end a tick early (see `Calls::finish`): the loop tries again until
            // the deadline has passed.
            Err(error) if is(&error, ERROR_SEM_TIMEOUT) => {}
            Err(error) if is(&error, ERROR_FILE_NOT_FOUND) => return Err(SendError::NoServer),
            Err(error) => return Err(SendError::Io(to_io(&error))),
        }
    }
}

/// What a failed call of [`send`] means: the server closed its end, or something else failed.
fn gone(error: &windows::core::Error) -> SendError {
    if [ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_PIPE_NOT_CONNECTED]
        .into_iter()
        .any(|code| is(error, code))
    {
        closed()
    } else {
        SendError::Io(to_io(error))
    }
}
