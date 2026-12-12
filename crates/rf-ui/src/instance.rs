//! One app process at a time: the lock that keeps a second one from opening the same job
//! journal (carry-m1-03 "single-instance journal guard").
//!
//! The lock is a file, [`LOCK_FILE`], in the folder of the journal, held with the system's
//! file lock (`File::try_lock`) for as long as the [`InstanceLock`] lives. The system lets go
//! of it when the process ends, however it ends, so a crash never leaves the app locked out.
//!
//! A second start of the app asks the one that runs to show its window (it may be hidden
//! behind the tray icon, XFER-15) and ends quietly: it puts a request file, [`SHOW_REQUEST`],
//! beside the lock ([`ask_to_show`]); the running app looks for it every [`SHOW_POLL`] on a
//! thread of its own ([`InstanceLock::watch_requests`]), takes it away and shows its window.
//! When nothing takes the request within [`SHOW_WAIT`] (an app that hangs, an older one, or one
//! that is ending and takes no more requests, [`RequestStop`]), the second start takes it back
//! and goes on trying the lock for the wait it is given (the app's is [`crate::QUIT_WAIT`]):
//! an app that is ending lets it go once it has saved its settings and stopped its jobs. Only
//! then does it say that the app runs, as it did before ([`take_or_ask`]). A request left over
//! from an earlier run goes when the lock is taken.
//!
//! A second start with a place to open (WINX-05) hands it over instead
//! ([`take_or_hand_over`]): it sends the request to the app's server of requests (`rf_ipc`),
//! which the running app starts once it has the lock, and ends once the app has taken it. A
//! server not up yet (the app is starting) is tried again for [`SHOW_WAIT`]; an app that is
//! ending answers so ([`answer`]), and the second start waits for its lock, to open the place
//! itself. A request that cannot be handed over is never dropped without a word: the app that
//! runs shows its window and the second start says that it runs.
//!
//! The clean removal (`--cleanup`, INST-04) asks the same way for the app to end:
//! it puts [`QUIT_REQUEST`] beside the lock ([`ask_to_quit`]), the running app takes it and ends
//! as its close button would (with its question when jobs run), and the removal waits for the
//! lock to be free ([`take_after_quit`]).

use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rf_ipc::{EncodeError, OpenRequest, Reply, Request, SendError};

/// The name of the lock file in the journal's folder: the one the start of the app looks at
/// before it moves an earlier install's data (`rf_core::app_paths::instance_lock_held`).
pub const LOCK_FILE: &str = rf_core::app_paths::INSTANCE_LOCK_FILE;

/// The name of the file a second start of the app puts beside the lock to have the running one
/// show its window.
pub const SHOW_REQUEST: &str = "show.request";

/// The name of the file the clean removal puts beside the lock to have the running app end.
pub const QUIT_REQUEST: &str = "quit.request";

/// How often the running app looks for a request to show its window or to end.
pub const SHOW_POLL: Duration = Duration::from_millis(250);

/// How long a second start waits for the running app to take its request.
pub const SHOW_WAIT: Duration = Duration::from_secs(3);

/// The single-instance lock. Dropping it lets another process take it.
#[derive(Debug)]
pub struct InstanceLock {
    /// Held open: closing it ends the lock.
    _file: File,
    path: PathBuf,
}

/// Why [`InstanceLock::acquire`] did not get the lock.
#[derive(Debug, thiserror::Error)]
pub enum InstanceError {
    /// Another process (or another lock in this one) holds it.
    #[error("another instance holds {0}")]
    AlreadyRunning(PathBuf),
    /// The folder or the lock file could not be made or opened, or the system would not lock
    /// it.
    #[error("instance lock {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

impl InstanceLock {
    /// Takes the lock in the folder `dir`, which is made if it is missing. Never waits: a lock
    /// another process holds is [`InstanceError::AlreadyRunning`] at once.
    pub fn acquire(dir: &Path) -> Result<InstanceLock, InstanceError> {
        let path = dir.join(LOCK_FILE);
        let io = |source| InstanceError::Io {
            path: path.clone(),
            source,
        };
        std::fs::create_dir_all(dir).map_err(io)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(io)?;
        match file.try_lock() {
            Ok(()) => {
                // A request of a start that came while the last run was ending.
                let _ = std::fs::remove_file(dir.join(SHOW_REQUEST));
                let _ = std::fs::remove_file(dir.join(QUIT_REQUEST));
                Ok(InstanceLock { _file: file, path })
            }
            Err(TryLockError::WouldBlock) => Err(InstanceError::AlreadyRunning(path)),
            Err(TryLockError::Error(source)) => Err(io(source)),
        }
    }

