//! The system's own ways to open an item (PRD OPS-04, OPS-06's system window, OPS-11): the app
//! that opens a file chosen by the user, a program run as administrator, a terminal in a folder,
//! the system's properties window of an item, and a folder in the system's own file manager
//! (WINX-08).
//!
//! - **Windows:** 연결 프로그램 is the shell's dialog (`SHOpenWithDialog`, which opens the file
//!   with the app chosen, `OAIF_EXEC`, and leaves "always use this app" off: a change of the
//!   system's file associations goes through rf-ledger, PRD INST-02); a program runs as
//!   administrator by the shell's `runas` verb (`ShellExecuteExW`; the consent prompt is the
//!   system's), but for a batch file at a path that `cmd.exe` would read as a command
//!   ([`elevation`]); the terminal is Windows Terminal (`wt.exe -d .`), or else PowerShell
//!   (`powershell.exe -NoExit`), each started in the folder; the properties window is the
//!   shell's (`SHObjectProperties`); a folder opens in File Explorer through the machine's own
//!   class of folders, whatever stands in for it for this user
//!   ([`open_in_system_file_manager`]). Every call runs on a thread of its own that initializes
//!   COM, as the trash does, so the caller's apartment is left alone, and gives the shell the
//!   app's window ([`Owner`]), so that the dialogs and the consent prompt come in front of it.
//! - **macOS:** the apps that can open a file come from `NSWorkspace`
//!   (`URLsForApplicationsToOpenURL:`, the default one first), for the app to show in a menu of
//!   its own, and the one chosen opens it (`openURLs:withApplicationAtURL:…`); the terminal is
//!   Terminal (`open -a Terminal <folder>`); the properties window is Finder's 정보 가져오기, by
//!   a fixed `AppleScript` that gets the path as its argument (`osascript`); a folder opens in
//!   Finder (`open -a Finder <folder>`). No program runs as administrator there.
//! - **Elsewhere** (Linux, which is for development): the terminal is `$TERMINAL`, or else
//!   `x-terminal-emulator`, started in the folder; the rest is `io::ErrorKind::Unsupported`.
//!
//! No path is ever put into a command line that another parser reads again: a program gets the
//! folder as the folder it starts in (Windows Terminal reads `.` as that folder, and PowerShell
//! starts there), or as an argument of its own (`open`, `osascript`), which is an absolute path,
//! so it never starts with `-`. Windows Terminal reads `;` as the end of one of its commands even
//! between quotes, and PowerShell reads `$`, backticks and `;` in a `-Command`, which is why the
//! folder goes to neither. A program named by its name alone is looked for in the folders of
//! `PATH` that are absolute paths, never in the app's own current folder. The argument lists
//! are made by pure functions ([`terminal_launches`], [`info_window_launch`]), which the tests
//! check on every system with names that a shell would read otherwise.
//!
//! Every function here blocks: a dialog stays until the user closes it, and the system may take
//! its time to start a program or answer. Call them from a worker thread, never from the UI
//! thread; none of them needs the main thread. A choice the user cancels (the dialog of
//! 연결 프로그램, the consent prompt) is no failure: the call returns `Ok`.

use std::ffi::{OsStr, OsString, c_void};
use std::io;
use std::num::{NonZeroIsize, NonZeroUsize};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use rf_core::Os;

use crate::natural_cmp;

#[cfg(target_os = "macos")]
use self::macos as imp;
#[cfg(not(any(windows, target_os = "macos")))]
use self::other as imp;
#[cfg(windows)]
use self::windows as imp;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(any(windows, target_os = "macos")))]
mod other;
#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub(crate) use self::windows::{ComScope, enter_apartment, owner_window};

/// How the system lets the user choose the app that opens a file (연결 프로그램).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OpenWith {
    /// The system's own dialog, [`open_with_dialog`] (Windows).
    Dialog,
    /// A list of the apps that can open it, [`apps_for`], for the app to show; the one chosen
    /// opens it, [`open_with_app`] (macOS).
    Apps,
    /// Neither (Linux).
    Unsupported,
}

/// How this system lets the user choose the app that opens a file.
pub const OPEN_WITH: OpenWith = imp::OPEN_WITH;

/// Whether this system runs a program as administrator ([`run_as_admin`]): Windows alone.
pub const RUNS_AS_ADMIN: bool = imp::RUNS_AS_ADMIN;

/// Whether this system has a file manager of its own that opens a folder
/// ([`open_in_system_file_manager`]): File Explorer on Windows, Finder on macOS.
pub const SYSTEM_FILES: bool = imp::SYSTEM_FILES;

/// Whether this system has a menu of its own of items that the app shows ([`system_menu`]):
/// Windows alone, its shell's.
pub const SYSTEM_MENU: bool = imp::SYSTEM_MENU;

/// Whether this system shares items through a picker of its own ([`share`]): macOS alone.
pub const SHARES: bool = imp::SHARES;

/// What the user chose in the system's menu of items ([`system_menu`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SystemMenuChoice {
    /// Nothing: the menu closed without a command.
    Nothing,
    /// A command the system carried out itself (the shell's own, or an extension's).
    Done,
    /// A command the app does with its own ([`app_verb`]); the system was not asked to do it.
    App(AppVerb),
}

/// A command of the system's menu that the app does with its own commands, as File Explorer's
/// view does these itself: 이름 바꾸기, the trash or a deletion for good (through the app's job
/// engine, which undoes them), and the clipboard's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AppVerb {
    Rename,
    /// To the trash, or for good (`permanent`: chosen with Shift held, as File Explorer does).
    Delete {
        permanent: bool,
    },
    Cut,
    Copy,
    Paste,
}

/// The app's own command for a command of the system's menu whose verb (the shell's canonical
/// name of it, `GetCommandString(GCS_VERBW)`) is `verb`, chosen with Shift held or not
/// (`shift`), whatever the case of its letters: `rename`, `delete` (for good with Shift), `cut`,
/// `copy`, `paste`. `None` for every other verb (`properties`, `open`, `link`, an extension's),
/// which the system does.
pub fn app_verb(verb: &str, shift: bool) -> Option<AppVerb> {
    [
        ("rename", AppVerb::Rename),
        ("delete", AppVerb::Delete { permanent: shift }),
        ("cut", AppVerb::Cut),
        ("copy", AppVerb::Copy),
        ("paste", AppVerb::Paste),
    ]
    .into_iter()
    .find_map(|(name, app)| verb.eq_ignore_ascii_case(name).then_some(app))
}

