#![allow(unsafe_code, reason = "named pipe FFI")]

//! The transport on Windows: a named pipe of the user's session.
//!
//! The server makes one instance of the pipe, with `FILE_FLAG_FIRST_PIPE_INSTANCE` (so it fails
//! when any process already has a pipe of that name, rather than share it), a limit of one
//! instance (so no other can be added beside it), `PIPE_REJECT_REMOTE_CLIENTS`, the user who
//! runs the server as its owner and a protected DACL that allows that user and nobody else
//! (`O:<user SID>D:P(A;;GA;;;<user SID>)`): no other user of the machine can open the pipe, so
//! none can hold its one instance or send it a request.
//!
//! Its thread then serves one client after another on that same instance: it waits for a client
//! (`ConnectNamedPipe`), reads one line, calls the handler, writes the reply, waits for the client
//! to close its end, and disconnects (`DisconnectNamedPipe`) to wait for the next. The instance
//! lives as long as the server, so its name never goes away between two clients: a client that
//! comes while another is served gets `ERROR_PIPE_BUSY` and waits, where it would get
//! `ERROR_FILE_NOT_FOUND`, "no app", if each client had an instance made for it. The wait for the
//! client to close matters: disconnecting throws away what the client has not read yet.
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
//! user is but cannot act as the user. Before it writes anything, it checks two things, and a
//! pipe that fails either gets nothing: the client closes it and takes it as
//! [`SendError::NoServer`].
//! - The pipe's owner is its own user (`GetSecurityInfo` on its own handle, `EqualSid`). The
//!   owner is a property of the pipe itself, and no other user can make an object owned by this
//!   one without `SeRestorePrivilege`: a pipe of the name that another user made first, before
//!   the app could, fails it.
//! - The process at the server end runs as its own user (`GetNamedPipeServerProcessId`, that
//!   process's token, `EqualSid`). A process id alone names no pipe, since ids are reused; the
//!   check is kept for what it refuses besides: an elevated app, whose token a process that is
//!   not elevated cannot open, stays out of reach of a launcher or a second start that is not.
//!
//! A pipe of the name that shuts the user out (`CreateFileW` fails with `ERROR_ACCESS_DENIED`:
//! another user's, or an elevated app's that carries a high label) is no server of ours either:
//! [`SendError::NoServer`] too.
//!
//! The client's write and read are overlapped too, each waited for with the time that is left of
//! the whole wait, and cancelled when it runs out.

use std::ffi::c_void;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rf_core::AppPaths;
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND, ERROR_IO_INCOMPLETE,
    ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED,
    ERROR_PIPE_NOT_CONNECTED, ERROR_SEM_TIMEOUT, ERROR_SUCCESS, GENERIC_READ, GENERIC_WRITE,
    HANDLE, HLOCAL, LocalFree, WAIT_EVENT, WAIT_OBJECT_0, WAIT_TIMEOUT, WIN32_ERROR,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_KERNEL_OBJECT,
};
use windows::Win32::Security::{
    EqualSid, GetTokenInformation, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE,
    OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
    WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeServerProcessId,
    PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT, WaitNamedPipeW,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetCurrentProcessId, INFINITE, OpenProcess, OpenProcessToken,
    PROCESS_QUERY_LIMITED_INFORMATION, ResetEvent, SetEvent, WaitForMultipleObjects,
};
use windows::core::{PCWSTR, PWSTR};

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

/// Memory that a call allocated with `LocalAlloc` for its caller, freed with `LocalFree` when
/// dropped.
#[derive(Debug)]
struct Local(*mut c_void);

impl Drop for Local {
    fn drop(&mut self) {
        // SAFETY: the pointer is null or came from a call that allocates with `LocalAlloc`; this
        // guard alone owns it, and frees it once, here.
        let _ = unsafe { LocalFree(Some(HLOCAL(self.0))) };
    }
}

/// The user an access token belongs to: its `TOKEN_USER`, with the SID it points to.
#[derive(Debug)]
struct User {
    /// What `GetTokenInformation` wrote: a `TOKEN_USER`, then the SID it points to. `u64` units
    /// keep the `TOKEN_USER` at the start aligned. The buffer never moves on the heap, so the
    /// pointer stays good while `self` lives, wherever `self` goes.
    buffer: Vec<u64>,
}

