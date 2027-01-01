//! The loader against real folders: listing on a worker thread, live changes, cancelling, a
//! folder that disappears or is replaced, and links.

use std::ffi::OsStr;
use std::io::Write;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

use rf_core::{Entry, ErrorKind, Os, Scheme, VPath};
use rf_jobs::testkit::wait_finished;
use rf_jobs::{EngineConfig, JobEngine, JobSpec, NonInteractive, Outcome, TransferSpec};
use rf_ui::files::Files;
use rf_ui::loader::{
    FolderName, LoadEvent, LoadRequest, LoadTicket, Loader, NamesRequest, Snapshot,
};
use rf_ui::pane::{Aside, Asked, Flat, Handled, LoadStatus, Pane, Row};
use rf_ui::search::{SearchForm, SearchKind};
use rf_ui::settings::Found;
use rf_ui::stickers::{Change, Label, LabelChange, Stickers, Targets};
use rf_vfs::{
    CancelToken, Capabilities, DeleteMode, Deleted, DiskSpace, LocalProvider, Password, Provider,
    ReadStream, RenameMode, SortSpec, Vfs, VisibilityFilter, WatchHandle, WatchSink, WriteMode,
    WriteStream,
};

/// The longest any test waits for an event.
const WAIT: Duration = Duration::from_secs(5);

fn loader() -> Loader {
    Loader::new(Vfs::with_local())
}

fn local(path: &Path) -> VPath {
    VPath::local(path).expect("a temporary folder is a local path")
}

fn request(path: VPath) -> LoadRequest {
    LoadRequest {
        generation: 1,
        path,
        sort: SortSpec::default(),
        deep: None,
        aside: Aside::default(),
        kept: None,
        stickers: Snapshot::default(),
    }
}

/// A sink that sends every event into `tx`.
fn sender(tx: &Sender<LoadEvent>) -> impl FnMut(LoadEvent) + Send + 'static {
    let tx = tx.clone();
    move |event| {
        // The test may have stopped listening.
        let _ = tx.send(event);
    }
}

/// The time left until `deadline`, or a panic naming `what` once it has passed.
fn left(deadline: Instant, what: &str) -> Duration {
    deadline
        .checked_duration_since(Instant::now())
        .unwrap_or_else(|| panic!("timed out waiting for {what}"))
}

/// Receives events until one matches `wanted` and returns it.
fn recv_until<T>(rx: &Receiver<T>, what: &str, wanted: impl Fn(&T) -> bool) -> T {
    let deadline = Instant::now() + WAIT;
    loop {
        match rx.recv_timeout(left(deadline, what)) {
            Ok(event) if wanted(&event) => return event,
            Ok(_) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => panic!("the sink was dropped before {what}"),
        }
    }
}

