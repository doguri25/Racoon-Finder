#![allow(
    unsafe_code,
    reason = "the window that hears of volumes, and what File Explorer tells it, need FFI"
)]

//! Windows: a top-level window that is never shown, on a thread of its own that only takes its messages.
//!
//! The system sends `WM_DEVICECHANGE` to all top-level windows when a volume came or went: a stick, a
//! card or a disc, and a letter that was given to a server or a folder (`subst`). A message-only window
//! gets none of it. That works without File Explorer, and for an app that runs as an administrator.
//!
//! File Explorer is the second source (`SHChangeNotifyRegister`), as it hears more: that a locked disk
//! (`BitLocker`) was unlocked has no message of its own, and shows as a change of a drive in 내 PC. What it
//! tells of shares (`SHCNE_NETSHARE`) is of folders that this computer shares, and of no drive.
//!
//! What can be unplugged is kept by nothing here: no device is opened, and only what the shell does is
//! asked for. For what happens in the file system (`SHCNRF_InterruptLevel`) it would open folders.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    FOLDERID_ComputerFolder, SHCNE_DRIVEADD, SHCNE_DRIVEREMOVED, SHCNE_ID, SHCNE_MEDIAINSERTED,
    SHCNE_MEDIAREMOVED, SHCNE_UPDATEITEM, SHCNRF_NewDelivery, SHCNRF_ShellLevel,
    SHChangeNotification_Lock, SHChangeNotification_Unlock, SHChangeNotifyDeregister,
    SHChangeNotifyEntry, SHChangeNotifyRegister, SHGetKnownFolderIDList,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DBT_DEVICEARRIVAL, DBT_DEVICEREMOVECOMPLETE, DBT_DEVTYP_VOLUME,
    DEV_BROADCAST_HDR, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, MSG,
    PostMessageW, RegisterClassExW, WM_APP, WM_CLOSE, WM_DEVICECHANGE, WM_NULL, WNDCLASSEXW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use super::{Hearer, OnChange};
use crate::win_util::to_io;

/// The class of the window.
const CLASS: PCWSTR = w!("RfComings");

/// What the window posts to itself for a change: the system waits for the answer to what it sends, and
/// who is called must not keep it.
const CHANGED: u32 = WM_APP;

/// What File Explorer posts.
const SHELL_SAYS: u32 = WM_APP + 1;

pub(super) struct Listening {
    /// The address of the window, which is its thread's.
    window: usize,
    ended: Arc<AtomicBool>,
    hearer: Hearer,
}

/// Returns once the window is there, which the system tells of volumes from then on.
pub(super) fn listen(on_change: OnChange) -> io::Result<Listening> {
    let ended = Arc::new(AtomicBool::new(false));
    let over = Arc::clone(&ended);
    let (ready, is_ready) = mpsc::channel();
    let hearer = Hearer::start(move || {
        let window = match Window::new() {
            Ok(window) => window,
            Err(error) => {
                let _ = ready.send(Err(error));
                return;
            }
        };
        let _ = ready.send(Ok(window.0.0.expose_provenance()));
        // Nobody waits for this: File Explorer may be busy.
        let _shell = ShellNews::to(&window);
        hear(&window, &over, &on_change);
    })?;
    let window = is_ready
        .recv()
        .map_err(|_| io::Error::other("the thread that hears of disks has ended"))??;
    Ok(Listening {
        window,
        ended,
        hearer,
    })
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.ended.store(true, Ordering::Release);
        // It only wakes the thread. SAFETY: a message that says nothing, to whatever window that is.
        let _ =
            unsafe { PostMessageW(Some(window_at(self.window)), WM_NULL, WPARAM(0), LPARAM(0)) };
        self.hearer.wait();
    }
}

fn window_at(address: usize) -> HWND {
    HWND(std::ptr::with_exposed_provenance_mut(address))
}

