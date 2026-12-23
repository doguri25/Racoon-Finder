//! What is in an archive, changed by jobs: what goes in and out, and what is left when a job stops.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use common::{at, list, noise, provider, read, tree};
use rf_archive::{ArchiveProvider, Options};
use rf_core::{Entry, EntryKind, ErrorKind, Os, VPath};
use rf_jobs::testkit::{
    Fault, FaultyProvider, ResolverCall, ScriptedResolver, temp_files, write_tree,
};
use rf_jobs::{
    ConflictAction, ConflictAnswer, ConflictPolicy, Control, CopyOf, CreateKind, DefaultLanes,
    DeleteCopiesSpec, DeleteMethod, DeleteSpec, ErrorPolicy, ExecEnv, FailureReason, IssueKind,
    JobId, JobReport, JobSpec, LaneId, LanePolicy, NonInteractive, Outcome, PackSpec, Resolver,
    Stage, TransferItem, TransferMode, TransferOptions, TransferSpec, UndoRecord, execute,
    numbered_name,
};
use rf_vfs::{Capabilities, DiskSpace, Lock, PackFormat, PackHow, Password, Provider, Vfs};

const WAIT: Duration = Duration::from_secs(20);

/// The formats that can be changed.
const CHANGED: [PackFormat; 2] = [PackFormat::Zip, PackFormat::SevenZ];

/// A folder with files and archives, and one of the provider's own.
struct Bench {
    dir: tempfile::TempDir,
    kept: tempfile::TempDir,
}

impl Bench {
    /// With the files `files` (see [`write_tree`]).
    fn new(files: &[(&str, &str)]) -> Bench {
        let folder = || tempfile::tempdir().expect("a folder");
        let bench = Bench {
            dir: folder(),
            kept: folder(),
        };
        write_tree(bench.dir.path(), files);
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

    fn disk(&self, path: &str) -> PathBuf {
        path.split('/')
            .fold(self.dir.path().to_path_buf(), |dir, name| dir.join(name))
    }

    /// The path `path` in the folder; what comes after a `!` is in the archive before it.
    fn path(&self, path: &str) -> VPath {
        let local = |path: &str| VPath::local(self.disk(path)).expect("a path");
        match path.split_once('!') {
            None => local(path),
            Some((file, "")) => VPath::archive(&local(file)),
            Some((file, inside)) => at(
                &VPath::archive(&local(file)),
                inside.trim_start_matches('/'),
            ),
        }
    }

    /// Packs the items `sources`, which go, into the archive `name`.
    fn pack(&self, sources: &[&str], name: &str, how: PackHow) {
        let spec = PackSpec {
            sources: sources.iter().map(|path| self.path(path)).collect(),
            target: self.path(name),
            how,
            piece: None,
            conflict: ConflictPolicy::Ask,
            errors: ErrorPolicy::Continue,
        };
        self.well(&JobSpec::Pack(spec));
        for source in sources {
            let path = self.disk(source);
            let gone = if path.is_dir() {
                std::fs::remove_dir_all(&path)
            } else {
                std::fs::remove_file(&path)
            };
            gone.expect("removed");
        }
    }

    fn run(&self, spec: &JobSpec, resolver: &dyn Resolver) -> JobReport {
        run_in(&self.vfs(), spec, resolver)
    }

    /// Runs `spec`, which goes well.
    fn well(&self, spec: &JobSpec) -> JobReport {
        let report = self.run(spec, &NonInteractive);
        assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
        assert_eq!(report.warnings, []);
        assert_eq!(report.done, report.planned);
        report
    }

    /// Runs `spec`, which goes well but for what it leaves out.
    fn in_part(&self, spec: &JobSpec) -> JobReport {
        let report = self.run(spec, &NonInteractive);
        assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
        assert_eq!(report.warnings, []);
        report
    }

    /// The transfer of `items`, each to its target.
    fn transfer(&self, mode: TransferMode, items: &[(&str, &str)]) -> TransferSpec {
        let item = |(source, target): &(&str, &str)| TransferItem {
            source: self.path(source),
            target: self.path(target),
        };
        TransferSpec {
            mode,
            items: items.iter().map(item).collect(),
            options: TransferOptions {
                errors: ErrorPolicy::Continue,
                ..TransferOptions::default()
            },
            retried: false,
            to_open: false,
            resumes: None,
        }
    }

    fn copy(&self, items: &[(&str, &str)]) -> TransferSpec {
        self.transfer(TransferMode::Copy, items)
    }

    fn moved(&self, items: &[(&str, &str)]) -> TransferSpec {
        self.transfer(TransferMode::Move, items)
    }

    /// What the archive called `name` holds.
    fn holds(&self, name: &str) -> Vec<String> {
        let mut names = tree(&self.archives(), &self.path(&format!("{name}!")));
        names.sort();
        names
    }

    fn text(&self, path: &str) -> String {
        let bytes = read(&self.archives(), &self.path(path)).expect("read");
        String::from_utf8(bytes).expect("text")
    }

    fn entry(&self, path: &str) -> Entry {
        self.archives().stat(&self.path(path)).expect("there")
    }

    /// What is in the folder itself.
    fn on_disk(&self) -> Vec<String> {
        fn walk(dir: &Path, above: &str, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).expect("listed") {
                let entry = entry.expect("listed");
                let name = entry.file_name().into_string().expect("text");
                if entry.file_type().expect("known").is_dir() {
                    found.push(format!("{above}{name}/"));
                    walk(&entry.path(), &format!("{above}{name}/"), found);
                } else {
                    found.push(format!("{above}{name}"));
                }
            }
        }
        let mut found = Vec::new();
        walk(self.dir.path(), "", &mut found);
        found.sort();
        found
    }

    fn bytes(&self, name: &str) -> Vec<u8> {
        std::fs::read(self.disk(name)).expect("read")
    }
}

fn run_in(vfs: &Vfs, spec: &JobSpec, resolver: &dyn Resolver) -> JobReport {
    execute(JobId::generate(), spec, &ExecEnv::new(vfs, resolver))
}