/// Waits until the only sender of `rx`, the sink of a cancelled ticket, is dropped, and checks
/// that it sent nothing.
fn assert_no_events(rx: &Receiver<LoadEvent>) {
    let deadline = Instant::now() + WAIT;
    loop {
        match rx.recv_timeout(left(deadline, "the sink to be released")) {
            Ok(event) => panic!("a cancelled request sent {event:?}"),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// A pane fed by a loader, the way the app's controller feeds it.
struct Live {
    loader: Loader,
    pane: Pane,
    ticket: LoadTicket,
    tx: Sender<LoadEvent>,
    rx: Receiver<LoadEvent>,
    /// Each folder the pane reported as vanished, with the folder it went to instead.
    vanished: Vec<(VPath, Option<VPath>)>,
}

impl Live {
    fn open(path: VPath) -> Live {
        let loader = loader();
        let (pane, request) = Pane::new(path, VisibilityFilter::default());
        let (tx, rx) = mpsc::channel();
        let ticket = loader.request(request, sender(&tx));
        Live {
            loader,
            pane,
            ticket,
            tx,
            rx,
            vanished: Vec::new(),
        }
    }

    /// Starts `request` in place of the running one.
    fn load(&mut self, request: LoadRequest) {
        self.ticket = self.loader.request(request, sender(&self.tx));
    }

    /// Hands events to the pane until `done` holds or `deadline` passes, and says whether it
    /// holds. It follows the controller's protocol: a rescan reloads, and the tab of a
    /// vanished folder goes to the nearest folder there is, which lists the folder itself
    /// again when it is back.
    fn pump_until(&mut self, deadline: Instant, done: impl Fn(&Live) -> bool) -> bool {
        while !done(self) {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            let event = match self.rx.recv_timeout(left) {
                Ok(event) => event,
                Err(RecvTimeoutError::Timeout) => return done(self),
                Err(RecvTimeoutError::Disconnected) => unreachable!("the test holds a sender"),
            };
            match self.pane.handle(event) {
                Handled::Reload { request, .. } => self.load(*request),
                Handled::Vanished {
                    generation, path, ..
                } => {
                    let found = self.loader.nearest_existing_parent(&path);
                    self.vanished.push((path, found.clone()));
                    let request = found.and_then(|found| {
                        Some(self.pane.tab_by_generation_mut(generation)?.navigate(found))
                    });
                    if let Some(request) = request {
                        self.load(request);
                    }
                }
                Handled::Applied { .. } | Handled::Stale => {}
            }
        }
        true
    }

    /// [`Live::pump_until`] for at most [`WAIT`], panicking with `what` when `done` never holds.
    fn wait_for(&mut self, what: &str, done: impl Fn(&Live) -> bool) {
        assert!(
            self.pump_until(Instant::now() + WAIT, done),
            "timed out waiting for {what}"
        );
    }

    /// Waits until the watch of the tab's folder `dir` reports changes. A watch can start a
    /// little after `Provider::watch` has returned (on Windows the OS read is set up on a
    /// thread of its own), and a change before that goes unreported. So a probe file is
    /// written every 100 ms until the listed tab shows it, which only the watch can make it
    /// do, and then removed again.
    fn arm_watch(&mut self, dir: &Path) {
        self.wait_for("the listing", Live::ready);
        let probe = dir.join("probe");
        let deadline = Instant::now() + WAIT;
        loop {
            std::fs::write(&probe, b"probe").unwrap();
            let step = (Instant::now() + Duration::from_millis(100)).min(deadline);
            if self.pump_until(step, |live| live.shows("probe")) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the watch never reported the probe"
            );
        }
        std::fs::remove_file(&probe).unwrap();
        self.wait_for("the probe to go", |live| live.lacks("probe"));
    }

    fn ready(&self) -> bool {
        self.pane.active_tab().status() == LoadStatus::Ready
    }

    /// Whether the tab is listed and shows `name`.
    fn shows(&self, name: &str) -> bool {
        self.ready()
            && self
                .pane
                .active_tab()
                .visible()
                .iter()
                .any(|entry| entry.name == name)
    }

    /// Whether the tab is listed and does not show `name`.
    fn lacks(&self, name: &str) -> bool {
        self.ready() && !self.shows(name)
    }
}

#[test]
fn listing_runs_off_the_ui_thread() {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("a.txt"), b"a").unwrap();
    let (tx, rx) = mpsc::channel::<(ThreadId, LoadEvent)>();
    let ticket = loader().request(request(local(t.path())), move |event| {
        let _ = tx.send((thread::current().id(), event));
    });
    let (listed_on, listed) = recv_until(&rx, "the listing", |(_, event)| {
        matches!(event, LoadEvent::Listed { .. })
    });
    assert_ne!(listed_on, thread::current().id());
    assert_eq!(listed.generation(), 1);
    let (space_on, _) = recv_until(&rx, "the free space", |(_, event)| {
        matches!(event, LoadEvent::Space { .. })
    });
    assert_ne!(space_on, thread::current().id());
    assert_eq!(ticket.generation(), 1);
}

#[test]
fn lists_and_sorts_a_folder() {
    let t = tempfile::tempdir().unwrap();
    for file in ["file10.txt", "file2.txt", "B.txt"] {
        std::fs::write(t.path().join(file), b"x").unwrap();
    }
    for dir in ["zeta", "Alpha"] {
        std::fs::create_dir(t.path().join(dir)).unwrap();
    }
    let (tx, rx) = mpsc::channel();
    let _ticket = loader().request(request(local(t.path())), sender(&tx));
    let LoadEvent::Listed {
        generation,
        entries,
    } = recv_until(&rx, "the listing", |event| {
        matches!(event, LoadEvent::Listed { .. })
    })
    else {
        unreachable!("only a listing matches");
    };
    assert_eq!(generation, 1);
    let names: Vec<&OsStr> = entries.iter().map(|entry| entry.name.as_os_str()).collect();
    assert_eq!(names, ["Alpha", "zeta", "B.txt", "file2.txt", "file10.txt"]);
    let LoadEvent::Space { available, .. } = recv_until(&rx, "the free space", |event| {
        matches!(event, LoadEvent::Space { .. })
    }) else {
        unreachable!("only the free space matches");
    };
    assert!(available > 0);
}

#[test]
fn a_missing_folder_fails() {
    let t = tempfile::tempdir().unwrap();
    let (tx, rx) = mpsc::channel();
    let _ticket = loader().request(request(local(&t.path().join("missing"))), sender(&tx));
    let event = recv_until(&rx, "the failure", |event| {
        !matches!(event, LoadEvent::Changes { .. })
    });
    assert_eq!(
        event,
        LoadEvent::Failed {
            generation: 1,
            kind: ErrorKind::NotFound,
        }
    );
}

/// A label of a file of a real disk: the list and a look at the file tell the same of it, so that nothing is
/// written anew each time the folder is opened, and a file that another program renamed has it still, where
/// the disk lets a file be known again.
#[test]
fn a_label_finds_its_file_on_a_real_disk() {
    let t = tempfile::tempdir().expect("a temporary folder");
    for name in ["a.txt", "b.txt"] {
        std::fs::write(t.path().join(name), name).expect("a file");
    }
    let folder = local(t.path());
    let path = |name: &str| folder.join(name).expect("a name");
    let loader = loader();
    let mut stickers = Stickers::default();
    let given = Change {
        label: LabelChange::Give(Label::Red),
        ..Change::default()
    };
    let targets = Targets {
        folder: folder.clone(),
        names: vec![("a.txt".into(), false)],
    };
    stickers.change(&[targets], &given);
    let (tell, told) = mpsc::channel();
    let tell = Mutex::new(tell);
    let all = Snapshot(Arc::new(stickers.clone()));
    loader.prove(vec![path("a.txt")], all, move |proved| {
        let _ = tell.lock().expect("one teller").send(proved);
    });
    let proved = told.recv_timeout(WAIT).expect("the disk answers");
    let keeps_ids = proved.seen.first().expect("the disk").keeps_ids;
    for seen in &proved.seen {
        stickers.disk_seen(seen);
    }
    stickers.meet_them(proved.met);

    // Opens the folder, and takes what comes of it; whether there was anything about the items.
    let open = |stickers: &mut Stickers| {
        let (tx, rx) = mpsc::channel();
        let request = LoadRequest {
            stickers: Snapshot(Arc::new(stickers.clone())),
            ..request(folder.clone())
        };
        let _ticket = loader.request(request, sender(&tx));
        let mut is_met = false;
        loop {
            match rx.recv_timeout(WAIT).expect("the list and the space") {
                LoadEvent::Disk { seen, .. } => {
                    stickers.disk_seen(&seen);
                }
                LoadEvent::Met { met, .. } => {
                    is_met = true;
                    stickers.meet_them(met);
                }
                LoadEvent::Space { .. } => return is_met,
                _ => {}
            }
        }
    };
    assert!(!open(&mut stickers), "nothing is new");
    assert!(stickers.at(&path("a.txt")).is_some());

    std::fs::rename(t.path().join("a.txt"), t.path().join("c.txt")).expect("renamed");
    open(&mut stickers);
    assert_eq!(stickers.at(&path("c.txt")).is_some(), keeps_ids);
    assert!(stickers.at(&path("b.txt")).is_none());
}

#[test]
fn watch_reports_new_and_removed_files() {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("old.txt"), b"old").unwrap();
    let mut live = Live::open(local(t.path()));
    live.wait_for("the listing", |live| live.shows("old.txt"));
    live.arm_watch(t.path());

    std::fs::write(t.path().join("new.txt"), b"new").unwrap();
    live.wait_for("the new file", |live| live.shows("new.txt"));

    std::fs::remove_file(t.path().join("old.txt")).unwrap();
    live.wait_for("the removal", |live| live.lacks("old.txt"));

    std::fs::rename(t.path().join("new.txt"), t.path().join("renamed.txt")).unwrap();
    live.wait_for("the rename", |live| {
        live.shows("renamed.txt") && live.lacks("new.txt")
    });
    // The probe is gone too.
    assert_eq!(live.pane.active_tab().visible().len(), 1);
    assert_eq!(live.vanished, []);
}

/// Two windows on one folder (LAY-07): each lists and watches it with a loader of its own, so a
/// folder made from one of them (by its job, on the disk) shows in the other as well.
#[test]
fn two_windows_on_one_folder_both_see_a_new_folder() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().canonicalize().unwrap();
    std::fs::write(dir.join("old.txt"), b"old").unwrap();
    let mut a = Live::open(local(&dir));
    let mut b = Live::open(local(&dir));
    a.arm_watch(&dir);
    b.arm_watch(&dir);

    std::fs::create_dir(dir.join("새 폴더")).unwrap();
    a.wait_for("the new folder in A", |live| live.shows("새 폴더"));
    b.wait_for("the new folder in B", |live| live.shows("새 폴더"));
    assert!(a.shows("old.txt") && b.shows("old.txt"));
}

#[test]
fn two_windows_on_one_folder_both_see_a_rename() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().canonicalize().unwrap();
    std::fs::write(dir.join("old.txt"), b"old").unwrap();
    let mut a = Live::open(local(&dir));
    let mut b = Live::open(local(&dir));
    a.arm_watch(&dir);
    b.arm_watch(&dir);

    // A rename in one window (here on disk, as its job does it) shows in both lists.
    std::fs::rename(dir.join("old.txt"), dir.join("새 이름.txt")).unwrap();
    for (live, which) in [(&mut a, "A"), (&mut b, "B")] {
        live.wait_for(&format!("the new name in {which}"), |live| {
            live.shows("새 이름.txt") && !live.shows("old.txt")
        });
    }
}

#[test]
fn vanished_folder_goes_to_nearest_parent() {
    let t = tempfile::tempdir().unwrap();
    let inner = t.path().join("a").join("b");
    std::fs::create_dir_all(&inner).unwrap();
    let mut live = Live::open(local(&inner));
    live.wait_for("the listing", Live::ready);

    // The folder and its parent go: the tab goes two levels up.
    std::fs::remove_dir_all(t.path().join("a")).unwrap();
    let top = local(t.path());
    live.wait_for("the tab to show the temporary folder", |live| {
        live.ready() && live.pane.active_tab().location() == &top
    });
    assert_eq!(live.vanished, [(local(&inner), Some(top.clone()))]);
    assert_eq!(live.pane.active_tab().visible(), []);

    // A folder that is still there is its own nearest folder.
    assert_eq!(live.loader.nearest_existing_parent(&top), Some(top));
}

