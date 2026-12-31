//! The `FFmpeg` of this computer, which converts songs and videos: where it is ([`find`]), and a run of
//! it that ends with the app ([`Run`]).
//!
//! The app brings none along. Many people have one, put there by a package manager or by hand.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};

use rf_core::Os;

use crate::shell::find_program;

/// The `FFmpeg` of this computer: the first in the folders of `PATH`, then the first in the usual places.
///
/// It looks at the disk each time, since one may be installed while the app runs.
pub fn find() -> Option<PathBuf> {
    find_in(Os::CURRENT, &|name| std::env::var_os(name), &is_program)
}

fn is_program(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    let runs = std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o111 != 0;
    #[cfg(not(unix))]
    let runs = true;
    meta.is_file() && runs
}

/// The `FFmpeg` of a computer with this system and these variables, as `exists` says.
fn find_in(
    os: Os,
    var: &dyn Fn(&str) -> Option<OsString>,
    exists: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let name = OsStr::new(if os == Os::Windows {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    });
    let path = var("PATH").unwrap_or_default();
    // A snap sees no hidden folder, and what is made goes into one first.
    let folders = std::env::split_paths(&path).filter(|it| it != Path::new("/snap/bin"));
    find_program(name, folders, exists).or_else(|| find_program(name, places(os, var), exists))
}

/// The folders where people have it who do not have it in `PATH`: an app that is started from the Dock
/// or from a menu often has a short one.
fn places(os: Os, var: &dyn Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let below = |name: &str, folder: &str| {
        let root = PathBuf::from(var(name)?);
        Some(root.join(folder))
    };
    match os {
        Os::Windows => [
            below("LOCALAPPDATA", r"Microsoft\WinGet\Links"),
            below("ProgramFiles", r"WinGet\Links"),
            below("SCOOP", "shims"),
            below("USERPROFILE", r"scoop\shims"),
            below("SCOOP_GLOBAL", "shims"),
            below("ProgramData", r"scoop\shims"),
            below("ChocolateyInstall", "bin"),
            below("ProgramData", r"chocolatey\bin"),
            Some(PathBuf::from(r"C:\ffmpeg\bin")),
        ]
        .into_iter()
        .flatten()
        .collect(),
        Os::MacOs => ["/opt/homebrew/bin", "/usr/local/bin"]
            .map(PathBuf::from)
            .to_vec(),
        Os::Other => Vec::new(),
    }
}

/// A program that was started, with all that it starts itself: package managers put a small one in the
/// place of another, which it starts. They end when this is dropped, and also when this program ends
/// without a word: what a cancelled task has started would work on for minutes.
#[derive(Debug)]
pub struct Run {
    child: Child,
    tie: imp::Tie,
}

impl Run {
    /// Starts `command`, without a window.
    pub fn start(command: &mut Command) -> io::Result<Run> {
        imp::prepare(command);
        let mut child = command.spawn()?;
        match imp::Tie::new(&child) {
            Ok(tie) => Ok(Run { child, tie }),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(error)
            }
        }
    }

    pub fn child(&mut self) -> &mut Child {
        &mut self.child
    }

    /// Waits until it ends by itself.
    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        self.child.wait()
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        // Once it is waited for, its number may be that of another.
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            self.tie.end_all(&self.child);
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[cfg(unix)]
mod imp {
    use std::io;
    use std::os::unix::process::CommandExt as _;
    use std::process::{Child, Command, Stdio};

    use rustix::process::{Pid, Signal, kill_process_group};

    pub(super) fn prepare(command: &mut Command) {
        // What it starts belongs to its group, which can be ended as one.
        command.process_group(0);
    }

    /// A shell that waits for the end of a pipe that only this program has open, and ends the group
    /// then. The systems have no better way in common.
    #[derive(Debug)]
    pub(super) struct Tie {
        pub(super) watch: Child,
    }

    impl Tie {
        pub(super) fn new(child: &Child) -> io::Result<Tie> {
            let watch = Command::new("/bin/sh")
                .args(["-c", "read -r gone; kill -s KILL -- \"-$0\""])
                .arg(child.id().to_string())
                .current_dir("/")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                // What a terminal says to this program is not said to it.
                .process_group(0)
                .spawn()?;
            Ok(Tie { watch })
        }

