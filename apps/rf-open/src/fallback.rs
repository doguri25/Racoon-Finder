//! The fallback: the system's file manager opens the place, once, and never comes back to the
//! launcher (PRD WINX-03: whatever fails, the folder opens).
//!
//! - **Windows:** `ShellExecuteExW` with the class key of `HKLM\Software\Classes\Folder`, so that
//!   the user's overrides under HKCU (the launcher's own registration among them) are not read:
//!   File Explorer opens the place. Before that call the launcher sets `RF_OPEN_FALLBACK=1` in its
//!   own environment, which every child inherits: should the shell route the place back to a
//!   launcher all the same, that launcher sees it and goes straight to `explorer.exe <place>`.
//!   This launcher does that too when the shell's call fails. With no place, `explorer.exe` starts
//!   with no argument, at File Explorer's own start.
//! - **macOS:** `open -a Finder <place>`.
//! - **Linux:** `xdg-open <place>`.
//!
//! On macOS and Linux, with no place, the home folder opens. The launcher waits for none of them.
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
        if !again {
            crate::win32::mark_fallback(ENV);
            if let Some(place) = place
                && crate::win32::open_folder(place).is_ok()
            {
                return Ok(());
            }
        }
        start(Command::new(crate::win32::explorer()).args(place))
    }
    #[cfg(not(windows))]
    {
        let _ = again;
        let home = std::env::home_dir().unwrap_or_else(|| "/".into());
        let place = place.unwrap_or(home.as_os_str());
        #[cfg(target_os = "macos")]
        let (program, options): (&str, &[&str]) = ("open", &["-a", "Finder"]);
        #[cfg(not(target_os = "macos"))]
        let (program, options): (&str, &[&str]) = ("xdg-open", &[]);
        start(Command::new(program).args(options).arg(place))
    }
}

/// Starts `command` with the fallback's mark, its standard handles closed, and does not wait for
/// it: the file manager it hands the place to may run on, and must not hold up the launcher or
/// whatever reads the launcher's output.
fn start(command: &mut Command) -> io::Result<()> {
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
