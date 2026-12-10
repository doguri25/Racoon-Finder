#![allow(
    unsafe_code,
    reason = "the launcher's Win32 calls: the escape key's state, the right to come to the front, \
              and the shell's open of a folder through HKLM's Folder class"
)]

//! The launcher's Win32 calls.
//!
//! - [`escape_down`]: `GetAsyncKeyState`, whose high bit is set while the key is down.
//! - [`let_the_app_come_forward`]: the launcher was started by the shell on the user's click or
//!   key, so it may bring a window to the front; it hands that right on to the app, which shows
//!   the folder (`AllowSetForegroundWindow`).
//! - [`open_folder`]: `ShellExecuteExW` with `SEE_MASK_CLASSKEY` and the key
//!   `HKLM\Software\Classes\Folder`, opened to read and closed after. COM is initialized on the
//!   thread first, as a single-threaded apartment, as the shell wants for the verbs it delegates.

use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::path::PathBuf;

use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegOpenKeyExW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VIRTUAL_KEY, VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::Shell::{
    SEE_MASK_CLASSKEY, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow, SW_SHOWNORMAL};
use windows::core::{PCWSTR, w};

use crate::args::EscapeKey;

/// Whether `key` is down now.
pub(crate) fn escape_down(key: EscapeKey) -> bool {
    let key: VIRTUAL_KEY = match key {
        EscapeKey::Shift => VK_SHIFT,
        EscapeKey::Ctrl => VK_CONTROL,
        EscapeKey::Alt => VK_MENU,
        EscapeKey::None => return false,
    };
    // SAFETY: reads the state of one virtual key; no pointer is passed.
    let state = unsafe { GetAsyncKeyState(i32::from(key.0)) };
    state < 0
}

/// Lets the app that gets the folder bring its window to the front, which the system allows a
/// process only when the process the user last acted on lets it. Best effort: without it the
/// folder still opens, behind.
pub(crate) fn let_the_app_come_forward() {
    // SAFETY: no pointer is passed; the call only widens who may set the foreground window.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
}

/// Sets `name=1` in the launcher's own environment, which `ShellExecuteExW`'s children inherit.
pub(crate) fn mark_fallback(name: &str) {
    // SAFETY: the launcher runs one thread here (rf-ipc's client starts none, and the launcher
    // serves nothing): no other thread reads or writes the environment at the same time.
    unsafe { std::env::set_var(name, "1") };
}

/// The Windows folder (`%SystemRoot%`), when the environment names it.
pub(crate) fn windows_folder() -> Option<PathBuf> {
    std::env::var_os("SystemRoot").map(PathBuf::from)
}

/// `explorer.exe` in the Windows folder (not looked for along `PATH`, nor beside the launcher).
pub(crate) fn explorer() -> PathBuf {
    windows_folder().map_or_else(
        || PathBuf::from("explorer.exe"),
        |root| root.join("explorer.exe"),
    )
}

/// Ends the COM use of the thread that began it.
struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: only made after `CoInitializeEx` succeeded on this thread: this balances it.
        unsafe { CoUninitialize() };
    }
}

/// The key `HKLM\Software\Classes\Folder`, open to read until dropped.
struct FolderClass(HKEY);

impl Drop for FolderClass {
    fn drop(&mut self) {
        // SAFETY: the key was opened by `RegOpenKeyExW` and is closed once, here.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

/// Opens `place` with the `open` verb of HKLM's `Folder` class: File Explorer, whatever HKCU
/// overrides. No message box: a failure comes back as an error.
pub(crate) fn open_folder(place: &OsStr) -> io::Result<()> {
    // SAFETY: no reserved pointer; this thread has no apartment yet, and gets a single-threaded
    // one, which the guard ends.
    let init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    let _apartment = init.is_ok().then_some(Apartment);
    let mut key = HKEY::default();
    // SAFETY: the subkey is a NUL-terminated literal and `key` a place for the handle, which is
    // closed by its guard.
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            w!(r"Software\Classes\Folder"),
            None,
            KEY_READ,
            &raw mut key,
        )
    };
    if !opened.is_ok() {
        return Err(io::Error::from_raw_os_error(opened.0.cast_signed()));
    }
    let class = FolderClass(key);
    let file: Vec<u16> = place.encode_wide().chain([0]).collect();
    // The folder the shell starts File Explorer in, if it starts a process: the Windows folder,
    // as for `explorer.exe` itself (`fallback`), never the launcher's, which may be the place.
    let directory: Option<Vec<u16>> = windows_folder()
        .filter(|folder| folder.is_dir())
        .map(|folder| folder.as_os_str().encode_wide().chain([0]).collect());
    let mut info = SHELLEXECUTEINFOW {
        cbSize: u32::try_from(size_of::<SHELLEXECUTEINFOW>()).unwrap_or(u32::MAX),
        fMask: SEE_MASK_CLASSKEY | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("open"),
        lpFile: PCWSTR(file.as_ptr()),
        lpDirectory: directory
            .as_ref()
            .map_or(PCWSTR::null(), |directory| PCWSTR(directory.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        hkeyClass: class.0,
        ..Default::default()
    };
    // SAFETY: `info` is a whole `SHELLEXECUTEINFOW` with its size set; its strings are
    // NUL-terminated and outlive the call (`file`, `directory`, two literals), and its class key
    // stays open until `class` drops after the call; no item ID list is passed and no process
    // handle asked.
    let done = unsafe { ShellExecuteExW(&raw mut info) };
    drop(class);
    done.map_err(io::Error::other)
}
