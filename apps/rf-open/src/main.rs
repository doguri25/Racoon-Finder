#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! `rf-open`, the launcher the shell runs to open a folder (PRD WINX-03, WINX-08). The Explorer
//! replacement registers it for folders, drives, This PC, the Recycle Bin and Win+E. It has no
//! window and says nothing, and it links only `rf-ipc` and `rf-core` beside the system's own
//! calls, so that it stays small and starts quickly.
//!
//! 1. It reads what the shell passed ([`args::plan`]). A virtual folder only File Explorer opens,
//!    a line it cannot read, the escape key held down, or a launcher started by a fallback goes
//!    to File Explorer.
//! 2. It sends the request to the app that runs, and waits for the answer `--wait-ms` (3 s) at
//!    most. `OK`: done.
//! 3. When no app serves, it starts the app beside it with the place on the app's command line,
//!    and asks it to `Show` until it answers, within the same wait. An answer: done.
//! 4. Anything else ends in one fallback ([`fallback`]): the app is ending, refuses, does not
//!    answer, cannot start, ends without answering or does not come up in time, or the place
//!    cannot be sent (a path that is not Unicode).
//!
//! Every path ends in exactly one delivered request or one fallback ([`run::run`]), as the
//! launcher sees it. Three known limits:
//! - **A very slow cold start opens the folder twice.** The wait runs out, File Explorer opens
//!   the folder, and the app, once it is up, opens it too: the place is on its command line. The
//!   launcher does not stop the app, which may be the start the user wanted.
//! - **An app that hangs past the wait and then resumes opens the folder too.** The request was
//!   already in the app's pipe or socket when the wait ran out (`TimedOut`), so File Explorer
//!   opens the folder, and the app, once it resumes, reads the request late and opens it as
//!   well. The launcher cannot take back a request it has sent. A reply lost after the app read
//!   the request (a broken connection, or `Refused` from a handler that failed) opens twice the
//!   same way.
//! - **An app run as administrator is out of reach** of a launcher that is not: rf-ipc cannot
//!   check that app's process and takes it for no server. The launcher then starts the app, whose
//!   second start cannot reach it either, and falls back: File Explorer opens the folder.

mod args;
mod fallback;
mod run;
#[cfg(windows)]
mod win32;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use rf_core::AppPaths;
use rf_core::identity::DISPLAY_NAME;
use rf_ipc::{Endpoint, OpenRequest, OpenTarget, Reply, Request, SendError};

use crate::args::{Options, Plan};
use crate::run::Outcome;