/// Takes the messages of this thread, and calls `on_change` for each change, until `ended`.
fn hear(window: &Window, ended: &AtomicBool, on_change: &OnChange) {
    let mut message = MSG::default();
    loop {
        // SAFETY: the messages of this thread, written to a live variable.
        let more = unsafe { GetMessageW(&raw mut message, None, 0, 0) };
        // It is negative for an error, and 0 for the last message of a thread.
        if more.0 <= 0 || ended.load(Ordering::Acquire) {
            return;
        }
        if message.hwnd == window.0 && message.message == CHANGED {
            on_change();
        } else {
            // SAFETY: the message that was just taken.
            unsafe { DispatchMessageW(&raw const message) };
        }
    }
}

/// The window, gone with this.
struct Window(HWND);

impl Window {
    fn new() -> io::Result<Window> {
        // SAFETY: the handle of the program itself, which stays loaded.
        let program = unsafe { GetModuleHandleW(None) }.map_err(|error| to_io(&error))?;
        let class = WNDCLASSEXW {
            cbSize: u32::try_from(size_of::<WNDCLASSEXW>()).unwrap_or(0),
            lpfnWndProc: Some(window_proc),
            hInstance: program.into(),
            lpszClassName: CLASS,
            ..WNDCLASSEXW::default()
        };
        // Once registered, the class stays: a second try fails, and the window is made of it.
        // SAFETY: the class names a procedure of this program and a constant, both of which outlive it.
        unsafe { RegisterClassExW(&raw const class) };
        // A tool window is neither in the taskbar nor in Alt+Tab, should anything ever show it.
        // SAFETY: a window of the class above, which this thread owns; the call keeps nothing.
        let window = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                CLASS,
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(program.into()),
                None,
            )
        }
        .map_err(|error| to_io(&error))?;
        Ok(Window(window))
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: the window that was made on this thread (an `HWND` is not `Send`).
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

/// What File Explorer tells a window, until this is dropped: the numbers of two requests, 0 for one that it
/// did not take.
struct ShellNews([u32; 2]);

impl ShellNews {
    fn to(window: &Window) -> ShellNews {
        // The empty list is the desktop, which everything is below.
        let mut desktop = ITEMIDLIST::default();
        let drives = [
            SHCNE_DRIVEADD,
            SHCNE_DRIVEREMOVED,
            SHCNE_MEDIAINSERTED,
            SHCNE_MEDIAREMOVED,
        ];
        // SAFETY: a list that lives for the call.
        let comings = unsafe { request(window, &raw mut desktop, true, &drives) };
        // SAFETY: the number of a folder of the system's, and no user but this one.
        let computer = unsafe { SHGetKnownFolderIDList(&FOLDERID_ComputerFolder, 0, None) };
        let changes = computer.map_or(0, |computer| {
            // What is in a drive changes all the time: only the drives themselves are asked for.
            // SAFETY: the list that the system just made, which is given back once, after the call.
            unsafe {
                let changes = request(window, computer, false, &[SHCNE_UPDATEITEM]);
                CoTaskMemFree(Some(computer.cast_const().cast()));
                changes
            }
        });
        ShellNews([comings, changes])
    }
}

impl Drop for ShellNews {
    fn drop(&mut self) {
        for request in self.0.into_iter().filter(|&request| request != 0) {
            // SAFETY: the number of a request that was taken and not ended yet.
            let _ = unsafe { SHChangeNotifyDeregister(request) };
        }
    }
}

/// Asks that `window` is told of `events` in `folder`, or also in all that is `below` it.
///
/// # Safety
/// `folder` is a list of the shell's that lives for the call.
unsafe fn request(
    window: &Window,
    folder: *mut ITEMIDLIST,
    below: bool,
    events: &[SHCNE_ID],
) -> u32 {
    let entry = SHChangeNotifyEntry {
        pidl: folder,
        fRecursive: below.into(),
    };
    let events = events.iter().fold(0, |all, event| all | event.0);
    // SAFETY: a live window, and one entry, which the shell copies with the list that it names.
    unsafe {
        SHChangeNotifyRegister(
            window.0,
            SHCNRF_ShellLevel | SHCNRF_NewDelivery,
            events.cast_signed(),
            SHELL_SAYS,
            1,
            &raw const entry,
        )
    }
}

