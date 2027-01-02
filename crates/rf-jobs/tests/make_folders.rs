//! Many folders made in one job (EDU-02), and their undo and redo (OPS-12).

mod common;

use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use common::*;
use rf_core::{ErrorKind, VPath};
use rf_jobs::testkit::{
    Fault, FaultyProvider, shutdown_with_grace, tree, wait_finished, write_tree,
};
use rf_jobs::{
    DefaultLanes, EngineConfig, ExecEnv, FailureReason, IssueKind, JobEngine, JobEvent, JobId,
    JobKind, JobReport, JobSpec, LaneId, LanePolicy, NonInteractive, Outcome, Stage, Totals,
    UndoRecord, execute,
};
use rf_vfs::Vfs;

const WAIT: Duration = Duration::from_secs(60);

fn folders(parent: &Path, names: &[&str]) -> JobSpec {
    JobSpec::MakeFolders {
        parent: v(parent),
        names: names.iter().map(OsString::from).collect(),
    }
}

/// The folders `names` in `parent`, as a record has them.
fn at(parent: &Path, names: &[&str]) -> Vec<VPath> {
    names.iter().map(|name| v(parent.join(name))).collect()
}

fn made(parent: &Path, names: &[&str]) -> UndoRecord {
    let at = at(parent, names);
    UndoRecord::FoldersMade { at }
}

fn removed(parent: &Path, names: &[&str]) -> UndoRecord {
    let at = at(parent, names);
    UndoRecord::FoldersRemoved { at }
}

