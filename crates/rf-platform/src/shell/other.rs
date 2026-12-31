//! Systems other than Windows and macOS (Linux, for development): a terminal starts in the
//! folder, as `$TERMINAL` or `x-terminal-emulator`; nothing else is supported (no menu of the
//! system's own, no sharing).

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::{App, Launch, OpenWith, Owner, SystemMenuChoice, WindowPoint, find_program};

pub const OPEN_WITH: OpenWith = OpenWith::Unsupported;
pub const RUNS_AS_ADMIN: bool = false;
pub const SYSTEM_FILES: bool = false;
pub const SYSTEM_MENU: bool = false;
pub const SHARES: bool = false;

fn unsupported(what: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!("{what} is not supported on this system"),
    )
}

/// Starts the first program of `launches` that is on `PATH` (or at its absolute path) and
/// starts, in its folder, without waiting for it: a terminal lives as long as its window. A
/// thread waits for it, so that it leaves no zombie behind. One that is there but does not
/// start (not executable) gives way to the next. `Unsupported` when none is there, and the last
/// failure when none starts. There is no window to own anything here.
pub fn start_terminal(launches: &[Launch], _owner: Owner) -> io::Result<()> {
    start_first(launches, &path_dirs())
}

/// The folders of `PATH`.
fn path_dirs() -> Vec<PathBuf> {
    std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default()
}

pub fn open_file(path: &Path, folder: &Path) -> io::Result<()> {
    open_with(path, folder, &path_dirs())
}

/// [`open_file`] with the folders of `PATH` given: `xdg-open` has the desktop open the file, and the
/// app inherits its folder.
fn open_with(path: &Path, folder: &Path, dirs: &[PathBuf]) -> io::Result<()> {
    // Nobody waits for what it says of a file that is gone. Any other trouble is its own to tell.
    if let Err(error) = std::fs::metadata(path)
        && error.kind() == io::ErrorKind::NotFound
    {
        return Err(error);
    }
    let opener = Launch {
        program: OsString::from("xdg-open"),
        args: vec![path.as_os_str().to_owned()],
        cwd: Some(folder.to_path_buf()),
    };
    start_first(&[opener], dirs)
}

/// [`start_terminal`] with the folders of `PATH` given.
fn start_first(launches: &[Launch], dirs: &[PathBuf]) -> io::Result<()> {
    let mut failed = None;
    for launch in launches {
        let Some(program) = find_program(&launch.program, dirs.iter().cloned(), Path::is_file)
        else {
            continue;
        };
        let mut command = Command::new(program);
        command
            .args(&launch.args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(cwd) = &launch.cwd {
            command.current_dir(cwd);
        }
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                failed = Some(error);
                continue;
            }
        };
        std::thread::Builder::new()
            .name("rf-platform-started".into())
            .spawn(move || {
                let _ = child.wait();
            })?;
        return Ok(());
    }
    Err(failed
        .unwrap_or_else(|| io::Error::new(io::ErrorKind::Unsupported, "no such program was found")))
}

pub fn show_properties(_path: &Path, _owner: Owner) -> io::Result<()> {
    Err(unsupported("the system's properties window"))
}

pub fn open_with_dialog(_path: &Path, _owner: Owner) -> io::Result<()> {
    Err(unsupported("choosing the app that opens a file"))
}

pub fn apps_for(_path: &Path) -> io::Result<Vec<App>> {
    Err(unsupported("listing the apps that open a file"))
}

pub fn open_with_app(_path: &Path, _app: &Path) -> io::Result<()> {
    Err(unsupported("opening a file with another app"))
}

pub fn run_as_admin(_path: &Path, _owner: Owner) -> io::Result<()> {
    Err(unsupported("running a program as administrator"))
}

pub fn open_folder(_folder: &Path, _owner: Owner) -> io::Result<()> {
    Err(unsupported("the system's own file manager"))
}

pub fn system_menu(
    _owner: Owner,
    _folder: &Path,
    _names: &[OsString],
    _at: WindowPoint,
    _extended: bool,
) -> io::Result<SystemMenuChoice> {
    Err(unsupported("the system's own menu of items"))
}

pub fn open_privacy_settings() -> io::Result<()> {
    Err(unsupported("the settings of what an app may read"))
}

pub fn share(_owner: Owner, _paths: &[PathBuf], _at: WindowPoint) -> io::Result<()> {
    Err(unsupported("sharing items"))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::ffi::OsString;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use super::*;

    fn launch(program: &str, cwd: &Path) -> Launch {
        Launch {
            program: OsString::from(program),
            args: Vec::new(),
            cwd: Some(cwd.to_path_buf()),
        }
    }

    #[test]
    fn a_missing_terminal_is_passed_over_for_the_next() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let bin = [PathBuf::from("/usr/bin"), PathBuf::from("/bin")];
        // `true` stands in for a terminal: it starts in the folder and ends.
        let launches = [
            launch("rf-no-such-terminal", dir.path()),
            launch("true", dir.path()),
        ];
        start_first(&launches, &bin).expect("the second one starts");
        let none = [launch("rf-no-such-terminal", dir.path())];
        let error = start_first(&none, &bin).expect_err("no terminal");
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    }

    /// What opens a file runs in the folder given, and not in the app's own, where nobody may write.
    #[test]
    fn a_file_opens_in_the_folder_given() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let (bin, folder) = (dir.path().join("bin"), dir.path().join("작업"));
        for made in [&bin, &folder] {
            std::fs::create_dir(made).expect("a folder");
        }
        // The shell stands in for the opener, so that the file is a script.
        std::os::unix::fs::symlink("/bin/sh", bin.join("xdg-open")).expect("a link");
        let file = dir.path().join("make.txt");
        std::fs::write(&file, "echo done > made.txt").expect("a file");
        open_with(&file, &folder, std::slice::from_ref(&bin)).expect("it opens");
        let (made, since) = (folder.join("made.txt"), Instant::now());
        while std::fs::read_to_string(&made).map_or(true, |text| text != "done\n") {
            assert!(since.elapsed() < Duration::from_secs(60), "nothing there");
            std::thread::sleep(Duration::from_millis(20));
        }

        let gone = dir.path().join("없음.txt");
        let error = open_with(&gone, &folder, &[bin]).expect_err("no file");
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        let error = open_with(&file, &folder, &[]).expect_err("no opener");
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    }

    #[test]
    fn a_terminal_that_does_not_start_gives_way_to_the_next() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        // There, but not executable: `execve` refuses it, even to root.
        std::fs::write(dir.path().join("rf-broken-terminal"), "not a program").expect("a file");
        let dirs = [
            dir.path().to_path_buf(),
            PathBuf::from("/usr/bin"),
            PathBuf::from("/bin"),
        ];
        let launches = [
            launch("rf-broken-terminal", dir.path()),
            launch("true", dir.path()),
        ];
        start_first(&launches, &dirs).expect("the second one starts");
        // None starts: the failure of the one that was there.
        let broken = [launch("rf-broken-terminal", dir.path())];
        let error = start_first(&broken, &dirs).expect_err("it does not start");
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    }
}
