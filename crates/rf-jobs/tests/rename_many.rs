//! Many names at once (REN-05): rows of them, rings of them, folders among them, what is taken, and that a
//! job that ends anywhere leaves no item under a name of the app and none without its content.

mod common;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use common::*;
use proptest::prelude::*;
use rf_core::{ErrorKind, VPath};
use rf_jobs::testkit::{
    Fault, FaultyProvider, Node, shutdown_with_grace, tree, wait_finished, write_tree,
};
use rf_jobs::{
    EngineConfig, FailureReason, JobEngine, JobEvent, JobKind, JobReport, JobSpec, NewName,
    NonInteractive, Outcome, Stage, UndoRecord, retry_spec,
};

const WAIT: Duration = Duration::from_secs(20);

/// A job that gives the items at the paths under `root` their names.
fn names(root: &Path, items: &[(&str, &str)]) -> JobSpec {
    let items = items.iter().map(|(path, name)| NewName {
        path: v(root.join(path)),
        name: (*name).to_owned(),
    });
    JobSpec::RenameMany {
        items: items.collect(),
        before: None,
    }
}

/// Files at `paths`, each with its path as its content.
fn files(root: &Path, paths: &[&str]) {
    let files: Vec<_> = paths.iter().map(|path| (*path, *path)).collect();
    write_tree(root, &files);
}

/// `before` once each of `items` has its name.
fn renamed(before: &BTreeMap<String, Node>, items: &[(&str, &str)]) -> BTreeMap<String, Node> {
    let new: BTreeMap<_, _> = items.iter().copied().collect();
    let mut after = BTreeMap::new();
    for (path, node) in before {
        let mut old = String::new();
        let mut now = Vec::new();
        for name in path.split('/') {
            if !old.is_empty() {
                old.push('/');
            }
            old.push_str(name);
            now.push(new.get(old.as_str()).copied().unwrap_or(name));
        }
        assert!(after.insert(now.join("/"), node.clone()).is_none());
    }
    after
}

fn undo(report: &JobReport) -> JobReport {
    run(&JobSpec::Undo(report.undo.clone().expect("a record")))
}

fn sorted(record: Option<&UndoRecord>) -> Vec<(VPath, VPath)> {
    let Some(UndoRecord::RenamedMany { items }) = record else {
        panic!("no names: {record:?}");
    };
    let items = items.iter();
    let mut ends: Vec<_> = items
        .map(|item| (item.from.clone(), item.to.clone()))
        .collect();
    ends.sort_by_key(|(from, _)| from.to_string());
    ends
}

type Case = (
    &'static [&'static str],
    &'static [(&'static str, &'static str)],
);

/// Files, and the names that some of them and of their folders get.
const CASES: [Case; 10] = [
    // Two that change places.
    (&["a", "b", "c"], &[("a", "b"), ("b", "a")]),
    // Three that go round, a row, and one of its own, all in no order.
    (
        &["1", "2", "3", "x", "y", "z", "n"],
        &[
            ("x", "y"),
            ("1", "2"),
            ("3", "1"),
            ("z", "w"),
            ("n", "m"),
            ("2", "3"),
            ("y", "z"),
        ],
    ),
    // A row from its end and from its beginning.
    (&["a", "b", "c"], &[("c", "d"), ("b", "c"), ("a", "b")]),
    (&["a", "b", "c"], &[("a", "b"), ("b", "c"), ("c", "d")]),
    // A folder and what is in it.
    (&["f/a", "f/b"], &[("f", "g"), ("f/a", "b"), ("f/b", "a")]),
    // Folders that change places, each with a ring in it.
    (
        &["f/a", "f/b", "g/a", "g/c"],
        &[
            ("f", "g"),
            ("f/a", "b"),
            ("g", "f"),
            ("g/c", "a"),
            ("g/a", "c"),
            ("f/b", "a"),
        ],
    ),
    // A file and a folder.
    (&["a", "f/b"], &[("a", "f"), ("f", "a"), ("f/b", "f")]),
    // Three rings of one folder.
    (
        &["1", "2", "3", "4", "5", "6"],
        &[
            ("1", "2"),
            ("2", "1"),
            ("3", "4"),
            ("4", "3"),
            ("5", "6"),
            ("6", "5"),
        ],
    ),
    // One of them has its name.
    (&["a", "b"], &[("a", "a"), ("b", "c")]),
    // A folder deep down that nobody else knows of.
    (
        &["p/q/r/a", "p/q/s"],
        &[("p/q/r/a", "b"), ("p", "o"), ("p/q/r", "s"), ("p/q/s", "r")],
    ),
];