#[test]
fn a_replaced_folder_shows_its_new_contents() {
    let t = tempfile::tempdir().unwrap();
    let dist = t.path().join("dist");
    std::fs::create_dir(&dist).unwrap();
    std::fs::write(dist.join("old.txt"), b"old").unwrap();
    let mut live = Live::open(local(&dist));
    live.wait_for("the listing", |live| live.shows("old.txt"));

    // A build replaces its output folder in one go.
    std::fs::remove_dir_all(&dist).unwrap();
    std::fs::create_dir(&dist).unwrap();
    std::fs::write(dist.join("new.txt"), b"new").unwrap();
    live.wait_for("the new folder's contents", |live| {
        live.shows("new.txt") && live.lacks("old.txt")
    });
    assert_eq!(live.pane.active_tab().location(), &local(&dist));
    assert_eq!(live.vanished, [(local(&dist), Some(local(&dist)))]);
}

/// A step the worker of a request took with a [`Gated`] provider.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    /// `capabilities` was called (and waits for the gate when held there).
    Capabilities,
    /// A watch was started.
    Watch,
    /// That watch was dropped.
    WatchDropped,
    /// `list` has read the folder (and waits for the gate when held there).
    Listing,
    /// `list` returned this.
    Listed(Result<(), ErrorKind>),
    /// `space` was called.
    Space,
    /// The provider was dropped: nothing uses it any more, so the worker has ended.
    Dropped,
}

/// Where a [`Gated`] provider waits for the test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hold {
    Capabilities,
    List,
}

/// The local provider, except that it reports each step of the worker into a log and waits for
/// the test at `hold`.
#[derive(Debug)]
struct Gated {
    local: LocalProvider,
    hold: Hold,
    log: Sender<Step>,
    gate: Mutex<Receiver<()>>,
}

impl Gated {
    /// A loader whose only provider is a `Gated` one, the provider's log, and the sender that
    /// opens its gate.
    fn loader(hold: Hold) -> (Loader, Receiver<Step>, Sender<()>) {
        let (log, steps) = mpsc::channel();
        let (open, gate) = mpsc::channel();
        let mut vfs = Vfs::new();
        vfs.register(Arc::new(Gated {
            local: LocalProvider::new(),
            hold,
            log,
            gate: Mutex::new(gate),
        }));
        (Loader::new(vfs), steps, open)
    }

    fn step(&self, step: Step) {
        let _ = self.log.send(step);
    }

    fn wait_at(&self, hold: Hold) {
        if self.hold == hold {
            // Bounded, so that a failing test cannot leave the worker waiting for ever.
            let _ = self.gate.lock().unwrap().recv_timeout(WAIT);
        }
    }
}

impl Drop for Gated {
    fn drop(&mut self) {
        self.step(Step::Dropped);
    }
}

/// Logs [`Step::WatchDropped`] when the watch it goes with is dropped.
struct WatchGuard(Sender<Step>);

impl Drop for WatchGuard {
    fn drop(&mut self) {
        let _ = self.0.send(Step::WatchDropped);
    }
}

impl Provider for Gated {
    fn scheme(&self) -> Scheme {
        self.local.scheme()
    }

    fn capabilities(&self, path: &VPath) -> Capabilities {
        self.step(Step::Capabilities);
        self.wait_at(Hold::Capabilities);
        self.local.capabilities(path)
    }

    fn list(
        &self,
        dir: &VPath,
        cancel: &CancelToken,
        sink: &mut dyn FnMut(Vec<Entry>),
    ) -> rf_core::Result<()> {
        let result = self.local.list(dir, cancel, sink).and_then(|()| {
            self.step(Step::Listing);
            self.wait_at(Hold::List);
            cancel.check()
        });
        self.step(Step::Listed(
            result.as_ref().copied().map_err(rf_core::Error::kind),
        ));
        result
    }

    fn stat(&self, path: &VPath) -> rf_core::Result<Entry> {
        self.local.stat(path)
    }

    fn create_dir(&self, path: &VPath) -> rf_core::Result<()> {
        self.local.create_dir(path)
    }

    fn create_file(&self, path: &VPath) -> rf_core::Result<()> {
        self.local.create_file(path)
    }

    fn rename(&self, from: &VPath, to: &VPath, mode: RenameMode) -> rf_core::Result<()> {
        self.local.rename(from, to, mode)
    }

    fn delete(&self, path: &VPath, mode: DeleteMode) -> rf_core::Result<Deleted> {
        self.local.delete(path, mode)
    }

    fn open_read(&self, path: &VPath) -> rf_core::Result<Box<dyn ReadStream>> {
        self.local.open_read(path)
    }

    fn open_write(&self, path: &VPath, mode: WriteMode) -> rf_core::Result<Box<dyn WriteStream>> {
        self.local.open_write(path, mode)
    }

    fn space(&self, path: &VPath) -> rf_core::Result<Option<DiskSpace>> {
        self.step(Step::Space);
        self.local.space(path)
    }

    fn watch(&self, dir: &VPath, sink: WatchSink) -> rf_core::Result<WatchHandle> {
        self.step(Step::Watch);
        let watch = self.local.watch(dir, sink)?;
        Ok(WatchHandle::new((watch, WatchGuard(self.log.clone()))))
    }
}

