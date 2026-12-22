//! Archives made by jobs: what goes in, what the file is called, and what is left when it fails.

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use common::{at, list, noise, provider, read, tree};
use rf_archive::{ArchiveProvider, Options};
use rf_core::{ErrorKind, Os, VPath};
use rf_jobs::testkit::{
    Fault, FaultyProvider, ResolverCall, ScriptedResolver, temp_files, wait_finished, wait_for,
    write_tree,
};
use rf_jobs::{
    ConflictAction, ConflictAnswer, ConflictPolicy, EngineConfig, ErrorPolicy, ExecEnv,
    FailureReason, JOURNAL_FILE, JobEngine, JobEvent, JobId, JobReport, JobSpec, NonInteractive,
    Outcome, PackSpec, Resolver, Stage, UndoRecord, execute, numbered_name,
};
use rf_vfs::{Lock, PackFormat, PackHow, Password, Vfs};

const WAIT: Duration = Duration::from_secs(20);

/// A folder to pack from, one to pack into, and one of the provider's own.
struct Bench {
    from: tempfile::TempDir,
    to: tempfile::TempDir,
    kept: tempfile::TempDir,
}

impl Bench {
    /// With the files `files` (see [`write_tree`]) to pack.
    fn new(files: &[(&str, &str)]) -> Bench {
        let folder = || tempfile::tempdir().expect("a folder");
        let bench = Bench {
            from: folder(),
            to: folder(),
            kept: folder(),
        };
        write_tree(bench.from.path(), files);
        bench
    }

    fn archives(&self) -> ArchiveProvider {
        provider(self.kept.path())
    }

    fn vfs(&self) -> Vfs {
        let mut vfs = Vfs::with_local();
        vfs.register(Arc::new(self.archives()));
        vfs
    }

    /// The archive called `name`, of the items `sources` of the folder to pack from.
    fn spec(&self, sources: &[&str], name: &str) -> PackSpec {
        let from = |name: &&str| local(&self.from.path().join(name));
        PackSpec {
            sources: sources.iter().map(from).collect(),
            target: local(&self.to.path().join(name)),
            how: PackHow::default(),
            piece: None,
            conflict: ConflictPolicy::Ask,
            errors: ErrorPolicy::Continue,
        }
    }

    fn run(&self, spec: &PackSpec, resolver: &dyn Resolver) -> JobReport {
        run_in(&self.vfs(), spec, resolver)
    }

    /// Runs `spec`, which goes well.
    fn pack(&self, spec: &PackSpec) -> JobReport {
        let report = self.run(spec, &NonInteractive);
        assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
        report
    }

    /// What the archive called `name` holds.
    fn holds(&self, name: &str) -> Vec<String> {
        let mut names = tree(&self.archives(), &self.root(name));
        names.sort();
        names
    }

    fn root(&self, name: &str) -> VPath {
        VPath::archive(&local(&self.to.path().join(name)))
    }

    /// The names in the folder that is packed into.
    fn made(&self) -> Vec<String> {
        names(self.to.path())
    }
}

fn run_in(vfs: &Vfs, spec: &PackSpec, resolver: &dyn Resolver) -> JobReport {
    let env = ExecEnv::new(vfs, resolver);
    execute(JobId::generate(), &JobSpec::Pack(spec.clone()), &env)
}

fn local(path: &Path) -> VPath {
    VPath::local(path).expect("a path")
}

fn names(dir: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(dir).expect("listed");
    let mut names: Vec<_> = entries
        .map(|entry| {
            entry
                .expect("listed")
                .file_name()
                .into_string()
                .expect("text")
        })
        .collect();
    names.sort();
    names
}

/// What a second thing called `stem` is called, ending in `ending`.
fn second(stem: &str, ending: &str) -> String {
    let name = numbered_name(stem.as_ref(), 2, true, Os::CURRENT);
    format!("{}{ending}", name.to_str().expect("text"))
}