#[test]
fn each_gets_its_name_and_an_undo_gives_all_back() {
    for (paths, items) in CASES {
        let f = fx();
        files(&f.src, paths);
        let before = tree(&f.src);
        let after = renamed(&before, items);
        let job = names(&f.src, items);
        assert_eq!((job.kind(), job.undoable()), (JobKind::Rename, true));
        let report = run(&job);
        assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
        assert_eq!(tree(&f.src), after, "{items:?}");
        assert_eq!(report.planned, report.done);
        let changed = items.iter().filter(|(path, name)| path != name).count();
        assert_eq!(report.done.files + report.done.dirs, changed as u64);
        // Where the items are, in their order.
        for ((path, _), output) in items.iter().zip(&report.outputs) {
            let there = output.as_local().expect("a local path");
            if let Some(Node::File(content)) = before.get(*path) {
                assert_eq!(&std::fs::read(there).expect("it is there"), content);
            } else {
                assert!(there.is_dir());
            }
        }
        assert_eq!(report.outputs.len(), items.len());
        let back = undo(&report);
        assert_eq!(back.outcome, Outcome::Completed, "{:?}", back.failures);
        assert_eq!(tree(&f.src), before, "{items:?}");
        let again = undo(&back);
        assert_eq!(again.outcome, Outcome::Completed, "{:?}", again.failures);
        assert_eq!(tree(&f.src), after, "{items:?}");
        assert_eq!(sorted(again.undo.as_ref()), sorted(report.undo.as_ref()));
    }
}

#[test]
fn a_long_row_moves_up_by_one_whichever_way_it_is_asked_for() {
    let numbers = |range: std::ops::Range<u32>| -> Vec<(String, String)> {
        range
            .map(|n| (format!("{n:03}.txt"), format!("{:03}.txt", n + 1)))
            .collect()
    };
    for backwards in [false, true] {
        let mut items = numbers(1..301);
        if backwards {
            items.reverse();
        }
        let items: Vec<_> = items
            .iter()
            .map(|(old, new)| (old.as_str(), new.as_str()))
            .collect();
        let f = fx();
        files(
            &f.src,
            &items.iter().map(|(old, _)| *old).collect::<Vec<_>>(),
        );
        let before = tree(&f.src);
        let report = run(&names(&f.src, &items));
        assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
        assert_eq!(tree(&f.src), renamed(&before, &items));
        assert_eq!(undo(&report).outcome, Outcome::Completed);
        assert_eq!(tree(&f.src), before);
    }
}

/// A disk that takes `a` and `A` for one name, and one that does not.
#[test]
fn only_the_letters_of_a_name_change() {
    let f = fx();
    files(&f.src, &["a.txt", "b"]);
    let items = [("a.txt", "A.TXT"), ("b", "B")];
    let report = run(&names(&f.src, &items));
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    let now: Vec<_> = tree(&f.src).into_keys().collect();
    assert_eq!(now, ["A.TXT", "B"]);
    assert_eq!(undo(&report).outcome, Outcome::Completed);
    let now: Vec<_> = tree(&f.src).into_keys().collect();
    assert_eq!(now, ["a.txt", "b"]);
    // They change places, by names in other letters: a ring where both are one name, and two that get a
    // name each where they are not.
    let report = run(&names(&f.src, &[("a.txt", "B"), ("b", "A.txt")]));
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    let now: Vec<_> = tree(&f.src).into_keys().collect();
    assert_eq!(now, ["A.txt", "B"]);
    assert_eq!(std::fs::read(f.src.join("B")).unwrap(), b"a.txt");
}

#[test]
fn a_name_that_is_taken_is_left_and_so_is_the_row_behind_it() {
    let f = fx();
    files(&f.src, &["a", "b", "c", "x", "y", "p", "q", "r"]);
    let before = tree(&f.src);
    // `c` keeps its name; and two want that of `p`, which goes round with `q`.
    let items = [
        ("a", "b"),
        ("b", "c"),
        ("x", "z"),
        ("p", "q"),
        ("q", "p"),
        ("r", "p"),
    ];
    let report = run(&names(&f.src, &items));
    assert_eq!(report.outcome, Outcome::CompletedWithErrors);
    let failed: Vec<_> = report
        .failures
        .iter()
        .map(|failure| (failure.stage, failure.kind, failure.source.clone()))
        .collect();
    let taken = |name: &str| {
        let path = v(f.src.join(name));
        (Stage::Rename, ErrorKind::AlreadyExists, Some(path))
    };
    assert_eq!(failed, [taken("b"), taken("a"), taken("r")]);
    let given = [("x", "z"), ("p", "q"), ("q", "p")];
    assert_eq!(tree(&f.src), renamed(&before, &given));
    // Once the name is free, a retry gives the others theirs.
    std::fs::remove_file(f.src.join("c")).unwrap();
    let again = retry_spec(&report.spec, &report.failures).expect("there is something to retry");
    let report = run(&again);
    assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
    assert_eq!(std::fs::read(f.src.join("b")).unwrap(), b"a");
    assert_eq!(std::fs::read(f.src.join("c")).unwrap(), b"b");
}

#[test]
fn an_item_that_is_not_there_is_told_and_the_rest_goes_on() {
    let f = fx();
    files(&f.src, &["a", "c", "d"]);
    // The ring is none without `b`.
    let items = [("a", "b"), ("b", "a"), ("c", "e")];
    let report = run(&names(&f.src, &items));
    let failed: Vec<_> = report
        .failures
        .iter()
        .map(|failure| (failure.stage, failure.kind))
        .collect();
    assert_eq!(failed, [(Stage::Plan, ErrorKind::NotFound)]);
    let now: Vec<_> = tree(&f.src).into_keys().collect();
    assert_eq!(now, ["b", "d", "e"]);
    assert_eq!(
        report.outputs,
        [v(f.src.join("b")), v(f.src.join("e"))],
        "what is not there is no output"
    );
}