fn how(format: PackFormat) -> PackHow {
    PackHow {
        format,
        ..PackHow::default()
    }
}

fn locked(format: PackFormat, names: bool) -> PackHow {
    PackHow {
        lock: Lock::With {
            password: Password::new("secret"),
            names,
        },
        ..how(format)
    }
}

/// What a second thing called `stem` is called, ending in `ending`.
fn second(stem: &str, ending: &str) -> String {
    let name = numbered_name(format!("{stem}{ending}").as_ref(), 2, false, Os::CURRENT);
    name.into_string().expect("text")
}

fn undo(report: &JobReport) -> JobSpec {
    JobSpec::Undo(report.undo.clone().expect("it can be undone"))
}

fn delete(paths: Vec<VPath>, method: DeleteMethod) -> JobSpec {
    JobSpec::Delete(DeleteSpec {
        paths,
        method,
        errors: ErrorPolicy::Continue,
        retried: false,
    })
}

#[test]
fn a_copy_into_an_archive_puts_the_files_there() {
    for format in CHANGED {
        let files = [
            ("old/a", "old a"),
            ("여행/사진.txt", "산"),
            ("여행/빈 것/", ""),
            ("b", "b"),
        ];
        let bench = Bench::new(&files);
        bench.pack(&["old"], "z", how(format));
        let spec = bench.copy(&[("여행", "z!old/여행"), ("b", "z!b")]);
        let report = bench.well(&JobSpec::Transfer(spec));
        let expected = [
            "b",
            "old/",
            "old/a",
            "old/여행/",
            "old/여행/빈 것/",
            "old/여행/사진.txt",
        ];
        assert_eq!(bench.holds("z"), expected, "{format:?}");
        assert_eq!(bench.text("z!old/여행/사진.txt"), "산");
        assert_eq!(bench.text("z!old/a"), "old a");
        assert_eq!((report.done.files, report.done.dirs), (2, 2));
        assert_eq!(
            report.outputs,
            [bench.path("z!old/여행"), bench.path("z!b")]
        );
        let left = ["b", "z", "여행/", "여행/빈 것/", "여행/사진.txt"];
        assert_eq!(bench.on_disk(), left);
    }
}

/// The names of a Mac's files come in pieces, and what its Finder keeps is no file of the user's.
#[test]
fn names_go_in_whole_and_what_the_finder_keeps_does_not() {
    let decomposed = "\u{1112}\u{1161}\u{11ab}";
    let bench = Bench::new(&[("x", "x"), ("d/.DS_Store", "f"), ("d/a", "a")]);
    write_tree(bench.dir.path(), &[(decomposed, "h")]);
    bench.pack(&["x"], "z.zip", how(PackFormat::Zip));
    let target = format!("z.zip!{decomposed}");
    let spec = bench.copy(&[(decomposed, &target), ("d", "z.zip!d")]);
    bench.well(&JobSpec::Transfer(spec));
    let archives = bench.archives();
    archives.set_options(Options {
        hide_mac_files: false,
        ..Options::default()
    });
    let mut names = tree(&archives, &bench.path("z.zip!"));
    names.sort();
    assert_eq!(names, ["d/", "d/a", "x", "한"]);
}

#[test]
fn a_taken_name_inside_asks_as_a_folder_does() {
    let number = second("a", ".txt");
    let answers = [
        (ConflictAction::Skip, vec!["a.txt"], "old", None),
        (ConflictAction::Overwrite, vec!["a.txt"], "new", None),
        (
            ConflictAction::Rename,
            vec![&*number, "a.txt"],
            "old",
            Some(&*number),
        ),
    ];
    for format in CHANGED {
        for (action, holds, text, other) in &answers {
            let bench = Bench::new(&[("a.txt", "old")]);
            bench.pack(&["a.txt"], "z", how(format));
            write_tree(bench.dir.path(), &[("a.txt", "new")]);
            let resolver = ScriptedResolver::new().on_conflict(ConflictAnswer::once(*action));
            let spec = bench.copy(&[("a.txt", "z!a.txt")]);
            let report = bench.run(&JobSpec::Transfer(spec), &resolver);
            assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
            let target = bench.path("z!a.txt");
            assert_eq!(resolver.calls(), [ResolverCall::Conflict { target }]);
            let mut holds = holds.clone();
            holds.sort_unstable();
            assert_eq!(bench.holds("z"), holds, "{format:?} {action:?}");
            assert_eq!(bench.text("z!a.txt"), *text);
            if let Some(other) = other {
                assert_eq!(bench.text(&format!("z!{other}")), "new");
            }
            assert_eq!(report.done, report.planned);
        }
    }
}

/// A folder joins the one of its name, whose spelling stays.
#[test]
fn a_folder_goes_into_the_one_that_is_there() {
    let bench = Bench::new(&[("d/a", "1"), ("d/e/x", "x")]);
    bench.pack(&["d"], "z.zip", how(PackFormat::Zip));
    write_tree(
        bench.dir.path(),
        &[("d/a", "2"), ("d/b", "b"), ("d/e/y", "y")],
    );
    let mut spec = bench.copy(&[("d", "z.zip!d")]);
    spec.options.conflict = ConflictPolicy::Overwrite;
    let report = bench.well(&JobSpec::Transfer(spec));
    let expected = ["d/", "d/a", "d/b", "d/e/", "d/e/x", "d/e/y"];
    assert_eq!(bench.holds("z.zip"), expected);
    assert_eq!(bench.text("z.zip!d/a"), "2");
    assert_eq!(report.outputs, []);
    let Some(UndoRecord::Copied {
        created,
        overwritten,
        ..
    }) = &report.undo
    else {
        panic!("{:?}", report.undo);
    };
    let created: Vec<_> = created.iter().map(|item| item.path.clone()).collect();
    assert_eq!(
        (created, *overwritten),
        (vec![bench.path("z.zip!d/b"), bench.path("z.zip!d/e/y")], 1)
    );
}