#[test]
fn a_job_packs_a_folder() {
    let files = [
        ("여행/사진.txt", "산"),
        ("여행/메모/a.txt", "aa"),
        ("여행/빈 것/", ""),
        ("b", "b"),
    ];
    let bench = Bench::new(&files);
    for format in PackFormat::ALL {
        let name = format!("모음.{}", format.ending());
        let mut spec = bench.spec(&["여행", "b"], &name);
        spec.how.format = format;
        let report = bench.pack(&spec);
        let holds = bench.holds(&name);
        let expected = [
            "b",
            "여행/",
            "여행/메모/",
            "여행/메모/a.txt",
            "여행/빈 것/",
            "여행/사진.txt",
        ];
        assert_eq!(holds, expected, "{format:?}");
        let photo = at(&bench.root(&name), "여행/사진.txt");
        assert_eq!(
            read(&bench.archives(), &photo).expect("read"),
            "산".as_bytes()
        );
        assert_eq!(
            (report.done.files, report.done.dirs, report.done.bytes),
            (3, 3, 6)
        );
        assert_eq!(report.done, report.planned);
        assert_eq!(report.outputs, [spec.target]);
    }
    assert_eq!(temp_files(bench.to.path()), [""; 0]);
}

#[test]
fn items_of_one_name_get_numbers() {
    let bench = Bench::new(&[("a/글.txt", "1"), ("b/글.txt", "2"), ("c/글.TXT", "3")]);
    bench.pack(&bench.spec(&["a/글.txt", "b/글.txt", "c/글.TXT"], "글.zip"));
    let third = numbered_name("글.TXT".as_ref(), 3, false, Os::CURRENT);
    let mut expected = vec![
        "글.txt".to_owned(),
        second("글", ".txt"),
        third.into_string().expect("text"),
    ];
    // The third is one that no system takes for the second.
    if bench.holds("글.zip").contains(&second("글", ".TXT")) {
        expected[2] = second("글", ".TXT");
    }
    expected.sort();
    assert_eq!(bench.holds("글.zip"), expected);
}

/// Until then it is called what no one takes for an archive.
#[test]
fn the_archive_has_its_name_only_when_it_is_whole() {
    let bench = Bench::new(&[("a", "aaaa")]);
    let disk = FaultyProvider::local(vec![Fault::Hold { file: 0 }]);
    let mut vfs = disk.vfs();
    vfs.register(Arc::new(bench.archives()));
    let spec = bench.spec(&["a"], "a.zip");
    let job = std::thread::spawn(move || run_in(&vfs, &spec, &NonInteractive));
    assert!(disk.wait_held(WAIT));
    let meanwhile = bench.made();
    disk.release();
    let report = job.join().expect("ended");
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    assert!(
        meanwhile.iter().all(|name| name.ends_with(".rfpart")),
        "{meanwhile:?}"
    );
    assert_eq!(bench.made(), ["a.zip"]);
}

#[test]
fn an_archive_in_the_packed_folder_is_not_in_itself() {
    let bench = Bench::new(&[("d/a", "a"), ("d/b", "b")]);
    let mut spec = bench.spec(&["d"], "");
    spec.target = local(&bench.from.path().join("d").join("d.zip"));
    spec.conflict = ConflictPolicy::Overwrite;
    let root = VPath::archive(&spec.target);
    for _ in 0..2 {
        let report = bench.pack(&spec);
        assert_eq!(tree(&bench.archives(), &root), ["d/", "d/a", "d/b"]);
        assert_eq!(report.done, report.planned);
    }
    // Beside the first one, that is one of the files of the folder.
    spec.conflict = ConflictPolicy::AutoRename;
    let report = bench.pack(&spec);
    let root = VPath::archive(&report.outputs[0]);
    let holds = tree(&bench.archives(), &root);
    assert_eq!(holds, ["d/", "d/a", "d/b", "d/d.zip"]);
}

#[test]
fn an_archive_that_is_packed_is_not_replaced() {
    let bench = Bench::new(&[("a", "a")]);
    bench.pack(&bench.spec(&["a"], "a.zip"));
    let mut spec = bench.spec(&["a"], "a.zip");
    spec.conflict = ConflictPolicy::Overwrite;
    // The archive itself, and what is in it.
    for source in [spec.target.clone(), at(&bench.root("a.zip"), "a")] {
        spec.sources = vec![source];
        let report = bench.pack(&spec);
        assert_eq!(report.outputs.len(), 1);
        assert_ne!(report.outputs[0], spec.target);
        assert_eq!(bench.holds("a.zip"), ["a"]);
    }
    assert_eq!(bench.made().len(), 3);
}