#[test]
fn a_name_that_the_disk_cannot_have_is_refused() {
    let f = fx();
    files(&f.src, &["a", "b", "c", "d", "e"]);
    let before = tree(&f.src);
    let disk = FaultyProvider::local(vec![Fault::FsName("NTFS".into())]);
    let items = [
        ("a", "x?"),
        ("b", "p/q"),
        ("c", ""),
        ("d", ".."),
        ("e", "nul"),
    ];
    let report = run_on(&names(&f.src, &items), &disk.vfs(), &NonInteractive);
    let kinds: Vec<_> = report.failures.iter().map(|failure| failure.kind).collect();
    assert_eq!(kinds, [ErrorKind::InvalidPath; 5]);
    assert_eq!(tree(&f.src), before);
    assert_eq!(report.undo, None);
}

#[test]
fn an_item_of_an_archive_is_refused() {
    let f = fx();
    files(&f.src, &["a.zip"]);
    let inside = VPath::archive(&v(f.src.join("a.zip"))).join("b").unwrap();
    let job = JobSpec::RenameMany {
        items: vec![NewName {
            path: inside,
            name: "c".to_owned(),
        }],
        before: None,
    };
    let report = run(&job);
    assert_eq!(report.failures.len(), 1);
    assert_eq!(report.failures[0].kind, ErrorKind::Unsupported);
}

/// A ring one of whose names cannot be given is taken back, all of it; the others are not touched by that.
#[test]
fn a_ring_that_cannot_be_finished_is_taken_back() {
    let items = [("1", "2"), ("2", "3"), ("3", "1"), ("a", "b"), ("b", "a")];
    // Both rings step aside, then the first goes on from its end.
    for call in 0..6 {
        let f = fx();
        files(&f.src, &["1", "2", "3", "a", "b"]);
        let before = tree(&f.src);
        let disk = FaultyProvider::local(vec![Fault::FailRename { call }]);
        let report = run_on(&names(&f.src, &items), &disk.vfs(), &NonInteractive);
        let failing = if call == 1 || call == 5 {
            &items[3..]
        } else {
            &items[..3]
        };
        let sources: Vec<_> = report
            .failures
            .iter()
            .map(|failure| failure.source.clone().expect("a source"))
            .collect();
        assert_eq!(sources.len(), failing.len(), "{call}: {sources:?}");
        for (path, _) in failing {
            assert!(
                sources.contains(&v(f.src.join(path))),
                "{call}: {sources:?}"
            );
        }
        let given: Vec<_> = items
            .iter()
            .filter(|item| !failing.contains(item))
            .copied()
            .collect();
        assert_eq!(tree(&f.src), renamed(&before, &given), "{call}");
        assert_eq!(undo(&report).outcome, Outcome::Completed);
        assert_eq!(tree(&f.src), before, "{call}");
    }
}

/// The disk takes no name any more in the middle of a ring: the report says where the item is, an undo
/// gives it its name back, and so does the next start of the app.
#[test]
fn an_item_that_stays_aside_is_told_and_comes_back() {
    let items = [("1", "2"), ("2", "3"), ("3", "1")];
    for from in 1..4 {
        for undone in [true, false] {
            let f = fx();
            files(&f.src, &["1", "2", "3"]);
            let before = tree(&f.src);
            let disk = FaultyProvider::local(vec![Fault::FailRenames { from }]);
            let (engine, events) = engine(&f, &disk);
            let id = engine.submit(names(&f.src, &items));
            let report = wait_finished(&events, id, WAIT);
            assert_eq!(report.outcome, Outcome::Aborted);
            let left: Vec<_> = report
                .failures
                .iter()
                .filter(|failure| failure.reason == Some(FailureReason::LeftAside))
                .collect();
            assert_eq!((left.len(), report.failures.len()), (1, 3), "{from}");
            let aside = left[0].source.as_ref().and_then(VPath::as_local);
            assert_eq!(std::fs::read(aside.expect("a path")).unwrap(), b"1");
            assert_eq!(left[0].target, Some(v(f.src.join("1"))));
            assert!(shutdown_with_grace(&engine, WAIT, WAIT));
            if undone {
                let back = undo(&report);
                assert_eq!(back.outcome, Outcome::Completed, "{:?}", back.failures);
                assert_eq!(tree(&f.src), before, "{from}");
                continue;
            }
            let (engine, _events, jobs, _) = restart(&f.root.join("state"), WAIT);
            assert_eq!(jobs.len(), 1);
            assert_eq!(tree(&f.src), before, "{from}");
            assert!(engine.dismiss_recovered(id));
            assert!(shutdown_with_grace(&engine, WAIT, WAIT));
            assert_eq!(tree(&f.src), before, "{from}");
        }
    }
}

fn engine(f: &Fx, disk: &Arc<FaultyProvider>) -> (JobEngine, Receiver<JobEvent>) {
    let config = EngineConfig::new(disk.vfs(), Arc::new(NonInteractive));
    JobEngine::start(config.with_journal(f.root.join("state")))
}