    /// The lock file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Looks every [`SHOW_POLL`], on a thread of its own, for a second start's request to show
    /// the window ([`ask_to_show`]) and for the clean removal's request to end ([`ask_to_quit`]);
    /// takes each one away and calls `on_show` or `on_quit`. The look stops when the
    /// [`RequestWatch`] is dropped, and takes no request once its [`RequestStop`] has stopped
    /// it.
    pub fn watch_requests(
        &self,
        on_show: impl Fn() + Send + 'static,
        on_quit: impl Fn() + Send + 'static,
    ) -> std::io::Result<RequestWatch> {
        let dir = self
            .path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let (show, quit) = (dir.join(SHOW_REQUEST), dir.join(QUIT_REQUEST));
        let stop = RequestStop::new();
        let stopped = stop.clone();
        let thread = std::thread::Builder::new()
            .name("rf-ui-instance".to_owned())
            .spawn(move || {
                loop {
                    std::thread::sleep(SHOW_POLL);
                    // Held while a request is taken: once `RequestStop::stop` (or `hold`) has
                    // returned, none is. A request left while the stop is held is not taken: the
                    // start that made it finds out by itself.
                    let taking = stopped.lock();
                    match *taking {
                        Taking::Stopped => return,
                        Taking::Held => continue,
                        Taking::Yes => {}
                    }
                    // Only the one that takes the file away answers it.
                    let shown = std::fs::remove_file(&show).is_ok();
                    let ended = std::fs::remove_file(&quit).is_ok();
                    drop(taking);
                    if shown {
                        on_show();
                    }
                    if ended {
                        on_quit();
                    }
                }
            })?;
        Ok(RequestWatch {
            stop,
            thread: Some(thread),
        })
    }
}

/// The look for requests to show the window ([`InstanceLock::watch_requests`]); dropping it
/// stops the look, within a [`SHOW_POLL`].
#[derive(Debug)]
pub struct RequestWatch {
    stop: RequestStop,
    thread: Option<JoinHandle<()>>,
}

impl RequestWatch {
    /// What stops the look from another place, without waiting for its thread: the app's end.
    pub fn stopper(&self) -> RequestStop {
        self.stop.clone()
    }
}

impl Drop for RequestWatch {
    fn drop(&mut self) {
        self.stop.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Stops a [`RequestWatch`] from taking requests, and the app's server of requests from taking
/// any more ([`answer`]). The app's end stops it as it begins: an app that is ending cannot show
/// its window to a second start, which then finds out by itself ([`take_or_ask`]), or is told
/// so ([`take_or_hand_over`]). The removal of the app holds it while it may still stop (the
/// backup), and lets it go if it does: the app then goes on, and takes requests again. Cloning
/// is cheap.
#[derive(Clone, Debug, Default)]
pub struct RequestStop(Arc<Mutex<Taking>>);

/// Whether requests are taken ([`RequestStop`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Taking {
    #[default]
    Yes,
    /// Not for now: the app may be ending (its removal works).
    Held,
    /// Never again: the app ends.
    Stopped,
}

impl RequestStop {
    /// One not stopped yet, of its own: for the server of requests when there is no look.
    pub fn new() -> RequestStop {
        RequestStop::default()
    }

    /// No request is taken from now on. Waits only while one is being taken.
    pub fn stop(&self) {
        *self.lock() = Taking::Stopped;
    }

    /// No request is taken until [`RequestStop::release`], as after [`RequestStop::stop`]: the
    /// app may be ending. Waits only while one is being taken.
    pub fn hold(&self) {
        let mut taking = self.lock();
        if *taking == Taking::Yes {
            *taking = Taking::Held;
        }
    }

    /// Requests are taken again after [`RequestStop::hold`]: the app goes on. Nothing once
    /// [`RequestStop::stop`] has run.
    pub fn release(&self) {
        let mut taking = self.lock();
        if *taking == Taking::Held {
            *taking = Taking::Yes;
        }
    }

    /// Whether [`RequestStop::stop`] has run.
    pub fn is_stopped(&self) -> bool {
        *self.lock() == Taking::Stopped
    }

    /// Runs `f`, which takes a request, unless the stop has come or is held: `None` then. The
    /// stop waits for `f`, so once [`RequestStop::stop`] (or [`RequestStop::hold`]) has returned
    /// no request is taken any more.
    pub fn unless_stopped<R>(&self, f: impl FnOnce() -> R) -> Option<R> {
        let taking = self.lock();
        if *taking != Taking::Yes {
            return None;
        }
        let taken = f();
        drop(taking);
        Some(taken)
    }