/// The old item goes only for one that is there.
#[test]
fn what_cannot_be_read_replaces_nothing() {
    for format in CHANGED {
        let bench = Bench::new(&[("a", "old"), ("b", "old b")]);
        bench.pack(&["a", "b"], "z", how(format));
        write_tree(
            bench.dir.path(),
            &[("a", "new"), ("b", "new b"), ("c", "c")],
        );
        let disk = FaultyProvider::local(vec![Fault::FailRead { name: "a".into() }]);
        let mut vfs = disk.vfs();
        vfs.register(Arc::new(bench.archives()));
        let mut spec = bench.copy(&[("a", "z!a"), ("b", "z!b"), ("c", "z!c")]);
        spec.options.conflict = ConflictPolicy::Overwrite;
        let report = run_in(&vfs, &JobSpec::Transfer(spec), &NonInteractive);
        assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
        assert_eq!(report.failures[0].source, Some(bench.path("a")));
        assert_eq!(bench.holds("z"), ["a", "b", "c"], "{format:?}");
        assert_eq!(bench.text("z!a"), "old");
        assert_eq!(bench.text("z!b"), "new b");
        assert_eq!(report.done.files, 2);
    }
}

#[test]
fn a_move_in_deletes_the_sources_after_the_archive_is_in_place() {
    for format in CHANGED {
        let bench = Bench::new(&[("x", "x"), ("d/a", "a"), ("d/.DS_Store", "f"), ("b", "b")]);
        bench.pack(&["x"], "z", how(format));
        let disk = FaultyProvider::local(vec![Fault::FailDelete { name: "b".into() }]);
        let mut vfs = disk.vfs();
        vfs.register(Arc::new(bench.archives()));
        let spec = bench.moved(&[("d", "z!d"), ("b", "z!b")]);
        let report = run_in(&vfs, &JobSpec::Transfer(spec), &NonInteractive);
        assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
        assert_eq!(report.failures[0].stage, Stage::DeleteSource);
        assert_eq!(bench.on_disk(), ["b", "z"], "{format:?}");
        assert_eq!(bench.holds("z"), ["b", "d/", "d/a", "x"]);
        let moves = match &report.undo {
            Some(UndoRecord::Moved { moves, .. }) => moves.len(),
            other => panic!("{other:?}"),
        };
        assert_eq!(moves, 1);

        // Back out again.
        let report = bench.run(&undo(&report), &NonInteractive);
        assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
        assert_eq!(bench.holds("z"), ["b", "x"]);
        // What the Finder kept about the folder went with it.
        assert_eq!(bench.on_disk(), ["b", "d/", "d/a", "z"]);
        // And in.
        bench.well(&undo(&report));
        assert_eq!(bench.holds("z"), ["b", "d/", "d/a", "x"]);
        assert_eq!(bench.on_disk(), ["b", "z"]);
    }
}

#[test]
fn a_move_out_takes_the_items_from_the_archive() {
    for format in CHANGED {
        let files = [
            ("d/a", "a"),
            ("d/e/b", "b"),
            ("c", "c"),
            ("x", "x"),
            ("out/c", "taken"),
        ];
        let bench = Bench::new(&files);
        bench.pack(&["d", "c", "x"], "z", how(format));
        let mut spec = bench.moved(&[("z!d", "out/d"), ("z!c", "out/c")]);
        spec.options.conflict = ConflictPolicy::Skip;
        let report = bench.in_part(&JobSpec::Transfer(spec));
        assert_eq!(report.skipped, 1);
        assert_eq!(bench.holds("z"), ["c", "x"], "{format:?}");
        let out = [
            "out/",
            "out/c",
            "out/d/",
            "out/d/a",
            "out/d/e/",
            "out/d/e/b",
            "z",
        ];
        assert_eq!(bench.on_disk(), out);
        assert_eq!(bench.bytes("out/d/e/b"), b"b");

        let report = bench.well(&undo(&report));
        assert_eq!(bench.holds("z"), ["c", "d/", "d/a", "d/e/", "d/e/b", "x"]);
        assert_eq!(bench.on_disk(), ["out/", "out/c", "z"]);
        bench.well(&undo(&report));
        assert_eq!(bench.holds("z"), ["c", "x"]);
    }
}

/// Of a folder that goes into another one, what cannot go stays with the folder.
#[test]
fn a_move_out_leaves_what_was_skipped() {
    let bench = Bench::new(&[("d/a", "a"), ("d/b", "b"), ("out/d/b", "taken")]);
    bench.pack(&["d"], "z.zip", how(PackFormat::Zip));
    let mut spec = bench.moved(&[("z.zip!d", "out/d")]);
    spec.options.conflict = ConflictPolicy::Skip;
    let report = bench.in_part(&JobSpec::Transfer(spec));
    assert_eq!(bench.holds("z.zip"), ["d/", "d/b"]);
    assert_eq!(
        bench.on_disk(),
        ["out/", "out/d/", "out/d/a", "out/d/b", "z.zip"]
    );
    bench.well(&undo(&report));
    assert_eq!(bench.holds("z.zip"), ["d/", "d/a", "d/b"]);
    assert_eq!(bench.on_disk(), ["out/", "out/d/", "out/d/b", "z.zip"]);
}

/// Nobody saw it, and it is nowhere else.
#[test]
fn a_move_out_leaves_what_only_macos_has_of_an_item() {
    let mac = ["d/a.txt", "d/._a.txt", "d/k", "b", "__MACOSX/._b"];
    let bench = Bench::new(&mac.map(|name| (name, name)));
    let seen = |bench: &Bench| {
        let archives = bench.archives();
        archives.set_options(Options {
            hide_mac_files: false,
            ..Options::default()
        });
        let mut names = tree(&archives, &bench.path("z.zip!"));
        names.sort();
        names
    };
    bench.pack(&["d", "b", "__MACOSX"], "z.zip", how(PackFormat::Zip));
    assert_eq!(bench.holds("z.zip"), ["b", "d/", "d/a.txt", "d/k"]);
    let moved = bench.moved(&[("z.zip!d", "d"), ("z.zip!b", "b")]);
    bench.well(&JobSpec::Transfer(moved));
    assert_eq!(bench.on_disk(), ["b", "d/", "d/a.txt", "d/k", "z.zip"]);
    assert_eq!(
        seen(&bench),
        ["__MACOSX/", "__MACOSX/._b", "d/", "d/._a.txt"]
    );
    // Nothing hides it now.
    assert_eq!(bench.holds("z.zip"), ["d/", "d/._a.txt"]);
}