/// Runs `job` until its rename number `call`, where the app is killed; `false` when it ended before.
fn killed_at(f: &Fx, job: JobSpec, call: usize) -> bool {
    let disk = FaultyProvider::local(vec![Fault::CrashAtRenameNumber { call }]);
    let (engine, events) = engine(f, &disk);
    engine.submit(job);
    loop {
        if disk.wait_crashed(Duration::from_millis(2)) {
            std::mem::forget(engine);
            return true;
        }
        let ended = |event| matches!(event, JobEvent::Finished { .. });
        if events.try_iter().any(ended) {
            assert!(shutdown_with_grace(&engine, WAIT, WAIT));
            return false;
        }
    }
}

/// No item is under a name of the app, and each is there once, by its old or by its new name.
fn all_there(now: &BTreeMap<String, Node>, before: &BTreeMap<String, Node>, told: &str) {
    assert!(
        !now.keys().any(|path| path.contains(".rf")),
        "{told}: {now:?}"
    );
    let contents = |tree: &BTreeMap<String, Node>| {
        let mut files: Vec<_> = tree
            .values()
            .filter_map(|node| match node {
                Node::File(content) => Some(content.clone()),
                _ => None,
            })
            .collect();
        files.sort();
        files
    };
    assert_eq!(contents(now), contents(before), "{told}");
}

/// The app is killed at each of the renames of a job, or of its undo. At the next start no item stays aside,
/// and the job that goes on ends as if nothing had been, with an undo of all of it.
#[test]
fn a_job_that_is_cut_off_anywhere_goes_on() {
    for (at, (paths, items)) in CASES.into_iter().enumerate() {
        for undoing in [false, true] {
            for call in 0.. {
                let told = format!("case {at}, undo {undoing}, rename {call}");
                let f = fx();
                files(&f.src, paths);
                let first = tree(&f.src);
                let mut job = names(&f.src, items);
                if undoing {
                    let report = run(&job);
                    job = JobSpec::Undo(report.undo.expect("a record"));
                }
                let before = tree(&f.src);
                if !killed_at(&f, job, call) {
                    break;
                }
                let (engine, events, jobs, _) = restart(&f.root.join("state"), WAIT);
                assert_eq!(jobs.len(), 1, "{told}");
                all_there(&tree(&f.src), &before, &told);
                let again = engine.resubmit_recovered(jobs[0].id).expect("it goes on");
                let report = wait_finished(&events, again, WAIT);
                let failures = &report.failures;
                assert_eq!(report.outcome, Outcome::Completed, "{told}: {failures:?}");
                let after = if undoing {
                    &first
                } else {
                    &renamed(&first, items)
                };
                assert_eq!(&tree(&f.src), after, "{told}");
                assert!(shutdown_with_grace(&engine, WAIT, WAIT));
                let back = undo(&report);
                assert_eq!(
                    back.outcome,
                    Outcome::Completed,
                    "{told}: {:?}",
                    back.failures
                );
                assert_eq!(tree(&f.src), before, "{told}");
            }
        }
    }
}

/// A job that goes on says which of its items the run before had given their names, also where a ring of
/// that run was ended at the start of the app. One that was not cut off says nothing.
#[test]
fn a_job_that_goes_on_tells_what_was_done_before() {
    for (at, (paths, items)) in CASES.into_iter().enumerate().take(4) {
        for undoing in [false, true] {
            for call in 0.. {
                let told = format!("case {at}, undo {undoing}, rename {call}");
                let f = fx();
                files(&f.src, paths);
                let mut job = names(&f.src, items);
                if undoing {
                    let report = run(&job);
                    assert_eq!(report.done_before, [], "{told}");
                    job = JobSpec::Undo(report.undo.expect("a record"));
                }
                if !killed_at(&f, job, call) {
                    break;
                }
                let (engine, events, jobs, _) = restart(&f.root.join("state"), WAIT);
                // Each file holds the name it had first.
                let now = by_content(&f.src);
                let ends = items.iter().map(|(old, new)| {
                    let (from, to) = if undoing { (new, old) } else { (old, new) };
                    (*old, *from, *to)
                });
                let mut done: Vec<_> = ends
                    .filter(|(content, _, to)| now[*content] == *to)
                    .map(|(_, from, _)| v(f.src.join(from)))
                    .collect();
                done.sort_by_key(ToString::to_string);
                let again = engine.resubmit_recovered(jobs[0].id).expect("it goes on");
                let report = wait_finished(&events, again, WAIT);
                assert!(shutdown_with_grace(&engine, WAIT, WAIT));
                let mut before = report.done_before.clone();
                before.sort_by_key(ToString::to_string);
                assert_eq!(before, done, "{told}");
            }
        }
    }
}