impl User {
    /// The user this process runs as.
    fn current() -> io::Result<User> {
        // SAFETY: no preconditions; the pseudo-handle it gives needs no closing.
        User::of_process(unsafe { GetCurrentProcess() })
    }

    /// The user that `process` runs as: a handle with `PROCESS_QUERY_LIMITED_INFORMATION`, or
    /// the current process's pseudo-handle.
    fn of_process(process: HANDLE) -> io::Result<User> {
        let mut token = HANDLE::default();
        // SAFETY: `process` is a process handle as above, open through the call; `token` is a
        // writable handle that the call fills.
        unsafe { OpenProcessToken(process, TOKEN_QUERY, &raw mut token) }.map_err(|e| to_io(&e))?;
        // SAFETY: `token` is a new, open handle that nothing else owns.
        let owned = unsafe { OwnedHandle::from_raw_handle(token.0) };
        // `owned` closes the token when this returns.
        let token = HANDLE(owned.as_raw_handle());
        let mut needed = 0_u32;
        // SAFETY: `token` is open with `TOKEN_QUERY`. A query of the size alone, with no buffer:
        // it fails with `ERROR_INSUFFICIENT_BUFFER` and sets `needed`.
        let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &raw mut needed) };
        let len = usize::try_from(needed).unwrap_or(0);
        if len < size_of::<TOKEN_USER>() {
            return Err(io::Error::other("the token has no user"));
        }
        let mut buffer = vec![0_u64; len.div_ceil(8)];
        // SAFETY: `token` as above; `buffer` is writable for at least `needed` bytes and lives
        // through the call.
        unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                Some(buffer.as_mut_ptr().cast()),
                needed,
                &raw mut needed,
            )
        }
        .map_err(|e| to_io(&e))?;
        Ok(User { buffer })
    }

    /// The user's SID. It points into `self`: use it only while `self` lives.
    fn sid(&self) -> PSID {
        // SAFETY: the buffer is at least a `TOKEN_USER` long and starts with the one that
        // `GetTokenInformation` wrote, aligned for it (`u64` units).
        unsafe { (*self.buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }

    /// Whether `self` and `other` are the same user.
    fn is(&self, other: &User) -> bool {
        // SAFETY: both SIDs point into `self` and `other`, which live through the call.
        unsafe { EqualSid(self.sid(), other.sid()) }.is_ok()
    }
}

/// A security descriptor that names the user this process runs as its owner, and whose
/// protected DACL has one entry: all access for that user. Nobody else may open what it guards:
/// not other users, not the system's services, not administrators who do not run as this user.
/// The owner is named, rather than left to the token's default (Administrators, for an elevated
/// administrator), so that a client can tell the pipe is this user's ([`owned_by_this_user`]).
fn for_this_user_alone() -> io::Result<Local> {
    let user = User::current()?;
    let mut text = PWSTR::null();
    // SAFETY: the SID is good while `user` lives, through the call; `text` is writable and, on
    // success, a NUL-terminated string that the call allocated with `LocalAlloc`.
    unsafe { ConvertSidToStringSidW(user.sid(), &raw mut text) }.map_err(|e| to_io(&e))?;
    let text = Local(text.0.cast());
    // SAFETY: `text` is the NUL-terminated string from above, freed only when `text` drops.
    let sid = unsafe { PWSTR(text.0.cast()).to_string() }.map_err(io::Error::other)?;
    let sddl = wide(&format!("O:{sid}D:P(A;;GA;;;{sid})"));
    let mut descriptor = PSECURITY_DESCRIPTOR(std::ptr::null_mut());
    // SAFETY: `sddl` is NUL-terminated and outlives the call; `descriptor` is writable and, on
    // success, a security descriptor that the call allocated with `LocalAlloc`.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl.as_ptr()),
            SDDL_REVISION_1,
            &raw mut descriptor,
            None,
        )
    }
    .map_err(|e| to_io(&e))?;
    Ok(Local(descriptor.0))
}