#[test]
fn a_file_that_cannot_be_read_is_told_and_left_out() {
    let bench = Bench::new(&[("d/a", "a"), ("d/c", "c")]);
    let report = bench.run(&bench.spec(&["d", "없음"], "d.zip"), &NonInteractive);
    assert_eq!(report.outcome, Outcome::CompletedWithErrors);
    let [failure] = &report.failures[..] else {
        panic!("{:?}", report.failures);
    };
    assert_eq!(
        (failure.stage, failure.kind),
        (Stage::Plan, ErrorKind::NotFound)
    );
    assert_eq!(bench.holds("d.zip"), ["d/", "d/a", "d/c"]);

    // An archive of nothing is not made.
    let report = bench.run(&bench.spec(&["없음"], "none.zip"), &NonInteractive);
    assert_eq!(report.outcome, Outcome::CompletedWithErrors);
    assert_eq!(bench.made(), ["d.zip"]);
}

#[cfg(unix)]
#[test]
fn an_item_that_is_no_file_is_told_and_left_out() {
    use std::os::unix::net::UnixListener;

    let bench = Bench::new(&[("d/a", "a")]);
    let _socket = UnixListener::bind(bench.from.path().join("d/s")).expect("made");
    let report = bench.run(&bench.spec(&["d"], "d.zip"), &NonInteractive);
    let reasons: Vec<_> = report
        .failures
        .iter()
        .map(|failure| &failure.reason)
        .collect();
    assert_eq!(reasons, [&Some(FailureReason::NotARegularFile)]);
    assert_eq!(bench.holds("d.zip"), ["d/", "d/a"]);
    // By itself it is all there is to pack.
    let report = bench.run(&bench.spec(&["d/s"], "s.zip"), &NonInteractive);
    assert_eq!((report.failures.len(), report.outputs.len()), (1, 0));
    assert_eq!(bench.made(), ["d.zip"]);
}

#[test]
fn a_full_disk_leaves_nothing() {
    let bench = Bench::new(&[("d/a", "")]);
    std::fs::write(bench.from.path().join("d/large"), noise(300_000)).expect("written");
    // The third piece, and one archive.
    for (piece, file) in [(Some(100_000), 2), (None, 0)] {
        let disk = FaultyProvider::local(vec![Fault::DiskFull { file, after: 5_000 }]);
        let mut vfs = disk.vfs();
        vfs.register(Arc::new(bench.archives()));
        let mut spec = bench.spec(&["d"], "d.zip");
        spec.piece = piece;
        let report = run_in(&vfs, &spec, &NonInteractive);
        assert_eq!(report.outcome, Outcome::Aborted);
        let [failure] = &report.failures[..] else {
            panic!("{:?}", report.failures);
        };
        assert_eq!(
            (failure.stage, failure.kind),
            (Stage::Write, ErrorKind::StorageFull)
        );
        assert_eq!(failure.target.as_ref(), Some(&spec.target));
        assert_eq!(bench.made(), [""; 0]);
        assert_eq!(report.retry_spec(), Some(JobSpec::Pack(spec)));
    }
}

#[test]
fn a_stopped_pack_leaves_nothing() {
    let bench = Bench::new(&[]);
    let bytes = noise(1 << 20).repeat(64);
    std::fs::write(bench.from.path().join("large"), bytes).expect("written");
    for format in [PackFormat::Zip, PackFormat::SevenZ, PackFormat::TarXz] {
        let config = EngineConfig::new(bench.vfs(), Arc::new(NonInteractive));
        let (engine, events) = JobEngine::start(config);
        let mut spec = bench.spec(&["large"], "large.zip");
        spec.how.format = format;
        let id = engine.submit(JobSpec::Pack(spec));
        let begun = |event: &JobEvent| matches!(event, JobEvent::Progress { progress, .. } if progress.done.bytes > 0);
        wait_for(&events, WAIT, begun);
        engine.cancel(id);
        let report = wait_finished(&events, id, WAIT);
        assert_eq!(report.outcome, Outcome::Cancelled, "{:?}", report.failures);
        assert_eq!(bench.made(), [""; 0]);
    }
}

