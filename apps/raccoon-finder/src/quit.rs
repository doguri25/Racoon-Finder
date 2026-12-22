//! `--quit` (WINX-04, INST-06): asks the app that runs to end and waits until it has, with no
//! window. The Windows installer runs it before it puts the app's files in place: a resident app
//! waits in the tray without a window, so the system's way to close an app for an install finds
//! nothing to close, or only hides its last window.
//!
//! The app is asked as `--cleanup` asks it ([`crate::cleanup::end_running`]): while jobs run it
//! asks its user first, so it may still run after [`QUIT_WAIT`]. Nothing else is touched: no
//! setting, no recorded change of the system, no data. The exit code says how it went, as
//! `--cleanup`'s does ([`Exit::Done`]: no app runs any more, or none did; [`Exit::Failed`];
//! [`Exit::Usage`]; [`Exit::StillRunning`]).

use std::ffi::OsString;
use std::io::Write;
use std::time::Duration;

use rf_core::AppPaths;
use rf_ui::instance::Quit;
use rf_ui::words;

use crate::cleanup::{Exit, QUIT_WAIT, end_running};
use crate::switch::say;

/// The option, which stands alone.
pub const OPTION: &str = "--quit";

/// `--quit` is followed by something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Usage;

/// Reads the arguments after the program's name: whether they are `--quit`.
pub fn parse(args: &[OsString]) -> Result<bool, Usage> {
    match args {
        [first] if first == OPTION => Ok(true),
        [first, ..] if first == OPTION => Err(Usage),
        _ => Ok(false),
    }
}

/// Ends the app that runs with the folders of this machine, saying a failure to `out`.
pub fn run(out: &mut dyn Write) -> Exit {
    match AppPaths::detect() {
        Ok(paths) => quit(&paths, QUIT_WAIT, out),
        Err(error) => {
            say(out, &words::no_app_folders(error.kind()));
            Exit::Failed
        }
    }
}

/// [`run`] for the app with the folders `paths`, waiting up to `wait` for its end.
pub fn quit(paths: &AppPaths, wait: Duration, out: &mut dyn Write) -> Exit {
    match end_running(paths, wait) {
        Ok(None | Some(Quit::Lock(_))) => Exit::Done,
        Ok(Some(Quit::Running)) => {
            say(out, words::cleanup_still_running());
            Exit::StillRunning
        }
        Err(error) => {
            say(out, &words::quit_failed(&error.to_string()));
            Exit::Failed
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::sync::mpsc;

    use rf_ui::instance::InstanceLock;
    use rf_ui::settings::{self, Settings};

    use super::*;
    use crate::switch::tests::{args, layout};

    #[test]
    fn quit_stands_alone_on_the_command_line() {
        assert_eq!(parse(&args(&[OPTION])), Ok(true));
        for other in [
            &[][..],
            &["--cleanup"],
            &["/tmp"],
            &["/tmp", OPTION],
            &["--", OPTION],
        ] {
            assert_eq!(parse(&args(other)), Ok(false), "{other:?}");
        }
        for odd in [&[OPTION, "now"][..], &[OPTION, OPTION], &[OPTION, ""]] {
            assert_eq!(parse(&args(odd)), Err(Usage), "{odd:?}");
        }
    }

    /// Every file under `dir` but the lock's and the request's, with what it holds.
    fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut found = BTreeMap::new();
        let mut folders = vec![dir.to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).expect("a listing") {
                let path = entry.expect("an entry").path();
                if path.is_dir() {
                    folders.push(path);
                } else if path.file_name().is_some_and(|name| name != "instance.lock") {
                    let holds = std::fs::read(&path).expect("read");
                    found.insert(path, holds);
                }
            }
        }
        found
    }

    /// An app with settings, a job journal and recorded changes, none of which `--quit` touches.
    fn used(root: &Path) -> AppPaths {
        let paths = layout(root, false);
        paths.ensure_dirs().expect("folders");
        let kept = Settings {
            resident: true,
            ..Settings::default()
        };
        kept.save(paths.config_dir()).expect("saved");
        assert!(paths.config_dir().join(settings::FILE_NAME).is_file());
        std::fs::write(paths.data_dir().join("journal"), b"journal").expect("a journal");
        std::fs::write(paths.data_dir().join("ledger.toml"), b"ledger").expect("a ledger");
        paths
    }

    #[test]
    fn the_app_that_runs_ends_and_nothing_else_changes() {
        let root = tempfile::tempdir().expect("a temp dir");
        let paths = used(root.path());
        let before = files(root.path());
        let running = InstanceLock::acquire(paths.data_dir()).expect("the app's lock");
        let (quit_asked, asked) = mpsc::channel::<()>();
        let watch = running
            .watch_requests(
                || {},
                move || {
                    let _ = quit_asked.send(());
                },
            )
            .expect("the look starts");
        // It ends a moment after it takes the request.
        let ending = std::thread::spawn(move || {
            asked
                .recv_timeout(Duration::from_secs(10))
                .expect("asked to quit");
            std::thread::sleep(Duration::from_millis(300));
            drop(watch);
            drop(running);
        });
        let mut out = Vec::new();
        assert_eq!(quit(&paths, Duration::from_secs(20), &mut out), Exit::Done);
        ending.join().expect("the app ended");
        assert_eq!(out, b"");
        assert_eq!(files(root.path()), before);
        // The next start of the app gets the lock.
        drop(InstanceLock::acquire(paths.data_dir()).expect("the lock is free"));
    }

    #[test]
    fn an_app_that_does_not_end_is_said_to_run() {
        let root = tempfile::tempdir().expect("a temp dir");
        let paths = used(root.path());
        let before = files(root.path());
        // It never takes the request.
        let running = InstanceLock::acquire(paths.data_dir()).expect("the app's lock");
        let mut out = Vec::new();
        assert_eq!(
            quit(&paths, Duration::from_millis(300), &mut out),
            Exit::StillRunning
        );
        assert_ne!(out, b"");
        assert_eq!(files(root.path()), before);
        drop(running);
    }

    #[test]
    fn where_no_app_runs_there_is_nothing_to_end() {
        let root = tempfile::tempdir().expect("a temp dir");
        // Never started: the app's folders are not made.
        let paths = layout(root.path(), false);
        let mut out = Vec::new();
        assert_eq!(quit(&paths, Duration::ZERO, &mut out), Exit::Done);
        assert!(!paths.data_dir().exists());
        let paths = used(root.path());
        assert_eq!(quit(&paths, Duration::ZERO, &mut out), Exit::Done);
        assert_eq!(out, b"");
    }
}
