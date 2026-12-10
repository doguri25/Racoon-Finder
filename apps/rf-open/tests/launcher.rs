//! The launcher itself against a real pipe or socket: a test server (`rf_ipc::serve` on an
//! endpoint of its own) stands for the app, and the launcher writes its fallback's decision to a
//! file (`--fallback-to`) instead of opening a file manager. The app it would start does not
//! exist (`--app`), so no test starts the real one either.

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

    /// The fallback's decisions so far, one per line; none when the launcher never fell back.
    fn decisions(&self) -> Vec<String> {
        match fs::read_to_string(self.decision_file()) {
            Ok(text) => text.lines().map(str::to_owned).collect(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => panic!("{error}"),
        }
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