/// The procedure of the window.
unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let changed = match message {
        // SAFETY: what the system gave with this message.
        WM_DEVICECHANGE => unsafe { is_of_a_volume(wparam, lparam) },
        SHELL_SAYS => {
            give_back(wparam, lparam);
            true
        }
        // A program that asks every window to close (the system's `taskkill`) asks the app's own; the
        // default handling would destroy this one.
        WM_CLOSE => return LRESULT(0),
        // That also says yes when the system asks whether the user may sign out.
        // SAFETY: the message as the system gave it, to its default handling.
        _ => return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    };
    if changed {
        // SAFETY: a message without data to this very window.
        let _ = unsafe { PostMessageW(Some(hwnd), CHANGED, WPARAM(0), LPARAM(0)) };
    }
    // To the system that is a yes, also when it asks whether a disk may be taken out.
    LRESULT(1)
}

/// Whether a `WM_DEVICECHANGE` with this data says that a volume came or went.
///
/// # Safety
/// For these two events `data` is 0 or the address of a `DEV_BROADCAST_HDR` that lives for the call, as the
/// system has it.
unsafe fn is_of_a_volume(event: WPARAM, data: LPARAM) -> bool {
    let comes_or_goes = [DBT_DEVICEARRIVAL, DBT_DEVICEREMOVECOMPLETE];
    // With other events the data may be anything.
    if data.0 == 0 || !u32::try_from(event.0).is_ok_and(|event| comes_or_goes.contains(&event)) {
        return false;
    }
    let header = std::ptr::with_exposed_provenance::<DEV_BROADCAST_HDR>(data.0.cast_unsigned());
    // SAFETY: the caller's word.
    let header = unsafe { header.read_unaligned() };
    header.dbch_devicetype == DBT_DEVTYP_VOLUME
}