#[test]
fn a_taken_name_asks_or_gets_a_number() {
    let bench = Bench::new(&[("a", "new")]);
    let taken = bench.to.path().join("a.tar.gz");
    std::fs::write(&taken, "old").expect("written");
    let mut spec = bench.spec(&["a"], "a.tar.gz");
    spec.how.format = PackFormat::TarGz;

    let ask = |action| ScriptedResolver::new().on_conflict(ConflictAnswer::once(action));
    let resolver = ask(ConflictAction::Skip);
    let report = bench.run(&spec, &resolver);
    assert_eq!((report.outcome, report.skipped), (Outcome::Completed, 1));
    let target = spec.target.clone();
    assert_eq!(resolver.calls(), [ResolverCall::Conflict { target }]);
    assert_eq!(std::fs::read(&taken).expect("there"), b"old");

    let report = bench.run(&spec, &ask(ConflictAction::Rename));
    let second = second("a", ".tar.gz");
    assert_eq!(report.outputs, [local(&bench.to.path().join(&second))]);
    assert_eq!(bench.holds(&second), ["a"]);

    let report = bench.run(&spec, &ask(ConflictAction::Cancel));
    assert_eq!(report.outcome, Outcome::Cancelled);
    let report = bench.run(&spec, &ask(ConflictAction::Overwrite));
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    assert_eq!(bench.holds("a.tar.gz"), ["a"]);
    assert_eq!(bench.made().len(), 2);

    // A folder is never replaced.
    std::fs::remove_file(&taken).expect("removed");
    std::fs::create_dir(&taken).expect("made");
    spec.conflict = ConflictPolicy::Overwrite;
    let report = bench.run(&spec, &NonInteractive);
    assert_eq!(report.failures[0].reason, Some(FailureReason::KindMismatch));
}

#[test]
fn a_split_archive_is_called_by_its_pieces() {
    let bench = Bench::new(&[]);
    let put = |len: usize| std::fs::write(bench.from.path().join("a"), noise(len));
    put(25_000).expect("written");
    let mut spec = bench.spec(&["a"], "a.zip");
    spec.piece = Some(10_000);
    let report = bench.pack(&spec);
    assert_eq!(bench.made(), ["a.zip.001", "a.zip.002", "a.zip.003"]);
    assert_eq!(report.outputs.len(), 3);
    let first = at(&bench.root("a.zip.001"), "a");
    assert!(read(&bench.archives(), &first).expect("read") == noise(25_000));

    // One piece of another is enough for the name to be taken.
    std::fs::remove_file(bench.to.path().join("a.zip.001")).expect("removed");
    spec.conflict = ConflictPolicy::AutoRename;
    bench.pack(&spec);
    let other = second("a", ".zip");
    let other = |n| format!("{other}.00{n}");
    assert!(bench.made().contains(&other(1)), "{:?}", bench.made());
    for n in 1..=3 {
        std::fs::remove_file(bench.to.path().join(other(n))).expect("removed");
    }

    // The new one has fewer: none of the old is left to be taken for a part of it.
    put(15_000).expect("written");
    spec.conflict = ConflictPolicy::Overwrite;
    let report = bench.pack(&spec);
    assert_eq!(bench.made(), ["a.zip.001", "a.zip.002"]);
    let Some(UndoRecord::Copied { overwritten, .. }) = report.undo else {
        panic!("{:?}", report.undo);
    };
    assert_eq!(overwritten, 1);

    // What fits into one file is one.
    put(5_000).expect("written");
    bench.pack(&spec);
    assert_eq!(bench.made(), ["a.zip"]);
}

/// The old one is whole again when the new one cannot have all of its names.
#[test]
fn a_split_archive_that_cannot_be_replaced_is_there_again() {
    let bench = Bench::new(&[]);
    let put = |len: usize| std::fs::write(bench.from.path().join("a"), noise(len));
    put(25_000).expect("written");
    let mut spec = bench.spec(&["a"], "a.zip");
    spec.piece = Some(10_000);
    spec.conflict = ConflictPolicy::Overwrite;
    bench.pack(&spec);
    let pieces = ["a.zip.001", "a.zip.002", "a.zip.003"];
    let all = || pieces.map(|name| std::fs::read(bench.to.path().join(name)).expect("there"));
    let before = all();
    // Somebody's file has the first name an old piece would get meanwhile.
    std::fs::write(bench.to.path().join("a.zip.002.old"), "mine").expect("written");
    let names = [&pieces[..2], &["a.zip.002.old"], &pieces[2..]].concat();
    put(26_000).expect("written");
    // Three old ones go aside, and three new ones get their names; one rename more is for the name
    // that is taken.
    for call in 0..7 {
        let disk = FaultyProvider::local(vec![Fault::FailRename { call }]);
        let mut vfs = disk.vfs();
        vfs.register(Arc::new(bench.archives()));
        let report = run_in(&vfs, &spec, &NonInteractive);
        assert_eq!(report.failures.len(), 1, "{call}");
        assert_eq!(report.warnings, [], "{call}");
        assert_eq!(bench.made(), names, "{call}");
        assert!(all() == before, "{call}");
    }
    bench.pack(&spec);
    assert_eq!(bench.made(), names);
    let first = at(&bench.root("a.zip.001"), "a");
    assert!(read(&bench.archives(), &first).expect("read") == noise(26_000));
    let mine = std::fs::read(bench.to.path().join("a.zip.002.old")).expect("there");
    assert_eq!(mine, b"mine");
}