fn main() -> ExitCode {
    let raw: Vec<OsString> = std::env::args_os().skip(1).collect();
    let options = args::options(&raw);
    let again = fallback::again();
    let plan = args::plan(&raw, fallback::escape_down(options.escape), again, is_file);
    let place = match plan {
        Plan::Explorer(place) => place,
        Plan::Send(request) => {
            let request = absolute(request);
            // Without an endpoint (on Unix, a data folder whose socket path is too long) the
            // launcher could start the app but never learn whether it came up.
            if let Some(endpoint) = endpoint(&options) {
                #[cfg(windows)]
                win32::let_the_app_come_forward();
                let mut world = Live {
                    endpoint,
                    app: app(&options),
                    started: None,
                };
                match run::run(&request, options.wait, &mut world) {
                    Outcome::Delivered | Outcome::Started => return ExitCode::SUCCESS,
                    Outcome::Fallback => {}
                }
            }
            args::explorer_place(&request)
        }
    };
    // The file manager runs in a folder of the system's, not the launcher's.
    let place = place.map(absolute_place);
    let fell_back = match (&options.fallback_to, &options.pipe) {
        (Some(file), _) => fallback::write_decision(file, place.as_deref()).is_ok(),
        // A test's launcher (`--pipe`) never opens a real file manager, even when its line
        // lacks `--fallback-to`: it opens nothing and ends with an error.
        (None, Some(_)) => false,
        (None, None) => fallback::open(place.as_deref(), again).is_ok(),
    };
    if fell_back {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Whether `path` is something other than a folder, which the app selects in its folder. The
/// launcher's one look at the disk; a path it cannot look at is taken for a folder.
fn is_file(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|metadata| !metadata.is_dir())
}

/// `request` with its relative paths made absolute, from the launcher's current folder: the app
/// runs in a folder of its own. The shell passes absolute paths; a terminal may not.
fn absolute(mut request: OpenRequest) -> OpenRequest {
    if let OpenTarget::Path(path) = &mut request.target {
        *path = made_absolute(std::mem::take(path));
    }
    request.select = request.select.into_iter().map(made_absolute).collect();
    request
}

/// `path` made absolute from the launcher's current folder when it is relative.
fn made_absolute(path: PathBuf) -> PathBuf {
    if path.is_relative() {
        std::path::absolute(&path).unwrap_or(path)
    } else {
        path
    }
}

/// The fallback's `place` with a relative path made absolute, from the launcher's current
/// folder: the file manager runs in a folder of the system's ([`fallback::open`]). A name of the
/// shell's (This PC, the Recycle Bin, `shell:…`) stays as it is.
fn absolute_place(place: OsString) -> OsString {
    if args::is_virtual(&place) {
        place
    } else {
        made_absolute(place.into()).into_os_string()
    }
}

/// The endpoint the request goes to: the test's (`--pipe`), or the app's.
fn endpoint(options: &Options) -> Option<Endpoint> {
    match &options.pipe {
        Some(name) => Some(Endpoint::named(name)),
        None => Endpoint::for_app(&AppPaths::detect().ok()?),
    }
}

/// The app's executable: the app package's name (the display name in lower case, its spaces
/// `-`) with the system's suffix.
fn app_file_name() -> String {
    format!(
        "{}{}",
        DISPLAY_NAME.to_lowercase().replace(' ', "-"),
        std::env::consts::EXE_SUFFIX
    )
}

/// The app to start: the test's (`--app`), or the one beside the launcher.
fn app(options: &Options) -> Option<PathBuf> {
    options.app.clone().or_else(|| {
        let exe = std::env::current_exe().ok()?;
        Some(exe.parent()?.join(app_file_name()))
    })
}

/// The real world of [`run::run`].
struct Live {
    endpoint: Endpoint,
    app: Option<PathBuf>,
    /// The app the run started.
    started: Option<Child>,
}

impl run::World for Live {
    fn send(&mut self, request: &Request, wait: Duration) -> Result<Reply, SendError> {
        rf_ipc::send(&self.endpoint, request, wait)
    }

    fn start_app(&mut self, args: &[OsString]) -> bool {
        let Some(app) = &self.app else {
            return false;
        };
        let mut command = Command::new(app);
        // No standard handles of the launcher: the app may run for long, and must not keep
        // whatever reads the launcher's output waiting.
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // The app starts in its own folder, not the launcher's: the folder a process runs in
        // stays in use for as long as it runs (on Windows it cannot be removed or renamed), and
        // the shell may start the launcher in the very folder it opens.
        if let Some(folder) = app.parent().filter(|folder| !folder.as_os_str().is_empty()) {
            command.current_dir(folder);
        }
        match command.spawn() {
            Ok(child) => {
                self.started = Some(child);
                true
            }
            Err(_) => false,
        }
    }

    fn app_ended(&mut self) -> bool {
        self.started
            .as_mut()
            .is_some_and(|child| matches!(child.try_wait(), Ok(Some(_))))
    }

    fn now(&self) -> Instant {
        Instant::now()
    }

    fn pause(&mut self, time: Duration) {
        std::thread::sleep(time);
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use super::*;

    /// The launcher starts the app by its package's name, which it makes from the display name:
    /// that package is in the workspace, beside the launcher's.
    #[test]
    fn the_app_beside_the_launcher_is_the_app_package() {
        let name = app_file_name();
        let name = name
            .strip_suffix(std::env::consts::EXE_SUFFIX)
            .unwrap_or(&name);
        let launcher = Path::new(env!("CARGO_MANIFEST_DIR"));
        let manifest = launcher.parent().unwrap().join(name).join("Cargo.toml");
        let text = std::fs::read_to_string(&manifest)
            .unwrap_or_else(|error| panic!("{}: {error}", manifest.display()));
        assert!(
            text.lines()
                .any(|line| line == format!("name = \"{name}\"")),
            "{} names another package",
            manifest.display()
        );
        assert!(
            !text.contains("[[bin]]"),
            "the app's executable is not named after its package"
        );
    }

    #[test]
    fn relative_paths_are_made_absolute() {
        let request = absolute(OpenRequest {
            target: OpenTarget::Path(PathBuf::from("a b")),
            select: vec![PathBuf::from("a b").join("c")],
            source: rf_ipc::Source::Launcher,
        });
        let here = std::env::current_dir().unwrap();
        assert_eq!(request.target, OpenTarget::Path(here.join("a b")));
        assert_eq!(request.select, vec![here.join("a b").join("c")]);
        // An absolute path and a place stay as they are.
        let root = here.ancestors().last().unwrap().to_path_buf();
        for target in [OpenTarget::Path(root), OpenTarget::ThisPc, OpenTarget::Home] {
            let request = OpenRequest {
                target: target.clone(),
                select: Vec::new(),
                source: rf_ipc::Source::Launcher,
            };
            assert_eq!(absolute(request).target, target);
        }
        // So is the fallback's place; a name of the shell's stays as it is.
        assert_eq!(
            absolute_place("a b".into()),
            here.join("a b").into_os_string()
        );
        for place in [
            here.ancestors().last().unwrap().as_os_str(),
            OsStr::new(args::TRASH),
            OsStr::new("shell:Downloads"),
        ] {
            assert_eq!(absolute_place(place.to_owned()), place);
        }
    }
}
