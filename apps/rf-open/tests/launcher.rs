//! The launcher itself against a real pipe or socket: a test server (`rf_ipc::serve` on an
//! endpoint of its own) stands for the app, and the launcher writes its fallback's decision to a
//! file (`--fallback-to`) instead of opening a file manager. The app it would start does not
//! exist (`--app`), so no test starts the real one either.
//!
//! On Unix, the cases that run the launcher with no `--fallback-to` give it a `PATH` that holds
//! only a fake opener in the case's folder, which writes down how it was run, so no real file
//! manager can be reached there either.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use rf_ipc::{Endpoint, OpenRequest, OpenTarget, Reply, Request, Server, Source};
use tempfile::TempDir;

const LAUNCHER: &str = env!("CARGO_BIN_EXE_rf-open");

/// The longest a launcher may run before the test gives up on it: far beyond any wait given
/// here, so that a launcher that hangs fails the test instead of holding it.
const STUCK: Duration = Duration::from_secs(20);

/// One case: a folder of its own, an endpoint name of its own, and the decision file.
struct Case {
    dir: TempDir,
    name: String,
}

impl Case {
    fn new() -> Case {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        Case {
            dir: tempfile::tempdir().unwrap(),
            // Short: a macOS socket path holds 104 bytes, and the temp folder takes half.
            name: format!(
                "rfo-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ),
        }
    }

    fn decision_file(&self) -> PathBuf {
        self.dir.path().join("decision.txt")
    }

    /// A folder `name` in the case's folder.
    fn folder(&self, name: &str) -> PathBuf {
        let folder = self.dir.path().join(name);
        fs::create_dir(&folder).unwrap();
        folder
    }

    /// A server on the case's endpoint that hands each request to the receiver it returns and
    /// answers `answer`, after `hold` has its say.
    fn serve(
        &self,
        answer: Reply,
        hold: impl Fn() + Send + 'static,
    ) -> (Server, Receiver<Request>) {
        let (sent, received) = mpsc::channel();
        let server = rf_ipc::serve(&Endpoint::named(&self.name), move |request| {
            let _ = sent.send(request);
            hold();
            answer.clone()
        })
        .unwrap();
        (server, received)
    }

    /// Runs the launcher on the case's endpoint, with no escape key, a missing app and the
    /// decision file, `args` after them; waits for it to end.
    fn launch(&self, wait_ms: u32, args: &[OsString], fallback_env: bool) -> ExitStatus {
        self.launch_with(wait_ms, args, fallback_env, |_| {})
    }

    fn launch_with(
        &self,
        wait_ms: u32,
        args: &[OsString],
        fallback_env: bool,
        more: impl FnOnce(&mut Command),
    ) -> ExitStatus {
        let mut command = Command::new(LAUNCHER);
        command
            .args(["--escape", "none", "--wait-ms", &wait_ms.to_string()])
            .args(["--pipe", &self.name])
            .arg("--app")
            .arg(self.dir.path().join("no-app"))
            .arg("--fallback-to")
            .arg(self.decision_file())
            .args(args)
            .stdin(Stdio::null())
            .env_remove("RF_OPEN_FALLBACK");
        if fallback_env {
            command.env("RF_OPEN_FALLBACK", "1");
        }
        more(&mut command);
        finish(command, args)
    }

    /// The fallback's decisions so far, one per line; none when the launcher never fell back.
    fn decisions(&self) -> Vec<String> {
        match fs::read_to_string(self.decision_file()) {
            Ok(text) => text.lines().map(str::to_owned).collect(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => panic!("{error}"),
        }
    }
}

/// The fake of the system's opener: it writes the folder it runs in and its arguments, one per
/// line, then `end`, to the file `RFO_OPENED` names.
#[cfg(unix)]
const OPENER: &str = "#!/bin/sh\n\
    { pwd -P; for arg in \"$@\"; do printf '%s\\n' \"$arg\"; done; echo end; } >> \"$RFO_OPENED\"\n";

/// The opener's own arguments before the place: `open -a Finder <place>` on macOS, `xdg-open
/// <place>` elsewhere.
#[cfg(target_os = "macos")]
const OPENER_OPTIONS: &[&str] = &["-a", "Finder"];
#[cfg(all(unix, not(target_os = "macos")))]
const OPENER_OPTIONS: &[&str] = &[];

/// A launcher whose fallback is real, with a fake opener (`xdg-open`, and `open` for macOS) alone
/// on its `PATH`, so that no real file manager can be reached. Unix only: on Windows the fallback
/// is the shell's call and `explorer.exe` from the Windows folder, which no `PATH` stands in for.
#[cfg(unix)]
impl Case {
    fn opened_file(&self) -> PathBuf {
        self.dir.path().join("opened.txt")
    }

    /// The home folder the launcher is given.
    fn home(&self) -> PathBuf {
        let home = self.dir.path().join("home");
        fs::create_dir_all(&home).unwrap();
        home
    }

    /// Runs the launcher with no escape key and no `--fallback-to`, `args` after them, with the
    /// fake opener for its `PATH` and the case's home for its home; waits for it to end.
    fn launch_real(&self, args: &[OsString], more: impl FnOnce(&mut Command)) -> ExitStatus {
        use std::os::unix::fs::PermissionsExt as _;

        let bin = self.dir.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        for name in ["xdg-open", "open"] {
            let script = bin.join(name);
            fs::write(&script, OPENER).unwrap();
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut command = Command::new(LAUNCHER);
        command
            .args(["--escape", "none", "--wait-ms", "3000"])
            .args(args)
            .stdin(Stdio::null())
            .env_remove("RF_OPEN_FALLBACK")
            .env("PATH", &bin)
            .env("HOME", self.home())
            .env("RFO_OPENED", self.opened_file());
        more(&mut command);
        finish(command, args)
    }

    /// What the fake opener wrote, waited for up to `wait` and then cleared: the folder it ran
    /// in, then its arguments. `None` when it has not run.
    fn opened(&self, wait: Duration) -> Option<Vec<String>> {
        let until = Instant::now() + wait;
        loop {
            if let Ok(text) = fs::read_to_string(self.opened_file()) {
                let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
                if lines.last().is_some_and(|line| line == "end") {
                    fs::remove_file(self.opened_file()).unwrap();
                    lines.pop();
                    return Some(lines);
                }
            }
            if Instant::now() > until {
                return None;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// Runs `command`, the launcher with `args`, and waits for it to end: a launcher that runs past
/// [`STUCK`] is killed and fails the test.
fn finish(mut command: Command, args: &[OsString]) -> ExitStatus {
    let mut child = command.spawn().unwrap();
    let stuck = Instant::now() + STUCK;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if Instant::now() > stuck {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the launcher ran for more than {STUCK:?}: {args:?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn arg(path: &Path) -> OsString {
    path.as_os_str().to_owned()
}

fn open(target: OpenTarget, select: Vec<PathBuf>, source: Source) -> Request {
    Request::Open(OpenRequest {
        target,
        select,
        source,
    })
}

fn explorer_at(place: &Path) -> Vec<String> {
    vec![format!("explorer {}", place.display())]
}

#[test]
fn every_failure_ends_in_one_fallback() {
    a_running_app_takes_the_request_and_nothing_falls_back();
    no_app_and_no_app_to_start_falls_back_once();
    an_app_that_does_not_answer_in_time_falls_back_once();
    an_ending_app_falls_back_once();
    a_launcher_started_by_a_fallback_sends_nothing();
    #[cfg(unix)]
    a_path_that_cannot_be_sent_falls_back_once();
    #[cfg(unix)]
    a_launcher_on_a_test_pipe_opens_no_file_manager();
    #[cfg(unix)]
    a_real_fallback_runs_in_the_home_folder();
    #[cfg(unix)]
    a_real_fallback_opens_home_for_a_name_of_the_windows_shell();
}

/// (a) A server takes each request: no fallback.
fn a_running_app_takes_the_request_and_nothing_falls_back() {
    let case = Case::new();
    let folder = case.folder("새 폴더 a");
    let file = folder.join("보고서 한글.txt");
    fs::write(&file, "").unwrap();
    let (server, requests) = case.serve(Reply::Ok, || {});
    let sent = |args: &[OsString]| {
        let status = case.launch(3000, args, false);
        assert!(status.success(), "{args:?}: {status}");
        requests.try_recv().unwrap()
    };
    assert_eq!(
        sent(&[arg(&folder)]),
        open(OpenTarget::Path(folder.clone()), vec![], Source::Launcher)
    );
    assert_eq!(
        sent(&[arg(&file)]),
        open(
            OpenTarget::Path(folder.clone()),
            vec![file.clone()],
            Source::Launcher
        )
    );
    assert_eq!(
        sent(&["--place".into(), "trash".into()]),
        open(OpenTarget::Trash, vec![], Source::Launcher)
    );
    assert_eq!(
        sent(&["--wine".into()]),
        open(OpenTarget::Home, vec![], Source::WinE)
    );
    // A relative path is the launcher's current folder's.
    let status = case.launch_with(3000, &["새 폴더 a".into()], false, |command| {
        command.current_dir(case.dir.path());
    });
    assert!(status.success(), "{status}");
    let Request::Open(OpenRequest {
        target: OpenTarget::Path(relative),
        ..
    }) = requests.try_recv().unwrap()
    else {
        panic!("not a folder");
    };
    assert_eq!(
        relative.canonicalize().unwrap(),
        folder.canonicalize().unwrap()
    );
    // RF1 on the real command line: Windows reads `"<folder>\"` as `<folder>"`.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;

        let status = case.launch_with(3000, &[], false, |command| {
            command.raw_arg(format!("\"{}\\\"", folder.display()));
        });
        assert!(status.success(), "{status}");
        assert_eq!(
            requests.try_recv().unwrap(),
            open(
                OpenTarget::Path(PathBuf::from(format!("{}\\", folder.display()))),
                vec![],
                Source::Launcher
            )
        );
    }
    assert_eq!(case.decisions(), Vec::<String>::new());
    drop(server);
}

/// (b) No server, and the app to start is not there.
fn no_app_and_no_app_to_start_falls_back_once() {
    let case = Case::new();
    let folder = case.folder("b");
    let status = case.launch(3000, &[arg(&folder)], false);
    assert!(status.success(), "{status}");
    assert_eq!(case.decisions(), explorer_at(&folder));
}

/// (c) The server takes the request and holds it past the wait: the app hangs.
fn an_app_that_does_not_answer_in_time_falls_back_once() {
    let case = Case::new();
    let folder = case.folder("c");
    let (release, held) = mpsc::channel::<()>();
    // Declared before `release`, so dropped after it: a failed assert lets the handler go first,
    // and the server's drop does not wait for it.
    let (server, requests) = case.serve(Reply::Ok, move || {
        let _ = held.recv_timeout(STUCK);
    });
    let release = release;
    let status = case.launch(300, &[arg(&folder)], false);
    assert!(status.success(), "{status}");
    assert_eq!(case.decisions(), explorer_at(&folder));
    // The request did reach the server, which had not answered when the launcher gave up. The
    // launcher gives up after its wait whether or not the server's thread has come to the
    // handler yet, so the request is waited for, not taken as already there.
    assert!(matches!(requests.recv_timeout(STUCK), Ok(Request::Open(_))));
    let _ = release.send(());
    drop(server);
}

/// (d) The app is ending.
fn an_ending_app_falls_back_once() {
    let case = Case::new();
    let folder = case.folder("d");
    let (server, requests) = case.serve(Reply::Ending, || {});
    let status = case.launch(3000, &[arg(&folder)], false);
    assert!(status.success(), "{status}");
    assert_eq!(case.decisions(), explorer_at(&folder));
    assert!(matches!(requests.try_recv(), Ok(Request::Open(_))));
    drop(server);
}

/// (e) `RF_OPEN_FALLBACK=1`: a fallback started this launcher, which goes back to File Explorer
/// without a word to the app.
fn a_launcher_started_by_a_fallback_sends_nothing() {
    let case = Case::new();
    let folder = case.folder("e");
    let (server, requests) = case.serve(Reply::Ok, || {});
    let status = case.launch(3000, &[arg(&folder)], true);
    assert!(status.success(), "{status}");
    assert_eq!(case.decisions(), explorer_at(&folder));
    assert_eq!(requests.try_recv(), Err(TryRecvError::Empty));
    drop(server);
}

/// A path that is not Unicode cannot go on the line: nothing is sent, and it falls back.
#[cfg(unix)]
fn a_path_that_cannot_be_sent_falls_back_once() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;

    let case = Case::new();
    let mut odd = case.dir.path().as_os_str().to_owned();
    odd.push(OsStr::from_bytes(b"/\xff"));
    let (server, requests) = case.serve(Reply::Ok, || {});
    let status = case.launch(3000, &[odd.clone()], false);
    assert!(status.success(), "{status}");
    assert_eq!(case.decisions(), explorer_at(Path::new(&odd)));
    assert_eq!(requests.try_recv(), Err(TryRecvError::Empty));
    drop(server);
}

/// A launcher on a test's endpoint (`--pipe`) with no `--fallback-to` opens nothing where it
/// would fall back, and ends with an error: a test that forgets `--fallback-to` opens no real
/// file manager. Here the fake opener would show it.
#[cfg(unix)]
fn a_launcher_on_a_test_pipe_opens_no_file_manager() {
    let case = Case::new();
    let folder = case.folder("m");
    let no_app = case.dir.path().join("no-app");
    let line = [
        "--pipe".into(),
        case.name.clone().into(),
        "--app".into(),
        arg(&no_app),
        arg(&folder),
    ];
    // No app serves and none can start; then a launcher started by a fallback, which sends
    // nothing.
    for fallback_env in [false, true] {
        let status = case.launch_real(&line, |command| {
            if fallback_env {
                command.env("RF_OPEN_FALLBACK", "1");
            }
        });
        assert!(!status.success(), "{fallback_env}: {status}");
    }
    // A short wait: an opener spawned just before the launcher ended would have written by then.
    assert_eq!(case.opened(Duration::from_millis(500)), None);
}

/// A real fallback (here that of a launcher started by a fallback, which goes straight to it)
/// runs the system's opener in the home folder, not in the launcher's folder, which may be the
/// very folder it opens; a relative place is made the launcher's folder's first.
#[cfg(unix)]
fn a_real_fallback_runs_in_the_home_folder() {
    let case = Case::new();
    let folder = case.folder("새 폴더 r");
    // A missing app: should the mark be missed, the launcher starts no real app.
    let no_app = arg(&case.dir.path().join("no-app"));
    let status = case.launch_real(&["--app".into(), no_app, "새 폴더 r".into()], |command| {
        command
            .current_dir(case.dir.path())
            .env("RF_OPEN_FALLBACK", "1");
    });
    assert!(status.success(), "{status}");
    let opened = case.opened(STUCK).expect("the opener ran");
    let (ran_in, args) = opened.split_first().unwrap();
    assert_eq!(Path::new(ran_in), case.home().canonicalize().unwrap());
    let (place, options) = args.split_last().unwrap();
    assert_eq!(options, OPENER_OPTIONS);
    assert!(Path::new(place).is_absolute(), "{place}");
    assert_eq!(
        Path::new(place).canonicalize().unwrap(),
        folder.canonicalize().unwrap()
    );
}

/// On macOS and Linux, a place only the Windows shell knows (This PC, the Recycle Bin, any
/// `::{…}` or `shell:…`) is no path: the real fallback opens the home folder, not the name.
#[cfg(unix)]
fn a_real_fallback_opens_home_for_a_name_of_the_windows_shell() {
    let case = Case::new();
    let home = case.home();
    let no_app = arg(&case.dir.path().join("no-app"));
    for line in [
        vec!["--place".into(), "trash".into()],
        vec!["--place".into(), "this-pc".into()],
        vec!["::{20D04FE0-3AEA-1069-A2D8-08002B30309D}".into()],
        vec!["::{21EC2020-3AEA-1069-A2DD-08002B30309D}".into()],
        vec!["shell:Downloads".into()],
    ] {
        // A missing app, as above.
        let line = [vec!["--app".into(), no_app.clone()], line].concat();
        let status = case.launch_real(&line, |command| {
            command.env("RF_OPEN_FALLBACK", "1");
        });
        assert!(status.success(), "{line:?}: {status}");
        let opened = case.opened(STUCK).expect("the opener ran");
        let mut wanted = vec![home.canonicalize().unwrap().display().to_string()];
        wanted.extend(OPENER_OPTIONS.iter().map(|option| (*option).to_owned()));
        wanted.push(home.display().to_string());
        assert_eq!(opened, wanted, "{line:?}");
    }
}