#[cfg(unix)]
#[test]
fn a_link_is_packed_as_a_link() {
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    use rf_vfs::Provider;

    let bench = Bench::new(&[("d/a", "a"), ("밖/b", "b")]);
    let from = bench.from.path();
    std::os::unix::fs::symlink("../밖", from.join("d/link")).expect("made");
    std::fs::set_permissions(from.join("d/a"), PermissionsExt::from_mode(0o755)).expect("set");
    for format in [PackFormat::Zip, PackFormat::SevenZ, PackFormat::Tar] {
        let name = format!("d.{}", format.ending());
        let mut spec = bench.spec(&["d"], &name);
        spec.how.format = format;
        bench.pack(&spec);
        let p = bench.archives();
        assert_eq!(tree(&p, &bench.root(&name)), ["d/", "d/a", "d/link"]);
        let link = p
            .read_link(&at(&bench.root(&name), "d/link"))
            .expect("a link");
        assert_eq!(link.target, PathBuf::from("../밖"));
        // It can be run when it is unpacked.
        let mode = p.extras(&at(&bench.root(&name), "d/a")).mode;
        assert_eq!(mode.map(|mode| mode & 0o777), Some(0o755), "{format:?}");
    }
}

#[test]
fn mac_folder_settings_stay_out() {
    let bench = Bench::new(&[("d/.DS_Store", "x"), ("d/a", "a"), (".DS_Store", "chosen")]);
    let report = bench.pack(&bench.spec(&["d", ".DS_Store"], "d.zip"));
    // The app shows none of them in an archive, unless it is told to.
    let p = bench.archives();
    p.set_options(Options {
        hide_mac_files: false,
        ..Options::default()
    });
    assert_eq!(tree(&p, &bench.root("d.zip")), ["d/", "d/a", ".DS_Store"]);
    assert_eq!(report.done, report.planned);
}

#[test]
fn items_of_an_archive_can_be_packed() {
    let bench = Bench::new(&[("d/a", "a"), ("d/b", "b"), ("c", "c")]);
    let mut locked = bench.spec(&["d", "c"], "locked.7z");
    locked.how = PackHow {
        format: PackFormat::SevenZ,
        lock: Lock::With {
            password: Password::new("비밀"),
            names: false,
        },
        ..PackHow::default()
    };
    bench.pack(&locked);
    let mut spec = bench.spec(&[], "again.zip");
    spec.sources = vec![at(&bench.root("locked.7z"), "d")];
    // It is asked for, once.
    let resolver = ScriptedResolver::new().on_password(Some("비밀"));
    let report = bench.run(&spec, &resolver);
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    assert_eq!(bench.holds("again.zip"), ["d/", "d/a", "d/b"]);
    let b = at(&bench.root("again.zip"), "d/b");
    assert_eq!(read(&bench.archives(), &b).expect("read"), b"b");
}

/// Nor does the log, and what the job says of itself.
#[test]
fn the_journal_holds_no_password() {
    let bench = Bench::new(&[("a", "a")]);
    let journal = tempfile::tempdir().expect("a folder");
    let config = EngineConfig::new(bench.vfs(), Arc::new(NonInteractive));
    let (engine, events) = JobEngine::start(config.with_journal(journal.path()));
    let mut spec = bench.spec(&["a"], "a.zip");
    let secret = "아무도 모르는 말";
    spec.how.lock = Lock::With {
        password: Password::new(secret),
        names: false,
    };
    let id = engine.submit(JobSpec::Pack(spec));
    let report = wait_finished(&events, id, WAIT);
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    assert!(engine.shutdown(WAIT));
    let written = std::fs::read_to_string(journal.path().join(JOURNAL_FILE)).expect("written");
    assert!(written.contains("a.zip"));
    let mut log = Vec::new();
    report.write_log(&mut log).expect("written");
    let log = String::from_utf8(log).expect("text");
    for text in [written, log, format!("{report:?}")] {
        assert!(!text.contains(secret));
    }
    assert!(list(&bench.archives(), &bench.root("a.zip")).is_ok());
    let locked = read(&bench.archives(), &at(&bench.root("a.zip"), "a"));
    assert_eq!(
        locked.expect_err("locked").kind(),
        ErrorKind::PasswordNeeded
    );
}