/// The same, and it is killed once more where it goes on.
#[test]
fn a_job_that_is_cut_off_twice_goes_on() {
    let (paths, items) = CASES[5];
    // Three rings of two, each of three renames.
    for first in 0..9 {
        for second in 0.. {
            let told = format!("{first} and {second}");
            let f = fx();
            files(&f.src, paths);
            let before = tree(&f.src);
            assert!(killed_at(&f, names(&f.src, items), first), "{told}");
            let state = f.root.join("state");
            let (engine, _events, jobs, _) = restart(&state, WAIT);
            assert!(shutdown_with_grace(&engine, WAIT, WAIT));
            let disk = FaultyProvider::local(vec![Fault::CrashAtRenameNumber { call: second }]);
            let config = EngineConfig::new(disk.vfs(), Arc::new(NonInteractive));
            let (engine, events) = JobEngine::start(config.with_journal(&state));
            let mut again = None;
            let ended = loop {
                if disk.wait_crashed(Duration::from_millis(2)) {
                    break None;
                }
                for event in events.try_iter() {
                    match event {
                        JobEvent::Recovered { .. } => {
                            again = engine.resubmit_recovered(jobs[0].id);
                        }
                        JobEvent::Finished { report, .. } => {
                            assert!(again.is_some() && report.undo.is_some());
                        }
                        _ => {}
                    }
                }
                if again.is_some() && engine.recovered().is_empty() && engine.jobs().is_empty() {
                    break Some(());
                }
            };
            if ended.is_some() {
                assert!(shutdown_with_grace(&engine, WAIT, WAIT));
                assert_eq!(tree(&f.src), renamed(&before, items), "{told}");
                break;
            }
            std::mem::forget(engine);
            let (engine, events, jobs, _) = restart(&state, WAIT);
            all_there(&tree(&f.src), &before, &told);
            // The first is noted as dismissed only once the second is noted.
            let last = jobs.last().expect("a job").id;
            let again = engine.resubmit_recovered(last).expect("it goes on");
            let report = wait_finished(&events, again, WAIT);
            let failures = &report.failures;
            assert_eq!(report.outcome, Outcome::Completed, "{told}: {failures:?}");
            assert_eq!(tree(&f.src), renamed(&before, items), "{told}");
            assert!(shutdown_with_grace(&engine, WAIT, WAIT));
            assert_eq!(undo(&report).outcome, Outcome::Completed, "{told}");
            assert_eq!(tree(&f.src), before, "{told}");
        }
    }
}

/// A cancel in the middle of a ring takes that one back, and what was done before stays.
#[test]
fn a_cancel_takes_the_ring_back() {
    let items = [("1", "2"), ("2", "3"), ("3", "1"), ("f/a", "b"), ("x", "y")];
    // The second of the ring goes last but one.
    let f = fx();
    files(&f.src, &["1", "2", "3", "f/a", "x"]);
    let before = tree(&f.src);
    let path = v(f.src.join("2"));
    let disk = FaultyProvider::local(vec![Fault::HoldAtRename { path }]);
    let (engine, events) = engine(&f, &disk);
    let id = engine.submit(names(&f.src, &items));
    assert!(disk.wait_held(WAIT));
    // A pause does not hold a ring.
    engine.pause(id);
    engine.cancel(id);
    disk.release();
    let report = wait_finished(&events, id, WAIT);
    assert_eq!(report.outcome, Outcome::Cancelled);
    assert_eq!(report.failures, []);
    assert_eq!(tree(&f.src), renamed(&before, &[("f/a", "b")]));
    let back = engine.undo().expect("there is something to undo");
    let back = wait_finished(&events, back, WAIT);
    assert_eq!(back.outcome, Outcome::Completed, "{:?}", back.failures);
    assert_eq!(tree(&f.src), before);
    assert!(shutdown_with_grace(&engine, WAIT, WAIT));
}

/// Someone takes the one free name while the app is not there: nothing is replaced, the job that goes on
/// says where the item is, and with the job dismissed it gets a numbered name.
#[test]
fn a_name_that_someone_takes_meanwhile_is_not_replaced() {
    for goes_on in [true, false] {
        let f = fx();
        files(&f.src, &["1", "2", "3"]);
        // `1` is aside and `3` has its name.
        let items = [("1", "2"), ("2", "3"), ("3", "1")];
        assert!(killed_at(&f, names(&f.src, &items), 2));
        std::fs::write(f.src.join("3"), "new").unwrap();
        let (engine, events, jobs, _) = restart(&f.root.join("state"), WAIT);
        let id = jobs[0].id;
        if goes_on {
            let again = engine.resubmit_recovered(id).expect("it goes on");
            let report = wait_finished(&events, again, WAIT);
            assert_eq!(report.outcome, Outcome::Aborted);
            let reasons: Vec<_> = report.failures.iter().map(|f| f.reason.clone()).collect();
            assert_eq!(reasons, [Some(FailureReason::LeftAside)]);
            assert!(shutdown_with_grace(&engine, WAIT, WAIT));
            let (engine, _events, jobs, _) = restart(&f.root.join("state"), WAIT);
            assert!(engine.dismiss_recovered(jobs[0].id));
            assert!(shutdown_with_grace(&engine, WAIT, WAIT));
        } else {
            assert!(engine.dismiss_recovered(id));
            assert!(shutdown_with_grace(&engine, WAIT, WAIT));
        }
        let name = rf_jobs::numbered_name("1".as_ref(), 2, false, rf_core::Os::CURRENT);
        let read = |name: &std::ffi::OsStr| std::fs::read(f.src.join(name)).unwrap();
        assert_eq!(read(&name), b"1");
        assert_eq!(
            (read("1".as_ref()), read("3".as_ref())),
            (b"3".to_vec(), b"new".to_vec())
        );
        assert_eq!(tree(&f.src).len(), 4);
    }
}

