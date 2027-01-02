//! Jobs on servers: what is waited for, what goes on after the line broke, what must never be lost, and
//! what a start of the app leaves alone. The servers are false ones in memory, and for them no time goes by
//! but what a test lets pass.

mod common;

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use common::{at, mtime, set_mtime, v};
use rf_core::{ErrorKind, RemoteProblem, Scheme, VPath};
use rf_jobs::testkit::{
    ResolverCall, ScriptedResolver, shutdown_with_grace, temp_files, wait_finished, wait_for,
};
use rf_jobs::{
    Checkpoints, ConflictPolicy, DeleteMethod, DeleteSpec, EngineConfig, ErrorPolicy,
    FailureReason, IncompleteJob, ItemFailure, JobEngine, JobEvent, JobId, JobReport, JobSpec,
    JobState, NewName, NonInteractive, Outcome, PasswordAsk, Patience, Resolver, TransferMode,
    TransferOptions, TransferSpec, Verify, temp_job,
};
use rf_remote::profile::{Print, ProfileId};
use rf_remote::provider::{Book, RemoteProvider};
use rf_remote::testkit::{Away, FalseServer, FalseServers, Habit, PASSWORD, Shelf};
use rf_vfs::{CancelToken, Password, Provider, Vfs};

const WAIT: Duration = Duration::from_secs(60);
const MIB: usize = 1 << 20;
/// What a false server takes and gives at a time.
const PIECE: usize = 64 * 1024;
/// A file that the journal notes how far it is of, as all from 2 MiB on here.
const LARGE: usize = 8 * MIB + 123;
const HASTE: Patience = Patience {
    look: Duration::from_millis(5),
    settle: Duration::from_millis(40),
};

/// The server `nas` and a folder here.
struct Desk {
    dir: tempfile::TempDir,
    servers: FalseServers,
    nas: FalseServer,
    shelf: Arc<Shelf>,
    id: ProfileId,
}

impl Desk {
    fn new() -> Desk {
        Desk::with(FalseServers::default())
    }

    fn with(servers: FalseServers) -> Desk {
        let (shelf, id) = Shelf::with("nas");
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("here")).unwrap();
        Desk {
            nas: servers.server("nas"),
            dir,
            servers,
            shelf,
            id,
        }
    }

    fn here(&self, name: &str) -> PathBuf {
        self.dir.path().join("here").join(name)
    }

    /// Puts a file in the folder here, as old as those on the servers.
    fn put(&self, name: &str, content: &[u8]) -> PathBuf {
        let path = self.here(name);
        std::fs::write(&path, content).unwrap();
        set_mtime(&path, 1_700_000_000);
        path
    }

    fn at(&self, path: &str) -> VPath {
        let names: Vec<&str> = path.split('/').filter(|name| !name.is_empty()).collect();
        VPath::new(Scheme::Remote, self.id.as_str(), &names).unwrap()
    }

    fn root(&self) -> VPath {
        self.at("")
    }

    /// One start of the app.
    fn start(&self) -> App {
        self.start_with(Arc::new(NonInteractive))
    }

    fn start_with(&self, resolver: Arc<dyn Resolver>) -> App {
        let provider = self.servers.provider(Arc::clone(&self.shelf) as _);
        let mut vfs = Vfs::with_local();
        vfs.register(Arc::clone(&provider) as _);
        let mut config =
            EngineConfig::new(vfs, resolver).with_journal(self.dir.path().join("state"));
        config.patience = HASTE;
        config.checkpoints = Checkpoints {
            from: 2 * MIB as u64,
            bytes: MIB as u64,
            time: Duration::ZERO,
        };
        let (engine, events) = JobEngine::start(config);
        let is_recovered = |event: &JobEvent| matches!(event, JobEvent::Recovered { .. });
        let JobEvent::Recovered { jobs, .. } = wait_for(&events, WAIT, is_recovered) else {
            unreachable!()
        };
        App {
            engine,
            events,
            provider,
            recovered: jobs,
        }
    }

    /// From now on the password is kept nowhere, as where the system has no store for it: each start asks.
    fn keeps_no_password(&self) {
        let profile = self.shelf.profile(&self.id).unwrap();
        self.shelf.save(&profile, None);
    }

    /// Runs `job` until its server is gone at the `nth` command of that name, and ends the app then. After
    /// that the server is back.
    fn cut_off(&self, job: JobSpec, command: &'static str, nth: usize) {
        self.at_command(command, nth, |nas| nas.go_away(Away::NoName));
        let app = self.start();
        app.engine.submit(job);
        app.waits();
        app.close();
        self.come_back();
        self.nas.watch(|_| {});
        self.nas.commands();
    }

    /// The server is there again, and has been left alone long enough to be asked once more.
    fn come_back(&self) {
        self.nas.come_back();
        self.servers.let_pass(Duration::from_secs(60));
    }

    /// Has `then` happen right before the `nth` command of that name.
    fn at_command(
        &self,
        command: &'static str,
        nth: usize,
        then: impl Fn(&FalseServer) + Send + Sync + 'static,
    ) {
        let (seen, nas) = (AtomicUsize::new(0), self.nas.clone());
        self.nas.watch(move |name| {
            if name == command && seen.fetch_add(1, Ordering::Relaxed) + 1 == nth {
                then(&nas);
            }
        });
    }

    /// There is nothing left to clear away: the next start has no job, and does nothing once somebody opens
    /// the server.
    #[track_caller]
    fn holds_no_more(&self) {
        let profile = self.shelf.profile(&self.id).unwrap();
        self.shelf.save(&profile, Some(PASSWORD));
        let app = self.start();
        assert_eq!(app.recovered, []);
        app.open(self);
        self.nas.commands();
        app.engine.sweep(&self.root());
        app.close();
        assert_eq!(self.nas.commands(), Vec::<String>::new());
    }

    /// The names of temporary files in the folder `dir` of the server.
    fn temps(&self, dir: &str) -> Vec<String> {
        let names = self.nas.names(dir).into_iter();
        names
            .filter(|name| temp_job(name.as_ref()).is_some())
            .collect()
    }
}

struct App {
    engine: JobEngine,
    events: Receiver<JobEvent>,
    provider: Arc<RemoteProvider>,
    recovered: Vec<IncompleteJob>,
}

impl App {
    fn run(&self, job: JobSpec) -> Arc<JobReport> {
        self.ends(self.engine.submit(job))
    }

    fn ends(&self, id: JobId) -> Arc<JobReport> {
        wait_finished(&self.events, id, WAIT)
    }

    fn waits(&self) {
        wait_for(&self.events, WAIT, is_away);
    }