/// An app that can open a file, as [`apps_for`] finds it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct App {
    /// Its name as the system shows it (`미리보기`, `TextEdit`).
    pub name: String,
    /// Where it is: the path of its bundle.
    pub path: PathBuf,
    /// The system opens the file with it by default.
    pub default: bool,
}

/// A program to start: its name or path, its arguments each as one entry, and the folder it
/// starts in (`None`: wherever).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Launch {
    pub program: OsString,
    pub args: Vec<OsString>,
    pub cwd: Option<PathBuf>,
}

/// The app's window: on Windows its `HWND`, so that a dialog of the system, and the consent
/// prompt of a program run as administrator, come in front of it, and the window's drop target
/// is registered on it ([`crate::dnd::register_drop_target`]); on macOS the `NSView` of its
/// content, which the drop target covers. [`Owner::NONE`] for none. Made from the live window
/// ([`Owner::of`]).
///
/// It holds the handle as a number, so that it can go to the worker thread of a dialog, and does
/// not keep the window alive: it is for use while the window lives, and only the thread of the
/// window may use the view it names.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Owner(Option<Handle>);

/// The handle an [`Owner`] holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Handle {
    Hwnd(NonZeroIsize),
    /// The address of an `NSView`, its provenance exposed (`Owner::view`, macOS).
    #[cfg_attr(
        not(target_os = "macos"),
        allow(dead_code, reason = "made by macOS code alone")
    )]
    View(NonZeroUsize),
}

impl Owner {
    /// No window: a dialog stands on its own.
    pub const NONE: Owner = Owner(None);

    /// The window whose Windows handle (`HWND`) is `hwnd`.
    pub fn hwnd(hwnd: NonZeroIsize) -> Owner {
        Owner(Some(Handle::Hwnd(hwnd)))
    }

    /// The window `window`, by the handle its system gives it (raw-window-handle's, borrowed
    /// from the live window): its `HWND` on Windows, the `NSView` of its content on macOS;
    /// [`Owner::NONE`] for a window without one of those (another system, a window not made
    /// yet). As every owner, it is for use while the window lives.
    pub fn of(window: &impl HasWindowHandle) -> Owner {
        let Ok(handle) = window.window_handle() else {
            return Owner::NONE;
        };
        match handle.as_raw() {
            RawWindowHandle::Win32(win32) => Owner::hwnd(win32.hwnd),
            #[cfg(target_os = "macos")]
            RawWindowHandle::AppKit(_) => imp::view_owner(handle),
            _ => Owner::NONE,
        }
    }

    /// The Windows handle of the window, if it has one.
    pub fn raw(self) -> Option<NonZeroIsize> {
        match self.0 {
            Some(Handle::Hwnd(hwnd)) => Some(hwnd),
            Some(Handle::View(_)) | None => None,
        }
    }

    /// The macOS `NSView` of the window's content, if it has one. Only the main thread may use
    /// it, while the window lives.
    pub fn ns_view(self) -> Option<NonNull<c_void>> {
        match self.0 {
            Some(Handle::View(address)) => Some(NonNull::with_exposed_provenance(address)),
            Some(Handle::Hwnd(_)) | None => None,
        }
    }
}

/// A place in the app's window, in logical pixels from the top left corner of its content (as
/// Slint lays it out). It is all the app and this crate tell each other of a place on the
/// window: screen coordinates, physical pixels and macOS's upward y are this crate's to turn
/// into it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WindowPoint {
    pub x: f32,
    pub y: f32,
}

/// The extensions of the files Windows runs as administrator, as File Explorer offers it on
/// them: programs (`exe`, `com`), batch files (`bat`, `cmd`) and management consoles (`msc`).
/// An installer (`msi`) asks for the rights it needs itself, so File Explorer has no "run as
/// administrator" on it.
pub const RUNNABLE: [&str; 5] = ["exe", "com", "bat", "cmd", "msc"];

/// The extensions of the batch files among [`RUNNABLE`]: the system runs them as administrator
/// through `cmd.exe /C "%1" %*`, which reads the path again.
pub const BATCH: [&str; 2] = ["bat", "cmd"];

/// The characters `cmd.exe` gives a meaning in a command line, quotes or not: it expands
/// `%VAR%` and `!VAR!`, and it drops the quotes around a path with `&`, `(`, `)`, `@`, `^` and
/// the separators `;`, `,`, `=` in it (`cmd /?`), which then run what follows them, elevated.
/// Windows names cannot hold `<`, `>`, `|` or `"`, which are here all the same.
pub const BATCH_UNSAFE: [char; 14] = [
    '%', '!', '^', '&', '(', ')', '@', ';', ',', '=', '<', '>', '|', '"',
];

/// Whether, and why not, Windows may run a file as administrator.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Elevation {
    /// One of [`RUNNABLE`], at a path the system takes as it is.
    Runs,
    /// A batch file ([`BATCH`]) at a path that `cmd.exe` would read as more than its path: it
    /// holds one of [`BATCH_UNSAFE`], or a white space other than a plain space.
    UnsafeBatch,
    /// Not one of [`RUNNABLE`].
    NotAProgram,
}

/// Whether Windows may run the file at `path` as administrator. Only the path is looked at: the
/// extension, and for a batch file the whole path, folders too, which `cmd.exe` reads again.
/// Programs and consoles start without such a reading (`CreateProcess`, `mmc`).
pub fn elevation(path: &Path) -> Elevation {
    let is = |list: &[&str], extension: &str| {
        list.iter()
            .any(|known| known.eq_ignore_ascii_case(extension))
    };
    let Some(extension) = path.extension().and_then(OsStr::to_str) else {
        return Elevation::NotAProgram;
    };
    if !is(&RUNNABLE, extension) {
        return Elevation::NotAProgram;
    }
    let unsafe_char =
        |c: char| BATCH_UNSAFE.contains(&c) || (c.is_whitespace() && c != ' ') || c.is_control();
    if is(&BATCH, extension) && path.to_string_lossy().chars().any(unsafe_char) {
        return Elevation::UnsafeBatch;
    }
    Elevation::Runs
}

/// Whether `path` names a file that Windows runs as administrator ([`elevation`]).
pub fn can_run_as_admin(path: &Path) -> bool {
    elevation(path) == Elevation::Runs
}

