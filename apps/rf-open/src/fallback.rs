//! The fallback: the system's file manager opens the place, once, and never comes back to the
//! launcher (PRD WINX-03: whatever fails, the folder opens).
//!
//! - **Windows:** `ShellExecuteExW` with the class key of `HKLM\Software\Classes\Folder`, so that
//!   the user's overrides under HKCU (the launcher's own registration among them) are not read:
//!   File Explorer opens the place. Before that call the launcher sets `RF_OPEN_FALLBACK=1` in its
//!   own environment, which every child inherits: should the shell route the place back to a
//!   launcher all the same, that launcher sees it and goes straight to `explorer.exe "<place>"`.
//!   This launcher does that too when the shell's call fails. The place is always quoted there:
//!   `explorer.exe` reads its own command line, where `,` parts arguments (`D:\a,b`). With no
//!   place, `explorer.exe` starts with no argument, at File Explorer's own start.
//! - **macOS:** `open -a Finder <place>`.
//! - **Linux:** `xdg-open <place>`.
//!
//! On macOS and Linux, with no place, the home folder opens, and so it does for a name only the
//! Windows shell knows (This PC, the Recycle Bin, `::{…}`, `shell:…`), which is no path there.
//! The launcher waits for none of them.
//!
//! The file manager starts in a folder of the system's: the Windows folder (`%SystemRoot%`), or
//! the home folder on macOS and Linux, never the launcher's. The shell may start the launcher in
//! the very folder it opens, and a folder a process runs in stays in use for as long as the
//! process runs: on Windows it cannot be renamed or removed, nor its drive ejected. So the place
//! is made absolute before the fallback (`main`).
//!
//! **How far the mark reaches.** `RF_OPEN_FALLBACK=1` goes to every process the fallback starts
//! and to theirs. With File Explorer's "Launch folder windows in a separate process" on, the
//! `explorer.exe` the launcher starts is the folder's window itself, and lives on: every program
//! started from that window carries the mark too, and a launcher that one of them starts (a
//! folder it opens through the shell) goes straight to File Explorer without asking the app. That
//! is what the mark is for: nothing a fallback starts comes back to the launcher's app. A window
//! that the shell's own process opens (most of them) carries no mark.
//!
//! With `--fallback-to <file>` the launcher only writes its decision there, one line: `explorer`,
//! or `explorer <place>`. The line is added to the file, so two fallbacks would show as two lines.
//! Tests never open a file manager.

use std::ffi::OsStr;
use std::fs::OpenOptions;
use std::io::{self, Write as _};
use std::path::Path;
use std::process::{Command, Stdio};

use crate::args::EscapeKey;

/// The environment variable a fallback leaves for whatever it starts.
pub(crate) const ENV: &str = "RF_OPEN_FALLBACK";

/// Whether this launcher was started by a fallback (`RF_OPEN_FALLBACK` is set): it then sends
/// nothing to the app and goes straight to `explorer.exe`.
pub(crate) fn again() -> bool {
    std::env::var_os(ENV).is_some()
}

/// Whether `key` is held down now. On Windows, `GetAsyncKeyState`'s high bit; elsewhere no key
/// escapes.
pub(crate) fn escape_down(key: EscapeKey) -> bool {
    #[cfg(windows)]
    {
        crate::win32::escape_down(key)
    }
    #[cfg(not(windows))]
    {
        let _ = key;
        false
    }
}

/// The decision's line for `place`.
fn decision(place: Option<&OsStr>) -> String {
    match place {
        Some(place) => format!("explorer {}\n", place.to_string_lossy()),
        None => "explorer\n".to_owned(),
    }
}

/// Adds the decision for `place` to `file` (`--fallback-to`), in place of the fallback.
pub(crate) fn write_decision(file: &Path, place: Option<&OsStr>) -> io::Result<()> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)?
        .write_all(decision(place).as_bytes())
}

/// Opens `place` (nothing: the file manager's own start) in the system's file manager. `again`
/// is [`again`]: this launcher is itself a fallback's.
pub(crate) fn open(place: Option<&OsStr>, again: bool) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;

        if !again {
            crate::win32::mark_fallback(ENV);
            if let Some(place) = place
                && crate::win32::open_folder(place).is_ok()
            {
                return Ok(());
            }
        }
        let mut explorer = Command::new(crate::win32::explorer());
        if let Some(place) = place {
            // `Command::arg` quotes only an argument with a space or a tab in it.
            explorer.raw_arg(explorer_arg(place));
        }
        start(&mut explorer, crate::win32::windows_folder().as_deref())
    }
    #[cfg(not(windows))]
    {
        let _ = again;
        let home = std::env::home_dir().unwrap_or_else(|| "/".into());
        // A name only the Windows shell knows (This PC, the Recycle Bin, `shell:…`) is no path
        // here: the home folder opens in its place.
        let place = place
            .filter(|place| !crate::args::is_virtual(place))
            .unwrap_or(home.as_os_str());
        #[cfg(target_os = "macos")]
        let (program, options): (&str, &[&str]) = ("open", &["-a", "Finder"]);
        #[cfg(not(target_os = "macos"))]
        let (program, options): (&str, &[&str]) = ("xdg-open", &[]);
        start(
            Command::new(program).args(options).arg(place),
            Some(home.as_path()),
        )
    }
}

/// `place` quoted for `explorer.exe`'s own command line, where `,` parts arguments: always, with
/// or without a space in it. A Windows path holds no `"`, so the quotes need no escape.
#[cfg(any(windows, test))]
fn explorer_arg(place: &OsStr) -> std::ffi::OsString {
    let mut arg = std::ffi::OsString::from("\"");
    arg.push(place);
    arg.push("\"");
    arg
}

/// Starts `command` with the fallback's mark, its standard handles closed and `folder` (when it
/// is one) for the folder it runs in, and does not wait for it: the file manager it hands the
/// place to may run on, and must not hold up the launcher or whatever reads the launcher's
/// output.
fn start(command: &mut Command, folder: Option<&Path>) -> io::Result<()> {
    if let Some(folder) = folder.filter(|folder| folder.is_dir()) {
        command.current_dir(folder);
    }
    let child = command
        .env(ENV, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    drop(child);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `explorer.exe` reads its own command line, where `,` parts arguments: the place is always
    /// quoted, with or without a space in it. A Windows path holds no `"`.
    #[test]
    fn explorer_is_given_the_place_quoted() {
        for (place, arg) in [
            (r"D:\a,b", r#""D:\a,b""#),
            (r"D:\새 폴더", r#""D:\새 폴더""#),
            (r"C:\", r#""C:\""#),
            (r"\\server\share\a,b", r#""\\server\share\a,b""#),
            (
                "::{645FF040-5081-101B-9F08-00AA002F954E}",
                r#""::{645FF040-5081-101B-9F08-00AA002F954E}""#,
            ),
        ] {
            assert_eq!(explorer_arg(OsStr::new(place)), arg, "{place}");
        }
    }

    #[test]
    fn the_decision_is_one_line() {
        assert_eq!(decision(None), "explorer\n");
        assert_eq!(
            decision(Some(OsStr::new(r"D:\새 폴더"))),
            "explorer D:\\새 폴더\n"
        );
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("decision.txt");
        write_decision(&file, Some(OsStr::new("/a b"))).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "explorer /a b\n");
        // A second decision is a second line: the tests count them.
        write_decision(&file, None).unwrap();
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "explorer /a b\nexplorer\n"
        );
    }
}