/// What the archive would not show stays where it can be seen, and the undo brings back the rest.
#[test]
fn a_move_in_leaves_what_would_not_show() {
    let bench = Bench::new(&[
        ("x", "x"),
        ("e/n", "n"),
        ("e/._n", "of the user"),
        ("e/._alone", "alone"),
        ("__MACOSX/k", "k"),
        ("._x", "of x"),
    ]);
    bench.pack(&["x"], "z.zip", how(PackFormat::Zip));
    let items = [
        ("e", "z.zip!e"),
        ("__MACOSX", "z.zip!__MACOSX"),
        ("._x", "z.zip!._x"),
    ];
    let spec = JobSpec::Transfer(bench.moved(&items));
    let report = bench.run(&spec, &NonInteractive);
    assert_eq!(report.outcome, Outcome::CompletedWithErrors);
    let mut left: Vec<_> = report
        .failures
        .iter()
        .map(|failure| {
            assert_eq!(failure.reason, Some(FailureReason::UnseenThere));
            failure.source.clone().expect("a source")
        })
        .collect();
    left.sort_by_key(ToString::to_string);
    let mut there = ["e/._n", "__MACOSX", "._x"].map(|path| bench.path(path));
    there.sort_by_key(ToString::to_string);
    assert_eq!(left, there);
    assert_eq!(
        bench.on_disk(),
        ["._x", "__MACOSX/", "__MACOSX/k", "e/", "e/._n", "z.zip"]
    );
    assert_eq!(bench.holds("z.zip"), ["e/", "e/._alone", "e/n", "x"]);
    // Trying again is no use.
    assert_eq!(report.retry_spec(), None);

    bench.in_part(&undo(&report));
    assert_eq!(
        bench.on_disk(),
        [
            "._x",
            "__MACOSX/",
            "__MACOSX/k",
            "e/",
            "e/._alone",
            "e/._n",
            "e/n",
            "z.zip"
        ]
    );
    assert_eq!(bench.holds("z.zip"), ["x"]);

    // A copy takes all of it: nothing is lost.
    let copied = bench.in_part(&JobSpec::Transfer(bench.copy(&items)));
    assert_eq!(copied.failures, []);
}

#[test]
fn a_move_between_two_archives() {
    let bench = Bench::new(&[("d/a", "a"), ("x", "x"), ("y", "y")]);
    bench.pack(&["d", "x"], "1.zip", how(PackFormat::Zip));
    bench.pack(&["y"], "2.7z", how(PackFormat::SevenZ));
    let report = bench.well(&JobSpec::Transfer(bench.moved(&[("1.zip!d", "2.7z!d")])));
    assert_eq!(bench.holds("1.zip"), ["x"]);
    assert_eq!(bench.holds("2.7z"), ["d/", "d/a", "y"]);
    bench.well(&undo(&report));
    assert_eq!(bench.holds("1.zip"), ["d/", "d/a", "x"]);
    assert_eq!(bench.holds("2.7z"), ["y"]);
}

#[test]
fn a_move_within_an_archive_is_a_rename() {
    for format in CHANGED {
        let files = [("d/a", "a"), ("d/b", "b"), ("e/d/b", "taken"), ("c", "c")];
        let bench = Bench::new(&files);
        bench.pack(&["d", "e", "c"], "z", how(format));
        let packed = std::fs::metadata(bench.disk("z")).expect("there").len();
        let mut spec = bench.moved(&[("z!d", "z!e/d"), ("z!c", "z!e/c")]);
        spec.options.conflict = ConflictPolicy::Overwrite;
        let report = bench.well(&JobSpec::Transfer(spec));
        assert_eq!(bench.holds("z"), ["e/", "e/c", "e/d/", "e/d/a", "e/d/b"]);
        assert_eq!(bench.text("z!e/d/b"), "b");
        // Nothing was unpacked and packed again.
        assert_eq!(report.done.bytes, packed, "{format:?}");
        let report = bench.run(&undo(&report), &NonInteractive);
        assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
        assert_eq!(bench.holds("z"), ["c", "d/", "d/a", "d/b", "e/", "e/d/"]);
    }
}

#[test]
fn a_copy_within_an_archive() {
    for format in CHANGED {
        let bench = Bench::new(&[("d/a.txt", "a"), ("b", "b")]);
        bench.pack(&["d", "b"], "z", how(format));
        // Onto itself it gets a number, as anywhere.
        let spec = bench.copy(&[("z!d", "z!e"), ("z!d/a.txt", "z!d/a.txt")]);
        bench.well(&JobSpec::Transfer(spec));
        let number = format!("d/{}", second("a", ".txt"));
        let mut expected = vec!["b", "d/", "d/a.txt", &number, "e/", "e/a.txt"];
        expected.sort_unstable();
        assert_eq!(bench.holds("z"), expected, "{format:?}");
        assert_eq!(bench.text("z!e/a.txt"), "a");
    }
}