/// The programs that open a terminal in `folder` on `os`, the first one that the system has
/// first: Windows Terminal and then PowerShell on Windows, Terminal on macOS, and elsewhere
/// `terminal` (the value of `$TERMINAL`, a program's name or absolute path, when it is one) and
/// then `x-terminal-emulator`. The folder is the folder each program starts in, or (macOS) the
/// argument of its own that `open` hands to Terminal; it is in no other argument.
/// `io::ErrorKind::InvalidInput` for a folder that is not an absolute path of `os`, or that
/// holds a NUL.
pub fn terminal_launches(
    os: Os,
    folder: &Path,
    terminal: Option<&OsStr>,
) -> io::Result<Vec<Launch>> {
    check_path(os, folder)?;
    let here = |program: &str, args: &[&str]| Launch {
        program: OsString::from(program),
        args: args.iter().copied().map(OsString::from).collect(),
        cwd: Some(folder.to_path_buf()),
    };
    Ok(match os {
        // Windows Terminal reads `.` as the folder it starts in: the folder itself would be read
        // by its own parser, which splits at `;` even between quotes.
        Os::Windows => vec![
            here("wt.exe", &["-d", "."]),
            here("powershell.exe", &["-NoExit"]),
        ],
        Os::MacOs => vec![Launch {
            program: OsString::from("/usr/bin/open"),
            args: vec![
                OsString::from("-a"),
                OsString::from("Terminal"),
                folder.as_os_str().to_owned(),
            ],
            cwd: None,
        }],
        Os::Other => {
            let mut launches = Vec::new();
            if let Some(terminal) = terminal.filter(|terminal| !terminal.is_empty()) {
                launches.push(Launch {
                    program: terminal.to_owned(),
                    ..here("", &[])
                });
            }
            launches.push(here("x-terminal-emulator", &[]));
            launches
        }
    })
}

/// The lines of the `AppleScript` that opens Finder's 정보 가져오기 window of the item whose path is
/// its one argument. The path is never part of the script: `osascript` hands it to the script's
/// `run` handler as `item 1 of argv`.
///
/// Inside `tell application "Finder"` a name of Finder's dictionary means Finder's own term
/// (`target` is the folder of Finder's front window), so the script's own variable has a name
/// Finder does not have.
pub const INFO_WINDOW_SCRIPT: [&str; 7] = [
    "on run argv",
    "set theItem to (POSIX file (item 1 of argv)) as alias",
    "tell application \"Finder\"",
    "activate",
    "open information window of theItem",
    "end tell",
    "end run",
];

/// The program that opens Finder's 정보 가져오기 window of the item at `path` (macOS):
/// `osascript` with [`INFO_WINDOW_SCRIPT`], a line for each `-e`, and the path as the one
/// argument after them. `io::ErrorKind::InvalidInput` for a path that is not absolute, or that
/// holds a NUL.
pub fn info_window_launch(path: &Path) -> io::Result<Launch> {
    check_path(Os::MacOs, path)?;
    let mut args = Vec::with_capacity(INFO_WINDOW_SCRIPT.len() * 2 + 1);
    for line in INFO_WINDOW_SCRIPT {
        args.push(OsString::from("-e"));
        args.push(OsString::from(line));
    }
    args.push(path.as_os_str().to_owned());
    Ok(Launch {
        program: OsString::from("/usr/bin/osascript"),
        args,
        cwd: None,
    })
}

/// What a failure of `osascript` was, from what it wrote: the system refused to let the app
/// control Finder (`-1743`, `-1744`: 개인정보 보호 및 보안 ▸ 자동화), the item is gone (`-43`), or
/// anything else.
pub fn osascript_failure(stderr: &str) -> io::ErrorKind {
    if stderr.contains("(-1743)") || stderr.contains("(-1744)") {
        io::ErrorKind::PermissionDenied
    } else if stderr.contains("(-43)") {
        io::ErrorKind::NotFound
    } else {
        io::ErrorKind::Other
    }
}

/// What a failure of `open -a Terminal` (or Finder) was, from what it wrote: no app of that name
/// (`Unsupported`, as when no terminal program is there), a folder that is gone, or anything
/// else.
pub fn open_failure(stderr: &str) -> io::ErrorKind {
    if stderr.contains("Unable to find application") {
        io::ErrorKind::Unsupported
    } else if stderr.contains("does not exist") {
        io::ErrorKind::NotFound
    } else {
        io::ErrorKind::Other
    }
}

/// The apps of `found` (each with its name and path), as a menu shows them: the system's
/// default `default` first, marked, then the others by their names, each app once.
pub fn arrange_apps(found: Vec<(String, PathBuf)>, default: Option<(String, PathBuf)>) -> Vec<App> {
    let mut apps: Vec<App> = Vec::with_capacity(found.len() + 1);
    let default_path = default.as_ref().map(|(_, path)| path.clone());
    if let Some((name, path)) = default {
        apps.push(App {
            name,
            path,
            default: true,
        });
    }
    let mut others: Vec<(String, PathBuf)> = found
        .into_iter()
        .filter(|(_, path)| Some(path) != default_path.as_ref())
        .collect();
    others.sort_by(|(a, _), (b, _)| {
        natural_cmp(OsStr::new(&a.to_lowercase()), OsStr::new(&b.to_lowercase()))
            .then_with(|| a.cmp(b))
    });
    for (name, path) in others {
        if apps.iter().all(|app| app.path != path) {
            apps.push(App {
                name,
                path,
                default: false,
            });
        }
    }
    apps
}

/// The arguments `args` as one line of parameters for a Windows program that reads its own
/// command line (`ShellExecuteExW`'s `lpParameters`): joined with spaces. `None` when an
/// argument is empty or holds a space, a tab, a quote or a NUL: such an argument would need the
/// quoting of the program that reads it, which this module never relies on.
pub fn parameters(args: &[OsString]) -> Option<OsString> {
    let plain = |arg: &OsString| {
        !arg.is_empty()
            && !arg
                .as_encoded_bytes()
                .iter()
                .any(|byte| matches!(byte, b' ' | b'\t' | b'"' | b'\0'))
    };
    if !args.iter().all(plain) {
        return None;
    }
    Some(args.join(OsStr::new(" ")))
}

/// The first program named `name` in the folders `dirs` (the folders of `PATH`), as `exists`
/// says: `name` itself when it is an absolute path. A folder that is not an absolute path is
/// skipped (an empty entry of `PATH` would mean the current folder), and so is a name with a
/// folder in it that is not absolute: a program is never looked for in the current folder.
pub fn find_program(
    name: &OsStr,
    dirs: impl IntoIterator<Item = PathBuf>,
    exists: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let path = Path::new(name);
    if path.is_absolute() {
        return exists(path).then(|| path.to_path_buf());
    }
    // A bare name: one part, which is a normal name (not `.` or `..`).
    let mut parts = path.components();
    if !matches!(
        (parts.next(), parts.next()),
        (Some(std::path::Component::Normal(_)), None)
    ) {
        return None;
    }
    dirs.into_iter()
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|candidate| exists(candidate))
}