        #[expect(clippy::unused_self, reason = "Windows needs what it is tied with")]
        pub(super) fn end_all(&self, child: &Child) {
            let group = i32::try_from(child.id()).ok().and_then(Pid::from_raw);
            if let Some(group) = group {
                // They may have ended already.
                let _ = kill_process_group(group, Signal::KILL);
            }
        }
    }

    impl Drop for Tie {
        fn drop(&mut self) {
            // Before its pipe is closed, which `wait` does.
            let _ = self.watch.kill();
            let _ = self.watch.wait();
        }
    }
}

#[cfg(windows)]
mod imp {
    #![allow(unsafe_code, reason = "job object FFI")]

    use std::io;
    use std::os::windows::io::AsRawHandle as _;
    use std::os::windows::process::CommandExt as _;
    use std::process::{Child, Command};

    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject,
    };
    use windows::Win32::System::Threading::CREATE_NO_WINDOW;
    use windows::core::PCWSTR;

    use crate::win_util::to_io;

    pub(super) fn prepare(command: &mut Command) {
        command.creation_flags(CREATE_NO_WINDOW.0);
    }

    /// A job that the program is in, with all that it starts. The system ends them when nobody has the
    /// job open any more, which is only this program.
    #[derive(Debug)]
    pub(super) struct Tie(HANDLE);

    impl Tie {
        pub(super) fn new(child: &Child) -> io::Result<Tie> {
            // SAFETY: a job without a name and with the default security; it is closed only on drop.
            let tie =
                Tie(unsafe { CreateJobObjectW(None, PCWSTR::null()) }.map_err(|it| to_io(&it))?);
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let size = u32::try_from(size_of_val(&limits)).map_err(io::Error::other)?;
            // SAFETY: the job is open, and `limits` is of the kind and the size that are said.
            unsafe {
                SetInformationJobObject(
                    tie.0,
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size,
                )
            }
            .map_err(|it| to_io(&it))?;
            // SAFETY: both are open: `child` has its own handle for as long as it lives.
            unsafe { AssignProcessToJobObject(tie.0, HANDLE(child.as_raw_handle())) }
                .map_err(|it| to_io(&it))?;
            Ok(tie)
        }

        pub(super) fn end_all(&self, _child: &Child) {
            // SAFETY: the job is open. They may have ended already.
            let _ = unsafe { TerminateJobObject(self.0, 1) };
        }
    }

    impl Drop for Tie {
        fn drop(&mut self) {
            // SAFETY: it was opened for this alone, and is closed once.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use super::*;

    /// What is found on a computer with these variables and these files, and all places that were
    /// looked at.
    fn looked(os: Os, vars: &[(&str, &str)], there: &[PathBuf]) -> (Option<PathBuf>, Vec<PathBuf>) {
        let vars: HashMap<_, _> = vars.iter().copied().collect();
        let seen = RefCell::new(Vec::new());
        let found = find_in(os, &|name| vars.get(name).map(OsString::from), &|path| {
            seen.borrow_mut().push(path.to_path_buf());
            there.iter().any(|it| it == path)
        });
        (found, seen.into_inner())
    }

    /// An absolute folder of the system that runs the tests.
    fn folder(name: &str) -> PathBuf {
        let root = if cfg!(windows) { "C:\\" } else { "/" };
        Path::new(root).join(name)
    }

    #[test]
    fn path_comes_first_and_only_with_whole_folders() {
        let name = if cfg!(windows) {
            "ffmpeg.exe"
        } else {
            "ffmpeg"
        };
        let folders = [
            PathBuf::new(),
            ".".into(),
            "bin".into(),
            folder("one"),
            folder("two"),
        ];
        let path = std::env::join_paths(folders).expect("joined");
        let vars = [("PATH", path.to_str().expect("text"))];
        let there = [folder("two").join(name), folder("one").join("other")];
        let (found, seen) = looked(Os::CURRENT, &vars, &there);
        assert_eq!(found, Some(there[0].clone()));
        assert_eq!(seen, [folder("one").join(name), there[0].clone()]);
        assert_eq!(looked(Os::CURRENT, &vars, &[]).0, None);
        assert_eq!(looked(Os::CURRENT, &[], &[]).0, None);
    }

    #[cfg(unix)]
    #[test]
    fn one_that_a_snap_shuts_in_is_passed_by() {
        let there = ["/snap/bin/ffmpeg", "/usr/bin/ffmpeg"].map(PathBuf::from);
        let vars = [("PATH", "/snap/bin:/usr/bin")];
        assert_eq!(looked(Os::Other, &vars, &there).0, Some(there[1].clone()));
    }

    #[cfg(unix)]
    #[test]
    fn the_folders_of_homebrew_are_looked_at_on_macos() {
        let vars = [("HOME", "/Users/me")];
        let places = ["/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg"].map(PathBuf::from);
        assert_eq!(looked(Os::MacOs, &vars, &[]).1, places);
        for place in places {
            let there = std::slice::from_ref(&place);
            assert_eq!(looked(Os::MacOs, &vars, there).0.as_ref(), Some(&place));
        }
    }

    #[cfg(windows)]
    #[test]
    fn the_package_managers_of_windows_are_looked_at() {
        let vars = [
            ("LOCALAPPDATA", r"C:\Users\me\AppData\Local"),
            ("USERPROFILE", r"C:\Users\me"),
            ("ProgramData", r"C:\ProgramData"),
            ("ProgramFiles", r"C:\Program Files"),
        ];
        let places = [
            r"C:\Users\me\AppData\Local\Microsoft\WinGet\Links\ffmpeg.exe",
            r"C:\Program Files\WinGet\Links\ffmpeg.exe",
            r"C:\Users\me\scoop\shims\ffmpeg.exe",
            r"C:\ProgramData\scoop\shims\ffmpeg.exe",
            r"C:\ProgramData\chocolatey\bin\ffmpeg.exe",
            r"C:\ffmpeg\bin\ffmpeg.exe",
        ]
        .map(PathBuf::from);
        assert_eq!(looked(Os::Windows, &vars, &[]).1, places);
        // A variable that is not set gives no place below the current folder.
        let bare = [PathBuf::from(r"C:\ffmpeg\bin\ffmpeg.exe")];
        assert_eq!(looked(Os::Windows, &[], &[]).1, bare);
    }

    #[test]
    fn one_that_ends_by_itself_tells_how() {
        let mut command = if cfg!(windows) {
            let mut command = Command::new("cmd");
            command.args(["/c", "exit 7"]);
            command
        } else {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", "exit 7"]);
            command
        };
        let mut run = Run::start(&mut command).expect("started");
        assert_eq!(run.wait().expect("ended").code(), Some(7));
    }

    #[cfg(unix)]
    mod ends {
        use std::io::{BufRead as _, BufReader};
        use std::process::Stdio;
        use std::time::{Duration, Instant};

        use rustix::process::{Pid, test_kill_process};

        use super::*;

        /// A program that starts another one, as the small ones of package managers do, tells its
        /// number, and waits for it.
        fn wrapper() -> (Run, Pid) {
            let mut command = Command::new("/bin/sh");
            command
                .args(["-c", "sleep 60 & echo $!; wait"])
                .stdout(Stdio::piped());
            let mut run = Run::start(&mut command).expect("started");
            let out = run.child().stdout.take().expect("piped");
            let mut line = String::new();
            BufReader::new(out).read_line(&mut line).expect("read");
            let inner = Pid::from_raw(line.trim().parse().expect("a number"));
            (run, inner.expect("not zero"))
        }

        /// Whether the program ends soon. One that nobody waits for may stay as a name only.
        fn is_gone(pid: Pid) -> bool {
            let begun = Instant::now();
            while begun.elapsed() < Duration::from_secs(10) {
                let stat = std::fs::read_to_string(format!("/proc/{}/stat", pid.as_raw_nonzero()));
                let is_name_only = stat.is_ok_and(|it| it.contains(") Z "));
                if is_name_only || test_kill_process(pid).is_err() {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            false
        }

        #[test]
        fn what_it_started_ends_with_it() {
            let (run, inner) = wrapper();
            assert!(test_kill_process(inner).is_ok());
            drop(run);
            assert!(is_gone(inner));
        }

        #[test]
        fn it_ends_when_the_one_that_started_it_does() {
            let (mut run, inner) = wrapper();
            // As when this program is gone: its end of the pipe closes.
            drop(run.tie.watch.stdin.take());
            assert!(is_gone(inner));
        }
    }
}