/// The steps in `log` up to the first that matches `wanted`, that one included.
fn steps_until(log: &Receiver<Step>, what: &str, wanted: impl Fn(&Step) -> bool) -> Vec<Step> {
    let deadline = Instant::now() + WAIT;
    let mut steps = Vec::new();
    loop {
        match log.recv_timeout(left(deadline, what)) {
            Ok(step) => {
                let done = wanted(&step);
                steps.push(step);
                if done {
                    return steps;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => panic!("the log ended before {what}"),
        }
    }
}

#[test]
fn a_ticket_dropped_before_the_watch_starts_opens_none() {
    let t = tempfile::tempdir().unwrap();
    let (loader, log, open) = Gated::loader(Hold::Capabilities);
    let (tx, rx) = mpsc::channel();
    let ticket = loader.request(request(local(t.path())), sender(&tx));
    drop((tx, loader));

    // The worker asks what the folder allows, which comes before the watch.
    steps_until(&log, "the capabilities", |step| *step == Step::Capabilities);
    drop(ticket);
    open.send(()).unwrap();
    // The worker ends without a watch, a listing or the free space.
    let rest = steps_until(&log, "the worker to end", |step| *step == Step::Dropped);
    assert_eq!(rest, [Step::Dropped]);
    assert_no_events(&rx);
}

#[test]
fn cancel_stops_the_listing_and_the_watch() {
    let t = tempfile::tempdir().unwrap();
    let (loader, log, open) = Gated::loader(Hold::List);
    let (tx, rx) = mpsc::channel();
    let ticket = loader.request(request(local(t.path())), sender(&tx));
    drop((tx, loader));

    // The watch comes first, then the listing.
    let before = steps_until(&log, "the listing", |step| *step == Step::Listing);
    assert_eq!(before, [Step::Capabilities, Step::Watch, Step::Listing]);
    ticket.cancel();
    // The watch is gone when the cancel returns.
    assert_eq!(log.try_recv(), Ok(Step::WatchDropped));
    open.send(()).unwrap();
    // The listing stops at its next check, and nothing more is asked of the provider.
    let rest = steps_until(&log, "the worker to end", |step| *step == Step::Dropped);
    assert_eq!(
        rest,
        [Step::Listed(Err(ErrorKind::Cancelled)), Step::Dropped]
    );
    assert_no_events(&rx);
    drop(ticket);
}

#[test]
fn a_folder_listing_has_only_folders_and_no_watch() {
    let t = tempfile::tempdir().unwrap();
    for dir in ["b10", "b2", "Alpha"] {
        std::fs::create_dir(t.path().join(dir)).unwrap();
    }
    std::fs::write(t.path().join("a.txt"), b"a").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(t.path().join("b2"), t.path().join("link")).unwrap();
    let (gated, log, open) = Gated::loader(Hold::List);
    // The gate is open from the start.
    open.send(()).unwrap();
    let (tx, rx) = mpsc::channel();
    let ticket = gated.list_folders(request(local(t.path())), sender(&tx));
    drop((tx, gated));

    let LoadEvent::Listed {
        generation,
        entries,
    } = recv_until(&rx, "the listing", |event| {
        matches!(event, LoadEvent::Listed { .. })
    })
    else {
        unreachable!("only a listing matches");
    };
    assert_eq!(generation, 1);
    // The folders, in natural order; no file, no link.
    let names: Vec<&OsStr> = entries.iter().map(|entry| entry.name.as_os_str()).collect();
    assert_eq!(names, ["Alpha", "b2", "b10"]);
    // The worker lists and ends: no watch, no free space.
    let steps = steps_until(&log, "the worker to end", |step| *step == Step::Dropped);
    assert_eq!(steps, [Step::Listing, Step::Listed(Ok(())), Step::Dropped]);
    drop(ticket);
    assert_no_events(&rx);

    // A folder that cannot be listed fails once.
    let (tx, rx) = mpsc::channel();
    let _ticket = loader().list_folders(request(local(&t.path().join("missing"))), sender(&tx));
    assert_eq!(
        recv_until(&rx, "the failure", |_| true),
        LoadEvent::Failed {
            generation: 1,
            kind: ErrorKind::NotFound,
        }
    );
}

/// What a [`Loader::list_names`] of `request` sent: the folders, how many more there are, and
/// whether links were left unexamined.
fn folders_of(loader: &Loader, request: NamesRequest) -> (Vec<FolderName>, usize, bool) {
    let generation = request.generation;
    let (tx, rx) = mpsc::channel();
    let _ticket = loader.list_names(request, sender(&tx));
    match recv_until(&rx, "the names", |_| true) {
        LoadEvent::Names {
            generation: sent,
            names,
            more,
            links_left,
        } => {
            assert_eq!(sent, generation);
            (names, more, links_left)
        }
        other => panic!("expected names, got {other:?}"),
    }
}

/// What a [`Loader::list_names`] of `request` sent: the names, and how many more there are.
fn names_of(loader: &Loader, request: NamesRequest) -> (Vec<String>, usize) {
    let (folders, more, links_left) = folders_of(loader, request);
    assert!(!links_left, "no link in these folders");
    let names = folders
        .iter()
        .map(|each| each.name.to_string_lossy().into_owned())
        .collect();
    (names, more)
}

#[test]
fn a_listing_of_names_keeps_the_folders_that_fit_and_counts_the_rest() {
    let t = tempfile::tempdir().unwrap();
    for dir in ["b10", "b2", "Alpha", "beta", "music"] {
        std::fs::create_dir(t.path().join(dir)).unwrap();
    }
    std::fs::write(t.path().join("b.txt"), b"a").unwrap();
    #[cfg(unix)]
    std::fs::create_dir(t.path().join(".cache")).unwrap();
    let request = |prefix: &str, filter: VisibilityFilter, limit: usize, os: Os| NamesRequest {
        generation: 7,
        folder: local(t.path()),
        prefix: prefix.to_owned(),
        filter,
        limit,
        os,
    };
    let shown = VisibilityFilter::default();
    let (gated, log, open) = Gated::loader(Hold::List);
    // The gate is open from the start.
    open.send(()).unwrap();
    // The folders, in natural order: no file, and no hidden folder while the panes hide them
    // (links: `a_listing_of_names_keeps_the_links_that_lead_to_folders`).
    assert_eq!(
        names_of(&gated, request("", shown, 100, Os::Other)),
        (strings(&["Alpha", "b2", "b10", "beta", "music"]), 0)
    );
    drop(gated);
    // The worker lists and ends: no watch, no free space.
    let steps = steps_until(&log, "the worker to end", |step| *step == Step::Dropped);
    assert_eq!(steps, [Step::Listing, Step::Listed(Ok(())), Step::Dropped]);

    // A prefix ignores case on Windows and macOS, and not elsewhere.
    let b = strings(&["b2", "b10", "beta"]);
    assert_eq!(
        names_of(&loader(), request("B", shown, 100, Os::Windows)),
        (b.clone(), 0)
    );
    assert_eq!(
        names_of(&loader(), request("B", shown, 100, Os::MacOs)),
        (b.clone(), 0)
    );
    assert_eq!(
        names_of(&loader(), request("B", shown, 100, Os::Other)),
        (Vec::new(), 0)
    );
    assert_eq!(
        names_of(&loader(), request("b", shown, 100, Os::Other)),
        (b, 0)
    );
    // At most the limit; the rest are counted.
    assert_eq!(
        names_of(&loader(), request("b", shown, 2, Os::Other)),
        (strings(&["b2", "b10"]), 1)
    );
    // Hidden folders count when the panes show them.
    #[cfg(unix)]
    {
        let hidden_too = VisibilityFilter {
            show_hidden: true,
            ..shown
        };
        let (names, _) = names_of(&loader(), request("", hidden_too, 100, Os::Other));
        assert!(names.contains(&".cache".to_owned()), "{names:?}");
    }

    // A folder that cannot be listed fails once.
    let (tx, rx) = mpsc::channel();
    let missing = NamesRequest {
        folder: local(&t.path().join("missing")),
        ..request("", shown, 100, Os::Other)
    };
    let _ticket = loader().list_names(missing, sender(&tx));
    assert_eq!(
        recv_until(&rx, "the failure", |_| true),
        LoadEvent::Failed {
            generation: 7,
            kind: ErrorKind::NotFound,
        }
    );
}

#[test]
fn a_listing_of_names_ignores_the_unicode_form_on_macos() {
    use rf_ui::loader::name_starts_with;

    // A folder named in decomposed Hangul (NFD, as HFS+ and some Mac apps write it), and the
    // composed start the path field gets from the input method (NFC).
    let t = tempfile::tempdir().unwrap();
    let nfd = "\u{1112}\u{1161}\u{11ab}\u{1100}\u{1173}\u{11af} 문서";
    std::fs::create_dir(t.path().join(nfd)).unwrap();
    std::fs::create_dir(t.path().join("other")).unwrap();
    let request = |os: Os| NamesRequest {
        generation: 7,
        folder: local(t.path()),
        prefix: "한글".to_owned(),
        filter: VisibilityFilter::default(),
        limit: 100,
        os,
    };
    assert_eq!(
        names_of(&loader(), request(Os::MacOs)),
        (strings(&[nfd]), 0)
    );
    for os in [Os::Windows, Os::Other] {
        assert_eq!(names_of(&loader(), request(os)), (Vec::new(), 0), "{os:?}");
    }
    // The address bar's own test of a name it has, each way round.
    assert!(name_starts_with(OsStr::new(nfd), "한글", Os::MacOs));
    assert!(name_starts_with(
        OsStr::new("한글 문서"),
        "\u{1112}\u{1161}\u{11ab}",
        Os::MacOs
    ));
    assert!(!name_starts_with(OsStr::new(nfd), "한글", Os::Windows));
    assert!(!name_starts_with(OsStr::new(nfd), "한글", Os::Other));
}

#[test]
fn a_cancelled_listing_of_names_sends_nothing() {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir(t.path().join("docs")).unwrap();
    let (loader, log, open) = Gated::loader(Hold::List);
    let (tx, rx) = mpsc::channel();
    let request = NamesRequest {
        generation: 1,
        folder: local(t.path()),
        prefix: String::new(),
        filter: VisibilityFilter::default(),
        limit: 10,
        os: Os::CURRENT,
    };
    let ticket = loader.list_names(request, sender(&tx));
    drop((tx, loader));
    // No watch: the listing comes first.
    let before = steps_until(&log, "the listing", |step| *step == Step::Listing);
    assert_eq!(before, [Step::Listing]);
    // The text changed, or the list closed: the ticket goes.
    drop(ticket);
    open.send(()).unwrap();
    let rest = steps_until(&log, "the worker to end", |step| *step == Step::Dropped);
    assert_eq!(
        rest,
        [Step::Listed(Err(ErrorKind::Cancelled)), Step::Dropped]
    );
    assert_no_events(&rx);
}

#[cfg(unix)]
#[test]
fn a_listing_of_names_keeps_the_links_that_lead_to_folders() {
    use std::os::unix::fs::symlink;

    let t = tempfile::tempdir().unwrap();
    for dir in ["docs", "music"] {
        std::fs::create_dir(t.path().join(dir)).unwrap();
    }
    std::fs::write(t.path().join("a.txt"), b"a").unwrap();
    symlink(t.path().join("docs"), t.path().join("docs link")).unwrap();
    symlink(t.path().join("a.txt"), t.path().join("file link")).unwrap();
    symlink(t.path().join("missing"), t.path().join("broken link")).unwrap();
    let request = |prefix: &str, limit: usize| NamesRequest {
        generation: 3,
        folder: local(t.path()),
        prefix: prefix.to_owned(),
        filter: VisibilityFilter::default(),
        limit,
        os: Os::Other,
    };
    let link = |name: &str| FolderName {
        name: name.into(),
        link: true,
    };
    // A link that leads to a folder is listed among the folders by its name, as a link; one to
    // a file or to nothing is not.
    assert_eq!(
        folders_of(&loader(), request("", 100)),
        (
            vec![
                FolderName::folder("docs"),
                link("docs link"),
                FolderName::folder("music"),
            ],
            0,
            false
        )
    );
    // Past the limit a link is not followed: the listing says links were left unexamined. A
    // folder past it is counted.
    assert_eq!(
        folders_of(&loader(), request("d", 1)),
        (vec![FolderName::folder("docs")], 0, true)
    );
    assert_eq!(
        folders_of(&loader(), request("", 1)),
        (vec![FolderName::folder("docs")], 1, true)
    );
    assert_eq!(
        folders_of(&loader(), request("m", 1)),
        (vec![FolderName::folder("music")], 0, false)
    );
}

#[cfg(unix)]
#[test]
fn a_listing_of_names_follows_at_most_twice_its_limit_of_links() {
    use std::os::unix::fs::symlink;

    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("a.txt"), b"a").unwrap();
    for name in ["a1", "a2", "a3"] {
        symlink(t.path().join("a.txt"), t.path().join(name)).unwrap();
    }
    std::fs::create_dir(t.path().join("b")).unwrap();
    let request = NamesRequest {
        generation: 4,
        folder: local(t.path()),
        prefix: String::new(),
        filter: VisibilityFilter::default(),
        limit: 1,
        os: Os::Other,
    };
    // Two links to files are followed (twice the limit), the third is left; the folder after
    // them is listed all the same.
    assert_eq!(
        folders_of(&loader(), request),
        (vec![FolderName::folder("b")], 0, true)
    );
}

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|name| (*name).to_owned()).collect()
}