/// Opens a terminal in `folder` (OPS-11): the first program of [`terminal_launches`] that the
/// system has and starts. `NotADirectory` when `folder` is not a folder (`NotFound` when it is
/// gone), `Unsupported` when no terminal program is there, and the last failure when the ones
/// there would not start. A link to a folder is that folder.
pub fn open_terminal(folder: &Path, owner: Owner) -> io::Result<()> {
    if !std::fs::metadata(folder)?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "a terminal opens in a folder",
        ));
    }
    let terminal = std::env::var_os("TERMINAL");
    let launches = terminal_launches(Os::CURRENT, folder, terminal.as_deref())?;
    imp::start_terminal(&launches, owner)
}

/// The program that opens `folder` in Finder (macOS): `open`, with the folder as an argument of
/// its own. `io::ErrorKind::InvalidInput` for a folder that is not an absolute path, or that
/// holds a NUL.
pub fn finder_launch(folder: &Path) -> io::Result<Launch> {
    check_path(Os::MacOs, folder)?;
    Ok(Launch {
        program: OsString::from("/usr/bin/open"),
        args: vec![
            OsString::from("-a"),
            OsString::from("Finder"),
            folder.as_os_str().to_owned(),
        ],
        cwd: None,
    })
}

/// Opens `folder` in the system's own file manager (WINX-08), File Explorer or Finder, also
/// while the app stands in for File Explorer: it never comes back to the app. `NotADirectory`
/// when `folder` is not a folder (`NotFound` when it is gone), and `Unsupported` where
/// [`SYSTEM_FILES`] is off. A link to a folder is that folder.
pub fn open_in_system_file_manager(folder: &Path, owner: Owner) -> io::Result<()> {
    check_path(Os::CURRENT, folder)?;
    if !std::fs::metadata(folder)?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "the system's file manager opens a folder",
        ));
    }
    imp::open_folder(folder, owner)
}

/// The program that shows where the user lets apps read everything (macOS, 전체 디스크 접근 권한):
/// `open`, with the address of that page of System Settings. Newer systems may stop at the page
/// above it, 개인정보 보호 및 보안, so the app names the whole way too.
pub fn privacy_settings_launch() -> Launch {
    Launch {
        program: OsString::from("/usr/bin/open"),
        args: vec![OsString::from(
            "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles",
        )],
        cwd: None,
    }
}

/// Opens the system's settings where the user lets the app read the folders the system keeps from
/// it (MACX-05): macOS alone, `Unsupported` elsewhere.
pub fn open_privacy_settings() -> io::Result<()> {
    imp::open_privacy_settings()
}

/// Tells the system that the classes that open folders changed (WINX-01): on Windows
/// `SHChangeNotify(SHCNE_ASSOCCHANGED)`, after every change of the registration that puts the app
/// in File Explorer's place, so that the shell reads it again. Nothing elsewhere.
///
/// It waits until the shell has taken the notice (`SHCNF_FLUSH`), so that a process that ends
/// right after (`--winx`) does not end before: call it only off the UI thread, from a worker or a
/// process without windows, never from the thread of the event loop.
pub fn associations_changed() {
    #[cfg(windows)]
    imp::associations_changed();
}

/// Shows the system's properties window of the item at `path` (OPS-06): File Explorer's on
/// Windows (in front of `owner`), Finder's 정보 가져오기 on macOS. It returns once the window is
/// asked for; the window stays until the user closes it. `Unsupported` elsewhere.
pub fn show_properties(path: &Path, owner: Owner) -> io::Result<()> {
    check_path(Os::CURRENT, path)?;
    imp::show_properties(path, owner)
}

/// Shows the system's dialog to choose the app that opens the file at `path`, which opens it
/// with the one chosen (Windows), and returns once the dialog closes. The dialog belongs to
/// `owner`, which takes no input until it closes. `Unsupported` where [`OPEN_WITH`] is not
/// [`OpenWith::Dialog`].
pub fn open_with_dialog(path: &Path, owner: Owner) -> io::Result<()> {
    check_path(Os::CURRENT, path)?;
    imp::open_with_dialog(path, owner)
}

/// The apps that can open the file at `path`, the default one first ([`arrange_apps`]).
/// `Unsupported` where [`OPEN_WITH`] is not [`OpenWith::Apps`].
pub fn apps_for(path: &Path) -> io::Result<Vec<App>> {
    check_path(Os::CURRENT, path)?;
    imp::apps_for(path)
}

/// Opens the file at `path` with the app at `app` (one of [`apps_for`]), and returns once the
/// system says it did, or after a while if it does not say. `Unsupported` where
/// [`OPEN_WITH`] is not [`OpenWith::Apps`].
pub fn open_with_app(path: &Path, app: &Path) -> io::Result<()> {
    check_path(Os::CURRENT, path)?;
    check_path(Os::CURRENT, app)?;
    imp::open_with_app(path, app)
}

/// Opens the file at `path` with the app that the system picks for it, which starts in `folder`, and
/// returns once the system has taken it. `NotFound` when there is no such file. `Unsupported` where
/// this module has no way to do it, so that the caller needs another one: on macOS, which starts an
/// app in a folder of its own choice, and on Linux without `xdg-open`.
pub fn open_file(path: &Path, folder: &Path) -> io::Result<()> {
    check_path(Os::CURRENT, path)?;
    check_path(Os::CURRENT, folder)?;
    imp::open_file(path, folder)
}

/// Runs the program at `path` as administrator (Windows): the system asks the user for
/// consent first, in front of `owner`. `InvalidInput` for a file that is not one of
/// [`RUNNABLE`], or a batch file at a path `cmd.exe` would read again ([`elevation`]), and
/// `Unsupported` where [`RUNS_AS_ADMIN`] is false.
pub fn run_as_admin(path: &Path, owner: Owner) -> io::Result<()> {
    check_path(Os::CURRENT, path)?;
    match elevation(path) {
        Elevation::Runs => imp::run_as_admin(path, owner),
        Elevation::UnsafeBatch => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "cmd.exe would read this batch file's path as a command",
        )),
        Elevation::NotAProgram => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "only a program runs as administrator",
        )),
    }
}