    /// Goes on with the one job that was cut off.
    fn go_on(&self) -> JobId {
        let [job] = &*self.recovered else {
            panic!("{:?}", self.recovered)
        };
        let id = self.engine.resubmit_recovered(job.id);
        id.expect("it is there to go on")
    }

    /// Runs `job`. Whenever its server of `desk` is away a minute goes by.
    fn run_in_spite(&self, desk: &Desk, job: JobSpec) -> Arc<JobReport> {
        self.engine.submit(job);
        loop {
            let matters =
                |event: &JobEvent| is_away(event) || matches!(event, JobEvent::Finished { .. });
            match wait_for(&self.events, WAIT, matters) {
                JobEvent::Finished { report, .. } => return report,
                _ => desk.servers.let_pass(Duration::from_secs(60)),
            }
        }
    }

    /// Somebody opens the server.
    fn open(&self, desk: &Desk) {
        let (root, cancel) = (desk.root(), CancelToken::new());
        self.provider.list(&root, &cancel, &mut |_| {}).unwrap();
    }

    /// Somebody opens the server and types its password.
    fn sign_in(&self, desk: &Desk) {
        let password = Password::new(PASSWORD);
        self.provider.unlock(&desk.root(), &password).unwrap();
    }

    /// Ends the app, and with it all it does.
    fn close(self) {
        assert!(shutdown_with_grace(&self.engine, WAIT, WAIT));
    }
}

fn is_away(event: &JobEvent) -> bool {
    matches!(event, JobEvent::State { state, .. } if *state == JobState::Away)
}

fn transfer(
    mode: TransferMode,
    sources: &[VPath],
    dest: &VPath,
    options: TransferOptions,
) -> JobSpec {
    JobSpec::Transfer(TransferSpec::into_dir(mode, sources, dest, options).unwrap())
}

fn copy(sources: &[VPath], dest: &VPath) -> JobSpec {
    transfer(
        TransferMode::Copy,
        sources,
        dest,
        TransferOptions::default(),
    )
}

fn replacing() -> TransferOptions {
    TransferOptions {
        conflict: ConflictPolicy::Overwrite,
        ..TransferOptions::default()
    }
}

/// Bytes that no part of is like another.
fn content(len: usize) -> Vec<u8> {
    let mut x = 0x9E37_79B9_u32;
    let next = || {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x.to_le_bytes()[0]
    };
    std::iter::repeat_with(next).take(len).collect()
}