/// The names of the items of `root` by what is in them.
fn by_content(root: &Path) -> BTreeMap<String, String> {
    let nodes = tree(root).into_iter();
    nodes
        .filter_map(|(path, node)| match node {
            Node::File(content) => Some((String::from_utf8(content).unwrap(), path)),
            _ => None,
        })
        .collect()
}

/// Someone takes an item of a ring away at any point of it: none of the others stays aside, and each has its
/// old name or its new one.
#[test]
fn an_item_that_is_taken_away_leaves_none_aside() {
    let items = [("1", "2"), ("2", "3"), ("3", "4"), ("4", "1")];
    for held in ["1", "4", "3", "2"] {
        for gone in ["1", "2", "3", "4"] {
            let told = format!("{gone} goes when {held} is to be renamed");
            let f = fx();
            files(&f.src, &["1", "2", "3", "4"]);
            let path = v(f.src.join(held));
            let disk = FaultyProvider::local(vec![Fault::HoldAtRename { path }]);
            let (engine, events) = engine(&f, &disk);
            let id = engine.submit(names(&f.src, &items));
            assert!(disk.wait_held(WAIT));
            std::fs::remove_file(f.src.join(&by_content(&f.src)[gone])).unwrap();
            disk.release();
            let report = wait_finished(&events, id, WAIT);
            assert!(shutdown_with_grace(&engine, WAIT, WAIT));
            let now = by_content(&f.src);
            assert_eq!(now.len(), 3, "{told}: {now:?}");
            for (old, new) in items.iter().filter(|(old, _)| *old != gone) {
                assert!(
                    [*old, *new].contains(&now[*old].as_str()),
                    "{told}: {now:?}"
                );
            }
            let reasons = report.failures.iter().map(|failure| &failure.reason);
            assert!(
                reasons.into_iter().all(Option::is_none),
                "{told}: {:?}",
                report.failures
            );
            let (engine, _events, jobs, _) = restart(&f.root.join("state"), WAIT);
            assert_eq!(jobs, [], "{told}");
            assert!(shutdown_with_grace(&engine, WAIT, WAIT));
        }
    }
}

/// One of several rings can neither be finished nor taken back: the others are, and only the one is told
/// to stay aside. It gets a name of its own once the user wants no more of the job.
#[test]
fn one_ring_that_stays_aside_does_not_keep_the_others_there() {
    let items = [
        ("a", "b"),
        ("b", "a"),
        ("c", "d"),
        ("d", "c"),
        ("e", "f"),
        ("f", "e"),
    ];
    let f = fx();
    files(&f.src, &["a", "b", "c", "d", "e", "f"]);
    let path = v(f.src.join("b"));
    let disk = FaultyProvider::local(vec![Fault::HoldAtRename { path }]);
    let (engine, events) = engine(&f, &disk);
    let id = engine.submit(names(&f.src, &items));
    assert!(disk.wait_held(WAIT));
    std::fs::write(f.src.join("a"), "new").unwrap();
    disk.release();
    let report = wait_finished(&events, id, WAIT);
    assert!(shutdown_with_grace(&engine, WAIT, WAIT));
    assert_eq!(report.outcome, Outcome::Aborted);
    let left: Vec<_> = report
        .failures
        .iter()
        .filter(|failure| failure.reason == Some(FailureReason::LeftAside))
        .filter_map(|failure| failure.target.clone())
        .collect();
    assert_eq!(left, [v(f.src.join("a"))]);
    let now = by_content(&f.src);
    for name in ["b", "c", "d", "e", "f"] {
        assert_eq!(now[name], name);
    }
    let (engine, _events, jobs, _) = restart(&f.root.join("state"), WAIT);
    assert_eq!(by_content(&f.src), now);
    assert!(engine.dismiss_recovered(jobs[0].id));
    assert!(shutdown_with_grace(&engine, WAIT, WAIT));
    let numbered = rf_jobs::numbered_name("a".as_ref(), 2, false, rf_core::Os::CURRENT);
    assert_eq!(by_content(&f.src)["a"], numbered.to_string_lossy());
}

/// What the user does with a job that was cut off.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Then {
    GoesOn,
    Dismissed,
    HeldAndDismissed,
    HeldAndCancelled,
}