#[test]
fn a_delete_a_rename_and_a_new_folder_inside() {
    for format in CHANGED {
        let bench = Bench::new(&[("d/a", "a"), ("d/b", "b"), ("c", "c"), ("k", "k")]);
        bench.pack(&["d", "c", "k"], "z", how(format));
        let gone = ["z!d/a", "z!c"].map(|path| bench.path(path)).to_vec();
        // There is no trash in an archive.
        let report = bench.run(&delete(gone.clone(), DeleteMethod::Trash), &NonInteractive);
        assert_eq!(report.failures.len(), 2);
        assert_eq!(report.failures[0].reason, Some(FailureReason::TrashRefused));
        let report = bench.well(&delete(gone, DeleteMethod::Permanent));
        assert_eq!((report.done.files, report.undo), (2, None));
        assert_eq!(bench.holds("z"), ["d/", "d/b", "k"], "{format:?}");
        // What is in a folder of the job goes with it.
        let rename = JobSpec::Rename {
            from: bench.path("z!d"),
            to: bench.path("z!새 이름"),
        };
        let renamed = bench.well(&rename);
        assert_eq!(bench.holds("z"), ["k", "새 이름/", "새 이름/b"]);
        assert_eq!(renamed.outputs, [bench.path("z!새 이름")]);

        let taken = JobSpec::Rename {
            from: bench.path("z!새 이름"),
            to: bench.path("z!k"),
        };
        let report = bench.run(&taken, &NonInteractive);
        assert_eq!(report.failures[0].kind, ErrorKind::AlreadyExists);

        let new = JobSpec::Create {
            parent: bench.path("z!"),
            name: "k".into(),
            kind: CreateKind::Dir,
        };
        let made = bench.well(&new);
        let name = numbered_name("k".as_ref(), 2, true, Os::CURRENT);
        let folder = format!("{}/", name.to_str().expect("text"));
        assert!(bench.holds("z").contains(&folder), "{:?}", bench.holds("z"));
        let modified = bench.entry(&format!("z!{}", folder.trim_end_matches('/')));
        let age = SystemTime::now().duration_since(modified.modified.expect("known"));
        assert!(age.is_ok_and(|age| age < Duration::from_secs(60)));

        // Each back, and forth again.
        let removed = bench.well(&undo(&made));
        assert_eq!(bench.holds("z"), ["k", "새 이름/", "새 이름/b"]);
        bench.well(&undo(&removed));
        assert!(bench.holds("z").contains(&folder));
        bench.well(&undo(&renamed));
        assert!(bench.holds("z").contains(&"d/b".to_owned()));
    }
}

#[test]
fn a_folder_and_what_is_in_it_are_deleted_once() {
    let bench = Bench::new(&[("d/a", "a"), ("d/b", "b"), ("k", "k")]);
    bench.pack(&["d", "k"], "z.zip", how(PackFormat::Zip));
    let paths = ["z.zip!d/a", "z.zip!d", "z.zip!d"].map(|path| bench.path(path));
    let report = bench.run(
        &delete(paths.to_vec(), DeleteMethod::Permanent),
        &NonInteractive,
    );
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    assert_eq!(bench.holds("z.zip"), ["k"]);
}

#[test]
fn an_archive_does_not_go_into_itself() {
    let bench = Bench::new(&[("x", "x"), ("d/b", "b")]);
    bench.pack(&["x"], "d/z.zip", how(PackFormat::Zip));
    for mode in [TransferMode::Copy, TransferMode::Move] {
        let spec = bench.transfer(mode, &[("d/z.zip", "d/z.zip!z.zip")]);
        let report = bench.run(&JobSpec::Transfer(spec), &NonInteractive);
        assert_eq!(
            report.failures[0].reason,
            Some(FailureReason::ArchiveInItself)
        );
        assert_eq!(bench.holds("d/z.zip"), ["x"]);
    }
    // The folder it is in goes in without it, and stays for it.
    let spec = bench.moved(&[("d", "d/z.zip!d")]);
    let report = bench.run(&JobSpec::Transfer(spec), &NonInteractive);
    assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
    assert_eq!(bench.holds("d/z.zip"), ["d/", "d/b", "x"]);
    assert_eq!(bench.on_disk(), ["d/", "d/z.zip"]);
    // Nor does a folder of it go into itself.
    let spec = bench.moved(&[("d/z.zip!d", "d/z.zip!d/d")]);
    let report = bench.run(&JobSpec::Transfer(spec), &NonInteractive);
    assert_eq!(report.failures[0].reason, Some(FailureReason::IntoItself));
    assert_eq!(bench.holds("d/z.zip"), ["d/", "d/b", "x"]);
}

#[test]
fn what_is_only_read_says_so() {
    let bench = Bench::new(&[("a", "a"), ("b", "b"), ("d/", "")]);
    bench.pack(&["a"], "z.tar.gz", how(PackFormat::TarGz));
    write_tree(bench.dir.path(), &[("a", "a")]);
    bench.pack(&["a"], "d/z.zip", how(PackFormat::Zip));
    let archives = bench.archives();
    let gives = |path| archives.capabilities(&bench.path(path));
    assert_eq!(gives("z.tar.gz!"), Capabilities::empty());
    assert_eq!(gives("d/z.zip!"), Capabilities::WRITE);

    let copy = JobSpec::Transfer(bench.copy(&[("b", "z.tar.gz!b")]));
    let rename = JobSpec::Rename {
        from: bench.path("z.tar.gz!a"),
        to: bench.path("z.tar.gz!c"),
    };
    let new = JobSpec::Create {
        parent: bench.path("z.tar.gz!"),
        name: "k".into(),
        kind: CreateKind::Dir,
    };
    let gone = delete(vec![bench.path("z.tar.gz!a")], DeleteMethod::Permanent);
    for spec in [copy, rename, new, gone] {
        let report = bench.run(&spec, &NonInteractive);
        let why: Vec<_> = report
            .failures
            .iter()
            .map(|failure| &failure.reason)
            .collect();
        assert_eq!(why, [&Some(FailureReason::ArchiveReadOnly)], "{spec:?}");
        if matches!(spec, JobSpec::Transfer(_) | JobSpec::Delete(_)) {
            assert_eq!(report.retry_spec(), None);
        }
    }
    // A file nobody may write to.
    let file = bench.disk("d/z.zip");
    let mut free = std::fs::metadata(&file).expect("there").permissions();
    let was = free.clone();
    free.set_readonly(true);
    std::fs::set_permissions(&file, free).expect("set");
    let report = bench.run(
        &JobSpec::Transfer(bench.copy(&[("b", "d/z.zip!b")])),
        &NonInteractive,
    );
    std::fs::set_permissions(&file, was).expect("set");
    assert_eq!(
        report.failures[0].reason,
        Some(FailureReason::ArchiveReadOnly)
    );
    assert_eq!(temp_files(bench.dir.path()), [""; 0]);
}