/// What is in `folder`, by name.
fn names_in(folder: &Path) -> Vec<String> {
    let names = std::fs::read_dir(folder).unwrap();
    let mut names: Vec<_> = names
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn run_with(job: &JobSpec, disk: &Arc<FaultyProvider>) -> JobReport {
    run_on(job, &disk.vfs(), &NonInteractive)
}

/// Runs `job`, and does `meanwhile` once the job has looked at `place` and before it does anything there.
fn run_while(job: &JobSpec, place: &Path, meanwhile: impl FnOnce()) -> JobReport {
    let disk = FaultyProvider::local(vec![Fault::SecondHoldAt { path: v(place) }]);
    std::thread::scope(|scope| {
        let run = scope.spawn(|| run_with(job, &disk));
        assert!(disk.wait_held_again(WAIT));
        meanwhile();
        disk.release_again();
        run.join().unwrap()
    })
}

fn assert_done(report: &JobReport) {
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    assert_eq!((&*report.failures, &*report.warnings), (&[][..], &[][..]));
}

fn kinds(report: &JobReport) -> Vec<(Stage, ErrorKind)> {
    let failures = report.failures.iter();
    failures.map(|it| (it.stage, it.kind)).collect()
}

fn start(f: &Fx, disk: &Arc<FaultyProvider>) -> (JobEngine, Receiver<JobEvent>) {
    let config = EngineConfig::new(disk.vfs(), Arc::new(NonInteractive));
    JobEngine::start(config.with_journal(f.root.join("state")))
}

#[test]
fn each_name_gets_a_folder() {
    let f = fx();
    let names = ["01 가은", "02 나래", "03 Dan"];
    let report = run(&folders(&f.dst, &names));
    assert_done(&report);
    assert_eq!(names_in(&f.dst), names);
    assert!(names.iter().all(|name| f.dst.join(name).is_dir()));
    assert_eq!(report.kind, JobKind::Create);
    assert_eq!(report.outputs, at(&f.dst, &names));
    assert_eq!(report.undo, Some(made(&f.dst, &names)));
    let three = Totals {
        files: 0,
        dirs: 3,
        bytes: 0,
    };
    assert_eq!((report.planned, report.done), (three, three));
    assert_eq!(report.skipped, 0);
}

#[test]
fn a_name_that_is_taken_is_passed_over() {
    let f = fx();
    write_tree(&f.dst, &[("b/work.txt", "work")]);
    let report = run(&folders(&f.dst, &["a", "b", "c"]));
    assert_done(&report);
    assert_eq!((report.skipped, report.done.dirs), (1, 2));
    // No second folder with a number comes beside it, and what is in it stays.
    assert_eq!(names_in(&f.dst), ["a", "b", "c"]);
    assert_eq!(names_in(&f.dst.join("b")), ["work.txt"]);
    assert_eq!(report.outputs, at(&f.dst, &["a", "c"]));
    assert_eq!(report.undo, Some(made(&f.dst, &["a", "c"])));

    // With all of them there nothing is made, and there is nothing to undo.
    let again = run(&folders(&f.dst, &["a", "b", "c"]));
    assert_done(&again);
    assert_eq!((again.skipped, again.done.dirs), (3, 0));
    assert_eq!((again.outputs, again.undo), (Vec::new(), None));
}

#[test]
fn a_file_of_that_name_is_left_alone() {
    let f = fx();
    std::fs::write(f.dst.join("a"), "mine").unwrap();
    let report = run(&folders(&f.dst, &["a", "b"]));
    assert_done(&report);
    assert_eq!(report.skipped, 1);
    assert_eq!(std::fs::read_to_string(f.dst.join("a")).unwrap(), "mine");
    assert_eq!(report.undo, Some(made(&f.dst, &["b"])));
}

#[test]
fn a_name_with_a_way_in_it_is_refused() {
    let f = fx();
    std::fs::create_dir(f.dst.join("a")).unwrap();
    let before = tree(&f.src);
    let names = ["a/b", "..", ".", "", "../src/x", "/", "good"];
    let report = run(&folders(&f.dst, &names));
    assert_eq!(report.outcome, Outcome::CompletedWithErrors);
    assert_eq!(kinds(&report), [(Stage::Create, ErrorKind::InvalidPath); 6]);
    // Nobody can say where it would have been but in this folder.
    let in_dst = |failure: &rf_jobs::ItemFailure| failure.target == Some(v(&f.dst));
    assert!(report.failures.iter().all(in_dst));
    // The others are made, and nothing outside of the folder or below it.
    assert_eq!(names_in(&f.dst), ["a", "good"]);
    assert_eq!(names_in(&f.dst.join("a")), Vec::<String>::new());
    assert_eq!(tree(&f.src), before);
    assert_eq!((report.skipped, report.done.dirs), (0, 1));
    assert_eq!(report.undo, Some(made(&f.dst, &["good"])));
    // Another try would come to the same.
    assert_eq!(report.retry_spec(), None);
}

/// A name that Windows would not open again is refused before anything is asked of the disk.
#[test]
fn a_name_the_disk_cannot_keep_is_refused() {
    let f = fx();
    let disk = FaultyProvider::local(vec![Fault::FsName("NTFS".to_owned())]);
    let long = "n".repeat(300);
    let report = run_with(&folders(&f.dst, &["CON", "a.", "b", &long]), &disk);
    assert_eq!(names_in(&f.dst), ["b"]);
    let reasons: Vec<_> = report
        .failures
        .iter()
        .map(|failure| (failure.stage, failure.reason.clone()))
        .collect();
    let issue = |kind| (Stage::Create, Some(FailureReason::Issue(kind)));
    let too_long = IssueKind::NameTooLong { len: 300, max: 255 };
    assert_eq!(
        reasons,
        [
            issue(IssueKind::ReservedName),
            issue(IssueKind::TrailingDotOrSpace),
            issue(too_long)
        ]
    );
    assert_eq!(report.failures[0].target, Some(v(f.dst.join("CON"))));
}

#[test]
fn one_that_fails_does_not_stop_the_others_and_is_tried_again() {
    let f = fx();
    let disk = FaultyProvider::local(vec![Fault::FailCreateDir { call: 1 }]);
    let report = run_with(&folders(&f.dst, &["a", "b", "c", "../d"]), &disk);
    assert_eq!(names_in(&f.dst), ["a", "c"]);
    assert_eq!(
        kinds(&report),
        [
            (Stage::Create, ErrorKind::Other),
            (Stage::Create, ErrorKind::InvalidPath)
        ]
    );
    assert_eq!(report.failures[0].target, Some(v(f.dst.join("b"))));
    assert_eq!(report.undo, Some(made(&f.dst, &["a", "c"])));
    assert_eq!(report.retry_spec(), Some(folders(&f.dst, &["b"])));
}

/// A name that cannot be looked at may well be taken.
#[test]
fn a_name_that_cannot_be_looked_at_fails() {
    let f = fx();
    let disk = FaultyProvider::local(vec![Fault::FailStat { name: "a".into() }]);
    let report = run_with(&folders(&f.dst, &["a", "b"]), &disk);
    assert_eq!(
        kinds(&report),
        [(Stage::Create, ErrorKind::PermissionDenied)]
    );
    assert_eq!(names_in(&f.dst), ["b"]);
}

#[test]
fn without_names_nothing_is_done() {
    let f = fx();
    let report = run(&folders(&f.dst, &[]));
    assert_done(&report);
    assert_eq!((report.undo, names_in(&f.dst)), (None, Vec::new()));
}

#[test]
fn undo_takes_the_empty_ones_and_keeps_the_rest() {
    let f = fx();
    let names = ["empty", "gone", "hidden", "moved", "work", "last"];
    let done = run(&folders(&f.dst, &names));
    let work = f.dst.join("work").join("home.txt");
    std::fs::write(&work, "homework").unwrap();
    // The Finder leaves this in folders it has shown: nobody can tell here that it is worth nothing.
    std::fs::write(f.dst.join("hidden").join(".DS_Store"), "x").unwrap();
    std::fs::remove_dir(f.dst.join("gone")).unwrap();
    // A file took the place of one.
    std::fs::remove_dir(f.dst.join("moved")).unwrap();
    std::fs::write(f.dst.join("moved"), "mine").unwrap();

    let report = run(&JobSpec::Undo(done.undo.unwrap()));
    assert_eq!(report.outcome, Outcome::CompletedWithErrors);
    assert_eq!(names_in(&f.dst), ["hidden", "moved", "work"]);
    assert_eq!(std::fs::read_to_string(&work).unwrap(), "homework");
    assert_eq!(
        std::fs::read_to_string(f.dst.join("moved")).unwrap(),
        "mine"
    );
    let kept: Vec<_> = report
        .failures
        .iter()
        .map(|it| (it.source.clone(), it.stage, it.kind, it.reason.clone()))
        .collect();
    let full = |name| {
        let kind = ErrorKind::DirectoryNotEmpty;
        (Some(v(f.dst.join(name))), Stage::Undo, kind, None)
    };
    let other = (
        Some(v(f.dst.join("moved"))),
        Stage::Undo,
        ErrorKind::Unsupported,
        Some(FailureReason::ChangedSinceCreated),
    );
    assert_eq!(kept, [full("hidden"), other, full("work")]);
    assert_eq!((report.planned.dirs, report.done.dirs), (6, 2));
    assert_eq!(report.skipped, 1);
    assert_eq!(report.undo, Some(removed(&f.dst, &["empty", "last"])));
    // Another try is about those that are left: what has come to the places of the others since is not
    // the job's.
    let left = made(&f.dst, &["hidden", "moved", "work"]);
    assert_eq!(report.retry_spec(), Some(JobSpec::Undo(left)));
}

#[test]
fn redo_makes_them_where_they_were() {
    let f = fx();
    let (engine, events) = JobEngine::start(EngineConfig::new(
        Vfs::with_local(),
        Arc::new(NonInteractive),
    ));
    let id = engine.submit(folders(&f.dst, &["a", "b", "c"]));
    assert_done(&wait_finished(&events, id, WAIT));
    let id = engine.undo().expect("something to undo");
    assert_done(&wait_finished(&events, id, WAIT));
    assert_eq!(names_in(&f.dst), Vec::<String>::new());

    // What has come to one of the places since stays, and that one is not made under another name.
    std::fs::write(f.dst.join("b"), "mine").unwrap();
    let id = engine.redo().expect("something to redo");
    let again = wait_finished(&events, id, WAIT);
    assert_done(&again);
    assert_eq!(names_in(&f.dst), ["a", "b", "c"]);
    assert_eq!(std::fs::read_to_string(f.dst.join("b")).unwrap(), "mine");
    assert_eq!((again.skipped, again.done.dirs), (1, 2));
    assert_eq!(again.outputs, at(&f.dst, &["a", "c"]));
    assert_eq!(again.undo, Some(made(&f.dst, &["a", "c"])));

    // And it can be undone once more.
    let id = engine.undo().expect("something to undo");
    assert_done(&wait_finished(&events, id, WAIT));
    assert_eq!(names_in(&f.dst), ["b"]);
    assert!(engine.shutdown(WAIT));
}

#[test]
fn a_redo_that_fails_tries_those_alone_again() {
    let f = fx();
    let disk = FaultyProvider::local(vec![Fault::FailCreateDir { call: 0 }]);
    let redo = JobSpec::Undo(removed(&f.dst, &["a", "b"]));
    let report = run_with(&redo, &disk);
    assert_eq!(kinds(&report), [(Stage::Undo, ErrorKind::Other)]);
    assert_eq!(report.failures[0].target, Some(v(f.dst.join("a"))));
    assert_eq!(report.undo, Some(made(&f.dst, &["b"])));
    let left = removed(&f.dst, &["a"]);
    assert_eq!(report.retry_spec(), Some(JobSpec::Undo(left)));
}

#[test]
fn a_folder_someone_else_made_is_not_undone() {
    let f = fx();
    std::fs::create_dir(f.dst.join("before")).unwrap();
    // One comes after the job has found that its name is free.
    let job = folders(&f.dst, &["before", "ours", "theirs"]);
    let theirs = f.dst.join("theirs");
    let done = run_while(&job, &theirs, || std::fs::create_dir(&theirs).unwrap());
    assert_done(&done);
    assert_eq!((done.skipped, done.done.dirs), (2, 1));
    assert_eq!(done.outputs, at(&f.dst, &["ours"]));
    assert_eq!(done.undo, Some(made(&f.dst, &["ours"])));

    let undone = run(&JobSpec::Undo(done.undo.unwrap()));
    assert_done(&undone);
    assert_eq!(names_in(&f.dst), ["before", "theirs"]);
}

/// Something comes into a folder after the undo has looked at it.
#[test]
fn a_folder_that_is_filled_while_it_is_undone_is_kept() {
    let f = fx();
    let undo = JobSpec::Undo(run(&folders(&f.dst, &["a", "b"])).undo.unwrap());
    let work = f.dst.join("a").join("work.txt");
    let report = run_while(&undo, &f.dst.join("a"), || {
        std::fs::write(&work, "work").unwrap();
    });
    assert_eq!(
        kinds(&report),
        [(Stage::Undo, ErrorKind::DirectoryNotEmpty)]
    );
    assert_eq!(std::fs::read_to_string(&work).unwrap(), "work");
    assert_eq!(report.undo, Some(removed(&f.dst, &["b"])));
}

/// One that goes after the undo has looked at it is as good as one that was gone.
#[test]
fn a_folder_that_goes_while_it_is_undone_is_passed_over() {
    let f = fx();
    let undo = JobSpec::Undo(run(&folders(&f.dst, &["a", "b"])).undo.unwrap());
    let a = f.dst.join("a");
    let report = run_while(&undo, &a, || std::fs::remove_dir(&a).unwrap());
    assert_done(&report);
    assert_eq!(report.skipped, 1);
    assert_eq!(report.undo, Some(removed(&f.dst, &["b"])));
}

#[test]
fn two_names_that_fold_together_make_one() {
    let f = fx();
    let disk = FaultyProvider::local(vec![Fault::FoldsNames]);
    // The same in another case, and with its letters taken apart.
    let job = folders(
        &f.dst,
        &["Kim", "KIM", "\u{ae40}", "\u{1100}\u{1175}\u{11b7}", "Kim"],
    );
    let report = run_with(&job, &disk);
    assert_done(&report);
    assert_eq!((report.skipped, report.done.dirs), (3, 2));
    assert_eq!(names_in(&f.dst).len(), 2);
    assert_eq!(report.undo, Some(made(&f.dst, &["Kim", "\u{ae40}"])));
    let undone = run_with(&JobSpec::Undo(report.undo.unwrap()), &disk);
    assert_done(&undone);
    assert_eq!(names_in(&f.dst), Vec::<String>::new());
}

/// The app is killed before the third folder. At the next start the job makes what is missing, and its undo
/// is of that alone: whether the others are still the job's, nobody can tell by then.
#[test]
fn a_cut_job_goes_on_with_what_is_missing() {
    let f = fx();
    let killed = FaultyProvider::local(vec![Fault::CrashAtChange { call: 2 }]);
    let (engine, _events) = start(&f, &killed);
    engine.submit(folders(&f.dst, &["a", "b", "c", "d"]));
    assert!(killed.wait_crashed(WAIT));
    std::mem::forget(engine);
    assert_eq!(names_in(&f.dst), ["a", "b"]);

    let (engine, events) = start(&f, &FaultyProvider::local(Vec::new()));
    let jobs = loop {
        if let JobEvent::Recovered { jobs, .. } = events.recv_timeout(WAIT).unwrap() {
            break jobs;
        }
    };
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    let again = engine.resubmit_recovered(jobs[0].id).expect("a job");
    let report = wait_finished(&events, again, WAIT);
    assert_done(&report);
    assert_eq!(names_in(&f.dst), ["a", "b", "c", "d"]);
    assert_eq!((report.skipped, report.done.dirs), (2, 2));
    assert_eq!(report.undo, Some(made(&f.dst, &["c", "d"])));
    let id = engine.undo().expect("something to undo");
    assert_done(&wait_finished(&events, id, WAIT));
    assert_eq!(names_in(&f.dst), ["a", "b"]);
    assert!(shutdown_with_grace(&engine, WAIT, WAIT));
}

/// What was made before the cancel can be undone.
#[test]
fn a_cancelled_job_tells_what_it_has_made() {
    let f = fx();
    let control = rf_jobs::Control::new();
    let job = folders(&f.dst, &["a", "b", "c"]);
    let disk = FaultyProvider::local(vec![Fault::SecondHoldAt {
        path: v(f.dst.join("b")),
    }]);
    let vfs = disk.vfs();
    let report = std::thread::scope(|scope| {
        let run = scope.spawn(|| {
            let env = ExecEnv::new(&vfs, &NonInteractive).control(control.clone());
            execute(JobId::generate(), &job, &env)
        });
        assert!(disk.wait_held_again(WAIT));
        control.cancel();
        disk.release_again();
        run.join().unwrap()
    });
    assert_eq!(report.outcome, Outcome::Cancelled);
    assert_eq!(report.failures, []);
    let there = names_in(&f.dst);
    assert!(there.len() < 3 && there[0] == "a", "{there:?}");
    let there: Vec<&str> = there.iter().map(String::as_str).collect();
    assert_eq!(report.undo, Some(made(&f.dst, &there)));
}

#[test]
fn a_few_are_quick_and_many_wait_their_turn() {
    let f = fx();
    for (count, lane) in [(100, LaneId::QUICK), (101, LaneId::MAIN)] {
        let names: Vec<String> = (0..count).map(|number| number.to_string()).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let job = folders(&f.dst, &names);
        assert_eq!(DefaultLanes.lane(&job), lane);
        for record in [made(&f.dst, &names), removed(&f.dst, &names)] {
            assert_eq!(record.item_count(), count);
            assert_eq!(DefaultLanes.lane(&JobSpec::Undo(record)), lane);
        }
        assert!(job.journaled() && job.undoable());
    }
}