    fn lock(&self) -> MutexGuard<'_, Taking> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What the app's server of requests answers a request (WINX-05), on the server's thread:
/// [`Reply::Ok`] once `post` has handed it to the event loop (`true`), which opens it there;
/// [`Reply::Ending`] once the app's end has begun (`stop`), while it may be ending (the stop is
/// held: the app's removal works), or when the event loop has ended and takes nothing
/// (`false`). It only posts and answers: a slow answer would hold up the
/// next client.
pub fn answer(stop: &RequestStop, post: impl FnOnce() -> bool) -> Reply {
    match stop.unless_stopped(post) {
        Some(true) => Reply::Ok,
        Some(false) | None => Reply::Ending,
    }
}

/// How a start of the app with the lock folder `dir` goes ([`take_or_ask`]).
#[derive(Debug)]
pub enum Start {
    /// This process has the lock: the app starts.
    Lock(InstanceLock),
    /// The app that runs took the request: to show its window, or to open a place
    /// ([`take_or_hand_over`]); or it may have, and nothing more is to be done (a connection
    /// that failed once the place may have been sent).
    Shown,
    /// The app that runs neither took the request nor ended meanwhile; or it showed its window
    /// but did not take the place to open.
    Running,
}

/// Takes the lock in `dir`, or, while another process holds it, asks that one to show its
/// window with `ask` (the app's is [`ask_to_show`] with [`SHOW_WAIT`]: `true` once it was
/// taken). A request nobody took may mean the app that holds the lock is ending, which takes no
/// more requests and lets the lock go only at the end of its end: the lock is tried every
/// [`SHOW_POLL`] for `wait` (the app's is [`crate::QUIT_WAIT`]) before the app is said to run.
pub fn take_or_ask(
    dir: &Path,
    ask: impl FnOnce(&Path) -> bool,
    wait: Duration,
) -> Result<Start, InstanceError> {
    match InstanceLock::acquire(dir) {
        Ok(lock) => return Ok(Start::Lock(lock)),
        Err(InstanceError::AlreadyRunning(_)) => {}
        Err(error) => return Err(error),
    }
    if ask(dir) {
        return Ok(Start::Shown);
    }
    wait_for_lock(dir, wait)
}

/// Takes the lock in `dir`, or, while another process holds it, hands that one the place to
/// open with `hand_over` (the app's sends an `rf_ipc` request, waiting the time it is given,
/// [`send_open`]) and ends once it took it: [`Start::Shown`]. A server not up yet (the app that
/// holds the lock is starting: nothing was sent) is tried again every [`SHOW_POLL`] for
/// [`SHOW_WAIT`], and the lock with it: an app that ended meanwhile leaves this one the lock, to
/// open the place itself. A request that may have reached the app is never sent again, so a
/// place never opens twice: with no answer in time the app is asked to show, as below, and a
/// connection that failed ends this start as if it was taken. An app that
/// answers that it is ending lets the lock go at the end of its end: the lock is tried for
/// `wait` (the app's is [`crate::QUIT_WAIT`]). A place that cannot be put in a request (a path
/// that is not Unicode) is left out: the app is only asked to show, as by [`take_or_ask`].
///
/// A place nobody took is never dropped without a word: the app that runs is asked to show its
/// window with `ask`, and, once it has, it is said to run ([`Start::Running`]); one that takes
/// no request at all may be ending, and the lock is tried for `wait` as above.
pub fn take_or_hand_over(
    dir: &Path,
    hand_over: impl FnMut(Duration) -> Result<Reply, SendError>,
    ask: impl FnOnce(&Path) -> bool,
    wait: Duration,
) -> Result<Start, InstanceError> {
    hand_over_for(dir, hand_over, ask, SHOW_WAIT, wait)
}

/// [`take_or_hand_over`], trying the server for `tries_for` in place of [`SHOW_WAIT`].
fn hand_over_for(
    dir: &Path,
    mut hand_over: impl FnMut(Duration) -> Result<Reply, SendError>,
    ask: impl FnOnce(&Path) -> bool,
    tries_for: Duration,
    wait: Duration,
) -> Result<Start, InstanceError> {
    match InstanceLock::acquire(dir) {
        Ok(lock) => return Ok(Start::Lock(lock)),
        Err(InstanceError::AlreadyRunning(_)) => {}
        Err(error) => return Err(error),
    }
    let deadline = Instant::now() + tries_for;
    loop {
        // Each try waits what is left, a poll's time at least.
        let left = deadline.saturating_duration_since(Instant::now());
        match hand_over(left.max(SHOW_POLL)) {
            // Taken. Or the connection failed, maybe once the line was written: the app may
            // have taken it, so it is not sent again (the place could open twice), and nothing
            // more is shown.
            Ok(Reply::Ok) | Err(SendError::Io(_)) => return Ok(Start::Shown),
            Ok(Reply::Ending) => return wait_for_lock(dir, wait),
            // The app will not take it (it could not read it): no use trying again. Or no answer
            // came in time (a server that is busy or hangs): the line may have reached the app,
            // so it is not sent again; the app is asked to show and said to run, as for a place
            // nobody took. If it did take it, the place opens too, with the notice.
            Ok(Reply::Refused(_)) | Err(SendError::TimedOut) => break,
            Err(SendError::Encode(_)) => return take_or_ask(dir, ask, wait),
            // Nothing was sent: no server yet (the app is starting). Tried again.
            Err(SendError::NoServer) => {}
        }
        match InstanceLock::acquire(dir) {
            Ok(lock) => return Ok(Start::Lock(lock)),
            Err(InstanceError::AlreadyRunning(_)) => {}
            Err(error) => return Err(error),
        }
        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(SHOW_POLL);
    }
    if ask(dir) {
        return Ok(Start::Running);
    }
    wait_for_lock(dir, wait)
}

/// Sends `request`, a place to open, with `send` (the app's is `rf_ipc::send`): one that cannot
/// be put on a line because it is too long (too many items to select) is sent again without its
/// items to select, so that the place opens at least. Only one too long is: it was not sent.
pub fn send_open(
    request: &OpenRequest,
    mut send: impl FnMut(&Request) -> Result<Reply, SendError>,
) -> Result<Reply, SendError> {
    match send(&Request::Open(request.clone())) {
        Err(SendError::Encode(EncodeError::TooLong(_))) if !request.select.is_empty() => {
            send(&Request::Open(OpenRequest {
                select: Vec::new(),
                ..request.clone()
            }))
        }
        sent => sent,
    }
}

/// Tries the lock in `dir` every [`SHOW_POLL`] for `wait`: [`Start::Lock`] once it is free, or
/// [`Start::Running`] when another process still holds it then.
fn wait_for_lock(dir: &Path, wait: Duration) -> Result<Start, InstanceError> {
    let deadline = Instant::now() + wait;
    loop {
        match InstanceLock::acquire(dir) {
            Ok(lock) => return Ok(Start::Lock(lock)),
            Err(InstanceError::AlreadyRunning(_)) if Instant::now() < deadline => {
                std::thread::sleep(SHOW_POLL);
            }
            Err(InstanceError::AlreadyRunning(_)) => return Ok(Start::Running),
            Err(error) => return Err(error),
        }
    }
}

/// Asks the app that holds the lock in the folder `dir` to show its window, and waits up to
/// `wait` for it to take the request: `true` once it has. A request nobody took is taken back,
/// so that it does not show the window of the next run at a moment nobody asked for.
pub fn ask_to_show(dir: &Path, wait: Duration) -> bool {
    ask(dir, SHOW_REQUEST, b"show", wait)
}

/// Asks the app that holds the lock in the folder `dir` to end, and waits up to `wait` for it to
/// take the request: `true` once it has. Taking it is not ending: the app ends as its close
/// button would, with its question when jobs run, and lets the lock go at the end of its end
/// ([`take_after_quit`]). A request nobody took is taken back.
pub fn ask_to_quit(dir: &Path, wait: Duration) -> bool {
    ask(dir, QUIT_REQUEST, b"quit", wait)
}

fn ask(dir: &Path, name: &str, content: &[u8], wait: Duration) -> bool {
    let request = dir.join(name);
    if std::fs::write(&request, content).is_err() {
        return false;
    }
    let deadline = Instant::now() + wait;
    loop {
        if !request.exists() {
            return true;
        }
        if Instant::now() >= deadline {
            // Taken meanwhile after all, if it is gone already.
            return std::fs::remove_file(&request).is_err() && !request.exists();
        }
        std::thread::sleep(SHOW_POLL / 5);
    }
}

/// How the clean removal gets the lock ([`take_after_quit`]).
#[derive(Debug)]
pub enum Quit {
    /// No app runs (any more): this process has the lock.
    Lock(InstanceLock),
    /// An app still holds the lock after the wait.
    Running,
}

/// Takes the lock in `dir`, or, while another process holds it, has that one end with `ask`
/// (the clean removal's is [`ask_to_quit`]) and tries the lock every [`SHOW_POLL`] for `wait` in
/// all, counted from the call: the app ends once its jobs have, or its user has answered its
/// question, which takes a while. Whether `ask` was answered does not matter: an app that is
/// ending already takes no request, and lets the lock go all the same.
pub fn take_after_quit(
    dir: &Path,
    ask: impl FnOnce(&Path),
    wait: Duration,
) -> Result<Quit, InstanceError> {
    let deadline = Instant::now() + wait;
    match InstanceLock::acquire(dir) {
        Ok(lock) => return Ok(Quit::Lock(lock)),
        Err(InstanceError::AlreadyRunning(_)) => {}
        Err(error) => return Err(error),
    }
    ask(dir);
    loop {
        match InstanceLock::acquire(dir) {
            Ok(lock) => return Ok(Quit::Lock(lock)),
            Err(InstanceError::AlreadyRunning(_)) if Instant::now() < deadline => {
                std::thread::sleep(SHOW_POLL);
            }
            Err(InstanceError::AlreadyRunning(_)) => return Ok(Quit::Running),
            Err(error) => return Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How long the tests' second starts go on trying the lock: long enough for an app that ends
    /// a moment later.
    const WAIT: Duration = Duration::from_secs(10);

    #[test]
    fn second_instance_is_refused() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let journal = dir.path().join("data");
        let first = InstanceLock::acquire(&journal).expect("the first instance gets the lock");
        assert_eq!(first.path(), journal.join(LOCK_FILE));
        assert!(first.path().is_file());

        // A second open of the same lock file, as a second process would make, is refused at
        // once and leaves the first lock as it is.
        match InstanceLock::acquire(&journal) {
            Err(InstanceError::AlreadyRunning(path)) => assert_eq!(path, journal.join(LOCK_FILE)),
            other => panic!("the second instance must be refused: {other:?}"),
        }

        // Once the first instance is gone, the next one starts.
        drop(first);
        let next = InstanceLock::acquire(&journal).expect("the lock is free again");
        drop(next);
    }

    /// The start of the app looks at the instance lock before it moves an earlier install's data
    /// (`rf_core::app_paths::instance_lock_held`): it sees the lock as the app holds it, in the
    /// file 0.7.1 and before held too, and lets it go at once.
    #[test]
    fn the_start_sees_the_lock_the_app_holds() {
        use rf_core::app_paths::instance_lock_held;

        assert_eq!(LOCK_FILE, "instance.lock", "the name 0.7.1 locked");
        let dir = tempfile::tempdir().expect("a temporary folder");
        let journal = dir.path().join("data");
        assert!(!instance_lock_held(&journal.join(LOCK_FILE)));
        assert!(!journal.exists(), "the look made the folder");
        let app = InstanceLock::acquire(&journal).expect("the app gets the lock");
        assert!(instance_lock_held(app.path()));
        // The look took nothing: the lock is still the app's.
        assert!(matches!(
            InstanceLock::acquire(&journal),
            Err(InstanceError::AlreadyRunning(_))
        ));
        drop(app);
        assert!(!instance_lock_held(&journal.join(LOCK_FILE)));
        // Nor does the look keep the lock from the next app.
        drop(InstanceLock::acquire(&journal).expect("the lock is free"));
    }

    #[test]
    fn a_second_start_has_the_running_app_show_its_window() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let journal = dir.path().join("data");
        let running = InstanceLock::acquire(&journal).expect("the running app's lock");
        let (shown, asked) = std::sync::mpsc::channel();
        let watch = running
            .watch_requests(
                move || {
                    let _ = shown.send(());
                },
                || {},
            )
            .expect("the look starts");
        // The second start's lock is refused; its request is taken, and answered.
        assert!(matches!(
            InstanceLock::acquire(&journal),
            Err(InstanceError::AlreadyRunning(_))
        ));
        assert!(ask_to_show(&journal, Duration::from_secs(10)));
        asked
            .recv_timeout(Duration::from_secs(10))
            .expect("the running app shows its window");
        assert!(!journal.join(SHOW_REQUEST).exists());
        // Each request once: a second one is answered again.
        assert!(ask_to_show(&journal, Duration::from_secs(10)));
        asked
            .recv_timeout(Duration::from_secs(10))
            .expect("shown again");
        // Once the look stops, nobody answers: the request is taken back.
        drop(watch);
        assert!(!ask_to_show(&journal, Duration::from_millis(300)));
        assert!(!journal.join(SHOW_REQUEST).exists());
        assert_eq!(
            asked.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Disconnected)
        );
    }