/// Waits for something that another thread brings about.
fn wait_until(what: &str, is_so: impl Fn() -> bool) {
    let begun = Instant::now();
    while !is_so() {
        assert!(begun.elapsed() < WAIT, "in vain: {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

fn count(commands: &[String], name: &str) -> usize {
    commands.iter().filter(|command| *command == name).count()
}

#[track_caller]
fn assert_whole(report: &JobReport) {
    assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
    assert_eq!((&*report.failures, &*report.warnings), (&[][..], &[][..]));
}

fn reasons(failures: &[ItemFailure]) -> Vec<Option<FailureReason>> {
    failures.iter().map(|it| it.reason.clone()).collect()
}

// ---- What is waited for

#[test]
fn a_lost_server_is_waited_for_and_the_copy_goes_on() {
    for how in [Away::NoName, Away::NoPort] {
        let desk = Desk::new();
        let bytes = content(LARGE);
        let source = desk.put("a.bin", &bytes);
        // Six and a half MiB are on their way then.
        desk.at_command("more", 104, move |nas| nas.go_away(how));
        let app = desk.start();
        let id = app.engine.submit(copy(&[v(&source)], &desk.root()));
        app.waits();
        assert_eq!(app.engine.jobs()[0].state, JobState::Away);
        assert_eq!(desk.temps("").len(), 1);
        desk.nas.commands();
        desk.come_back();
        let report = app.ends(id);
        assert_whole(&report);
        assert_eq!(report.done.bytes, LARGE as u64);
        assert!(desk.nas.content("a.bin") == Some(bytes), "not the same");
        assert_eq!(desk.nas.names(""), ["a.bin"]);
        // What had arrived did not go up again.
        let sent = count(&desk.nas.commands(), "more");
        assert!(sent <= 4 * MIB / PIECE, "{sent} pieces");
        app.close();
    }
}

#[test]
fn a_name_that_is_not_found_for_a_while_is_waited_for() {
    let desk = Desk::new();
    desk.nas.put("there.txt", b"hello");
    let here = desk.put("here.txt", b"hi");
    let app = desk.start();
    let jobs = [
        copy(&[v(&here)], &desk.root()),
        copy(&[desk.at("there.txt")], &v(desk.here(""))),
    ];
    for job in jobs {
        desk.nas.go_away(Away::NoName);
        let id = app.engine.submit(job);
        app.waits();
        desk.come_back();
        assert_whole(&app.ends(id));
    }
    assert_eq!(desk.nas.content("here.txt").unwrap(), b"hi");
    assert_eq!(std::fs::read(desk.here("there.txt")).unwrap(), b"hello");
    app.close();
}

#[test]
fn a_job_finds_its_server_again_after_a_restart() {
    let desk = Desk::new();
    let bytes = content(LARGE);
    let source = desk.put("a.bin", &bytes);
    desk.at_command("more", 104, |nas| nas.go_away(Away::NoName));
    let app = desk.start();
    app.engine.submit(copy(&[v(&source)], &desk.root()));
    app.waits();
    app.close();
    let app = desk.start();
    assert_eq!(app.recovered.len(), 1);
    let id = app
        .engine
        .resubmit_recovered(app.recovered[0].id)
        .expect("it is there");
    // Without its server it would take what it had done for gone.
    app.waits();
    desk.nas.commands();
    desk.come_back();
    assert_whole(&app.ends(id));
    assert!(desk.nas.content("a.bin") == Some(bytes), "not the same");
    assert_eq!(desk.nas.names(""), ["a.bin"]);
    let sent = count(&desk.nas.commands(), "more");
    assert!(sent <= 4 * MIB / PIECE, "{sent} pieces");
    app.close();
    assert_eq!(desk.start().recovered, []);
}

#[test]
fn a_changed_key_ends_the_job_with_its_reason() {
    let desk = Desk::new();
    desk.nas.set_print(Print([1; 32]));
    desk.shelf
        .edit(&desk.id, |it| it.trusted = Some(Print([1; 32])));
    let source = desk.put("a.bin", &content(LARGE));
    desk.at_command("more", 40, |nas| {
        nas.set_print(Print([2; 32]));
        nas.cut();
    });
    let app = desk.start();
    let report = app.run(copy(&[v(&source)], &desk.root()));
    assert_eq!(report.outcome, Outcome::CompletedWithErrors);
    let [failure] = &*report.failures else {
        panic!("{report:?}")
    };
    assert_eq!(failure.kind, ErrorKind::NotTrusted);
    let reason = FailureReason::Server(RemoteProblem::NotTrusted);
    assert_eq!(failure.reason, Some(reason));
    assert!(!desk.nas.is_there("a.bin"));
    app.close();
}

/// Waiting makes no other server of it.
#[test]
fn a_server_that_is_another_one_now_ends_the_job() {
    for (how, problem) in [
        (Away::AnotherService, RemoteProblem::NotThatService),
        (Away::TooOld, RemoteProblem::TooOld),
    ] {
        let desk = Desk::new();
        let source = desk.put("a.bin", &content(LARGE));
        desk.at_command("more", 40, move |nas| nas.go_away(how));
        let app = desk.start();
        let report = app.run(copy(&[v(&source)], &desk.root()));
        let reason = FailureReason::Server(problem);
        assert_eq!(reasons(&report.failures), [Some(reason)]);
        app.close();
    }
}

#[test]
fn a_job_asks_for_the_password_of_a_server_once() {
    let names = ["a.txt", "b.txt", "c.txt"];
    let ask = |desk: &Desk, wrong| {
        ResolverCall::Password(PasswordAsk {
            archive: desk.root(),
            wrong,
        })
    };
    for upload in [true, false] {
        // What is saved, what is typed, and what is asked.
        for (saved, typed, asked) in [
            (None, &[Some(PASSWORD)][..], &[false][..]),
            (None, &[Some("wrong"), Some(PASSWORD)], &[false, true]),
            (Some("old"), &[Some(PASSWORD)], &[true]),
            (None, &[None], &[false]),
        ] {
            let desk = Desk::new();
            let profile = desk.shelf.profile(&desk.id).unwrap();
            desk.shelf.save(&profile, saved);
            let sources = names.map(|name| {
                desk.nas.put(&format!("there/{name}"), name.as_bytes());
                let here = desk.put(name, name.as_bytes());
                if upload {
                    v(here)
                } else {
                    desk.at(&format!("there/{name}"))
                }
            });
            let to = desk.here("to");
            std::fs::create_dir(&to).unwrap();
            let to = if upload { desk.root() } else { v(to) };
            let resolver = typed
                .iter()
                .fold(ScriptedResolver::new(), |it, typed| it.on_password(*typed));
            let resolver = Arc::new(resolver);
            let app = desk.start_with(Arc::clone(&resolver) as _);
            let report = app.run(copy(&sources, &to));
            let asked: Vec<_> = asked.iter().map(|wrong| ask(&desk, *wrong)).collect();
            assert_eq!(resolver.calls(), asked);
            if typed == [None] {
                let reason = FailureReason::Server(RemoteProblem::LoginNeeded);
                let expected = vec![Some(reason); names.len()];
                assert_eq!(reasons(&report.failures), expected);
            } else {
                assert_whole(&report);
            }
            app.close();
        }
    }
}

// ---- What goes on

/// What a move had done when it was cut off it finds done, also where its server lets nobody in until
/// somebody types the password. Where nobody knows that, the items did not get lost.
#[test]
fn a_move_that_goes_on_finds_what_it_has_moved() {
    let names = ["a.bin", "b.bin", "c.bin"];
    for upload in [true, false] {
        for typed in [Some(PASSWORD), None] {
            let (desk, job) = half_moved(upload);
            desk.keeps_no_password();
            let resolver = Arc::new(ScriptedResolver::new().on_password(typed));
            let app = desk.start_with(Arc::clone(&resolver) as _);
            let report = app.ends(app.go_on());
            assert_eq!(resolver.calls().len(), 1);
            let JobSpec::Transfer(job) = &job else {
                unreachable!()
            };
            if typed.is_some() {
                assert_whole(&report);
                let targets: Vec<_> = job.items.iter().map(|it| it.target.clone()).collect();
                assert_eq!(report.outputs, targets);
                let before = report.moved_before.iter().map(|it| &it.from);
                let moved = job.items[..2].iter().map(|it| &it.source);
                assert!(before.eq(moved), "{:?}", report.moved_before);
            } else {
                let reason = FailureReason::Server(RemoteProblem::LoginNeeded);
                let expected = vec![Some(reason); names.len()];
                assert_eq!(reasons(&report.failures), expected, "{upload}");
            }
            app.close();
        }
    }
}

/// Nor does it take them for lost when the line breaks as it looks for them.
#[test]
fn a_move_that_goes_on_finds_them_though_the_line_breaks() {
    for upload in [true, false] {
        for nth in 1..=8 {
            let (desk, _) = half_moved(upload);
            let (seen, nas) = (AtomicUsize::new(0), desk.nas.clone());
            desk.nas.watch(move |_| {
                if seen.fetch_add(1, Ordering::Relaxed) + 1 == nth {
                    nas.go_away(Away::NoPort);
                }
            });
            let app = desk.start();
            let id = app.go_on();
            app.waits();
            desk.come_back();
            let report = app.ends(id);
            assert_whole(&report);
            assert_eq!(report.outputs.len(), 3, "{upload} {nth}");
            assert_eq!(report.moved_before.len(), 2, "{upload} {nth}");
            app.close();
        }
    }
}

/// A move of three files from here or to here that was cut off in the third.
fn half_moved(upload: bool) -> (Desk, JobSpec) {
    let desk = Desk::new();
    let files = [("a.bin", 3_000), ("b.bin", 3_000), ("c.bin", LARGE)];
    let sources = files.map(|(name, len)| {
        if upload {
            v(desk.put(name, &content(len)))
        } else {
            desk.nas.put(name, content(len));
            desk.at(name)
        }
    });
    let (to, command) = if upload {
        (desk.root(), "more")
    } else {
        (v(desk.here("")), "bytes")
    };
    let options = TransferOptions::default();
    let job = transfer(TransferMode::Move, &sources, &to, options);
    desk.cut_off(job.clone(), command, 60);
    let is_here = |name: &str| desk.here(name).exists();
    let is_there = |name: &str| desk.nas.is_there(name);
    for name in ["a.bin", "b.bin"] {
        assert_eq!((is_here(name), is_there(name)), (!upload, upload));
    }
    (desk, job)
}

#[test]
fn a_begun_upload_is_not_fetched_back() {
    for verify in [Verify::No, Verify::Xxh3] {
        let desk = Desk::new();
        let bytes = content(LARGE);
        let source = desk.put("a.bin", &bytes);
        desk.at_command("more", 104, FalseServer::cut);
        let options = TransferOptions {
            verify,
            ..TransferOptions::default()
        };
        let app = desk.start();
        let job = transfer(TransferMode::Copy, &[v(&source)], &desk.root(), options);
        let report = app.run(job);
        assert_whole(&report);
        assert_eq!(report.done.bytes, LARGE as u64);
        assert!(desk.nas.content("a.bin") == Some(bytes), "not the same");
        let commands = desk.nas.commands();
        // The check of the copy reads all of it at the end, which is another matter.
        let whole = commands
            .iter()
            .rposition(|it| it == "end_of_write")
            .unwrap();
        let (read, two_mib) = (count(&commands[..whole], "bytes"), 2 * MIB / PIECE);
        assert!((two_mib..=two_mib + 1).contains(&read), "{read} pieces");
        // It went on a MiB before the last note.
        let sent = count(&commands, "more");
        assert_eq!(sent, 103 + (3 * MIB + 123).div_ceil(PIECE));
        app.close();
    }
}

/// Wherever the line breaks, before a piece is taken or after, and when it does so time and again.
#[test]
fn an_upload_that_broke_off_is_whole() {
    let bytes = content(4 * MIB + 321);
    let pieces = bytes.len().div_ceil(PIECE);
    for place in 0..20 {
        let desk = Desk::new();
        let source = desk.put("a.bin", &bytes);
        // Before the file is opened, in each part of it, and as it is finished and named.
        let (nth, is_done) = (place * (pieces + 12) / 20, place % 2 == 1);
        desk.nas.cut_after(nth, is_done);
        let app = desk.start();
        assert_whole(&app.run_in_spite(&desk, copy(&[v(&source)], &desk.root())));
        let is_same = desk.nas.content("a.bin").as_ref() == Some(&bytes);
        assert!(is_same, "broken at {nth}");
        assert_eq!(desk.nas.names(""), ["a.bin"], "broken at {nth}");
        app.close();
    }
    // A line that never holds for more than a MiB and a half brings a long file there all the same.
    let desk = Desk::new();
    let bytes = content(LARGE);
    let source = desk.put("a.bin", &bytes);
    let (sent, nas) = (AtomicUsize::new(0), desk.nas.clone());
    desk.nas.watch(move |name| {
        if name == "more" && sent.fetch_add(1, Ordering::Relaxed) % 42 == 41 {
            nas.cut();
        }
    });
    let app = desk.start();
    assert_whole(&app.run(copy(&[v(&source)], &desk.root())));
    assert!(desk.nas.content("a.bin") == Some(bytes), "not the same");
    app.close();
}

#[test]
fn a_server_that_lost_the_middle_starts_again() {
    // How much of the temporary file the server still has, and whether the end of that is what it was.
    for (kept, is_sound) in [(6 * MIB, false), (MIB / 2, true), (0, true)] {
        let desk = Desk::new();
        let bytes = content(LARGE);
        let source = desk.put("a.bin", &bytes);
        desk.at_command("more", 104, |nas| nas.go_away(Away::NoName));
        let app = desk.start();
        let id = app.engine.submit(copy(&[v(&source)], &desk.root()));
        app.waits();
        let temp = desk.temps("").pop().expect("it is under way");
        let mut there = desk.nas.content(&temp).unwrap();
        there.truncate(kept);
        if !is_sound {
            there[4 * MIB..4 * MIB + 4096].fill(0);
        }
        desk.nas.put(&temp, there.clone());
        desk.nas.commands();
        desk.come_back();
        assert_whole(&app.ends(id));
        assert!(desk.nas.content("a.bin") == Some(bytes), "not the same");
        assert_eq!(desk.nas.names(""), ["a.bin"]);
        let sent = count(&desk.nas.commands(), "more");
        assert_eq!(sent, LARGE.div_ceil(PIECE), "{kept} were there");
        app.close();
    }
}

#[test]
fn a_changed_source_starts_again() {
    for same_time in [true, false] {
        let desk = Desk::new();
        let mut bytes = content(LARGE);
        let source = desk.put("a.bin", &bytes);
        desk.at_command("more", 104, |nas| nas.go_away(Away::NoName));
        let app = desk.start();
        let id = app.engine.submit(copy(&[v(&source)], &desk.root()));
        app.waits();
        // Far before what is fetched back, and as long as it was.
        bytes[MIB] ^= 1;
        std::fs::write(&source, &bytes).unwrap();
        let time = 1_700_000_000 + if same_time { 0 } else { 60 };
        set_mtime(&source, time);
        desk.nas.commands();
        desk.come_back();
        assert_whole(&app.ends(id));
        assert!(desk.nas.content("a.bin") == Some(bytes), "not the same");
        let sent = count(&desk.nas.commands(), "more");
        assert_eq!(sent, LARGE.div_ceil(PIECE));
        app.close();
    }
}

/// Such a server tells the time of a file to the minute, in its lists and for one file alike.
#[test]
fn a_download_goes_on_from_a_server_without_mlsd() {
    let desk = Desk::new();
    let bytes = content(LARGE);
    desk.nas.put("a.bin", bytes.clone());
    desk.nas.set_modified("a.bin", at(1_700_000_040));
    desk.at_command("bytes", 104, |nas| nas.go_away(Away::NoName));
    let app = desk.start();
    app.engine
        .submit(copy(&[desk.at("a.bin")], &v(desk.here(""))));
    app.waits();
    // The app ends, and the next one goes on.
    app.close();
    assert_eq!(temp_files(&desk.here("")).len(), 1);
    desk.come_back();
    desk.nas.commands();
    let app = desk.start();
    let id = app
        .engine
        .resubmit_recovered(app.recovered[0].id)
        .expect("it is there");
    assert_whole(&app.ends(id));
    assert!(std::fs::read(desk.here("a.bin")).unwrap() == bytes);
    assert_eq!(mtime(&desk.here("a.bin")), at(1_700_000_040));
    assert_eq!(temp_files(&desk.here("")), Vec::<String>::new());
    let read = count(&desk.nas.commands(), "bytes");
    assert!(read <= 3 * MIB / PIECE + 2, "{read} pieces");
    app.close();
}

/// Such a copy looks at no more than the end of what it has there already, unless it is to check its copies.
#[test]
fn what_has_arrived_is_not_fetched_back_when_a_copy_goes_on() {
    for verify in [Verify::No, Verify::Xxh3] {
        let desk = Desk::new();
        let bytes = content(LARGE);
        let names = ["a.bin", "b.bin", "c.bin"];
        let sources = names.map(|name| v(desk.put(name, &bytes)));
        let options = TransferOptions {
            verify,
            ..TransferOptions::default()
        };
        // In the third file.
        let nth = 2 * LARGE.div_ceil(PIECE) + 40;
        let job = transfer(TransferMode::Copy, &sources, &desk.root(), options);
        desk.cut_off(job, "more", nth);
        assert_eq!(desk.nas.names("").len(), 3);
        let app = desk.start();
        let report = app.ends(app.go_on());
        assert_whole(&report);
        assert_eq!(report.done.bytes, 3 * LARGE as u64);
        assert_eq!(report.outputs.len(), 3);
        for name in names {
            assert!(desk.nas.content(name).as_ref() == Some(&bytes), "{name}");
        }
        let read = count(&desk.nas.commands(), "bytes");
        let whole = LARGE.div_ceil(PIECE);
        if verify == Verify::No {
            // And what the third is compared by.
            assert!(read <= 2 * MIB / PIECE + 8, "{read} pieces");
        } else {
            assert!(read >= 3 * whole, "{read} pieces");
        }
        app.close();
    }
}

// ---- What must not be lost

/// What only looks like the copy of an earlier run is none: where the job copies, its end tells, and where
/// it takes the source away, all of it is compared.
#[test]
fn a_file_that_only_looks_copied_is_told_from_one_that_is() {
    for (mode, at) in [
        (TransferMode::Copy, LARGE - 1),
        (TransferMode::Move, 4 * MIB),
    ] {
        let desk = Desk::new();
        let bytes = content(LARGE);
        let sources = ["a.bin", "b.bin"].map(|name| desk.put(name, &bytes));
        let paths = sources.each_ref().map(v);
        desk.cut_off(
            transfer(mode, &paths, &desk.root(), replacing()),
            "more",
            40,
        );
        let mut old = bytes.clone();
        old[at] ^= 1;
        desk.nas.put("b.bin", old);
        let app = desk.start();
        assert_whole(&app.ends(app.go_on()));
        assert!(desk.nas.content("b.bin") == Some(bytes), "{mode:?}");
        assert_eq!(sources[1].exists(), mode == TransferMode::Copy);
        app.close();
    }
}

#[test]
fn a_replaced_local_file_survives_a_short_download() {
    for habit in [Habit::EndsEarly, Habit::BreaksOff] {
        for len in [1_000, LARGE] {
            let desk = Desk::new();
            desk.nas.put("a.bin", content(len));
            desk.nas.take_up(habit);
            let old = desk.put("a.bin", b"what was there");
            let app = desk.start();
            let (from, to) = ([desk.at("a.bin")], v(desk.here("")));
            let job = transfer(TransferMode::Copy, &from, &to, replacing());
            let report = app.run(job);
            assert_eq!(report.outcome, Outcome::CompletedWithErrors, "{report:?}");
            assert_eq!(report.failures.len(), 1, "{report:?}");
            assert_eq!(std::fs::read(&old).unwrap(), b"what was there");
            assert_eq!(temp_files(&desk.here("")), Vec::<String>::new());
            app.close();
        }
    }
}

/// Wherever the line breaks as a file here is replaced: it is the old one or all of the new one.
#[test]
fn a_replaced_local_file_is_one_of_the_two() {
    for nth in 0..14 {
        for is_done in [false, true] {
            let desk = Desk::new();
            let (old, new) = (content(3_000), content(2 * PIECE));
            desk.nas.put("a.bin", new.clone());
            let path = desk.put("a.bin", &old);
            let app = desk.start();
            desk.nas.cut_after(nth, is_done);
            let (watched, seen) = (path.clone(), Arc::new(Mutex::new(Vec::new())));
            let see = Arc::clone(&seen);
            desk.nas.watch(move |_| {
                see.lock().unwrap().push(std::fs::read(&watched).unwrap());
            });
            let (from, to) = ([desk.at("a.bin")], v(desk.here("")));
            let job = transfer(TransferMode::Copy, &from, &to, replacing());
            assert_whole(&app.run_in_spite(&desk, job));
            assert!(std::fs::read(&path).unwrap() == new);
            let seen = seen.lock().unwrap();
            assert!(seen.iter().all(|it| *it == old || *it == new));
            app.close();
        }
    }
}

/// A server that replaces nothing by itself has the old file under another name for a moment. Wherever the
/// line breaks, before a command is done or after, one of the two is there, and in the end it is the new one
/// with nothing beside it.
#[test]
fn a_file_replaced_on_a_server_is_never_lost() {
    for replaces in [false, true] {
        for upload in [true, false] {
            for is_done in [false, true] {
                // Until the job is over before the line breaks.
                for nth in 0.. {
                    assert!(nth < 200, "it never ends");
                    if !is_replaced_in_spite_of(replaces, upload, (nth, is_done)) {
                        break;
                    }
                }
            }
        }
    }
}

/// Replaces a file on a server while the line breaks at the command after `nth` others: by a copy from here
/// or by a move on the server. Whether the line broke at all.
fn is_replaced_in_spite_of(replaces: bool, upload: bool, (nth, is_done): (usize, bool)) -> bool {
    let desk = Desk::new();
    let (old, new) = (content(3_000), content(2 * PIECE));
    if !replaces {
        desk.nas.take_up(Habit::ReplacesNothing);
    }
    desk.nas.put("to/a.bin", old.clone());
    desk.nas.put("from/a.bin", new.clone());
    let here = v(desk.put("a.bin", &new));
    let app = desk.start();
    let (nas, was_lost) = (desk.nas.clone(), Arc::new(AtomicUsize::new(0)));
    let lost = Arc::clone(&was_lost);
    let (one, other) = (old.clone(), new.clone());
    desk.nas.watch(move |_| {
        let is_whole = |path: &str, content: &Vec<u8>| nas.content(path).as_ref() == Some(content);
        let is_there = is_whole("to/a.bin", &one)
            || is_whole("to/a.bin", &other)
            || is_whole("to/a.bin.rf-old", &one);
        if !is_there {
            lost.fetch_add(1, Ordering::Relaxed);
        }
    });
    desk.nas.cut_after(nth, is_done);
    let (mode, source) = if upload {
        (TransferMode::Copy, here)
    } else {
        (TransferMode::Move, desk.at("from/a.bin"))
    };
    let job = transfer(mode, &[source], &desk.at("to"), replacing());
    let report = app.run_in_spite(&desk, job);
    let case = format!("{replaces} {upload} {nth} {is_done}");
    assert_eq!(report.outcome, Outcome::Completed, "{case}: {report:?}");
    assert!(report.warnings.is_empty(), "{case}: {report:?}");
    assert_eq!(was_lost.load(Ordering::Relaxed), 0, "{case}");
    assert!(
        desk.nas.content("to/a.bin").as_ref() == Some(&new),
        "{case}"
    );
    assert_eq!(desk.nas.names("to"), ["a.bin"], "{case}");
    assert_eq!(desk.nas.names("from").is_empty(), !upload, "{case}");
    app.close();
    let commands = desk.nas.commands();
    commands.len() > nth
}

/// The source of a move goes once all of it is on the server under its name, and at no other moment.
#[test]
fn a_move_to_a_server_keeps_the_source_until_the_name_is_given() {
    for (names, len) in [(&["a.bin"][..], LARGE), (&["a.bin", "b.bin"], 3_000)] {
        for (nth, is_done) in [(1, false), (1, true), (2, false), (2, true)] {
            let desk = Desk::new();
            let bytes = content(len);
            let sources: Vec<_> = names.iter().map(|name| desk.put(name, &bytes)).collect();
            let (nas, lost) = (desk.nas.clone(), Arc::new(AtomicUsize::new(0)));
            let (ways, count_lost, whole) = (sources.clone(), Arc::clone(&lost), bytes.clone());
            let renames = AtomicUsize::new(0);
            desk.nas.watch(move |command| {
                for way in &ways {
                    let name = way.file_name().unwrap().to_str().unwrap();
                    let is_there = nas.content(name).as_ref() == Some(&whole);
                    if !is_there && !way.exists() {
                        count_lost.fetch_add(1, Ordering::Relaxed);
                    }
                }
                let is_rename = command == "rename";
                if is_rename && renames.fetch_add(1, Ordering::Relaxed) + 1 == nth {
                    nas.cut_after(0, is_done);
                }
            });
            let app = desk.start();
            let paths: Vec<_> = sources.iter().map(v).collect();
            let options = TransferOptions::default();
            let job = transfer(TransferMode::Move, &paths, &desk.root(), options);
            assert_whole(&app.run_in_spite(&desk, job));
            assert_eq!(lost.load(Ordering::Relaxed), 0, "{nth} {is_done}");
            assert!(sources.iter().all(|source| !source.exists()));
            assert_eq!(desk.nas.names(""), names);
            for name in names {
                let there = desk.nas.content(name);
                assert!(there.is_some_and(|there| there == bytes));
            }
            app.close();
        }
    }
    // A server that does not keep all of it says so by its size.
    let desk = Desk::new();
    desk.nas.take_up(Habit::LosesTheLastByte);
    let source = desk.put("a.bin", &content(3_000));
    let app = desk.start();
    let options = TransferOptions::default();
    let job = transfer(TransferMode::Move, &[v(&source)], &desk.root(), options);
    let report = app.run(job);
    assert_eq!(report.failures.len(), 1, "{report:?}");
    assert_eq!(std::fs::read(&source).unwrap(), content(3_000));
    app.close();
}

/// A server that was told how long a file is does not take half of one for the whole, when a program here
/// cuts it short meanwhile.
#[test]
fn an_upload_says_its_length() {
    // One file by itself, a large one, and the files of a group.
    for (others, len) in [(0, 3_000), (0, LARGE), (2, 3 * PIECE)] {
        let desk = Desk::new();
        let source = desk.put("a.bin", &content(len));
        let mut paths = vec![v(&source)];
        paths.extend((0..others).map(|at| v(desk.put(&format!("b{at}.bin"), b"other"))));
        // Each time it is about to be written, since a small one is tried again.
        let cut = source.clone();
        desk.nas.watch(move |command| {
            if command == "write" {
                let file = std::fs::File::options().write(true).open(&cut).unwrap();
                file.set_len(file.metadata().unwrap().len() / 2).unwrap();
            }
        });
        let app = desk.start();
        let report = app.run(copy(&paths, &desk.root()));
        assert_eq!(report.failures.len(), 1, "{len}: {report:?}");
        assert!(!desk.nas.is_there("a.bin"));
        assert_eq!(report.done.files, others);
        assert_eq!(desk.temps(""), Vec::<String>::new());
        app.close();
    }
    // It is the length the file has when it is opened, not the one it was found with.
    let desk = Desk::new();
    let source = desk.put("a.bin", &content(1_000));
    let grown = source.clone();
    desk.at_command("stat", 1, move |_| {
        std::fs::write(&grown, content(2_000)).unwrap();
    });
    let app = desk.start();
    assert_whole(&app.run(copy(&[v(&source)], &desk.root())));
    assert_eq!(desk.nas.content("a.bin").unwrap(), content(2_000));
    app.close();
}

#[test]
fn a_link_out_of_the_folder_makes_nothing_outside() {
    let desk = Desk::new();
    desk.nas.put("photos/a.txt", b"hello");
    for (name, target) in [
        ("up", "../../outside"),
        ("absolute", "/etc/passwd"),
        ("through", "sub/../../outside"),
    ] {
        desk.nas.put_link(&format!("photos/{name}"), target);
    }
    let app = desk.start();
    let report = app.run(copy(&[desk.at("photos")], &v(desk.here(""))));
    assert_eq!(report.outcome, Outcome::CompletedWithErrors);
    assert_eq!(
        reasons(&report.failures),
        vec![Some(FailureReason::UnsafeLink); 3]
    );
    let made: Vec<_> = std::fs::read_dir(desk.here("photos")).unwrap().collect();
    assert_eq!(made.len(), 1);
    assert_eq!(std::fs::read(desk.here("photos/a.txt")).unwrap(), b"hello");
    assert!(!desk.here("outside").exists());
    app.close();
}

#[test]
fn names_the_server_refuses_fail_alone() {
    let desk = Desk::new();
    desk.nas.refuse_name("b.txt");
    desk.nas.refuse_name("sub");
    let sources = ["a.txt", "b.txt", "c.txt"].map(|name| v(desk.put(name, name.as_bytes())));
    std::fs::create_dir(desk.here("sub")).unwrap();
    desk.put("sub/d.txt", b"d");
    let mut sources = sources.to_vec();
    sources.insert(0, v(desk.here("sub")));
    let app = desk.start();
    let report = app.run(copy(&sources, &desk.root()));
    assert_eq!(report.outcome, Outcome::CompletedWithErrors);
    let refused = Some(FailureReason::Server(RemoteProblem::Refused));
    assert_eq!(reasons(&report.failures), vec![refused; 2], "{report:?}");
    assert_eq!(report.failures[1].source, Some(v(desk.here("b.txt"))));
    assert_eq!(desk.nas.names(""), ["a.txt", "c.txt"]);
    app.close();
}

/// There is no trash on a server, so the undo takes nothing away, and says why. Whoever asks may have the
/// user say that it is to go for good.
#[test]
fn an_undone_upload_asks_before_it_deletes() {
    let desk = Desk::new();
    let source = desk.put("a.txt", b"hello");
    let app = desk.start();
    assert_whole(&app.run(copy(&[v(&source)], &desk.root())));
    let undo = app.engine.undo().expect("there is something to undo");
    let report = app.ends(undo);
    assert_eq!(
        reasons(&report.failures),
        [Some(FailureReason::TrashRefused)]
    );
    assert_eq!(desk.nas.content("a.txt").unwrap(), b"hello");
    // It can be undone still, once there is an answer.
    assert_eq!(app.engine.undo_history().len(), 1);
    let gone = app.run(JobSpec::Delete(DeleteSpec {
        paths: vec![desk.at("a.txt")],
        method: DeleteMethod::Permanent,
        errors: ErrorPolicy::Continue,
        retried: false,
    }));
    assert_whole(&gone);
    assert_eq!(desk.nas.names(""), Vec::<String>::new());
    app.close();
}

// ---- Stopping, and the next start

#[test]
fn a_cancel_ends_an_upload_to_a_silent_server() {
    // A small file, one that goes up by the job's own thread, and one that is read ahead. Silent in the
    // middle of the file, and as it is about to get its name.
    for (len, command, nth) in [
        (3_000, "rename", 1),
        (LARGE, "more", 40),
        (64 * MIB, "more", 40),
        (LARGE, "list", 1),
    ] {
        let desk = Desk::with(FalseServers::in_real_time());
        let source = desk.put("a.bin", &content(len));
        if command != "list" {
            desk.at_command(command, nth, |nas| nas.fall_silent(false));
        }
        let app = desk.start();
        let job = if command == "list" {
            // A download from one that has nothing to say from the start.
            desk.nas.fall_silent(false);
            copy(&[desk.at("folder")], &v(desk.here("")))
        } else {
            copy(&[v(&source)], &desk.root())
        };
        let id = app.engine.submit(job);
        wait_until("it waits for the server", || desk.nas.waiting() > 0);
        let begun = Instant::now();
        assert!(app.engine.cancel(id));
        let report = app.ends(id);
        let took = begun.elapsed();
        assert_eq!(report.outcome, Outcome::Cancelled);
        assert!(took < Duration::from_secs(3), "{command}: {took:?}");
        // The last thing it heard it may have done.
        let there = desk.nas.content("a.bin");
        assert!(there.is_none_or(|there| command == "rename" && there.len() == len));
        app.close();
        assert!(begun.elapsed() < Duration::from_secs(6), "{command}");
    }
}

/// What a job that was cut off left on a server, by both ways a start clears that away: the job is there to
/// go on, or it was let go.
#[test]
fn a_start_after_a_broken_upload_connects_to_nothing() {
    for (len, nth) in [(3 * PIECE, 2), (LARGE, 40)] {
        let desk = Desk::new();
        let source = desk.put("a.bin", &content(len));
        desk.at_command("more", nth, |nas| nas.go_away(Away::NoName));
        let app = desk.start();
        app.engine.submit(copy(&[v(&source)], &desk.root()));
        app.waits();
        app.close();
        desk.come_back();
        let temps = desk.temps("");
        assert_eq!(temps.len(), 1);
        let tries = desk.nas.tries();
        // It is there to go on.
        let app = desk.start();
        assert_eq!(app.recovered.len(), 1);
        assert!(app.engine.dismiss_recovered(app.recovered[0].id));
        app.close();
        assert_eq!(desk.nas.tries(), tries);
        // It was let go.
        let app = desk.start();
        assert_eq!(app.recovered, []);
        app.close();
        assert_eq!(desk.nas.tries(), tries);
        assert_eq!(desk.temps(""), temps);
    }
}

#[test]
fn what_was_left_goes_when_the_server_is_back() {
    // A small file, and a large one that the journal knows how far it is of.
    for (len, nth) in [(3 * PIECE, 2), (LARGE, 40)] {
        for dismiss_at in [0, 1] {
            let desk = Desk::new();
            let source = desk.put("a.bin", &content(len));
            desk.nas.put("sub/.keep", b"");
            desk.at_command("more", nth, |nas| nas.go_away(Away::NoName));
            let app = desk.start();
            app.engine.submit(copy(&[v(&source)], &desk.at("sub")));
            app.waits();
            app.close();
            desk.come_back();
            let app = desk.start();
            let id = app.recovered[0].id;
            let app = if dismiss_at == 0 {
                assert!(app.engine.dismiss_recovered(id));
                app.close();
                desk.start()
            } else {
                app
            };
            // Another server that comes back is not this one.
            app.engine.sweep(&v(desk.here("")));
            assert_eq!(desk.temps("sub").len(), 1);
            // Somebody opens the server.
            app.open(&desk);
            if dismiss_at == 1 {
                // What a job can go on with stays until the job is let go.
                assert_eq!(app.engine.recovered()[0].unswept, [desk.at("sub")]);
                app.engine.sweep(&desk.root());
                wait_until("it was looked at", || {
                    app.engine.recovered()[0].unswept.is_empty()
                });
                assert_eq!(desk.temps("sub").len(), usize::from(len == LARGE));
                assert_eq!(app.engine.recovered().len(), 1);
                assert!(app.engine.dismiss_recovered(id));
            } else {
                app.engine.sweep(&desk.root());
            }
            wait_until("it is gone", || desk.temps("sub").is_empty());
            assert!(desk.nas.is_there("sub/.keep"));
            app.close();
            // That is the end of it.
            desk.nas.commands();
            let app = desk.start();
            assert_eq!(app.recovered, []);
            app.open(&desk);
            desk.nas.commands();
            app.engine.sweep(&desk.root());
            app.close();
            assert_eq!(desk.nas.commands(), Vec::<String>::new());
        }
    }
}

/// A job that is cancelled while its server is away leaves what it has there for another time too.
#[test]
fn what_a_cancelled_job_left_goes_when_the_server_is_back() {
    let desk = Desk::new();
    let source = desk.put("a.bin", &content(LARGE));
    desk.at_command("more", 40, |nas| nas.go_away(Away::NoName));
    let app = desk.start();
    let id = app.engine.submit(copy(&[v(&source)], &desk.root()));
    app.waits();
    assert!(app.engine.cancel(id));
    let report = app.ends(id);
    assert_eq!(report.outcome, Outcome::Cancelled);
    assert_eq!(
        reasons(&report.warnings),
        [Some(FailureReason::TempLeftBehind)]
    );
    desk.come_back();
    app.open(&desk);
    assert_eq!(desk.temps("").len(), 1);
    app.engine.sweep(&desk.root());
    wait_until("it is gone", || desk.temps("").is_empty());
    app.close();
    assert_eq!(desk.start().recovered, []);
}

/// So does one that had gone on after a start, and never got to what the run before it left.
#[test]
fn what_an_earlier_run_left_goes_too() {
    let desk = Desk::new();
    let source = desk.put("a.bin", &content(3 * PIECE));
    desk.at_command("more", 2, |nas| nas.go_away(Away::NoName));
    let app = desk.start();
    app.engine.submit(copy(&[v(&source)], &desk.root()));
    app.waits();
    app.close();
    let app = desk.start();
    let id = app
        .engine
        .resubmit_recovered(app.recovered[0].id)
        .expect("it is there to go on");
    app.waits();
    assert!(app.engine.cancel(id));
    assert_eq!(app.ends(id).outcome, Outcome::Cancelled);
    app.close();
    desk.come_back();
    assert_eq!(desk.temps("").len(), 1);
    let app = desk.start();
    assert_eq!(app.recovered, []);
    app.open(&desk);
    app.engine.sweep(&desk.root());
    wait_until("it is gone", || desk.temps("").is_empty());
    app.close();
}

/// So it does when the server lets nobody in yet as the job goes on: nothing could be looked at then. Nobody
/// may know the password, and then it stays until somebody does.
#[test]
fn what_an_earlier_run_left_goes_once_somebody_has_signed_in() {
    for typed in [Some(PASSWORD), None] {
        let desk = Desk::new();
        let source = desk.put("a.bin", &content(3 * PIECE));
        desk.cut_off(copy(&[v(&source)], &desk.root()), "more", 2);
        desk.keeps_no_password();
        let app = desk.start_with(Arc::new(ScriptedResolver::new().on_password(typed)));
        assert_eq!(desk.temps("").len(), 1);
        let report = app.ends(app.go_on());
        if typed.is_some() {
            assert_whole(&report);
        } else {
            let reason = FailureReason::Server(RemoteProblem::LoginNeeded);
            assert_eq!(reasons(&report.failures), [Some(reason)]);
            assert_eq!(desk.temps("").len(), 1);
            app.sign_in(&desk);
            app.engine.sweep(&desk.root());
        }
        wait_until("it is gone", || desk.temps("").is_empty());
        app.close();
        desk.holds_no_more();
    }
}

/// And so it does when the line breaks just as it is looked for.
#[test]
fn what_an_earlier_run_left_goes_though_the_line_broke_again() {
    let desk = Desk::new();
    let source = desk.put("a.bin", &content(3 * PIECE));
    desk.cut_off(copy(&[v(&source)], &desk.root()), "more", 2);
    desk.at_command("list", 1, |nas| nas.go_away(Away::NoName));
    let app = desk.start();
    let id = app.go_on();
    app.waits();
    assert_eq!(desk.temps("").len(), 1);
    desk.come_back();
    assert_whole(&app.ends(id));
    wait_until("it is gone", || desk.temps("").is_empty());
    app.close();
    desk.holds_no_more();
}

/// The large file that a job went on with has the number of the run before it in its name. It goes too when
/// that job ends without its server.
#[test]
fn what_a_job_went_on_with_goes_when_the_server_is_back() {
    for is_cancelled in [true, false] {
        let desk = Desk::new();
        let source = desk.put("a.bin", &content(LARGE));
        desk.cut_off(copy(&[v(&source)], &desk.root()), "more", 40);
        let app = if is_cancelled {
            let app = desk.start();
            app.open(&desk);
            app.engine.sweep(&desk.root());
            wait_until("it was looked at", || {
                app.engine.recovered()[0].unswept.is_empty()
            });
            desk.at_command("more", 20, |nas| nas.go_away(Away::NoName));
            let id = app.go_on();
            app.waits();
            assert!(app.engine.cancel(id));
            assert_eq!(app.ends(id).outcome, Outcome::Cancelled);
            desk.come_back();
            app.open(&desk);
            app
        } else {
            // Nobody knows the password any more.
            desk.keeps_no_password();
            let resolver = ScriptedResolver::new().on_password(None);
            let app = desk.start_with(Arc::new(resolver));
            let report = app.ends(app.go_on());
            assert_eq!(report.outcome, Outcome::CompletedWithErrors);
            app.sign_in(&desk);
            app
        };
        assert_eq!(desk.temps("").len(), 1);
        app.engine.sweep(&desk.root());
        wait_until("it is gone", || desk.temps("").is_empty());
        app.close();
        desk.holds_no_more();
    }
}

/// A build of the app that knows no servers finds the journal of one that does. It can do nothing about what
/// is there, and does not forget it either.
#[test]
fn an_app_without_servers_leaves_what_is_there_to_one_with_them() {
    for len in [3 * PIECE, LARGE] {
        let desk = Desk::new();
        let source = desk.put("a.bin", &content(len));
        let nth = if len == LARGE { 40 } else { 2 };
        desk.at_command("more", nth, |nas| nas.go_away(Away::NoName));
        let app = desk.start();
        app.engine.submit(copy(&[v(&source)], &desk.root()));
        app.waits();
        app.close();
        desk.come_back();
        let config = EngineConfig::new(Vfs::with_local(), Arc::new(NonInteractive));
        let (engine, events) = JobEngine::start(config.with_journal(desk.dir.path().join("state")));
        let is_recovered = |event: &JobEvent| matches!(event, JobEvent::Recovered { .. });
        wait_for(&events, WAIT, is_recovered);
        let found = engine.recovered();
        assert_eq!(found.len(), 1);
        assert!(engine.dismiss_recovered(found[0].id));
        engine.sweep(&desk.root());
        assert!(shutdown_with_grace(&engine, WAIT, WAIT));
        assert_eq!(desk.temps("").len(), 1);
        let app = desk.start();
        assert_eq!(app.recovered, []);
        app.open(&desk);
        app.engine.sweep(&desk.root());
        wait_until("it is gone", || desk.temps("").is_empty());
        app.close();
    }
}

/// Two files that change their names, cut off while the first is under a name of the app's: it must not
/// stay so, and still no start connects.
#[test]
fn an_item_left_aside_on_a_server_gets_a_name_again() {
    let desk = Desk::new();
    desk.nas.put("a", b"first");
    desk.nas.put("b", b"second");
    desk.at_command("rename", 2, |nas| nas.go_away(Away::NoName));
    let app = desk.start();
    let name = |path: &str, name: &str| NewName {
        path: desk.at(path),
        name: name.to_owned(),
    };
    app.engine.submit(JobSpec::RenameMany {
        items: vec![name("a", "b"), name("b", "a")],
        before: None,
    });
    app.waits();
    app.close();
    desk.come_back();
    let are_named = || desk.nas.is_there("a") && desk.nas.is_there("b");
    assert!(!are_named());
    let tries = desk.nas.tries();
    let app = desk.start();
    assert!(app.engine.dismiss_recovered(app.recovered[0].id));
    app.close();
    let app = desk.start();
    assert_eq!(app.recovered, []);
    assert_eq!(desk.nas.tries(), tries);
    app.open(&desk);
    app.engine.sweep(&desk.root());
    wait_until("both have names", are_named);
    app.close();
    let mut all = ["a", "b"].map(|name| desk.nas.content(name).unwrap());
    all.sort();
    assert_eq!(all, [b"first".to_vec(), b"second".to_vec()]);
    assert_eq!(desk.start().recovered, []);
}