#[test]
fn a_stop_leaves_the_archive_as_it_was() {
    for format in CHANGED {
        let bench = Bench::new(&[("x", "x"), ("a", "aaaa"), ("b", "b")]);
        bench.pack(&["x"], "z", how(format));
        let before = bench.bytes("z");
        let disk = FaultyProvider::local(vec![Fault::Hold { file: 0 }]);
        let mut vfs = disk.vfs();
        vfs.register(Arc::new(bench.archives()));
        let spec = JobSpec::Transfer(bench.moved(&[("a", "z!a"), ("b", "z!b")]));
        let control = Control::new();
        let stop = control.clone();
        let job = std::thread::spawn(move || {
            let env = ExecEnv::new(&vfs, &NonInteractive).control(stop);
            execute(JobId::generate(), &spec, &env)
        });
        assert!(disk.wait_held(WAIT));
        control.cancel();
        disk.release();
        let report = job.join().expect("ended");
        assert_eq!(report.outcome, Outcome::Cancelled, "{:?}", report.failures);
        assert_eq!(report.failures, []);
        assert_eq!((report.undo, report.done.files), (None, 0));
        assert_eq!(bench.bytes("z"), before, "{format:?}");
        assert_eq!(bench.on_disk(), ["a", "b", "z"]);
    }
}

#[test]
fn a_full_disk_leaves_the_archive_as_it_was() {
    let bench = Bench::new(&[("x", "x")]);
    std::fs::write(bench.disk("big"), noise(300_000)).expect("written");
    std::fs::write(bench.disk("too"), "too").expect("written");
    bench.pack(&["x"], "z.zip", how(PackFormat::Zip));
    let before = bench.bytes("z.zip");
    let disk = FaultyProvider::local(vec![Fault::DiskFull {
        file: 0,
        after: 1000,
    }]);
    let mut vfs = disk.vfs();
    vfs.register(Arc::new(bench.archives()));
    let spec = JobSpec::Transfer(bench.moved(&[("big", "z.zip!big"), ("too", "z.zip!too")]));
    let report = run_in(&vfs, &spec, &NonInteractive);
    assert_eq!(report.outcome, Outcome::Aborted);
    let failures: Vec<_> = report
        .failures
        .iter()
        .map(|failure| (failure.kind, failure.source.clone(), failure.target.clone()))
        .collect();
    let archive = Some(bench.path("z.zip"));
    assert_eq!(failures, [(ErrorKind::StorageFull, None, archive)]);
    assert_eq!(bench.bytes("z.zip"), before);
    assert_eq!(bench.on_disk(), ["big", "too", "z.zip"]);
    // All of it can be tried again.
    assert_eq!(report.retry_spec(), Some(spec));
}

/// All of the archive is written anew beside it.
#[test]
fn the_space_an_archive_takes_again_is_counted() {
    let bench = Bench::new(&[("a", "aaaa")]);
    std::fs::write(bench.disk("x"), noise(100_000)).expect("written");
    bench.pack(&["x"], "z.zip", how(PackFormat::Zip));
    let size = || bench.bytes("z.zip").len() as u64;
    let run = |to: &str, available: u64| {
        let space = DiskSpace {
            total: 1 << 30,
            available,
            free: available,
        };
        let disk = FaultyProvider::local(vec![Fault::Space(space)]);
        let mut vfs = disk.vfs();
        vfs.register(Arc::new(bench.archives()));
        let spec = JobSpec::Transfer(bench.copy(&[("a", to)]));
        run_in(&vfs, &spec, &NonInteractive)
    };
    // What comes in may pack well, so that it is tried.
    let short = IssueKind::NotEnoughSpace {
        needed: size() + 4,
        available: size() + 3,
    };
    let report = run("z.zip!a", size() + 3);
    let issues: Vec<_> = report.issues.iter().map(|issue| &issue.kind).collect();
    assert_eq!(issues, [&short]);
    assert_eq!(bench.holds("z.zip"), ["a", "x"]);
    // But not when what is there does not fit.
    let before = bench.bytes("z.zip");
    let report = run("z.zip!b", size() - 1);
    assert_eq!(report.failures[0].kind, ErrorKind::StorageFull);
    assert_eq!(bench.bytes("z.zip"), before);
    assert_eq!(run("z.zip!b", size() + 4).issues, []);
}

/// While it is written, the new archive is as private as the one it replaces.
#[cfg(unix)]
#[test]
fn nobody_else_can_read_an_archive_that_is_written_anew() {
    use std::os::unix::fs::PermissionsExt;
    let bench = Bench::new(&[("x", "x"), ("a", "a")]);
    bench.pack(&["x"], "z.zip", how(PackFormat::Zip));
    let mode = |path: &Path| {
        let there = std::fs::metadata(path).expect("there");
        there.permissions().mode() & 0o777
    };
    let set = std::fs::Permissions::from_mode(0o640);
    std::fs::set_permissions(bench.disk("z.zip"), set).expect("set");
    let disk = FaultyProvider::local(vec![Fault::Hold { file: 0 }]);
    let mut vfs = disk.vfs();
    vfs.register(Arc::new(bench.archives()));
    let spec = JobSpec::Transfer(bench.copy(&[("a", "z.zip!a")]));
    let job = std::thread::spawn(move || run_in(&vfs, &spec, &NonInteractive));
    assert!(disk.wait_held(WAIT));
    let temps = temp_files(bench.dir.path());
    let modes: Vec<_> = temps.iter().map(|name| mode(&bench.disk(name))).collect();
    disk.release();
    let report = job.join().expect("ended");
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    assert_eq!(modes, [0o600]);
    assert_eq!(mode(&bench.disk("z.zip")), 0o640);
}