/// The drive of a job that was cut off in a ring is not there when the user has it go on, or wants no more of
/// it, or its items are held: what is aside is not forgotten, and has its name at the first start that can.
#[test]
fn what_is_aside_is_not_forgotten_while_its_drive_is_away() {
    let items = [("1", "2"), ("2", "3"), ("3", "1")];
    let all = [
        Then::GoesOn,
        Then::Dismissed,
        Then::HeldAndDismissed,
        Then::HeldAndCancelled,
    ];
    for then in all {
        let f = fx();
        files(&f.src, &["1", "2", "3"]);
        let before = tree(&f.src);
        let (state, away) = (f.root.join("state"), f.root.join("away"));
        assert!(killed_at(&f, names(&f.src, &items), 2));
        let held = matches!(then, Then::HeldAndDismissed | Then::HeldAndCancelled);
        let (engine, events, id) = if held {
            let path = v(f.dst.join("x"));
            files(&f.dst, &["x"]);
            let faults = vec![Fault::FailRenames { from: 0 }, Fault::HoldAt { path }];
            let disk = FaultyProvider::local(faults);
            let (engine, events) = engine(&f, &disk);
            let recovered = |event: &JobEvent| matches!(event, JobEvent::Recovered { .. });
            rf_jobs::testkit::wait_for(&events, WAIT, recovered);
            let id = engine.recovered()[0].id;
            if then == Then::HeldAndCancelled {
                let first = engine.submit(names(&f.dst, &[("x", "y")]));
                assert!(disk.wait_held(WAIT));
                let again = engine.resubmit_recovered(id).expect("it goes on");
                assert!(engine.cancel(again));
                disk.release();
                wait_finished(&events, first, WAIT);
            }
            (engine, events, id)
        } else {
            std::fs::rename(&f.src, &away).unwrap();
            let (engine, events, jobs, _) = restart(&state, WAIT);
            (engine, events, jobs[0].id)
        };
        match then {
            Then::GoesOn => {
                let again = engine.resubmit_recovered(id).expect("it goes on");
                let report = wait_finished(&events, again, WAIT);
                assert_eq!(report.outcome, Outcome::Aborted);
                let reasons: Vec<_> = report.failures.iter().map(|f| f.reason.clone()).collect();
                assert_eq!(reasons, [Some(FailureReason::LeftAside)]);
            }
            Then::Dismissed | Then::HeldAndDismissed => assert!(engine.dismiss_recovered(id)),
            Then::HeldAndCancelled => {}
        }
        assert!(shutdown_with_grace(&engine, WAIT, WAIT));
        if !held {
            std::fs::rename(&away, &f.src).unwrap();
        }
        assert!(
            tree(&f.src).keys().any(|name| name.contains(".rf")),
            "{then:?}"
        );
        // Whoever goes on gets asked again, and nobody else.
        let (engine, _events, jobs, _) = restart(&state, WAIT);
        assert_eq!(jobs.len(), usize::from(then == Then::GoesOn), "{then:?}");
        assert!(shutdown_with_grace(&engine, WAIT, WAIT));
        assert_eq!(tree(&f.src), renamed(&before, &items), "{then:?}");
        if then != Then::GoesOn {
            let (engine, _events, _, _) = restart(&state, WAIT);
            assert!(shutdown_with_grace(&engine, WAIT, WAIT));
            let journal = std::fs::read(state.join("jobs.journal")).unwrap();
            assert_eq!(String::from_utf8(journal).unwrap(), "", "{then:?}");
        }
    }
}

/// The drive is there again when a job goes on that was cut off in a ring. It ends the ring, and says which
/// of its items had their names before.
#[test]
fn a_job_that_ends_a_ring_tells_what_had_its_name_before() {
    let f = fx();
    files(&f.src, &["1", "2", "3"]);
    let items = [("1", "2"), ("2", "3"), ("3", "1")];
    // `1` is aside and `3` has its name.
    assert!(killed_at(&f, names(&f.src, &items), 2));
    let away = f.root.join("away");
    std::fs::rename(&f.src, &away).unwrap();
    let (engine, events, jobs, _) = restart(&f.root.join("state"), WAIT);
    std::fs::rename(&away, &f.src).unwrap();
    let again = engine.resubmit_recovered(jobs[0].id).expect("it goes on");
    let report = wait_finished(&events, again, WAIT);
    assert!(shutdown_with_grace(&engine, WAIT, WAIT));
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    assert_eq!(report.done_before, [v(f.src.join("3"))]);
    assert_eq!(sorted(report.undo.as_ref()).len(), 3);
}

/// An undo that nothing cut off takes no item for done: here none can get its old name back.
#[test]
fn an_undo_does_not_take_the_items_of_others_for_its_own() {
    let f = fx();
    files(&f.src, &["1", "2", "3"]);
    let report = run(&names(&f.src, &[("1", "2"), ("2", "3"), ("3", "4")]));
    std::fs::write(f.src.join("1"), "new").unwrap();
    std::fs::remove_file(f.src.join("4")).unwrap();
    let before = tree(&f.src);
    let back = undo(&report);
    assert_eq!((back.failures.len(), back.skipped), (3, 0));
    assert_eq!(back.undo, None);
    assert_eq!(tree(&f.src), before);
}

/// A row with an item that was never there is cut off anywhere: no item gets the name of the one after.
#[test]
fn a_row_with_a_gap_goes_on_without_a_guess() {
    let items = [("1", "2"), ("2", "3"), ("3", "4"), ("4", "5")];
    for missing in ["1", "2", "3", "4"] {
        for call in 0.. {
            let told = format!("{missing} is not there, rename {call}");
            let f = fx();
            let there: Vec<_> = items
                .iter()
                .map(|item| item.0)
                .filter(|name| *name != missing)
                .collect();
            files(&f.src, &there);
            if !killed_at(&f, names(&f.src, &items), call) {
                break;
            }
            let (engine, events, jobs, _) = restart(&f.root.join("state"), WAIT);
            let again = engine.resubmit_recovered(jobs[0].id).expect("it goes on");
            let report = wait_finished(&events, again, WAIT);
            assert!(shutdown_with_grace(&engine, WAIT, WAIT));
            let now = by_content(&f.src);
            assert_eq!(now.len(), 3, "{told}: {now:?}");
            for (old, new) in items.iter().filter(|(old, _)| *old != missing) {
                assert!(
                    [*old, *new].contains(&now[*old].as_str()),
                    "{told}: {now:?}"
                );
            }
            // Each of the others gets its name.
            assert_eq!(report.outcome, Outcome::Completed, "{told}");
            for (old, new) in items.iter().filter(|(old, _)| *old != missing) {
                assert_eq!(now[*old], *new, "{told}");
            }
        }
    }
}