/// The user that the process at the server end of the client end `pipe` runs as; `None` when
/// that cannot be learnt.
fn server_user(pipe: HANDLE) -> Option<User> {
    let mut process_id = 0_u32;
    // SAFETY: `pipe` is an open client end of a pipe; `process_id` is a writable `u32`.
    unsafe { GetNamedPipeServerProcessId(pipe, &raw mut process_id) }.ok()?;
    // SAFETY: no preconditions beyond the arguments; a failure comes back as an `Err`.
    let process =
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id) }.ok()?;
    // SAFETY: `process` is a new, open handle that nothing else owns.
    let process = unsafe { OwnedHandle::from_raw_handle(process.0) };
    User::of_process(HANDLE(process.as_raw_handle())).ok()
}

/// Whether the server at the other end of the client end `pipe` runs as the user this process
/// runs as. Anything that cannot be learnt counts as no.
fn served_by_this_user(pipe: HANDLE) -> bool {
    User::current().is_ok_and(|user| server_user(pipe).is_some_and(|server| server.is(&user)))
}

/// Whether the pipe whose client end is `pipe` is owned by the user this process runs as, as
/// the app's server makes it ([`for_this_user_alone`]). Only that user, or an administrator with
/// `SeRestorePrivilege`, can make an object owned by that user, so another user's pipe of the
/// name fails this however its server's process id is reused. Anything that cannot be learnt
/// counts as no.
fn owned_by_this_user(pipe: HANDLE) -> bool {
    let Ok(user) = User::current() else {
        return false;
    };
    let mut owner = PSID(std::ptr::null_mut());
    let mut descriptor = PSECURITY_DESCRIPTOR(std::ptr::null_mut());
    // SAFETY: `pipe` is an open client end, opened with `GENERIC_READ`, which includes
    // `READ_CONTROL`; `owner` and `descriptor` are writable. On success `descriptor` was
    // allocated with `LocalAlloc`, and `owner` points into it.
    let read = unsafe {
        GetSecurityInfo(
            pipe,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&raw mut owner),
            None,
            None,
            None,
            Some(&raw mut descriptor),
        )
    };
    if read != ERROR_SUCCESS {
        return false;
    }
    // Freed once the owner has been compared.
    let _descriptor = Local(descriptor.0);
    // SAFETY: `owner` points into the descriptor that `_descriptor` keeps until this returns;
    // `user`'s SID lives with `user`.
    !owner.0.is_null() && unsafe { EqualSid(owner, user.sid()) }.is_ok()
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
        // From here on `overlapped` is reached only through `call`: the kernel may write it until
        // the call has ended, so no reference to it is made.
        let call = &raw mut overlapped;
        // SAFETY: `self.pipe` is the server end of a pipe made for overlapped calls, open while
        // `self` lives. `call` points to a writable `OVERLAPPED` whose event is open; it stays in
        // place until `finish` has seen the call end.
        let started = unsafe { ConnectNamedPipe(self.pipe, Some(call)) };
        match started {
            // A client came between the pipe's making (or its last disconnect) and this call: it
            // is connected, and nothing is pending.
            Err(error) if is(&error, ERROR_PIPE_CONNECTED) => Ended::Moved(0),
            // SAFETY: `call` is the `OVERLAPPED` of the call that `started` tells of; it stays in
            // place, a local of this function, and nothing but the kernel touches it until
            // `finish` returns.
            started => unsafe { self.finish(call, started, None) },
        }
    }

    /// Reads what has come, up to `buffer.len()` bytes.
    fn read(&self, buffer: &mut [u8], deadline: Instant) -> Ended {
        let mut overlapped = self.overlapped();
        // As in `connect`: `overlapped` is reached only through `call` from here on.
        let call = &raw mut overlapped;
        // SAFETY: `self.pipe` is an end of a pipe opened for overlapped calls, open while `self`
        // lives. `buffer` is writable for its whole length and `call` points to a writable
        // `OVERLAPPED` whose event is open; both stay in place until `finish` has seen the call
        // end (`buffer` is borrowed for all of this function). No byte count is asked for, as an
        // overlapped call should.
        let started = unsafe { ReadFile(self.pipe, Some(buffer), None, Some(call)) };
        // SAFETY: as in `connect`.
        unsafe { self.finish(call, started, Some(deadline)) }
    }

    /// Writes some of `bytes`.
    fn write(&self, bytes: &[u8], deadline: Instant) -> Ended {
        let mut overlapped = self.overlapped();
        // As in `connect`: `overlapped` is reached only through `call` from here on.
        let call = &raw mut overlapped;
        // SAFETY: as in `read`; `bytes` is readable for its whole length and stays in place
        // until `finish` has seen the call end.
        let started = unsafe { WriteFile(self.pipe, Some(bytes), None, Some(call)) };
        // SAFETY: as in `connect`.
        unsafe { self.finish(call, started, Some(deadline)) }
    }

    /// Waits for the call with the `OVERLAPPED` at `call`, which `started` tells how it began,
    /// to end, and returns only once it has: the kernel is then done with the `OVERLAPPED` and
    /// the call's buffer.
    ///
    /// # Safety
    ///
    /// `call` points to the `OVERLAPPED` of the call that `started` tells of. It stays in place
    /// until this returns, and nothing but the kernel reads or writes it meanwhile: no reference
    /// to it lives, since the kernel may write it while the call runs.
    unsafe fn finish(
        &self,
        call: *mut OVERLAPPED,
        started: windows::core::Result<()>,
        deadline: Option<Instant>,
    ) -> Ended {
        let mut moved = 0_u32;
        match started {
            Ok(()) => {
                // It completed at once, as it may; the `OVERLAPPED` holds its result.
                // SAFETY: `call` is the call's (see `# Safety`), which has completed; `moved` is
                // writable.
                match unsafe { GetOverlappedResult(self.pipe, call, &raw mut moved, false) } {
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
            // SAFETY: `call` is the call's (see `# Safety`), whose event is set: it has completed.
            return match unsafe { GetOverlappedResult(self.pipe, call, &raw mut moved, false) } {
                Ok(()) => Ended::Moved(moved),
                Err(error) => Ended::Failed(error),
            };
        }
        // The deadline passed, the server stopped, or the wait failed: cancel the call.
        // SAFETY: cancels only the call with `call`, which is in place (see `# Safety`); when that
        // call has already ended it fails, which is fine.
        let _ = unsafe { CancelIoEx(self.pipe, Some(call)) };
        // SAFETY: as above; with `bwait` it returns only once the call has ended, cancelled or
        // completed, so the kernel writes `call` no more after it.
        let ended = unsafe { GetOverlappedResult(self.pipe, call, &raw mut moved, true) };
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
    // The default security of a pipe lets everyone, anonymous included, open it for reading,
    // which is a whole connection: another user could hold the one instance.
    let descriptor = for_this_user_alone()?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).unwrap_or(u32::MAX),
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: false.into(),
    };
    // SAFETY: `name` is NUL-terminated and outlives the call. `attributes` and the security
    // descriptor it points to (owned by `descriptor`) live through the call; the pipe keeps a
    // copy of the descriptor, not the pointer.
    let pipe = unsafe {
        CreateNamedPipeW(
            PCWSTR(name.as_ptr()),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            BUFFER,
            BUFFER,
            0,
            Some(&raw const attributes),
        )
    };
    // The error is taken before `LocalFree` could change it.
    let made = if pipe.is_invalid() {
        Err(io::Error::last_os_error())
    } else {
        Ok(pipe)
    };
    drop(descriptor);
    let pipe = made?;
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

impl Server {
    pub(crate) fn is_running(&self) -> bool {
        self.thread
            .as_ref()
            .is_some_and(|thread| !thread.is_finished())
    }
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

/// Serves the connected client: reads its line, answers it, and waits for the client to close
/// its end. The client has `timeout` for all of that together (the handler's time aside), so a
/// client that is slow at every step still holds the instance no longer. Returns `false` once
/// the server is stopped.
fn exchange(calls: &Calls<'_>, handler: &mut Handler, timeout: Duration) -> bool {
    let mut deadline = Instant::now() + timeout;
    let mut reader = LineReader::default();
    let mut chunk = [0_u8; BUFFER as usize];
    let reply = loop {
        // A read only waits, and so only looks at the deadline, when nothing has come; a client
        // that keeps sending nothing (zero-byte writes) ends every read at once.
        if crate::left(deadline).is_none() {
            return true;
        }
        match calls.read(&mut chunk, deadline) {
            Ended::Moved(read) => match reader.push(&chunk[..bytes(read)]) {
                Line::More => {}
                Line::Whole(line) => break answer(&line, handler, &mut deadline),
                Line::TooLong => break Reply::Refused(DecodeError::TooLong.to_string()),
            },
            Ended::Stopped => return false,
            // Silent too long, or gone.
            Ended::TimedOut | Ended::Failed(_) => return true,
        }
    };
    let line = reply.line();
    let mut rest = line.as_bytes();
    while !rest.is_empty() {
        match calls.write(rest, deadline) {
            Ended::Moved(written) if written > 0 => {
                rest = rest.get(bytes(written)..).unwrap_or(&[]);
            }
            Ended::Stopped => return false,
            _ => return true,
        }
    }
    // The client closes once it has the reply: its end closing fails a read. Whatever it sends
    // before that is read and dropped, until it closes or its time is up.
    loop {
        if crate::left(deadline).is_none() {
            return true;
        }
        match calls.read(&mut chunk, deadline) {
            Ended::Moved(_) => {}
            Ended::Stopped => return false,
            Ended::TimedOut | Ended::Failed(_) => return true,
        }
    }
}

pub(crate) fn send(name: &str, line: &[u8], wait: Duration) -> Result<Reply, SendError> {
    let deadline = Instant::now() + wait;
    let pipe = open(&wide(name), deadline)?;
    // A pipe of this name that another user made would get every path sent: send it nothing,
    // and close it (`pipe` drops) as if no app ran. The owner tells whose the pipe is; the
    // process check keeps an elevated app out of reach of a client that is not elevated.
    let raw = HANDLE(pipe.as_raw_handle());
    if !owned_by_this_user(raw) || !served_by_this_user(raw) {
        return Err(SendError::NoServer);
    }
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
        // As in `exchange`: reads that end at once with nothing must not outlast the wait.
        if crate::left(deadline).is_none() {
            return Err(SendError::TimedOut);
        }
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
        // No pipe of the name; or one that shuts this user out, which no server of ours makes:
        // another user's, or an elevated app's.
        if is(&error, ERROR_FILE_NOT_FOUND) || is(&error, ERROR_ACCESS_DENIED) {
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

#[cfg(test)]
mod tests {
    use windows::Win32::Security::{
        ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, GetAce,
    };

    use super::*;
    use crate::tests::{raw, unique};
    use crate::{Request, send, serve};

    /// `ACCESS_ALLOWED_ACE_TYPE` of winnt.h, which the `windows` crate keeps behind a feature this
    /// crate needs for nothing else.
    const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;

    #[test]
    fn the_pipe_admits_its_own_user_alone() {
        let endpoint = unique("dacl");
        let _server = serve(&endpoint, |_| Reply::Ok).unwrap();
        let client = raw(&endpoint);
        let pipe = HANDLE(client.as_raw_handle());
        let user = User::current().unwrap();

        let mut owner = PSID(std::ptr::null_mut());
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut descriptor = PSECURITY_DESCRIPTOR(std::ptr::null_mut());
        // SAFETY: `pipe` is open for reading, which includes `READ_CONTROL`; `owner`, `dacl` and
        // `descriptor` are writable. On success `descriptor` was allocated with `LocalAlloc`, and
        // `owner` and `dacl` point into it.
        let read = unsafe {
            GetSecurityInfo(
                pipe,
                SE_KERNEL_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                Some(&raw mut owner),
                None,
                Some(&raw mut dacl),
                None,
                Some(&raw mut descriptor),
            )
        };
        assert_eq!(read, ERROR_SUCCESS);
        let _descriptor = Local(descriptor.0);
        // The pipe is the user's own, not the token's default owner's (Administrators, for an
        // elevated administrator).
        assert!(!owner.0.is_null());
        // SAFETY: `owner` points into the descriptor that `_descriptor` keeps; `user`'s SID lives
        // with `user`.
        assert!(unsafe { EqualSid(owner, user.sid()) }.is_ok());
        assert!(owned_by_this_user(pipe));
        // A null DACL would let everyone in.
        assert!(!dacl.is_null());
        // SAFETY: `dacl` points to the ACL in the descriptor, which `_descriptor` keeps.
        let count = unsafe { (*dacl).AceCount };
        let mut entries = Vec::new();
        for index in 0..u32::from(count) {
            let mut ace: *mut c_void = std::ptr::null_mut();
            // SAFETY: `dacl` as above, and `index` is below its count; `ace` is writable and, on
            // success, points to the entry, inside the ACL.
            unsafe { GetAce(dacl, index, &raw mut ace) }.unwrap();
            // SAFETY: every entry starts with an `ACE_HEADER`.
            let kind = unsafe { (*ace.cast::<ACE_HEADER>()).AceType };
            let is_user = (kind == ACCESS_ALLOWED_ACE_TYPE).then(|| {
                // SAFETY: an access-allowed entry is an `ACCESS_ALLOWED_ACE`, whose SID starts at
                // `SidStart` and runs to the end of the entry; no reference is made to it.
                let sid = unsafe { &raw mut (*ace.cast::<ACCESS_ALLOWED_ACE>()).SidStart };
                // SAFETY: `sid` is in the ACL that `_descriptor` keeps; `user`'s SID lives with
                // `user`.
                unsafe { EqualSid(PSID(sid.cast()), user.sid()) }.is_ok()
            });
            entries.push((kind, is_user));
        }
        // One entry: this user may. Nobody else is named, so nobody else may.
        assert_eq!(entries, [(ACCESS_ALLOWED_ACE_TYPE, Some(true))]);
    }

    /// A pipe of the name that shuts the user out, as another user's or an elevated app's does:
    /// its DACL is empty and protected, so not even its owner may open it to read and write.
    /// `CreateFileW` fails with `ERROR_ACCESS_DENIED`, which is no server of ours.
    #[test]
    fn a_pipe_that_shuts_the_user_out_is_no_server() {
        let endpoint = unique("shut");
        let name = wide(&endpoint.0);
        let sddl = wide("D:P");
        let mut descriptor = PSECURITY_DESCRIPTOR(std::ptr::null_mut());
        // SAFETY: `sddl` is NUL-terminated and outlives the call; `descriptor` is writable and, on
        // success, a security descriptor that the call allocated with `LocalAlloc`.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl.as_ptr()),
                SDDL_REVISION_1,
                &raw mut descriptor,
                None,
            )
        }
        .unwrap();
        let descriptor = Local(descriptor.0);
        let attributes = SECURITY_ATTRIBUTES {
            nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).unwrap(),
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        // SAFETY: `name` is NUL-terminated and outlives the call; `attributes` and the descriptor
        // it points to (owned by `descriptor`) live through the call.
        let pipe = unsafe {
            CreateNamedPipeW(
                PCWSTR(name.as_ptr()),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                1,
                BUFFER,
                BUFFER,
                0,
                Some(&raw const attributes),
            )
        };
        assert!(!pipe.is_invalid(), "{}", io::Error::last_os_error());
        // SAFETY: `pipe` is a new, open handle that nothing else owns.
        let _pipe = unsafe { OwnedHandle::from_raw_handle(pipe.0) };
        let result = send(&endpoint, &Request::Show, Duration::from_secs(10));
        assert!(matches!(result, Err(SendError::NoServer)), "{result:?}");
    }

    #[test]
    fn a_client_finds_its_own_user_at_the_server_end() {
        let endpoint = unique("whose");
        let _server = serve(&endpoint, |_| Reply::Ok).unwrap();
        let client = raw(&endpoint);
        let pipe = HANDLE(client.as_raw_handle());
        let server = server_user(pipe).unwrap();
        assert!(server.is(&User::current().unwrap()));
        assert!(served_by_this_user(pipe));
        assert!(owned_by_this_user(pipe));
    }
}