/// Gives the shell the memory back in which it says what happened. Which event it was does not matter: only
/// those come that were asked for.
fn give_back(memory: WPARAM, process: LPARAM) {
    let memory = HANDLE(std::ptr::with_exposed_provenance_mut(memory.0));
    let process = u32::try_from(process.0).unwrap_or(0);
    // SAFETY: the two numbers of the message, which the shell looks at; what it finds is not read here, and
    // is let go at once.
    unsafe {
        let lock = SHChangeNotification_Lock(memory, process, None, None);
        if !lock.0.is_null() {
            let _ = SHChangeNotification_Unlock(lock);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use windows::Win32::UI::WindowsAndMessaging::{
        DBT_DEVICEQUERYREMOVE, DBT_DEVNODES_CHANGED, DBT_DEVTYP_PORT,
        DEV_BROADCAST_HDR_DEVICE_TYPE, DEV_BROADCAST_VOLUME, DEV_BROADCAST_VOLUME_FLAGS, GA_PARENT,
        GWL_EXSTYLE, GetAncestor, GetDesktopWindow, GetWindowLongPtrW, IsWindow, IsWindowVisible,
        SendMessageW, WM_ENDSESSION, WM_QUERYENDSESSION,
    };

    use super::*;

    /// Longer than anything here takes that is not to hang.
    const LONG: Duration = Duration::from_secs(60);

    /// What the system says of the drive `E:`, as of a device of this `kind`.
    fn said(kind: DEV_BROADCAST_HDR_DEVICE_TYPE) -> DEV_BROADCAST_VOLUME {
        DEV_BROADCAST_VOLUME {
            dbcv_size: u32::try_from(size_of::<DEV_BROADCAST_VOLUME>()).expect("a small size"),
            dbcv_devicetype: kind.0,
            dbcv_reserved: 0,
            dbcv_unitmask: 1 << 4,
            dbcv_flags: DEV_BROADCAST_VOLUME_FLAGS(0),
        }
    }

    fn with(event: u32, said: Option<&DEV_BROADCAST_VOLUME>) -> (WPARAM, LPARAM) {
        let data = said.map_or(0, |said| (&raw const *said).expose_provenance());
        (WPARAM(event as usize), LPARAM(data.cast_signed()))
    }

    fn send(window: HWND, message: u32, (wparam, lparam): (WPARAM, LPARAM)) -> isize {
        // SAFETY: a message with what belongs to it, which lives until the answer is here.
        unsafe { SendMessageW(window, message, Some(wparam), Some(lparam)) }.0
    }

    #[test]
    fn a_volume_is_told_from_other_devices() {
        let (volume, port) = (said(DBT_DEVTYP_VOLUME), said(DBT_DEVTYP_PORT));
        for (event, data, expected) in [
            (DBT_DEVICEARRIVAL, Some(&volume), true),
            (DBT_DEVICEREMOVECOMPLETE, Some(&volume), true),
            (DBT_DEVICEARRIVAL, Some(&port), false),
            (DBT_DEVICEARRIVAL, None, false),
            (DBT_DEVICEQUERYREMOVE, Some(&volume), false),
            (DBT_DEVNODES_CHANGED, None, false),
        ] {
            let (wparam, lparam) = with(event, data);
            // SAFETY: the data is that of such a message.
            let found = unsafe { is_of_a_volume(wparam, lparam) };
            assert_eq!(found, expected, "{event:#x}");
        }
    }

    #[test]
    fn a_volume_that_comes_or_goes_is_told() {
        let (told, hears) = mpsc::channel();
        let on_change = move || {
            let _ = told.send(());
        };
        let listening = listen(Box::new(on_change)).expect("somebody listens");
        let window = window_at(listening.window);
        let volume = said(DBT_DEVTYP_VOLUME);
        for event in [DBT_DEVICEARRIVAL, DBT_DEVICEREMOVECOMPLETE] {
            let yes = send(window, WM_DEVICECHANGE, with(event, Some(&volume)));
            assert_eq!(yes, 1);
            hears.recv_timeout(LONG).expect("a change");
        }
        drop(listening);
        // SAFETY: only asks whether there is such a window.
        assert!(!unsafe { IsWindow(Some(window)) }.as_bool());
        while hears.recv_timeout(LONG).is_ok() {}
        assert_eq!(hears.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }

    #[test]
    fn the_window_is_in_nobody_s_way() {
        let (told, hears) = mpsc::channel();
        let on_change = move || {
            let _ = told.send(());
        };
        let listening = listen(Box::new(on_change)).expect("somebody listens");
        let window = window_at(listening.window);
        // SAFETY: questions about a window that is there.
        let (shows, style, above, desktop) = unsafe {
            (
                IsWindowVisible(window).as_bool(),
                GetWindowLongPtrW(window, GWL_EXSTYLE),
                GetAncestor(window, GA_PARENT),
                GetDesktopWindow(),
            )
        };
        assert!(!shows);
        let tool = isize::try_from(WS_EX_TOOLWINDOW.0).expect("a small number");
        assert_ne!(style & tool, 0);
        // Only a top-level window is told of volumes.
        assert_eq!(above, desktop);
        // A sign-out may go on, and so may a disk that is to be taken out.
        let nothing = (WPARAM(0), LPARAM(0));
        let volume = said(DBT_DEVTYP_VOLUME);
        let taken_out = with(DBT_DEVICEQUERYREMOVE, Some(&volume));
        assert_eq!(send(window, WM_QUERYENDSESSION, nothing), 1);
        assert_eq!(send(window, WM_ENDSESSION, nothing), 0);
        assert_eq!(send(window, WM_DEVICECHANGE, taken_out), 1);
        // Who asks it to close does not end it.
        send(window, WM_CLOSE, nothing);
        let arrival = with(DBT_DEVICEARRIVAL, Some(&volume));
        send(window, WM_DEVICECHANGE, arrival);
        hears.recv_timeout(LONG).expect("a change");
    }
}