#[cfg(unix)]
#[test]
fn links_open_by_what_they_lead_to() {
    use rf_ui::loader::Followed;
    use rf_ui::pane::OpenAction;

    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir(t.path().join("dir")).unwrap();
    std::fs::write(t.path().join("file"), b"x").unwrap();
    std::os::unix::fs::symlink("dir", t.path().join("to-dir")).unwrap();
    std::os::unix::fs::symlink("file", t.path().join("to-file")).unwrap();
    std::os::unix::fs::symlink("nothing", t.path().join("dangling")).unwrap();
    let at = |name: &str| local(&t.path().join(name));

    let loader = loader();
    let (tx, rx) = mpsc::channel();
    for (generation, name) in [(1, "to-dir"), (2, "to-file"), (3, "dangling")] {
        let tx = tx.clone();
        loader.follow(generation, at(name), move |followed| {
            let _ = tx.send((thread::current().id(), followed));
        });
    }
    let mut results: Vec<(ThreadId, Followed)> = (0..3)
        .map(|_| recv_until(&rx, "a link's target", |_| true))
        .collect();
    // Each result comes from a worker thread, with the generation it was asked with.
    assert!(results.iter().all(|(on, _)| *on != thread::current().id()));
    results.sort_by_key(|(_, followed)| followed.generation);
    let results: Vec<Followed> = results.into_iter().map(|(_, followed)| followed).collect();
    assert_eq!(
        results,
        [
            Followed {
                generation: 1,
                result: Ok(OpenAction::Navigate(at("to-dir"))),
            },
            Followed {
                generation: 2,
                result: Ok(OpenAction::OpenFile(at("to-file"))),
            },
            Followed {
                generation: 3,
                result: Err(ErrorKind::NotFound),
            },
        ]
    );
}

#[test]
fn inspect_target_tells_folder_room_and_volume() {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir(t.path().join("from")).unwrap();
    std::fs::create_dir(t.path().join("to")).unwrap();
    std::fs::write(t.path().join("notes.txt"), b"x").unwrap();
    let at = |name: &str| local(&t.path().join(name));
    let loader = loader();

    // A folder beside the items' folder: on its volume, with room and writable.
    let facts = loader.inspect_target(&at("to"), &at("from"));
    assert_eq!(facts.folder, Ok(()));
    assert!(facts.writable);
    assert!(facts.available.is_some_and(|room| room > 0), "{facts:?}");
    assert!(facts.same_volume, "{facts:?}");

    // A file and nothing at all are no folders, and tell nothing more.
    let file = loader.inspect_target(&at("notes.txt"), &at("from"));
    assert_eq!(file.folder, Err(ErrorKind::NotADirectory));
    assert!(!file.writable && file.available.is_none() && !file.same_volume);
    let gone = loader.inspect_target(&at("gone"), &at("from"));
    assert_eq!(gone.folder, Err(ErrorKind::NotFound));

    // A link to a folder is the folder.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("to", t.path().join("to-link")).unwrap();
        let linked = loader.inspect_target(&at("to-link"), &at("from"));
        assert_eq!(linked.folder, Ok(()));
        assert!(linked.same_volume);
    }
}

#[test]
fn a_folder_of_the_last_run_is_there_gone_or_offline() {
    use rf_ui::loader::{Looked, holds_volumes};
    use rf_ui::settings::Found;

    let dir = tempfile::tempdir().expect("a temp dir");
    let here = dir.path().join("here");
    std::fs::create_dir(&here).expect("made");
    std::fs::write(dir.path().join("file"), "x").expect("written");
    let loader = loader();

    assert_eq!(loader.look_at(&local(&here)), Found::Folder);
    // Its parent is there: it was removed.
    assert_eq!(loader.look_at(&local(&here.join("gone"))), Found::Gone);
    assert_eq!(
        loader.look_at(&local(&dir.path().join("a/b/c"))),
        Found::Gone
    );
    // A file where the folder was is no folder.
    assert_eq!(
        loader.look_at(&local(&dir.path().join("file"))),
        Found::Gone
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&here, dir.path().join("link")).expect("linked");
        assert_eq!(
            loader.look_at(&local(&dir.path().join("link"))),
            Found::Folder
        );
    }

    // A collection is on no drive that could be away: its tab comes back as it was.
    assert_eq!(
        loader.look_at(&rf_ui::collections::collection_path("여행")),
        Found::Folder
    );

    // A request from outside (WINX-05) opens a folder, or the folder of another item, which it
    // selects there; nothing at all is gone.
    assert_eq!(loader.look_at_asked(&local(&here)), Looked::Folder);
    assert_eq!(
        loader.look_at_asked(&local(&dir.path().join("file"))),
        Looked::Item
    );
    assert_eq!(
        loader.look_at_asked(&local(&here.join("gone"))),
        Looked::Gone
    );

    // Right below where the system mounts volumes, a missing folder is a volume not there.
    for mounts in ["/Volumes", "/media", "/media/kim", "/run/media/kim", "/mnt"] {
        assert!(holds_volumes(Path::new(mounts)), "{mounts}");
    }
    for other in [
        "/",
        "/home/kim",
        "/media/kim/USB",
        "/run",
        "/run/media",
        "Volumes",
    ] {
        assert!(!holds_volumes(Path::new(other)), "{other}");
    }
}