#[test]
fn an_archive_changed_meanwhile_is_left_alone() {
    let bench = Bench::new(&[("x", "x"), ("a", "aaaa"), ("b", "b")]);
    bench.pack(&["x"], "z.zip", how(PackFormat::Zip));
    let disk = FaultyProvider::local(vec![Fault::Hold { file: 0 }]);
    let mut vfs = disk.vfs();
    vfs.register(Arc::new(bench.archives()));
    let spec = JobSpec::Transfer(bench.moved(&[("a", "z.zip!a"), ("b", "z.zip!b")]));
    let job = std::thread::spawn(move || run_in(&vfs, &spec, &NonInteractive));
    assert!(disk.wait_held(WAIT));
    std::fs::write(bench.disk("z.zip"), b"another").expect("written");
    disk.release();
    let report = job.join().expect("ended");
    assert_eq!(report.outcome, Outcome::Aborted);
    assert_eq!(report.failures[0].kind, ErrorKind::ArchiveChanged);
    assert_eq!(report.failures[0].stage, Stage::Commit);
    assert_eq!(bench.bytes("z.zip"), b"another");
    assert_eq!(bench.on_disk(), ["a", "b", "z.zip"]);
}

#[test]
fn a_locked_archive_asks_and_locks_what_is_added() {
    for (format, names) in [
        (PackFormat::Zip, false),
        (PackFormat::SevenZ, false),
        (PackFormat::SevenZ, true),
    ] {
        let bench = Bench::new(&[("x", "x"), ("a", "added")]);
        bench.pack(&["x"], "z", locked(format, names));
        let spec = JobSpec::Transfer(bench.copy(&[("a", "z!a")]));
        // Nobody to ask.
        let report = bench.run(&spec, &NonInteractive);
        assert_eq!(report.failures[0].kind, ErrorKind::PasswordNeeded);
        let resolver = ScriptedResolver::new()
            .on_password(Some("wrong"))
            .on_password(Some("secret"));
        let report = bench.run(&spec, &resolver);
        assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
        assert_eq!(resolver.calls().len(), 2, "{:?}", resolver.calls());

        let archives = bench.archives();
        if !names {
            let refused = read(&archives, &bench.path("z!a")).expect_err("locked");
            assert_eq!(refused.kind(), ErrorKind::PasswordNeeded, "{format:?}");
        }
        archives
            .unlock(&bench.path("z!"), &Password::new("secret"))
            .expect("the password");
        for (path, text) in [("z!a", "added"), ("z!x", "x")] {
            assert_eq!(
                read(&archives, &bench.path(path)).expect("read"),
                text.as_bytes()
            );
        }
    }
}

/// The password that is known is of an archive that had the name before.
#[test]
fn what_is_added_gets_the_password_of_what_is_there() {
    for format in CHANGED {
        let bench = Bench::new(&[("x", "x"), ("a", "added")]);
        let with = |word: &str| PackHow {
            lock: Lock::With {
                password: Password::new(word),
                names: false,
            },
            ..how(format)
        };
        bench.pack(&["x"], "z", with("one"));
        let archives = Arc::new(bench.archives());
        let mut vfs = Vfs::with_local();
        vfs.register(archives.clone());
        archives
            .unlock(&bench.path("z!"), &Password::new("one"))
            .expect("right");
        std::fs::remove_file(bench.disk("z")).expect("removed");
        write_tree(bench.dir.path(), &[("x", "another")]);
        bench.pack(&["x"], "z", with("two"));

        let spec = JobSpec::Transfer(bench.moved(&[("a", "z!a")]));
        let report = run_in(&vfs, &spec, &NonInteractive);
        assert_eq!(report.failures.len(), 1, "{format:?}");
        assert_eq!(bench.on_disk(), ["a", "z"], "{format:?}");
        let resolver = ScriptedResolver::new().on_password(Some("two"));
        let report = run_in(&vfs, &spec, &resolver);
        assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
        assert_eq!(resolver.calls().len(), 1, "{format:?}");
        assert_eq!(bench.on_disk(), ["z"]);
        for (path, text) in [("z!x", "another"), ("z!a", "added")] {
            let archives = bench.archives();
            archives
                .unlock(&bench.path(path), &Password::new("two"))
                .expect("the one password");
            let bytes = read(&archives, &bench.path(path)).expect("read");
            assert_eq!(bytes, text.as_bytes(), "{format:?}");
        }
    }
}

/// An undo deletes nothing for good, and an archive has no trash: the user is asked, and has the
/// copies deleted by a job of its own.
#[test]
fn the_undo_takes_out_what_was_put_in_and_renames_back() {
    for format in CHANGED {
        let bench = Bench::new(&[("x", "x"), ("d/a", "a"), ("b", "b"), ("c", "c")]);
        bench.pack(&["x"], "z", how(format));
        let items = [("d", "z!d"), ("b", "z!b"), ("c", "z!c")];
        let report = bench.well(&JobSpec::Transfer(bench.copy(&items)));
        let Some(UndoRecord::Copied { created, at, .. }) = report.undo.clone() else {
            panic!("{:?}", report.undo);
        };
        let undone = bench.run(&undo(&report), &NonInteractive);
        let why: Vec<_> = undone
            .failures
            .iter()
            .map(|failure| &failure.reason)
            .collect();
        assert_eq!(why, [&Some(FailureReason::TrashRefused); 3], "{format:?}");
        assert_eq!(bench.holds("z").len(), 5);

        // One whose original went stays.
        std::fs::remove_file(bench.disk("c")).expect("removed");
        let copies = created.into_iter().zip(["d", "b", "c"]);
        let spec = JobSpec::DeleteCopies(DeleteCopiesSpec {
            copies: copies
                .map(|(made, original)| CopyOf {
                    made,
                    original: bench.path(original),
                })
                .collect(),
            at,
            resumed: false,
        });
        let report = bench.run(&spec, &NonInteractive);
        assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
        assert_eq!(report.failures[0].source, Some(bench.path("z!c")));
        assert_eq!(bench.holds("z"), ["c", "x"]);
        assert_eq!(bench.on_disk(), ["b", "d/", "d/a", "z"]);
    }
}