/// The app is killed anywhere, and an item is taken away before the job goes on: none of the others gets a
/// name that it was not to have.
#[test]
fn an_item_that_is_taken_away_meanwhile_leads_to_no_wrong_name() {
    let items = [
        ("1", "2"),
        ("2", "3"),
        ("3", "4"),
        ("a", "b"),
        ("b", "c"),
        ("c", "a"),
    ];
    for gone in items.map(|item| item.0) {
        for goes_on in [true, false] {
            for call in 0.. {
                let told = format!("{gone} goes at rename {call}, goes on: {goes_on}");
                let f = fx();
                files(&f.src, &items.map(|item| item.0));
                if !killed_at(&f, names(&f.src, &items), call) {
                    break;
                }
                std::fs::remove_file(f.src.join(&by_content(&f.src)[gone])).unwrap();
                let (engine, events, jobs, _) = restart(&f.root.join("state"), WAIT);
                if goes_on {
                    let again = engine.resubmit_recovered(jobs[0].id).expect("it goes on");
                    wait_finished(&events, again, WAIT);
                } else {
                    assert!(engine.dismiss_recovered(jobs[0].id));
                }
                assert!(shutdown_with_grace(&engine, WAIT, WAIT));
                let now = by_content(&f.src);
                assert_eq!(now.len(), 5, "{told}: {now:?}");
                for (old, new) in items.iter().filter(|(old, _)| *old != gone) {
                    assert!(
                        [*old, *new].contains(&now[*old].as_str()),
                        "{told}: {now:?}"
                    );
                }
            }
        }
    }
}

/// What failed in a job, or in its undo, is tried again as it was asked: none gets the name that an item has
/// while it is aside, and none that has its name gets another one.
#[test]
fn what_failed_is_tried_again_by_its_own_names() {
    let items = [("a", "b"), ("b", "a"), ("x", "y")];
    for undoing in [false, true] {
        for call in 0..4 {
            let told = format!("undo {undoing}, rename {call}");
            let f = fx();
            files(&f.src, &["a", "b", "x"]);
            let before = tree(&f.src);
            let after = renamed(&before, &items);
            let mut job = names(&f.src, &items);
            if undoing {
                job = JobSpec::Undo(run(&job).undo.expect("a record"));
            }
            let disk = FaultyProvider::local(vec![Fault::FailRename { call }]);
            let report = run_on(&job, &disk.vfs(), &NonInteractive);
            let failed = if call == 3 { 1 } else { 2 };
            assert_eq!(
                report.failures.len(),
                failed,
                "{told}: {:?}",
                report.failures
            );
            let again = retry_spec(&job, &report.failures).expect("something to try again");
            let again = run(&again);
            assert_eq!(again.failures, [], "{told}");
            assert_eq!(tree(&f.src), if undoing { before } else { after }, "{told}");
        }
    }
}

/// An item that is asked for twice gets the first of its names. What has its old name by then is another.
#[test]
fn an_item_asked_for_twice_gets_the_first_name() {
    let f = fx();
    files(&f.src, &["a", "b"]);
    let before = tree(&f.src);
    let report = run(&names(&f.src, &[("a", "b"), ("b", "a"), ("b", "x")]));
    assert_eq!(report.failures.len(), 1);
    assert_eq!(report.failures[0].kind, ErrorKind::NotFound);
    assert_eq!(report.failures[0].target, Some(v(f.src.join("x"))));
    assert_eq!(tree(&f.src), renamed(&before, &[("a", "b"), ("b", "a")]));
    assert_eq!(undo(&report).outcome, Outcome::Completed);
    assert_eq!(tree(&f.src), before);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(200))]
    #[test]
    fn any_names_for_any_items(
        new in proptest::collection::vec(0usize..9, 6),
        order in Just([0usize, 1, 2, 3, 4, 5]).prop_shuffle(),
    ) {
        let old = ["a", "b", "c", "d", "e", "f", "g", "h", "i"];
        let f = fx();
        files(&f.src, &old[..6]);
        let before = tree(&f.src);
        // The first that wants a name gets it, and the others keep theirs, if nobody has got that: which
        // of them it is, only names that are all different say beforehand.
        let items: Vec<_> = order.iter().map(|at| (old[*at], old[new[*at]])).collect();
        let report = run(&names(&f.src, &items));
        let now = tree(&f.src);
        all_there(&now, &before, "");
        let mut wanted = new.clone();
        wanted.sort_unstable();
        wanted.dedup();
        if wanted.len() == new.len() {
            prop_assert_eq!(report.outcome, Outcome::Completed);
            prop_assert_eq!(&now, &renamed(&before, &items));
        }
        if report.undo.is_some() {
            prop_assert_eq!(undo(&report).outcome, Outcome::Completed);
        }
        prop_assert_eq!(tree(&f.src), before);
    }
}