#[test]
fn a_volume_is_not_there_when_the_folders_that_hold_it_are_missing_too() {
    use rf_ui::loader::volume_not_there;

    let not_there =
        |path: &str, nearest: &str| volume_not_there(Path::new(path), Path::new(nearest));
    // The nearest folder there is where the volumes go: the volume is not there.
    assert!(not_there("/Volumes/USB/docs", "/Volumes"));
    assert!(not_there("/run/media/kim/USB/docs", "/run/media/kim"));
    // After a restart `/run/media/kim` is made only once a volume is: a folder above where
    // the volumes go is the nearest one there.
    assert!(not_there("/run/media/kim/USB/docs", "/run/media"));
    assert!(not_there("/run/media/kim/USB", "/run"));
    assert!(not_there("/media/kim/USB/docs", "/media"));
    assert!(not_there("/mnt/nas/share", "/"));
    // The volume is there, and the folder on it is gone.
    assert!(!not_there("/run/media/kim/USB/docs", "/run/media/kim/USB"));
    assert!(!not_there("/Volumes/USB/a/b", "/Volumes/USB/a"));
    // Nowhere near where the volumes go.
    assert!(!not_there("/home/kim/docs", "/home"));
    assert!(!not_there("/run/user/docs", "/run"));
}

#[test]
fn a_look_at_a_copy_is_the_one_the_delete_of_copies_makes() {
    use rf_jobs::{Compared, CopyFound};

    let dir = tempfile::TempDir::new().expect("a temporary folder");
    let (src, dst) = (dir.path().join("src"), dir.path().join("dst"));
    let at = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    for folder in [&src, &dst] {
        std::fs::create_dir(folder).expect("a folder");
        let path = folder.join("a.txt");
        std::fs::write(&path, "AAAA").expect("a test file");
        std::fs::File::options()
            .write(true)
            .open(&path)
            .and_then(|file| file.set_modified(at))
            .expect("the time is set");
    }
    let copy = local(&dst.join("a.txt"));
    let entry = LocalProvider::new().stat(&copy).expect("the copy is there");
    let made = rf_jobs::CreatedItem::from_entry(copy, &entry);
    let (loader, go_on) = (loader(), CancelToken::new());
    let original = local(&src.join("a.txt"));
    // rf-jobs' look, which the delete of copies runs again before it deletes a copy.
    assert_eq!(
        loader.check_copy(&made, None, &original, &go_on),
        CopyFound::SAME
    );
    std::fs::write(src.join("a.txt"), "changed").expect("written");
    assert_eq!(
        loader.check_copy(&made, None, &original, &go_on),
        CopyFound {
            copy: Compared::Same,
            original: Compared::Changed,
        }
    );
}

#[test]
fn a_newer_look_at_copies_stops_the_one_before() {
    use rf_ui::loader::CopyChecks;

    let mut checks = CopyChecks::default();
    let first = checks.start();
    assert!(!first.is_cancelled());
    // A newer check replaces it: its answer would be dropped, so it stops looking.
    let second = checks.start();
    assert!(first.is_cancelled());
    assert!(!second.is_cancelled());
    // The app ends: the look under way stops, and so does any that starts after.
    checks.stop();
    assert!(second.is_cancelled());
    assert!(checks.start().is_cancelled());
}

/// The names of the rows, `/` between the folders on every system.
fn below(rows: &[Row]) -> Vec<String> {
    rows.iter()
        .map(|row| {
            let parts: Vec<_> = Path::new(&row.name)
                .iter()
                .map(|part| part.to_string_lossy().into_owned())
                .collect();
            parts.join("/")
        })
        .collect()
}