/// One that was to be locked would be an open one.
#[test]
fn a_locked_pack_does_not_run_again_after_a_crash() {
    let bench = Bench::new(&[("a", "a")]);
    let journal = tempfile::tempdir().expect("a folder");
    let mut spec = bench.spec(&["a"], "a.zip");
    let open = JobSpec::Pack(spec.clone());
    spec.how.lock = Lock::With {
        password: Password::new("비밀"),
        names: false,
    };
    let start = |disk: &Arc<FaultyProvider>| {
        let mut vfs = disk.vfs();
        vfs.register(Arc::new(bench.archives()));
        let config = EngineConfig::new(vfs, Arc::new(NonInteractive));
        JobEngine::start(config.with_journal(journal.path()))
    };
    let disk = FaultyProvider::local(vec![Fault::Crash { file: 0, after: 10 }]);
    let (engine, _events) = start(&disk);
    engine.submit(JobSpec::Pack(spec));
    assert!(disk.wait_crashed(WAIT));
    assert_eq!(bench.made().len(), 1, "the temporary file");
    // The app has ended: nothing of it runs any more.
    std::mem::forget(engine);

    let (engine, events) = start(&FaultyProvider::local(Vec::new()));
    wait_for(&events, WAIT, |event| {
        matches!(event, JobEvent::Recovered { .. })
    });
    let recovered = engine.recovered();
    assert_eq!(recovered.len(), 1);
    assert!(!recovered[0].spec.can_run_again());
    assert!(open.can_run_again());
    assert_eq!(bench.made(), [""; 0], "it is tidied up");
    // Even so.
    let id = engine.resubmit_recovered(recovered[0].id).expect("listed");
    let report = wait_finished(&events, id, WAIT);
    assert_eq!(report.failures[0].kind, ErrorKind::Unsupported);
    assert_eq!(bench.made(), [""; 0]);
}

#[cfg(unix)]
#[test]
fn the_undo_sends_the_archive_to_the_trash() {
    let bench = Bench::new(&[("a", "a")]);
    let trash = tempfile::tempdir().expect("a folder");
    let root = trash.path().join("Trash");
    let disk = FaultyProvider::local(vec![Fault::TrashInto { root }]);
    let mut vfs = disk.vfs();
    vfs.register(Arc::new(bench.archives()));
    let mut spec = bench.spec(&["a"], "a.zip");
    spec.piece = Some(60);
    let report = run_in(&vfs, &spec, &NonInteractive);
    assert!(bench.made().len() > 1, "{:?}", report.failures);
    let undo = JobSpec::Undo(report.undo.expect("it can be"));
    let env = ExecEnv::new(&vfs, &NonInteractive);
    let report = execute(JobId::generate(), &undo, &env);
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    assert_eq!(bench.made(), [""; 0]);
}

/// A name that comes up while the archive is packed is not written over.
#[test]
fn a_name_taken_meanwhile_is_left_alone() {
    let bench = Bench::new(&[]);
    std::fs::write(bench.from.path().join("a"), noise(25_000)).expect("written");
    let disk = FaultyProvider::local(vec![Fault::Hold { file: 0 }]);
    let mut vfs = disk.vfs();
    vfs.register(Arc::new(bench.archives()));
    let mut spec = bench.spec(&["a"], "a.zip");
    spec.piece = Some(10_000);
    let job = std::thread::spawn(move || run_in(&vfs, &spec, &NonInteractive));
    assert!(disk.wait_held(WAIT));
    let mine = bench.to.path().join("a.zip.002");
    std::fs::write(&mine, "mine").expect("written");
    disk.release();
    let report = job.join().expect("ended");
    assert_eq!(report.outcome, Outcome::Aborted);
    assert_eq!(report.failures[0].stage, Stage::Commit);
    assert_eq!(report.failures[0].kind, ErrorKind::AlreadyExists);
    assert_eq!(bench.made(), ["a.zip.002"]);
    assert_eq!(std::fs::read(&mine).expect("there"), b"mine");
}