#[test]
fn the_mark_and_the_times_of_the_archive() {
    let bench = Bench::new(&[("x", "x"), ("a", "a")]);
    bench.pack(&["x"], "z.zip", how(PackFormat::Zip));
    let file = bench.path("z.zip");
    let disk = rf_vfs::LocalProvider::new();
    let made = disk.stat(&file).expect("there").created;
    #[cfg(windows)]
    rf_platform::put_origin_mark(&file, b"[ZoneTransfer]\r\nZoneId=3\r\n").expect("marked");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::Permissions::from_mode(0o640);
        std::fs::set_permissions(bench.disk("z.zip"), mode).expect("set");
    }
    std::thread::sleep(Duration::from_millis(50));
    let report = bench.well(&JobSpec::Transfer(bench.copy(&[("a", "z.zip!a")])));
    assert_eq!(report.warnings, []);
    assert_eq!(bench.holds("z.zip"), ["a", "x"]);
    #[cfg(windows)]
    {
        let mark = rf_platform::origin_mark(&file).expect("read");
        assert_eq!(mark, b"[ZoneTransfer]\r\nZoneId=3\r\n");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(bench.disk("z.zip"))
            .expect("there")
            .permissions();
        assert_eq!(mode.mode() & 0o777, 0o640);
    }
    // Linux has no way to set the time a file was made.
    if cfg!(any(windows, target_os = "macos")) {
        assert_eq!(disk.stat(&file).expect("there").created, made);
    }
}

/// A link stays one, and leads to the archive as it is now.
#[cfg(unix)]
#[test]
fn an_archive_behind_a_link_is_changed_where_it_is() {
    let bench = Bench::new(&[("x", "x"), ("a", "a"), ("d/", "")]);
    bench.pack(&["x"], "d/z.zip", how(PackFormat::Zip));
    std::os::unix::fs::symlink("d/z.zip", bench.disk("l.zip")).expect("a link");
    bench.well(&JobSpec::Transfer(bench.copy(&[("a", "l.zip!a")])));
    assert!(bench.disk("l.zip").is_symlink());
    assert_eq!(bench.holds("d/z.zip"), ["a", "x"]);
}

/// What the window shows of an archive is what is in it now.
#[test]
fn one_provider_sees_its_own_changes() {
    let bench = Bench::new(&[("x", "x"), ("a", "a")]);
    bench.pack(&["x"], "z.zip", how(PackFormat::Zip));
    let archives = Arc::new(bench.archives());
    let mut vfs = Vfs::with_local();
    vfs.register(archives.clone());
    let root = bench.path("z.zip!");
    let names = || {
        let listed = list(&archives, &root).expect("listed");
        let names = listed.into_iter().map(|entry| {
            assert_eq!(entry.kind, EntryKind::File);
            entry.name.into_string().expect("text")
        });
        names.collect::<Vec<_>>()
    };
    assert_eq!(names(), ["x"]);
    let open = archives.open_read(&bench.path("z.zip!x")).expect("opened");
    let spec = JobSpec::Transfer(bench.copy(&[("a", "z.zip!a")]));
    let report = run_in(&vfs, &spec, &NonInteractive);
    drop(open);
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    let mut now = names();
    now.sort();
    assert_eq!(now, ["a", "x"]);
}

#[test]
fn a_move_in_joins_the_folder_that_is_there() {
    for format in CHANGED {
        let bench = Bench::new(&[("d/b", "old"), ("x", "x")]);
        bench.pack(&["d", "x"], "z", how(format));
        write_tree(
            bench.dir.path(),
            &[("d/a", "a"), ("d/b", "new"), ("d/e/c", "c")],
        );
        let mut spec = bench.moved(&[("d", "z!d")]);
        spec.options.conflict = ConflictPolicy::Overwrite;
        let report = bench.well(&JobSpec::Transfer(spec));
        assert_eq!(bench.on_disk(), ["z"], "{format:?}");
        assert_eq!(bench.holds("z"), ["d/", "d/a", "d/b", "d/e/", "d/e/c", "x"]);
        assert_eq!(bench.text("z!d/b"), "new");
        let back = bench.run(&undo(&report), &NonInteractive);
        assert_eq!(back.outcome, Outcome::Completed, "{:?}", back.failures);
        let why: Vec<_> = back
            .warnings
            .iter()
            .map(|warning| &warning.reason)
            .collect();
        assert_eq!(why, [&Some(FailureReason::Overwritten)]);
        assert_eq!(bench.on_disk(), ["d/", "d/a", "d/b", "d/e/", "d/e/c", "z"]);
        assert_eq!(bench.holds("z"), ["d/", "x"]);
    }
}

/// Two jobs that change one archive at the same time would each undo what the other did.
#[test]
fn changes_of_an_archive_wait_in_line() {
    let bench = Bench::new(&[]);
    let (inside, outside) = (bench.path("z.zip!a"), bench.path("a"));
    let of = |path: &VPath| {
        let rename = JobSpec::Rename {
            from: path.clone(),
            to: path.clone(),
        };
        let new = JobSpec::Create {
            parent: path.clone(),
            name: "k".into(),
            kind: CreateKind::Dir,
        };
        let back = JobSpec::Undo(UndoRecord::Created {
            path: path.clone(),
            kind: CreateKind::Dir,
        });
        [rename, new, back].map(|spec| DefaultLanes.lane(&spec))
    };
    assert_eq!(of(&inside), [LaneId::MAIN; 3]);
    assert_eq!(of(&outside), [LaneId::QUICK; 3]);
}