    #[test]
    fn an_app_that_is_ending_takes_no_request_to_show() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let journal = dir.path().join("data");
        let running = InstanceLock::acquire(&journal).expect("the running app's lock");
        let (shown, asked) = std::sync::mpsc::channel();
        let watch = running
            .watch_requests(
                move || {
                    let _ = shown.send(());
                },
                || {},
            )
            .expect("the look starts");
        // The app's end begins: the look stops taking requests, though it is not dropped yet.
        watch.stopper().stop();
        assert!(!ask_to_show(&journal, Duration::from_millis(800)));
        assert!(!journal.join(SHOW_REQUEST).exists());
        drop(watch);
        assert_eq!(
            asked.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Disconnected)
        );
    }

    #[test]
    fn a_second_start_shows_the_app_that_runs_or_takes_the_lock_of_one_that_ended() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let journal = dir.path().join("data");
        // Nobody runs: the lock.
        let first = match take_or_ask(&journal, |_| panic!("nobody to ask"), WAIT) {
            Ok(Start::Lock(lock)) => lock,
            other => panic!("the lock, not {other:?}"),
        };
        // It runs and takes the request: shown.
        assert!(matches!(
            take_or_ask(&journal, |_| true, WAIT),
            Ok(Start::Shown)
        ));
        // It runs and does not take it, and still holds the lock once the wait is over: it
        // runs.
        assert!(matches!(
            take_or_ask(&journal, |_| false, Duration::ZERO),
            Ok(Start::Running)
        ));
        // It ended while it was asked (an app that is ending takes no request): the lock.
        let mut held = Some(first);
        let lock = match take_or_ask(
            &journal,
            |_| {
                drop(held.take());
                false
            },
            Duration::ZERO,
        ) {
            Ok(Start::Lock(lock)) => lock,
            other => panic!("the lock, not {other:?}"),
        };
        assert_eq!(lock.path(), journal.join(LOCK_FILE));
    }

    #[test]
    fn a_second_start_waits_out_an_app_that_ends_slowly() {
        // The app that runs is ending: it took no request, and lets the lock go only once it
        // has saved its settings and stopped its jobs, a while after the request was given up.
        let dir = tempfile::tempdir().expect("a temporary folder");
        let journal = dir.path().join("data");
        let first = InstanceLock::acquire(&journal).expect("the lock");
        let (asked, ending) = std::sync::mpsc::channel::<()>();
        let quit = std::thread::spawn(move || {
            ending.recv().expect("the request was given up");
            std::thread::sleep(Duration::from_millis(300));
            drop(first);
        });
        let start = take_or_ask(
            &journal,
            |_| {
                asked.send(()).expect("the ending app");
                false
            },
            WAIT,
        );
        quit.join().expect("the ending app");
        assert!(matches!(start, Ok(Start::Lock(_))), "{start:?}");
    }

    #[test]
    fn a_second_start_hands_its_place_to_the_app_that_runs_and_tries_again_while_it_starts() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let journal = dir.path().join("data");
        // Nobody runs: the lock, and nothing is sent.
        let first = match take_or_hand_over(
            &journal,
            |_| panic!("nobody to send to"),
            |_| panic!("nobody to ask"),
            WAIT,
        ) {
            Ok(Start::Lock(lock)) => lock,
            other => panic!("the lock, not {other:?}"),
        };
        // It runs and takes the place: done, and it is not asked to show.
        assert!(matches!(
            take_or_hand_over(&journal, |_| Ok(Reply::Ok), |_| panic!("not asked"), WAIT),
            Ok(Start::Shown)
        ));
        // Its server is not up yet (it is starting): the place is sent again until it is
        // taken, each try with a poll's time at least.
        let mut answers = vec![
            Err(SendError::NoServer),
            Err(SendError::NoServer),
            Ok(Reply::Ok),
        ]
        .into_iter();
        let start = take_or_hand_over(
            &journal,
            |wait| {
                assert!(wait >= SHOW_POLL, "{wait:?}");
                answers.next().expect("one try too many")
            },
            |_| panic!("not asked"),
            WAIT,
        );
        assert!(matches!(start, Ok(Start::Shown)), "{start:?}");
        assert_eq!(answers.len(), 0);
        // It ended while the place was being sent: this one takes the lock, and opens it.
        let mut held = Some(first);
        let start = take_or_hand_over(
            &journal,
            |_| {
                drop(held.take());
                Err(SendError::NoServer)
            },
            |_| panic!("not asked"),
            WAIT,
        );
        assert!(matches!(start, Ok(Start::Lock(_))), "{start:?}");
    }

    #[test]
    fn a_place_nobody_takes_is_not_dropped_without_a_word() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let journal = dir.path().join("data");
        let running = InstanceLock::acquire(&journal).expect("the running app's lock");
        let tries = Duration::from_millis(300);
        // No server answers within the tries (one that runs without, or an older app), and the
        // app shows its window: it is said to run, so the user knows the place did not open.
        let mut asked = false;
        let start = hand_over_for(
            &journal,
            |_| Err(SendError::NoServer),
            |_| {
                asked = true;
                true
            },
            tries,
            WAIT,
        );
        assert!(matches!(start, Ok(Start::Running)), "{start:?}");
        assert!(asked);
        // It refuses the place (it cannot read it): no use trying again; the same.
        let mut sent = 0;
        let start = hand_over_for(
            &journal,
            |_| {
                sent += 1;
                Ok(Reply::Refused("internal".to_owned()))
            },
            |_| true,
            WAIT,
            WAIT,
        );
        assert!(matches!(start, Ok(Start::Running)), "{start:?}");
        assert_eq!(sent, 1);
        // A place that cannot be put in a request: it only shows, as a start without one.
        let start = hand_over_for(
            &journal,
            |_| Err(SendError::Encode(EncodeError::TooLong(1))),
            |_| true,
            tries,
            WAIT,
        );
        assert!(matches!(start, Ok(Start::Shown)), "{start:?}");
        // Nothing takes the request to show either: the app may be ending, and the lock is
        // tried for the wait; it still runs after it.
        let start = hand_over_for(
            &journal,
            |_| Err(SendError::NoServer),
            |_| false,
            tries,
            Duration::ZERO,
        );
        assert!(matches!(start, Ok(Start::Running)), "{start:?}");
        // It ended meanwhile: the lock, to open the place here.
        let mut held = Some(running);
        let start = hand_over_for(
            &journal,
            |_| Err(SendError::NoServer),
            |_| {
                drop(held.take());
                false
            },
            Duration::ZERO,
            Duration::ZERO,
        );
        assert!(matches!(start, Ok(Start::Lock(_))), "{start:?}");
    }

    #[test]
    fn a_place_that_may_have_reached_the_app_is_never_sent_again() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let journal = dir.path().join("data");
        let _running = InstanceLock::acquire(&journal).expect("the running app's lock");
        // No answer in time: sent once; the app is asked to show and said to run (if it took
        // the place after all, it opens too, with the notice).
        let mut sent = 0;
        let mut asked = false;
        let start = take_or_hand_over(
            &journal,
            |_| {
                sent += 1;
                Err(SendError::TimedOut)
            },
            |_| {
                asked = true;
                true
            },
            WAIT,
        );
        assert!(matches!(start, Ok(Start::Running)), "{start:?}");
        assert_eq!((sent, asked), (1, true));
        // The connection failed, maybe once the place was written: sent once, and nothing
        // more is shown.
        let mut sent = 0;
        let start = take_or_hand_over(
            &journal,
            |_| {
                sent += 1;
                Err(SendError::Io(std::io::Error::other("cut short")))
            },
            |_| panic!("not asked"),
            WAIT,
        );
        assert!(matches!(start, Ok(Start::Shown)), "{start:?}");
        assert_eq!(sent, 1);
    }

    #[test]
    fn too_many_items_to_select_leave_the_place_to_open() {
        let c = PathBuf::from(if cfg!(windows) { r"C:\c" } else { "/c" });
        let request = OpenRequest {
            target: rf_ipc::OpenTarget::Path(c.clone()),
            select: vec![c.join("a"), c.join("b")],
            source: rf_ipc::Source::Start,
        };
        // Too long a line with its items: sent again without them, and the place opens.
        let mut sent = Vec::new();
        let reply = send_open(&request, |line| {
            sent.push(line.clone());
            match line {
                Request::Open(open) if !open.select.is_empty() => {
                    Err(SendError::Encode(EncodeError::TooLong(1)))
                }
                _ => Ok(Reply::Ok),
            }
        });
        assert_eq!(reply.ok(), Some(Reply::Ok));
        let place = OpenRequest {
            select: Vec::new(),
            ..request.clone()
        };
        assert_eq!(sent, [Request::Open(request.clone()), Request::Open(place)]);
        // The place alone is too long: it only shows, as before; any other answer is as it came.
        let alone = OpenRequest {
            select: Vec::new(),
            ..request.clone()
        };
        let mut tries = 0;
        let reply = send_open(&alone, |_| {
            tries += 1;
            Err(SendError::Encode(EncodeError::TooLong(1)))
        });
        assert!(matches!(reply, Err(SendError::Encode(_))), "{reply:?}");
        assert_eq!(tries, 1);
        let mut tries = 0;
        let reply = send_open(&request, |_| {
            tries += 1;
            Err(SendError::NoServer)
        });
        assert!(matches!(reply, Err(SendError::NoServer)), "{reply:?}");
        assert_eq!(tries, 1);
    }

    #[test]
    fn a_second_start_waits_for_the_lock_of_an_app_that_says_it_is_ending() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let journal = dir.path().join("data");
        let first = InstanceLock::acquire(&journal).expect("the lock");
        let (ending, told) = std::sync::mpsc::channel::<()>();
        // The app lets the lock go a moment after it said that it is ending.
        let quit = std::thread::spawn(move || {
            told.recv().expect("the ending app answered");
            std::thread::sleep(Duration::from_millis(300));
            drop(first);
        });
        let start = take_or_hand_over(
            &journal,
            |_| {
                let _ = ending.send(());
                Ok(Reply::Ending)
            },
            |_| panic!("an app that is ending is not asked to show"),
            WAIT,
        );
        quit.join().expect("the ending app");
        assert!(matches!(start, Ok(Start::Lock(_))), "{start:?}");
    }

    #[test]
    fn the_server_of_requests_answers_ending_once_the_app_s_end_has_begun() {
        let stop = RequestStop::new();
        assert!(!stop.is_stopped());
        assert_eq!(answer(&stop, || true), Reply::Ok);
        // The event loop has ended and takes nothing.
        assert_eq!(answer(&stop, || false), Reply::Ending);
        // The end begins: nothing is posted any more.
        stop.stop();
        assert!(stop.is_stopped());
        assert_eq!(
            answer(&stop, || panic!("nothing is posted once the end has begun")),
            Reply::Ending
        );
        // The removal of the app holds the stop while it may still stop, and lets it go when
        // it does: the app goes on and takes requests again. An end that came meanwhile stays.
        let held = RequestStop::new();
        held.hold();
        assert!(!held.is_stopped());
        assert_eq!(
            answer(&held, || panic!("nothing is posted while it may be ending")),
            Reply::Ending
        );
        held.release();
        assert_eq!(answer(&held, || true), Reply::Ok);
        held.hold();
        held.stop();
        held.release();
        assert!(held.is_stopped());
        assert_eq!(answer(&held, || true), Reply::Ending);
        // The look for `show.request` and the server stop as one.
        let dir = tempfile::tempdir().expect("a temporary folder");
        let running = InstanceLock::acquire(dir.path()).expect("the lock");
        let watch = running.watch_requests(|| {}, || {}).expect("the look");
        let stop = watch.stopper();
        assert_eq!(answer(&stop, || true), Reply::Ok);
        watch.stopper().stop();
        assert_eq!(answer(&stop, || true), Reply::Ending);
    }

    #[test]
    fn the_clean_removal_has_the_running_app_end_and_takes_the_lock_it_lets_go() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let journal = dir.path().join("data");
        // The running app: it takes the request to end, shows nothing, and lets the lock go a
        // moment after.
        let running = InstanceLock::acquire(&journal).expect("the running app's lock");
        let (quit, asked) = std::sync::mpsc::channel::<()>();
        let watch = running
            .watch_requests(
                || panic!("nobody asked to show the window"),
                move || {
                    let _ = quit.send(());
                },
            )
            .expect("the look starts");
        let ending = std::thread::spawn(move || {
            asked
                .recv_timeout(Duration::from_secs(10))
                .expect("asked to end");
            std::thread::sleep(Duration::from_millis(300));
            drop(watch);
            drop(running);
        });
        let start = take_after_quit(
            &journal,
            |dir| assert!(ask_to_quit(dir, Duration::from_secs(10))),
            WAIT,
        );
        ending.join().expect("the app ended");
        assert!(matches!(start, Ok(Quit::Lock(_))), "{start:?}");
        assert!(!journal.join(QUIT_REQUEST).exists());
    }

    #[test]
    fn the_clean_removal_waits_the_time_it_is_given_for_an_app_that_does_not_end() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let journal = dir.path().join("data");
        let running = InstanceLock::acquire(&journal).expect("the running app's lock");
        let (quit, asked) = std::sync::mpsc::channel::<()>();
        let watch = running
            .watch_requests(
                || {},
                move || {
                    let _ = quit.send(());
                },
            )
            .expect("the look starts");
        // With no lock to be had, the removal gives up when its time is over, and an app that
        // asks its user about running jobs has taken the request by then.
        let started = Instant::now();
        let start = take_after_quit(
            &journal,
            |dir| assert!(ask_to_quit(dir, Duration::from_secs(10))),
            Duration::from_millis(900),
        );
        assert!(matches!(start, Ok(Quit::Running)), "{start:?}");
        assert!(started.elapsed() >= Duration::from_millis(900));
        asked.try_recv().expect("the request was taken");
        // Nothing runs: the lock at once, and nobody is asked.
        drop(watch);
        drop(running);
        let start = take_after_quit(&journal, |_| panic!("nobody to ask"), WAIT);
        assert!(matches!(start, Ok(Quit::Lock(_))), "{start:?}");
    }

    #[test]
    fn an_app_that_is_ending_takes_no_request_to_end_and_a_stale_one_goes_with_the_lock() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let journal = dir.path().join("data");
        let running = InstanceLock::acquire(&journal).expect("the running app's lock");
        let (quit, asked) = std::sync::mpsc::channel::<()>();
        let watch = running
            .watch_requests(
                || {},
                move || {
                    let _ = quit.send(());
                },
            )
            .expect("the look starts");
        watch.stopper().stop();
        assert!(!ask_to_quit(&journal, Duration::from_millis(800)));
        assert!(!journal.join(QUIT_REQUEST).exists());
        drop(watch);
        assert_eq!(
            asked.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Disconnected)
        );
        drop(running);
        // A request left from an earlier run is not the next run's to answer.
        std::fs::write(journal.join(QUIT_REQUEST), b"quit").expect("left over");
        let lock = InstanceLock::acquire(&journal).expect("the lock");
        assert!(!journal.join(QUIT_REQUEST).exists());
        drop(lock);
    }

    #[test]
    fn a_request_left_from_an_earlier_run_goes_with_the_lock() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let journal = dir.path().join("data");
        std::fs::create_dir_all(&journal).expect("the folder");
        std::fs::write(journal.join(SHOW_REQUEST), b"show").expect("a request left over");
        let lock = InstanceLock::acquire(&journal).expect("the lock");
        assert!(!journal.join(SHOW_REQUEST).exists());
        drop(lock);
        // Without a folder there is nobody to ask.
        assert!(!ask_to_show(
            &dir.path().join("no folder"),
            Duration::from_millis(100)
        ));
    }

    #[test]
    fn a_folder_that_cannot_be_made_is_an_io_error() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let file = dir.path().join("not-a-folder");
        std::fs::write(&file, b"x").expect("a file");
        match InstanceLock::acquire(&file.join("data")) {
            Err(InstanceError::Io { .. }) => {}
            other => panic!("a file in the way is an I/O error: {other:?}"),
        }
    }
}