/// A flat view through a real pane and loader: every file below the folder, then what a job did
/// to some of them, looked at again by [`Loader::recheck`].
#[test]
fn a_flat_view_lists_every_file_below_and_follows_what_the_app_did() {
    let t = tempfile::tempdir().unwrap();
    for (name, text) in [
        ("1/report.txt", "one"),
        ("2/report.txt", "two"),
        ("x.txt", "x"),
    ] {
        let path = t.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let folder = local(t.path());
    let (mut pane, _) = Pane::new(folder.clone(), VisibilityFilter::default());
    let request = pane.tabs_mut()[0].show_deep(Asked::Flat(Flat::Files));
    let generation = request.generation;
    let (tx, rx) = mpsc::channel();
    let loader = loader();
    let _ticket = loader.request(request, sender(&tx));
    let deadline = Instant::now() + WAIT;
    while pane.active_tab().walking() {
        let event = rx
            .recv_timeout(left(deadline, "the end of the walk"))
            .expect("an event");
        pane.handle(event);
    }
    let shown = |pane: &Pane| below(pane.active_tab().visible());
    assert_eq!(shown(&pane), ["1/report.txt", "2/report.txt", "x.txt"]);

    // One is moved away and another renamed: the app looks at those again, and at no others (a
    // file another app adds shows after F5).
    std::fs::remove_file(t.path().join("1").join("report.txt")).unwrap();
    std::fs::rename(
        t.path().join("2").join("report.txt"),
        t.path().join("2").join("summary.txt"),
    )
    .unwrap();
    std::fs::write(t.path().join("new.txt"), "new").unwrap();
    let at = |month: &str, name: &str| {
        folder
            .join(month)
            .and_then(|path| path.join(name))
            .expect("a name")
    };
    let asked = pane.tabs_mut()[0]
        .recheck(&[
            (at("1", "report.txt"), None),
            (at("2", "summary.txt"), Some(at("2", "report.txt"))),
            (at("2", "report.txt"), None),
        ])
        .expect("three items of the list");
    assert_eq!(loader.recheck(&asked, &CancelToken::new()).len(), 3);
    let stopped = CancelToken::new();
    stopped.cancel();
    assert_eq!(loader.recheck(&asked, &stopped), []);
    let changes = loader.recheck(&asked, &CancelToken::new());
    pane.handle(LoadEvent::Rechecked {
        generation,
        changes,
    });
    assert_eq!(pane.tabs_mut()[0].looked(), None);
    assert_eq!(shown(&pane), ["2/summary.txt", "x.txt"]);

    // A whole folder goes, and its rows with it.
    std::fs::remove_dir_all(t.path().join("2")).unwrap();
    let asked = pane.tabs_mut()[0]
        .recheck(&[(folder.join("2").expect("a name"), None)])
        .expect("a folder with rows of the list");
    let changes = loader.recheck(&asked, &CancelToken::new());
    pane.handle(LoadEvent::Rechecked {
        generation,
        changes,
    });
    assert_eq!(pane.tabs_mut()[0].looked(), None);
    assert_eq!(shown(&pane), ["x.txt"]);

    // Only the case of a name changes. Where case does not count, the disk still finds the item
    // under its old name (here: a file of that name, on the disks that tell the two apart).
    std::fs::rename(t.path().join("x.txt"), t.path().join("X.txt")).unwrap();
    std::fs::write(t.path().join("x.txt"), "x").unwrap();
    let (was, is) = (
        folder.join("x.txt").expect("a name"),
        folder.join("X.txt").expect("a name"),
    );
    let asked = pane.tabs_mut()[0]
        .recheck(&[(is, Some(was.clone())), (was, None)])
        .expect("an item of the list");
    let changes = loader.recheck(&asked, &CancelToken::new());
    pane.handle(LoadEvent::Rechecked {
        generation,
        changes,
    });
    assert_eq!(shown(&pane), ["X.txt"]);
}

/// A search from the fields of its window to the rows of the list, over real files: by name, kind
/// and content at once, without the folders left out; and a found item a job renamed stays in the
/// list though its name is no longer one the search finds.
#[test]
fn a_search_finds_by_its_fields_and_keeps_what_the_app_renamed() {
    let t = tempfile::tempdir().unwrap();
    for (name, text) in [
        ("1/report.txt", "the MEETING of March"),
        ("2/report.md", "nothing of it"),
        ("2/report.jpg", "a meeting"),
        ("3/notes.txt", "a meeting"),
        ("skip/report.txt", "a meeting"),
        ("4/deep/report.txt", "a meeting"),
    ] {
        let path = t.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let form = SearchForm {
        name: "report".into(),
        content: "meeting".into(),
        kind: SearchKind::Documents,
        // Not today: a file written right before midnight is of yesterday right after it.
        from: "7 days ago".into(),
        size_max: "1 KB".into(),
        depth: "1".into(),
        excluded: "SKIP".into(),
        ..SearchForm::default()
    };
    let search = form
        .read(&rf_ui::search::now(&jiff::tz::TimeZone::system()))
        .expect("a search");
    let folder = local(t.path());
    let (mut pane, _) = Pane::new(folder.clone(), VisibilityFilter::default());
    let request = pane.tabs_mut()[0].show_deep(Asked::Search(Arc::new(search)));
    let generation = request.generation;
    let (tx, rx) = mpsc::channel();
    let loader = loader();
    let _ticket = loader.request(request, sender(&tx));
    let deadline = Instant::now() + WAIT;
    while pane.active_tab().walking() {
        let event = rx
            .recv_timeout(left(deadline, "the end of the walk"))
            .expect("an event");
        pane.handle(event);
    }
    assert_eq!(below(pane.active_tab().visible()), ["1/report.txt"]);

    let first = folder.join("1").expect("a name");
    std::fs::rename(
        t.path().join("1").join("report.txt"),
        t.path().join("1").join("march.txt"),
    )
    .unwrap();
    let (was, is) = (
        first.join("report.txt").expect("a name"),
        first.join("march.txt").expect("a name"),
    );
    let asked = pane.tabs_mut()[0]
        .recheck(&[(is, Some(was.clone())), (was, None)])
        .expect("an item of the list");
    let changes = loader.recheck(&asked, &CancelToken::new());
    pane.handle(LoadEvent::Changes {
        generation,
        changes,
    });
    assert_eq!(below(pane.active_tab().visible()), ["1/march.txt"]);
}

// ------------------------------------------------------------------------------------------------
// Archives.

/// A ZIP of `items`, each locked with `password` if there is one.
fn zip_of(items: &[(&str, &[u8])], password: Option<&str>) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in items {
        let plain = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        let options = match password {
            Some(password) => plain.with_aes_encryption(zip::AesMode::Aes256, password),
            None => plain,
        };
        zip.start_file(*name, options).expect("a name");
        zip.write_all(bytes).expect("written");
    }
    zip.finish().expect("a zip").into_inner()
}

/// The names a listing of `path` gives, and the address it was of where that is another one.
fn names_at(loader: &Loader, path: VPath) -> (Vec<String>, Option<VPath>) {
    let (tx, rx) = mpsc::channel();
    let _ticket = loader.request(request(path), sender(&tx));
    let mut inside = None;
    loop {
        match rx.recv_timeout(WAIT).expect("a listing") {
            LoadEvent::Inside { path, .. } => inside = Some(path),
            LoadEvent::Listed { entries, .. } => {
                let name = |entry: &Entry| entry.name.to_string_lossy().into_owned();
                return (entries.iter().map(name).collect(), inside);
            }
            LoadEvent::Failed { kind, .. } => panic!("not listed: {kind:?}"),
            _ => {}
        }
    }
}

#[test]
fn a_typed_path_into_an_archive_opens_it() {
    let dir = tempfile::tempdir().expect("a folder");
    let photos = zip_of(&[("여름/바다.jpg", b"1"), ("읽어.txt", b"2")], None);
    let both = zip_of(&[("안/사진.zip", &photos), ("a.txt", b"3")], None);
    std::fs::write(dir.path().join("모음.zip"), both).expect("written");
    let loader = Loader::new(Files::new(&dir.path().join("temp")).all());

    let file = local(dir.path()).join("모음.zip").expect("a name");
    let typed = |rest: &[&str]| {
        rest.iter()
            .fold(file.clone(), |at, name| at.join(name).expect("a name"))
    };
    let root = VPath::archive(&file);
    let (names, inside) = names_at(&loader, typed(&[]));
    assert_eq!(
        (names, inside),
        (vec!["안".into(), "a.txt".into()], Some(root.clone()))
    );
    let folder = root.join("안").expect("a name");
    let (names, inside) = names_at(&loader, typed(&["안"]));
    assert_eq!(
        (names, inside),
        (vec!["사진.zip".into()], Some(folder.clone()))
    );
    // On into the archive in it.
    let deeper = VPath::archive(&folder.join("사진.zip").expect("a name"));
    let summer = deeper.join("여름").expect("a name");
    let (names, inside) = names_at(&loader, typed(&["안", "사진.zip", "여름"]));
    assert_eq!(
        (names, inside),
        (vec!["바다.jpg".into()], Some(summer.clone()))
    );
    // Its own address needs no finding.
    assert_eq!(
        names_at(&loader, summer.clone()),
        (vec!["바다.jpg".into()], None)
    );

    // What is not there is not, in or out of an archive.
    for rest in [&["없음"][..], &["안", "없음.zip", "a"][..]] {
        let (tx, rx) = mpsc::channel();
        let _ticket = loader.request(request(typed(rest)), sender(&tx));
        let end = recv_until(&rx, "the failure", |event| {
            matches!(event, LoadEvent::Failed { .. })
        });
        assert!(
            matches!(
                end,
                LoadEvent::Failed {
                    kind: ErrorKind::NotFound,
                    ..
                }
            ),
            "{rest:?}: {end:?}"
        );
    }

    // Where a tab goes from a place in it: the nearest that is there, out of the archive too.
    assert_eq!(loader.look_at(&summer), Found::Folder);
    let lost = summer.join("2024").expect("a name");
    assert_eq!(loader.look_at(&lost), Found::Gone);
    assert_eq!(loader.nearest_existing_parent(&lost), Some(summer.clone()));
    std::fs::remove_file(dir.path().join("모음.zip")).expect("removed");
    // One provider takes a file it has just looked at for the same for a moment.
    let loader = Loader::new(Files::new(&dir.path().join("temp")).all());
    assert_eq!(loader.look_at(&summer), Found::Gone);
    assert_eq!(
        loader.nearest_existing_parent(&summer),
        Some(local(dir.path()))
    );
}

/// Whether the archive that `path` is in was told to take changes, before its list came.
fn changes_at(loader: &Loader, path: &VPath) -> (VPath, bool) {
    let (tx, rx) = mpsc::channel();
    let _ticket = loader.request(request(path.clone()), sender(&tx));
    let told = recv_until(&rx, "what is known of the archive", |event| {
        matches!(
            event,
            LoadEvent::Archive { .. } | LoadEvent::Listed { .. } | LoadEvent::Failed { .. }
        )
    });
    let LoadEvent::Archive { file, changes, .. } = told else {
        panic!("{path}: {told:?}");
    };
    (file, changes)
}

#[test]
fn a_listing_tells_whether_its_archive_takes_changes() {
    let dir = tempfile::tempdir().expect("a folder");
    let photos = zip_of(&[("여름/바다.jpg", b"1")], None);
    let zip = zip_of(&[("안/사진.zip", &photos), ("a.txt", b"3")], None);
    std::fs::write(dir.path().join("모음.zip"), zip).expect("written");
    let mut tar = vec![0; 1024];
    tar[..5].copy_from_slice(b"a.txt");
    tar[100..107].copy_from_slice(b"0000644");
    tar[124..135].copy_from_slice(b"00000000000");
    tar[136..147].copy_from_slice(b"00000000000");
    tar[148..156].copy_from_slice(b"        ");
    let sum: u32 = tar[..512].iter().map(|byte| u32::from(*byte)).sum();
    tar[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    tar.extend([0; 1024]);
    std::fs::write(dir.path().join("b.tar"), tar).expect("written");
    let loader = Loader::new(Files::new(&dir.path().join("temp")).all());

    let file = |name: &str| local(dir.path()).join(name).expect("a name");
    let zip = file("모음.zip");
    let inner = VPath::archive(&zip).join("안").expect("a name");
    assert_eq!(changes_at(&loader, &inner), (zip.clone(), true));
    // One in another archive is only read, and so is a format this app does not change.
    let nested = inner.join("사진.zip").expect("a name");
    let place = VPath::archive(&nested);
    assert_eq!(changes_at(&loader, &place), (nested, false));
    let tar = file("b.tar");
    assert_eq!(changes_at(&loader, &VPath::archive(&tar)), (tar, false));

    // A list of what is below a folder tells it as well, also when nothing is there.
    let walked = |path: &VPath, text: &str| {
        let (mut pane, _) = Pane::new(path.clone(), VisibilityFilter::default());
        let form = SearchForm {
            name: text.into(),
            ..SearchForm::default()
        };
        let search = form
            .read(&rf_ui::search::now(&jiff::tz::TimeZone::UTC))
            .expect("a search");
        let asked = pane.tabs_mut()[0].show_deep(Asked::Search(Arc::new(search)));
        let (tx, rx) = mpsc::channel();
        let _ticket = loader.request(asked, sender(&tx));
        recv_until(&rx, "what is known of the archive", |event| {
            let ends = matches!(event, LoadEvent::Found { done: Some(_), .. });
            ends || matches!(event, LoadEvent::Archive { .. } | LoadEvent::Failed { .. })
        })
    };
    for text in ["사진", "없는 이름"] {
        let told = walked(&VPath::archive(&zip), text);
        let LoadEvent::Archive { file, changes, .. } = &told else {
            panic!("{text}: {told:?}");
        };
        assert_eq!((file, *changes), (&zip, true));
    }

    // A folder of the disk tells nothing of the kind.
    let (tx, rx) = mpsc::channel();
    let _ticket = loader.request(request(local(dir.path())), sender(&tx));
    let first = recv_until(&rx, "the list", |event| {
        matches!(event, LoadEvent::Archive { .. } | LoadEvent::Listed { .. })
    });
    assert!(matches!(first, LoadEvent::Listed { .. }), "{first:?}");
}

/// The picker takes a path that goes on into an archive, as it shows one itself.
#[test]
fn a_typed_path_that_goes_on_into_an_archive_is_looked_at_there() {
    let dir = tempfile::tempdir().expect("a folder");
    let zip = zip_of(&[("안/a.txt", b"3")], None);
    std::fs::write(dir.path().join("모음.zip"), zip).expect("written");
    let loader = Loader::new(Files::new(&dir.path().join("temp")).all());
    let here = local(dir.path());
    let file = here.join("모음.zip").expect("a name");
    let root = VPath::archive(&file);
    for (typed, there, folder) in [
        ("모음.zip", root.clone(), Ok(())),
        ("모음.zip/안", root.join("안").expect("a name"), Ok(())),
    ] {
        let typed = local(&dir.path().join(typed));
        let (path, facts) = loader.inspect_typed(typed, &here);
        assert_eq!((path, facts.folder), (there, folder));
        assert!(facts.writable);
    }
    // What is nowhere is not there under the path that was typed.
    let gone = here.join("없음").expect("a name");
    let (path, facts) = loader.inspect_typed(gone.clone(), &here);
    assert_eq!((path, facts.folder), (gone, Err(ErrorKind::NotFound)));
}

#[test]
fn a_file_of_an_archive_is_copied_out_to_be_opened() {
    let dir = tempfile::tempdir().expect("a folder");
    let photos = zip_of(&[("여름/읽어.txt", b"text")], None);
    let both = zip_of(&[("안/사진.zip", &photos)], None);
    std::fs::write(dir.path().join("모음.zip"), both).expect("written");
    let files = Files::new(&dir.path().join("temp"));
    let folder = files.folder_for_copy().expect("a folder");
    let below = |at: VPath, names: &[&str]| {
        names
            .iter()
            .fold(at, |at, name| at.join(name).expect("a name"))
    };
    let zip = VPath::archive(&below(local(dir.path()), &["모음.zip"]));
    let inner = VPath::archive(&below(zip, &["안", "사진.zip"]));
    let file = below(inner, &["여름", "읽어.txt"]);

    let (engine, events) =
        JobEngine::start(EngineConfig::new(files.all(), Arc::new(NonInteractive)));
    let spec = TransferSpec::copy_to_open(&file, &local(&folder)).expect("a copy");
    let id = engine.submit(JobSpec::Transfer(spec));
    let report = wait_finished(&events, id, WAIT);
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    let copy = folder.join("읽어.txt");
    assert_eq!(report.outputs, [local(&copy)]);
    assert_eq!(std::fs::read(&copy).expect("the copy"), b"text");
    assert_eq!(report.undo, None);
    assert!(engine.shutdown(WAIT));
    files.delete_copies();
    assert!(!folder.exists());
}

#[test]
fn a_locked_archive_says_what_its_password_unlocks() {
    // The list itself is locked, with the password `secret`.
    let dir = tempfile::tempdir().expect("a folder");
    let bytes = include_bytes!("../../rf-archive/tests/data/7z/hidden.7z");
    std::fs::write(dir.path().join("a.7z"), bytes).expect("written");
    let files = Files::new(&dir.path().join("temp"));
    let loader = Loader::new(files.all());
    let file = local(dir.path()).join("a.7z").expect("a name");

    let (tx, rx) = mpsc::channel();
    let ticket = loader.request(request(file.clone()), sender(&tx));
    let end = recv_until(&rx, "the locked list", |event| {
        matches!(event, LoadEvent::Failed { .. } | LoadEvent::Locked { .. })
    });
    let LoadEvent::Locked { path, .. } = end else {
        panic!("a locked list, got {end:?}");
    };
    assert_eq!(path, VPath::archive(&file));
    drop(ticket);
    assert_eq!(
        loader.look_at(&path),
        Found::Folder,
        "only its password tells"
    );

    let wrong = files.archives().unlock(&path, &Password::new("x"));
    assert_eq!(
        wrong.map_err(|error| error.kind()),
        Err(ErrorKind::PasswordWrong)
    );
    files
        .archives()
        .unlock(&path, &Password::new("secret"))
        .expect("the right one");
    assert_ne!(names_at(&loader, path).0, Vec::<String>::new());
}