/// Shows the system's own menu of the items `names` of the folder at `folder` (with no names,
/// the folder's own menu, as its part without items shows it) at the point `at` of the window
/// `owner`, with the commands the system keeps for Shift (`extended`), and carries out what the
/// user chooses there: the system's command, or none of it for one the app does itself
/// ([`SystemMenuChoice::App`], [`app_verb`]), whose items are the ones of the menu. It returns
/// once the menu has closed and the command is done.
///
/// Windows alone ([`SYSTEM_MENU`]): the shell's menu of the items (`IContextMenu`), its
/// submenus (보내기, 연결 프로그램) and its extensions' items filled as they open, which runs a
/// loop of the system's own on the calling thread while it shows. Call it on the window's
/// thread, with nothing borrowed that the window's drop target or the app's callbacks need,
/// never from inside one of them. A command's own failure is its handler's to tell (File
/// Explorer leaves it to it); a failure before the menu shows is an error. `InvalidInput` for a
/// folder that is not an absolute path, a name that is not one plain name, and an owner without
/// a window handle; `Unsupported` elsewhere.
pub fn system_menu(
    owner: Owner,
    folder: &Path,
    names: &[OsString],
    at: WindowPoint,
    extended: bool,
) -> io::Result<SystemMenuChoice> {
    check_path(Os::CURRENT, folder)?;
    if !names.iter().all(|name| plain_name(name)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "an item of a folder is named by one plain name",
        ));
    }
    imp::system_menu(owner, folder, names, at, extended)
}

/// Shows the system's picker of the ways to share the files and folders at `paths` (`AirDrop`,
/// 메일, 메시지…) at the point `at` of the window `owner`'s content, and returns: the picker
/// goes on by itself. macOS alone ([`SHARES`]): `NSSharingServicePicker` with the items' file
/// URLs, byte for byte as the clipboard writes them, by that point of the window's view. Call it
/// on the main thread (the window's). `InvalidInput` for no paths, a path that is not absolute
/// and an owner without a view; `Unsupported` elsewhere.
pub fn share(owner: Owner, paths: &[PathBuf], at: WindowPoint) -> io::Result<()> {
    if paths.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "nothing to share",
        ));
    }
    for path in paths {
        check_path(Os::CURRENT, path)?;
    }
    imp::share(owner, paths, at)
}

/// Whether `name` is one plain name of an item in a folder: not empty, no `.` or `..`, no
/// separator of a path and no NUL.
fn plain_name(name: &OsStr) -> bool {
    let mut parts = Path::new(name).components();
    matches!(
        (parts.next(), parts.next()),
        (Some(std::path::Component::Normal(part)), None) if part == name
    ) && !name.as_encoded_bytes().contains(&0)
}

/// The point `at` of the window's content as a macOS view `view_height` points high names it:
/// as it is in a view whose y grows downward (`flipped`, winit's), else from its bottom.
#[cfg_attr(
    not(target_os = "macos"),
    allow(dead_code, reason = "used by macOS code; tested on every OS")
)]
fn view_point(at: WindowPoint, view_height: f64, flipped: bool) -> (f64, f64) {
    let (x, y) = (f64::from(at.x), f64::from(at.y));
    if flipped {
        (x, y)
    } else {
        (x, view_height - y)
    }
}

/// `InvalidInput` unless `path` is an absolute path of `os` without a NUL.
fn check_path(os: Os, path: &Path) -> io::Result<()> {
    let bytes = path.as_os_str().as_encoded_bytes();
    let absolute = match os {
        // `C:\…` or `C:/…`, or a UNC path (`\\server\share`).
        Os::Windows => {
            bytes.starts_with(b"\\\\")
                || matches!(bytes, [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic())
        }
        Os::MacOs | Os::Other => bytes.starts_with(b"/"),
    };
    if !absolute || bytes.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "an absolute path without a NUL is needed",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Names a command line would read otherwise, each as the last folder of a path.
    const TRICKY: [&str; 12] = [
        "two words",
        "it's \"quoted\"",
        "a;b",
        "rock & roll",
        "100%PATH%",
        "$HOME and ${HOME}",
        "back`tick`",
        "-leading-dash",
        "--help",
        "보고서 폴더",
        "semi; wt new-tab cmd",
        "end\\",
    ];

    fn unix(name: &str) -> PathBuf {
        PathBuf::from(format!("/home/me/{name}"))
    }

    fn windows(name: &str) -> PathBuf {
        PathBuf::from(format!("C:\\Users\\me\\{name}"))
    }

    /// A path far longer than `MAX_PATH`.
    fn long(base: &str, separator: char) -> PathBuf {
        let mut path = String::from(base);
        for i in 0..40 {
            path.push(separator);
            path.push_str("긴 폴더 이름 ");
            path.push_str(&i.to_string());
        }
        PathBuf::from(path)
    }

    fn os(text: &str) -> OsString {
        OsString::from(text)
    }

    fn plain(args: &[&str]) -> Vec<OsString> {
        args.iter().copied().map(os).collect()
    }

    #[test]
    fn windows_starts_windows_terminal_then_powershell_in_the_folder() {
        let mut folders: Vec<PathBuf> = TRICKY.iter().map(|name| windows(name)).collect();
        folders.push(long("C:\\Users", '\\'));
        folders.push(PathBuf::from("\\\\server\\share\\a;b"));
        for folder in folders {
            let launches = terminal_launches(Os::Windows, &folder, None).expect("launches");
            assert_eq!(
                launches,
                [
                    Launch {
                        program: os("wt.exe"),
                        args: plain(&["-d", "."]),
                        cwd: Some(folder.clone()),
                    },
                    Launch {
                        program: os("powershell.exe"),
                        args: plain(&["-NoExit"]),
                        cwd: Some(folder.clone()),
                    },
                ],
                "{folder:?}"
            );
            // The folder is in no argument, so neither program's own reading can split it:
            // and the arguments need no quoting to make one line of parameters.
            for launch in &launches {
                assert!(parameters(&launch.args).is_some(), "{launch:?}");
            }
        }
    }

    #[test]
    fn windows_ignores_terminal_variable() {
        let folder = windows("x");
        let launches =
            terminal_launches(Os::Windows, &folder, Some(OsStr::new("evil.exe"))).expect("ok");
        assert_eq!(launches[0].program, "wt.exe");
        assert_eq!(launches.len(), 2);
    }

    #[test]
    fn macos_hands_the_folder_to_terminal_as_an_argument_of_its_own() {
        let mut folders: Vec<PathBuf> = TRICKY.iter().map(|name| unix(name)).collect();
        folders.push(long("/Users", '/'));
        for folder in folders {
            let launches = terminal_launches(Os::MacOs, &folder, None).expect("launches");
            let mut args = plain(&["-a", "Terminal"]);
            args.push(folder.clone().into_os_string());
            assert_eq!(
                launches,
                [Launch {
                    program: os("/usr/bin/open"),
                    args,
                    cwd: None,
                }],
                "{folder:?}"
            );
            // Absolute: it starts with `/`, never with `-`, so `open` takes no option from it.
            assert!(launches[0].args[2].as_encoded_bytes().starts_with(b"/"));
        }
    }

    #[test]
    fn finder_gets_the_folder_as_an_argument_of_its_own() {
        let folder = unix("a;b $HOME `x` -a 보고서");
        let launch = finder_launch(&folder).expect("a launch");
        assert_eq!(launch.program, os("/usr/bin/open"));
        assert_eq!(launch.args[..2], plain(&["-a", "Finder"]));
        assert_eq!(launch.args[2..], [folder.as_os_str().to_owned()]);
        assert_eq!(launch.cwd, None);
        for refused in [Path::new("보고서"), Path::new("/a\0b")] {
            assert_eq!(
                finder_launch(refused).expect_err("refused").kind(),
                io::ErrorKind::InvalidInput
            );
        }
    }

    #[test]
    fn the_settings_of_macos_open_by_their_address() {
        let launch = privacy_settings_launch();
        assert_eq!(launch.program, os("/usr/bin/open"));
        assert_eq!(launch.args.len(), 1);
        let address = launch.args[0].to_str().expect("text");
        assert!(
            address.starts_with("x-apple.systempreferences:"),
            "{address}"
        );
        assert!(address.ends_with("?Privacy_AllFiles"), "{address}");
        if cfg!(not(target_os = "macos")) {
            assert_eq!(
                open_privacy_settings().expect_err("refused").kind(),
                io::ErrorKind::Unsupported
            );
        }
    }

    #[test]
    fn linux_starts_the_terminal_variable_then_the_system_terminal_in_the_folder() {
        let mut folders: Vec<PathBuf> = TRICKY.iter().map(|name| unix(name)).collect();
        folders.push(long("/home", '/'));
        for folder in folders {
            let at = |program: &str| Launch {
                program: os(program),
                args: Vec::new(),
                cwd: Some(folder.clone()),
            };
            assert_eq!(
                terminal_launches(Os::Other, &folder, None).expect("launches"),
                [at("x-terminal-emulator")],
                "{folder:?}"
            );
            assert_eq!(
                terminal_launches(Os::Other, &folder, Some(OsStr::new("kitty"))).expect("ok"),
                [at("kitty"), at("x-terminal-emulator")]
            );
            // `$TERMINAL` is a program's name, not a command line: it is never split.
            assert_eq!(
                terminal_launches(Os::Other, &folder, Some(OsStr::new("foot -e sh"))).expect("ok"),
                [at("foot -e sh"), at("x-terminal-emulator")]
            );
            // An empty one is none.
            assert_eq!(
                terminal_launches(Os::Other, &folder, Some(OsStr::new(""))).expect("ok"),
                [at("x-terminal-emulator")]
            );
        }
    }

    #[test]
    fn a_folder_that_is_not_absolute_or_holds_a_nul_is_refused() {
        let refused = [
            (Os::Windows, "relative\\folder"),
            (Os::Windows, "\\no-drive"),
            (Os::Windows, "C:no-slash"),
            (Os::Windows, "-d"),
            (Os::Windows, "C:\\a\0b"),
            (Os::MacOs, "relative/folder"),
            (Os::MacOs, "-a"),
            (Os::MacOs, "/a\0b"),
            (Os::Other, "relative"),
            (Os::Other, ""),
            (Os::Other, "/a\0b"),
        ];
        for (os, folder) in refused {
            let error = terminal_launches(os, Path::new(folder), None).expect_err(folder);
            assert_eq!(
                error.kind(),
                io::ErrorKind::InvalidInput,
                "{os:?} {folder:?}"
            );
        }
        for (os, folder) in [
            (Os::Windows, "C:\\"),
            (Os::Windows, "d:/x"),
            (Os::Windows, "\\\\server\\share"),
            (Os::MacOs, "/"),
            (Os::Other, "/tmp"),
        ] {
            assert!(
                terminal_launches(os, Path::new(folder), None).is_ok(),
                "{folder}"
            );
        }
    }

    #[test]
    fn finder_gets_the_path_as_the_scripts_argument_never_in_its_text() {
        let mut paths: Vec<PathBuf> = TRICKY.iter().map(|name| unix(name)).collect();
        paths.push(long("/Users", '/'));
        // AppleScript would read these inside a string of the script.
        paths.push(unix("x\" & (do shell script \"touch /tmp/owned\") & \""));
        paths.push(unix("line\nbreak"));
        for path in paths {
            let launch = info_window_launch(&path).expect("launch");
            assert_eq!(launch.program, "/usr/bin/osascript");
            assert_eq!(launch.cwd, None);
            let mut wanted = Vec::new();
            for line in INFO_WINDOW_SCRIPT {
                wanted.push(os("-e"));
                wanted.push(os(line));
            }
            wanted.push(path.clone().into_os_string());
            assert_eq!(launch.args, wanted, "{path:?}");
        }
        // The script names no path of its own.
        assert!(INFO_WINDOW_SCRIPT.iter().all(|line| !line.contains('/')));
        for refused in ["relative", "-e", "/a\0b", ""] {
            let error = info_window_launch(Path::new(refused)).expect_err(refused);
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        }
    }

    #[test]
    fn osascript_errors_say_what_went_wrong() {
        let refused = "execution error: Not authorized to send Apple events to Finder. (-1743)";
        assert_eq!(osascript_failure(refused), io::ErrorKind::PermissionDenied);
        assert_eq!(
            osascript_failure("execution error: … (-1744)"),
            io::ErrorKind::PermissionDenied
        );
        let gone = "execution error: File /x wasn’t found. (-43)";
        assert_eq!(osascript_failure(gone), io::ErrorKind::NotFound);
        assert_eq!(osascript_failure("(-10000)"), io::ErrorKind::Other);
        assert_eq!(osascript_failure(""), io::ErrorKind::Other);
    }

    #[test]
    fn only_programs_run_as_administrator() {
        for name in [
            "setup.exe",
            "SETUP.EXE",
            "tool.Com",
            "run.bat",
            "run.CMD",
            "devmgmt.msc",
            "보고서 (최종).exe",
        ] {
            assert!(can_run_as_admin(Path::new(name)), "{name}");
        }
        for name in [
            "setup.msi",
            "readme.txt",
            "exe",
            ".exe",
            "folder",
            "archive.exe.zip",
            "",
        ] {
            assert!(!can_run_as_admin(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn batch_files_run_as_administrator_only_at_paths_cmd_takes_as_they_are() {
        // `cmd.exe /C "%1"` reads these as more than a path: `&` ends the command (`x&calc&.bat`
        // would start calc elevated), `%` and `!` expand, parentheses and the separators let it
        // drop the quotes.
        for path in [
            r"C:\R&D\build.bat",
            r"C:\설치 (최종).bat",
            r"C:\Program Files (x86)\x.bat",
            r"C:\%TEMP%.cmd",
            r"C:\a!b.cmd",
            r"C:\x&calc&.bat",
            r"C:\a^b.bat",
            r"C:\a@b.cmd",
            r"C:\a;b\x.bat",
            r"C:\a,b.bat",
            r"C:\a=b.BAT",
            "C:\\tab\there.cmd",
            "C:\\no\u{a0}break.bat",
        ] {
            let path = Path::new(path);
            assert_eq!(elevation(path), Elevation::UnsafeBatch, "{path:?}");
            assert!(!can_run_as_admin(path), "{path:?}");
        }
        for path in [
            r"C:\tools\build.bat",
            r"C:\내 도구\빌드.CMD",
            "/home/me/run.bat",
        ] {
            assert_eq!(elevation(Path::new(path)), Elevation::Runs, "{path}");
        }
        // A program or a console starts without such a reading: its path may hold them.
        for path in [
            r"C:\Program Files (x86)\App\setup.exe",
            r"C:\R&D\tool.com",
            r"C:\100%\devmgmt.msc",
        ] {
            assert_eq!(elevation(Path::new(path)), Elevation::Runs, "{path}");
        }
        assert_eq!(elevation(Path::new(r"C:\a&b.txt")), Elevation::NotAProgram);
    }

    #[test]
    fn the_script_names_no_variable_after_a_term_of_finder() {
        // Inside `tell application "Finder"` these are Finder's own: `target` is the folder of
        // its front window, and `open information window of target` would open that.
        const FINDER_TERMS: [&str; 6] = ["target", "item", "file", "folder", "window", "name"];
        let mut names = Vec::new();
        for line in INFO_WINDOW_SCRIPT {
            let words: Vec<&str> = line.split_whitespace().collect();
            match words.as_slice() {
                ["on", "run", parameter] => names.push(*parameter),
                ["set", name, "to", ..] => names.push(*name),
                _ => {}
            }
        }
        assert_eq!(names, ["argv", "theItem"]);
        for name in names {
            assert!(
                !FINDER_TERMS
                    .iter()
                    .any(|term| term.eq_ignore_ascii_case(name)),
                "{name} is a term of Finder"
            );
        }
        // The window opens for the item the path names, which comes from `argv` alone.
        assert!(INFO_WINDOW_SCRIPT.contains(&"open information window of theItem"));
        assert!(INFO_WINDOW_SCRIPT[1].contains("(item 1 of argv)"));
    }

    #[test]
    fn open_errors_say_what_went_wrong() {
        let missing = "Unable to find application named 'Terminal'";
        assert_eq!(open_failure(missing), io::ErrorKind::Unsupported);
        let gone = "The file /Users/me/x does not exist.";
        assert_eq!(open_failure(gone), io::ErrorKind::NotFound);
        assert_eq!(
            open_failure("LSOpenURLsWithRole() failed"),
            io::ErrorKind::Other
        );
        assert_eq!(open_failure(""), io::ErrorKind::Other);
    }

    #[test]
    fn the_default_app_comes_first_and_the_others_by_name() {
        let app = |name: &str| {
            (
                name.to_owned(),
                PathBuf::from(format!("/Applications/{name}.app")),
            )
        };
        let arranged = arrange_apps(
            vec![
                app("TextEdit"),
                app("BBEdit"),
                app("미리보기"),
                app("Xcode"),
                app("atom"),
                // The same app twice.
                app("BBEdit"),
            ],
            Some(app("Xcode")),
        );
        let names: Vec<(&str, bool)> = arranged
            .iter()
            .map(|app| (app.name.as_str(), app.default))
            .collect();
        assert_eq!(
            names,
            [
                ("Xcode", true),
                ("atom", false),
                ("BBEdit", false),
                ("TextEdit", false),
                ("미리보기", false),
            ]
        );
        // A default the list left out still comes first; no default, none is marked.
        let arranged = arrange_apps(vec![app("TextEdit")], Some(app("Pages")));
        assert_eq!(arranged[0].name, "Pages");
        assert!(arranged[0].default);
        assert_eq!(arranged.len(), 2);
        assert!(
            arrange_apps(vec![app("TextEdit")], None)
                .iter()
                .all(|app| !app.default)
        );
    }

    #[test]
    fn parameters_join_plain_arguments_only() {
        assert_eq!(parameters(&plain(&["-d", "."])), Some(os("-d .")));
        assert_eq!(parameters(&plain(&["-NoExit"])), Some(os("-NoExit")));
        assert_eq!(parameters(&[]), Some(os("")));
        for bad in ["two words", "tab\there", "\"quoted\"", "", "nul\0"] {
            assert_eq!(parameters(&plain(&["-d", bad])), None, "{bad:?}");
        }
    }

    #[test]
    fn programs_are_looked_for_in_absolute_folders_only() {
        // Folders that are absolute on the system the test runs on: on Windows a path needs a
        // drive or a UNC prefix for that, so `/usr/bin` would be relative there, and so is a
        // path from the root of the current drive (`\bin`).
        let (local_bin, bin, term) = if cfg!(windows) {
            (r"C:\Tools\bin", r"C:\Windows\System32", r"C:\Opt\term.exe")
        } else {
            ("/usr/local/bin", "/usr/bin", "/opt/term")
        };
        let dirs = || {
            let mut dirs = vec![PathBuf::new(), PathBuf::from("."), PathBuf::from("bin")];
            if cfg!(windows) {
                dirs.push(PathBuf::from(r"\bin"));
            }
            dirs.extend([PathBuf::from(local_bin), PathBuf::from(bin)]);
            dirs
        };
        let everywhere = |_: &Path| true;
        // The first absolute folder that has it.
        assert_eq!(
            find_program(OsStr::new("x-terminal-emulator"), dirs(), everywhere),
            Some(Path::new(local_bin).join("x-terminal-emulator"))
        );
        let only_bin = |path: &Path| path.starts_with(bin);
        assert_eq!(
            find_program(OsStr::new("kitty"), dirs(), only_bin),
            Some(Path::new(bin).join("kitty"))
        );
        assert_eq!(find_program(OsStr::new("kitty"), dirs(), |_| false), None);
        // An absolute path is itself, when it is there.
        assert_eq!(
            find_program(OsStr::new(term), dirs(), everywhere),
            Some(PathBuf::from(term))
        );
        assert_eq!(find_program(OsStr::new(term), dirs(), |_| false), None);
        // A relative path with a folder would be read in the current folder, and so would a
        // path from the current drive's root on Windows.
        assert_eq!(
            find_program(OsStr::new("bin/term"), dirs(), everywhere),
            None
        );
        assert_eq!(find_program(OsStr::new("./term"), dirs(), everywhere), None);
        if cfg!(windows) {
            assert_eq!(
                find_program(OsStr::new(r"\Opt\term.exe"), dirs(), everywhere),
                None
            );
        }
        assert_eq!(find_program(OsStr::new(""), dirs(), everywhere), None);
    }

    #[test]
    fn a_program_runs_as_administrator_only_where_the_system_does_it() {
        assert_eq!(RUNS_AS_ADMIN, cfg!(windows));
        let expected = if cfg!(windows) {
            OpenWith::Dialog
        } else if cfg!(target_os = "macos") {
            OpenWith::Apps
        } else {
            OpenWith::Unsupported
        };
        assert_eq!(OPEN_WITH, expected);
    }

    #[test]
    fn the_app_does_the_verbs_it_has_commands_for() {
        assert_eq!(app_verb("rename", false), Some(AppVerb::Rename));
        assert_eq!(
            app_verb("delete", false),
            Some(AppVerb::Delete { permanent: false })
        );
        // Shift deletes for good, as in File Explorer.
        assert_eq!(
            app_verb("delete", true),
            Some(AppVerb::Delete { permanent: true })
        );
        for shift in [false, true] {
            assert_eq!(app_verb("cut", shift), Some(AppVerb::Cut));
            assert_eq!(app_verb("copy", shift), Some(AppVerb::Copy));
            assert_eq!(app_verb("paste", shift), Some(AppVerb::Paste));
            assert_eq!(app_verb("rename", shift), Some(AppVerb::Rename));
        }
        // Whatever the case of the letters.
        assert_eq!(app_verb("Rename", false), Some(AppVerb::Rename));
        assert_eq!(
            app_verb("DELETE", true),
            Some(AppVerb::Delete { permanent: true })
        );
        assert_eq!(app_verb("CoPy", false), Some(AppVerb::Copy));
        // The rest is the system's.
        for verb in [
            "properties",
            "open",
            "link",
            "runas",
            "openas",
            "pastelink",
            "copyaspath",
            "7-zip.add",
            "",
            " delete",
            "delete ",
            "renamed",
            "cut2",
        ] {
            for shift in [false, true] {
                assert_eq!(app_verb(verb, shift), None, "{verb:?}");
            }
        }
    }

    #[test]
    fn the_system_s_menu_and_sharing_are_where_the_system_has_them() {
        assert_eq!(SYSTEM_MENU, cfg!(windows));
        assert_eq!(SHARES, cfg!(target_os = "macos"));
    }

    #[test]
    fn the_system_s_menu_takes_plain_names_in_an_absolute_folder() {
        let at = WindowPoint::default();
        let folder = std::env::temp_dir();
        let refused = |folder: &Path, names: &[&str]| {
            let names: Vec<OsString> = names.iter().map(OsString::from).collect();
            system_menu(Owner::NONE, folder, &names, at, false)
                .expect_err("refused")
                .kind()
        };
        for names in [
            &[""][..],
            &["."],
            &[".."],
            &["a/b"],
            &["ok", "a/b"],
            &["a\0b"],
        ] {
            assert_eq!(
                refused(&folder, names),
                io::ErrorKind::InvalidInput,
                "{names:?}"
            );
        }
        assert_eq!(
            refused(Path::new("relative"), &["a"]),
            io::ErrorKind::InvalidInput
        );
        assert!(plain_name(OsStr::new("보고서 (1).txt")));
        assert!(plain_name(OsStr::new("a;b & $HOME")));
        assert!(!plain_name(OsStr::new("a\0b")));
        if !SYSTEM_MENU {
            // Plain names: the system has no such menu.
            assert_eq!(refused(&folder, &["a.txt"]), io::ErrorKind::Unsupported);
            assert_eq!(refused(&folder, &[]), io::ErrorKind::Unsupported);
        }
    }

    #[test]
    fn sharing_takes_absolute_paths() {
        let at = WindowPoint::default();
        let error = share(Owner::NONE, &[], at).expect_err("nothing to share");
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        let error = share(Owner::NONE, &[PathBuf::from("relative")], at).expect_err("refused");
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        if !SHARES {
            let error = share(Owner::NONE, &[std::env::temp_dir()], at).expect_err("none");
            assert_eq!(error.kind(), io::ErrorKind::Unsupported);
        }
    }

    #[test]
    fn a_point_of_the_window_is_named_as_a_macos_view_names_it() {
        let at = |x, y| WindowPoint { x, y };
        // winit's view: y grows downward, as the window's content names it.
        assert_eq!(view_point(at(120.5, 40.0), 600.0, true), (120.5, 40.0));
        // A view whose y grows upward from its bottom.
        assert_eq!(view_point(at(120.5, 40.0), 600.0, false), (120.5, 560.0));
        assert_eq!(view_point(at(0.0, 0.0), 812.5, false), (0.0, 812.5));
        assert_eq!(view_point(at(10.0, 812.5), 812.5, false), (10.0, 0.0));
    }

    #[test]
    fn a_window_is_named_by_the_handle_of_its_system() {
        /// A window without a handle (not made yet).
        struct NotMade;

        impl HasWindowHandle for NotMade {
            fn window_handle(
                &self,
            ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError>
            {
                Err(raw_window_handle::HandleError::Unavailable)
            }
        }

        let hwnd = NonZeroIsize::new(0x1234).expect("not zero");
        let windows = Owner::hwnd(hwnd);
        assert_eq!(windows.raw(), Some(hwnd));
        assert_eq!(windows.ns_view(), None);
        assert_eq!(Owner::NONE.raw(), None);
        assert_eq!(Owner::NONE.ns_view(), None);
        assert_eq!(Owner::default(), Owner::NONE);
        // A window without a handle has no owner.
        assert_eq!(Owner::of(&NotMade), Owner::NONE);
    }
}
