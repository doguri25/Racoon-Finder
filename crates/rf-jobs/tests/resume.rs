//! A transfer that was cut off goes on: it passes over what is done and continues the large file it
//! was in the middle of (XFER-10).

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use common::*;
use rf_jobs::testkit::{
    Fault, FaultyProvider, Node, shutdown_with_grace, temp_files, tree, wait_finished, wait_for,
    write_tree,
};
use rf_jobs::{
    Checkpoints, Conflict, ConflictAction, ConflictAnswer, ConflictPolicy, EngineConfig,
    ErrorAnswer, IncompleteJob, Issue, ItemFailure, JobEngine, JobEvent, JobId, JobReport, JobSpec,
    JobState, LargeFiles, NonInteractive, Outcome, Partial, PreflightAnswer, Resolver, Resumes,
    TransferMode, TransferOptions, Verify, temp_name,
};
use rf_vfs::Medium;

const WAIT: Duration = Duration::from_secs(20);
const MIB: u64 = 1 << 20;
/// A large file here, whose copy is noted after each MiB.
const LARGE: u64 = 4 * MIB + 123;
const EACH_MIB: Checkpoints = Checkpoints {
    from: 2 * MIB,
    bytes: MIB,
    time: Duration::ZERO,
};

/// From this size on a file is read ahead here, and goes around the memory of the system.
const LARGER: u64 = 8 * MIB;

/// An engine over `disk`, with its journal in the folder `state` of `f`.
fn start(f: &Fx, disk: &Arc<FaultyProvider>) -> (JobEngine, Receiver<JobEvent>) {
    let mut config = EngineConfig::new(disk.vfs(), Arc::new(NonInteractive)).with_journal(state(f));
    config.checkpoints = EACH_MIB;
    config.large_files = LargeFiles {
        ahead: LARGER,
        direct: LARGER,
        block: None,
    };
    JobEngine::start(config)
}

fn state(f: &Fx) -> PathBuf {
    f.root.join("state")
}

/// The next start of the app: what it recovers, which is one job.
fn next_start(
    f: &Fx,
    disk: &Arc<FaultyProvider>,
) -> (JobEngine, Receiver<JobEvent>, IncompleteJob, usize) {
    let (engine, events) = start(f, disk);
    let recovered = wait_for(&events, WAIT, |event| {
        matches!(event, JobEvent::Recovered { .. })
    });
    let JobEvent::Recovered {
        mut jobs,
        temp_files_removed,
    } = recovered
    else {
        unreachable!()
    };
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    (engine, events, jobs.remove(0), temp_files_removed)
}

/// Runs `job` until the writing or deleting thread stops for good, as when the app is killed, with
/// the journal as far as `notes` notes of large files.
fn killed(f: &Fx, disk: &Arc<FaultyProvider>, job: JobSpec, notes: usize) {
    let (engine, _events) = start(f, disk);
    engine.submit(job);
    assert!(disk.wait_crashed(WAIT));
    noted(f, notes);
}

/// Waits until the journal has `notes` notes of how far a large file is.
fn noted(f: &Fx, notes: usize) {
    let begun = Instant::now();
    loop {
        let journal = std::fs::read_to_string(state(f).join("jobs.journal")).unwrap();
        let there = journal.matches("{\"Partial\":").count();
        if there == notes {
            return;
        }
        assert!(begun.elapsed() < WAIT, "{there} notes: {journal}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Goes on with `job`, and waits for its end.
fn go_on(engine: &JobEngine, events: &Receiver<JobEvent>, job: &IncompleteJob) -> Arc<JobReport> {
    let again = engine.resubmit_recovered(job.id).expect("resubmitted");
    wait_finished(events, again, WAIT)
}

fn large(f: &Fx, name: &str) -> PathBuf {
    let path = f.src.join(name);
    std::fs::write(&path, pattern(LARGE)).unwrap();
    set_mtime(&path, 1_000_000);
    path
}

fn crash(file: usize, after: u64) -> Arc<FaultyProvider> {
    FaultyProvider::local(vec![Fault::Crash { file, after }])
}

fn sound() -> Arc<FaultyProvider> {
    FaultyProvider::local(Vec::new())
}

fn assert_nothing_left(f: &Fx) {
    assert_eq!(temp_files(&f.dst), Vec::<String>::new());
    let (engine, _events, jobs, _) = restart(&state(f), WAIT);
    assert_eq!(jobs, Vec::<IncompleteJob>::new());
    assert!(shutdown_with_grace(&engine, WAIT, WAIT));
}

#[test]
fn a_large_copy_cut_off_goes_on_where_it_was() {
    for verify in [Verify::No, Verify::Xxh3, Verify::Sha256] {
        let f = fx();
        let path = large(&f, "a.bin");
        let options = TransferOptions {
            verify,
            ..TransferOptions::default()
        };
        let job = spec(TransferMode::Copy, &[path], &f.dst, options);
        killed(&f, &crash(0, 3 * MIB + 10), job, 3);
        let disk = sound();
        let (engine, events, job, removed) = next_start(&f, &disk);
        assert_eq!(removed, 0);
        assert_eq!(
            job.partials.iter().map(|left| left.end).collect::<Vec<_>>(),
            [3 * MIB]
        );
        assert_eq!(temp_files(&f.dst).len(), 1);
        let report = go_on(&engine, &events, &job);
        assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
        assert_eq!(report.warnings, [], "{verify:?}");
        assert_eq!(report.done.bytes, report.planned.bytes);
        assert_eq!(disk.resumed(), [3 * MIB]);
        assert_eq!(std::fs::read(f.dst.join("a.bin")).unwrap(), pattern(LARGE));
        assert_eq!(mtime(&f.dst.join("a.bin")), at(1_000_000));
        assert!(shutdown_with_grace(&engine, WAIT, WAIT));
        assert_nothing_left(&f);
    }
}

/// The one that is read ahead is noted after each MiB, and the one that goes around the memory of the
/// system after each of its blocks, of 8 MiB. What was noted is on the disk.
#[test]
fn a_file_copied_as_a_large_one_goes_on_where_it_was() {
    let length = 20 * MIB + 123;
    for (medium, notes, end) in [
        (Medium::Unknown, 17, 17 * MIB),
        (Medium::Solid, 2, 16 * MIB),
    ] {
        for verify in [Verify::No, Verify::Xxh3] {
            let f = fx();
            let path = f.src.join("a.bin");
            std::fs::write(&path, pattern(length)).unwrap();
            let options = TransferOptions {
                verify,
                ..TransferOptions::default()
            };
            let job = spec(TransferMode::Copy, &[path], &f.dst, options);
            let crash = Fault::Crash {
                file: 0,
                after: 17 * MIB + 10,
            };
            let disk = FaultyProvider::local(vec![crash, Fault::Medium(medium)]);
            killed(&f, &disk, job, notes);
            let disk = FaultyProvider::local(vec![Fault::Medium(medium)]);
            let (engine, events, job, removed) = next_start(&f, &disk);
            assert_eq!(removed, 0);
            let report = go_on(&engine, &events, &job);
            assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
            assert_eq!(report.warnings, [], "{medium:?} {verify:?}");
            assert_eq!(report.done.bytes, report.planned.bytes);
            assert_eq!(disk.resumed(), [end]);
            assert!(std::fs::read(f.dst.join("a.bin")).unwrap() == pattern(length));
            assert!(shutdown_with_grace(&engine, WAIT, WAIT));
            assert_nothing_left(&f);
        }
    }
}

#[test]
fn a_copy_cut_off_twice_goes_on_from_the_second_place() {
    let f = fx();
    let job = copy(&[large(&f, "a.bin")], &f.dst);
    killed(&f, &crash(0, MIB + 10), job, 1);
    let second = crash(0, 2 * MIB + 10);
    let (engine, _events, job, _) = next_start(&f, &second);
    engine.resubmit_recovered(job.id).expect("resubmitted");
    assert!(second.wait_crashed(WAIT));
    assert_eq!(second.resumed(), [MIB]);
    // The one from before, and those at 2 MiB and at 3 MiB.
    noted(&f, 3);
    let disk = sound();
    let (engine, events, job, removed) = next_start(&f, &disk);
    assert_eq!(removed, 0);
    assert_eq!(job.partials.len(), 1, "{job:?}");
    let report = go_on(&engine, &events, &job);
    assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
    assert_eq!(disk.resumed(), [3 * MIB]);
    assert_eq!(std::fs::read(f.dst.join("a.bin")).unwrap(), pattern(LARGE));
    assert!(shutdown_with_grace(&engine, WAIT, WAIT));
    assert_nothing_left(&f);
}

/// The first write of a large file is held, and so `end` comes in its middle: it gets what lets the
/// file go on.
fn held(f: &Fx, end: impl FnOnce(&JobEngine, JobId, &dyn Fn())) {
    let disk = FaultyProvider::local(vec![Fault::Hold { file: 0 }]);
    let (engine, _events) = start(f, &disk);
    let id = engine.submit(copy(&[large(f, "a.bin")], &f.dst));
    assert!(disk.wait_held(WAIT));
    end(&engine, id, &|| disk.release());
    assert!(shutdown_with_grace(&engine, WAIT, WAIT));
}

#[test]
fn the_end_of_the_app_leaves_the_file_it_cuts_off() {
    let f = fx();
    held(&f, |engine, id, release| {
        assert!(engine.pause(id));
        let is_paused = || {
            engine
                .jobs()
                .iter()
                .any(|job| job.state == JobState::Paused)
        };
        assert!(is_paused());
        std::thread::scope(|scope| {
            scope.spawn(|| assert!(shutdown_with_grace(engine, WAIT, WAIT)));
            // The end of the app cancels it, and then it is paused no more.
            let begun = Instant::now();
            while is_paused() {
                assert!(begun.elapsed() < WAIT);
                std::thread::sleep(Duration::from_millis(1));
            }
            release();
        });
    });
    let disk = sound();
    let (engine, events, job, removed) = next_start(&f, &disk);
    assert_eq!((removed, job.partials.len()), (0, 1), "{job:?}");
    let report = go_on(&engine, &events, &job);
    assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
    assert_eq!(disk.resumed(), [MIB]);
    assert_eq!(std::fs::read(f.dst.join("a.bin")).unwrap(), pattern(LARGE));
    assert!(shutdown_with_grace(&engine, WAIT, WAIT));
    assert_nothing_left(&f);
}

#[test]
fn the_users_cancel_keeps_nothing() {
    let f = fx();
    held(&f, |engine, id, release| {
        assert!(engine.cancel(id));
        release();
    });
    assert_nothing_left(&f);
}

/// A crash in the middle of a large file, something that happens to it (`meanwhile`, which gets the
/// source and the temporary file), and the next start: it is copied anew.
fn copied_anew(meanwhile: impl FnOnce(&Path, &Path)) {
    let f = fx();
    let path = large(&f, "a.bin");
    killed(
        &f,
        &crash(0, 2 * MIB + 10),
        copy(std::slice::from_ref(&path), &f.dst),
        2,
    );
    let temp = f.dst.join(&temp_files(&f.dst)[0]);
    meanwhile(&path, &temp);
    let disk = sound();
    let (engine, events, job, _) = next_start(&f, &disk);
    let report = go_on(&engine, &events, &job);
    assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
    assert_eq!(report.warnings, []);
    assert_eq!(report.done.bytes, report.planned.bytes);
    assert_eq!(disk.resumed(), Vec::<u64>::new());
    assert_eq!(
        std::fs::read(f.dst.join("a.bin")).unwrap(),
        std::fs::read(&path).unwrap()
    );
    assert!(shutdown_with_grace(&engine, WAIT, WAIT));
    assert_nothing_left(&f);
}

#[test]
fn a_source_that_changed_is_copied_anew() {
    copied_anew(|source, _| {
        let mut other = pattern(LARGE);
        other[7] = 0;
        std::fs::write(source, other).unwrap();
    });
}

#[test]
fn a_partial_file_with_other_bytes_is_copied_anew() {
    copied_anew(|_, temp| {
        let mut other = std::fs::read(temp).unwrap();
        other[usize::try_from(MIB).unwrap()] ^= 1;
        std::fs::write(temp, other).unwrap();
    });
    // The disk had not written out what was noted.
    copied_anew(|_, temp| {
        let short = pattern(MIB);
        std::fs::write(temp, short).unwrap();
    });
    copied_anew(|_, temp| std::fs::remove_file(temp).unwrap());
}

#[test]
fn a_dismissed_job_leaves_no_partial_file() {
    let f = fx();
    let job = copy(&[large(&f, "a.bin")], &f.dst);
    killed(&f, &crash(0, 2 * MIB + 10), job, 2);
    let (engine, _events, job, _) = next_start(&f, &sound());
    assert_eq!(temp_files(&f.dst).len(), 1);
    assert!(engine.dismiss_recovered(job.id));
    assert!(shutdown_with_grace(&engine, WAIT, WAIT));
    assert_nothing_left(&f);
}

/// Cancelled before a worker takes it up, a job that was to go on leaves nothing either.
#[test]
fn a_resumed_job_cancelled_in_the_queue_leaves_no_partial_file() {
    let f = fx();
    let job = copy(&[large(&f, "a.bin")], &f.dst);
    killed(&f, &crash(0, 2 * MIB + 10), job, 2);
    let disk = FaultyProvider::local(vec![Fault::Hold { file: 0 }]);
    let (engine, events, job, _) = next_start(&f, &disk);
    let other = f.root.join("other");
    std::fs::create_dir(&other).unwrap();
    let ahead = engine.submit(copy(&[large(&f, "b.bin")], &other));
    assert!(disk.wait_held(WAIT));
    let again = engine.resubmit_recovered(job.id).expect("resubmitted");
    assert!(engine.cancel(again));
    disk.release();
    assert_eq!(
        wait_finished(&events, ahead, WAIT).outcome,
        Outcome::Completed
    );
    assert!(shutdown_with_grace(&engine, WAIT, WAIT));
    assert_nothing_left(&f);
}

/// The items of a job: files, one of whose names is taken at the target, a folder, and a large file
/// it is cut off in.
fn items(f: &Fx) -> Vec<PathBuf> {
    write_tree(
        &f.src,
        &[
            ("one.txt", "one"),
            ("taken.txt", "new and longer"),
            ("folder/", ""),
            ("folder/in.txt", "in"),
            ("folder/deep/", ""),
            ("folder/deep/two.txt", "two"),
        ],
    );
    for (name, secs) in [
        ("one.txt", 1_000),
        ("taken.txt", 2_000_000_000),
        ("folder/in.txt", 3_000),
        ("folder/deep/two.txt", 4_000),
        ("folder/deep", 5_000),
        ("folder", 6_000),
    ] {
        set_mtime(&f.src.join(name), secs);
    }
    large(f, "z.bin");
    ["one.txt", "taken.txt", "folder", "z.bin"]
        .map(|name| f.src.join(name))
        .to_vec()
}

const POLICIES: [ConflictPolicy; 6] = [
    ConflictPolicy::Ask,
    ConflictPolicy::Overwrite,
    ConflictPolicy::Skip,
    ConflictPolicy::OverwriteIfNewer,
    ConflictPolicy::OverwriteIfSizeDiffers,
    ConflictPolicy::AutoRename,
];

fn options(conflict: ConflictPolicy) -> TransferOptions {
    TransferOptions {
        conflict,
        ..TransferOptions::default()
    }
}

/// What a copy leaves that nothing cuts off, for the same items and the same target, and what it
/// says it did.
fn uncut(conflict: ConflictPolicy) -> (Fx, JobReport) {
    let f = fx();
    std::fs::write(f.dst.join("taken.txt"), "old").unwrap();
    let items = items(&f);
    let report = run(&spec(TransferMode::Copy, &items, &f.dst, options(conflict)));
    assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
    (f, report)
}

#[test]
fn what_was_done_is_passed_over_when_a_copy_runs_again() {
    for conflict in POLICIES {
        let f = fx();
        std::fs::write(f.dst.join("taken.txt"), "old").unwrap();
        let items = items(&f);
        let keeps = matches!(conflict, ConflictPolicy::Ask | ConflictPolicy::Skip);
        // The large file is the last to be written.
        let before = if keeps { 3 } else { 4 };
        let job = spec(TransferMode::Copy, &items, &f.dst, options(conflict));
        killed(&f, &crash(before, 2 * MIB + 10), job, 2);
        let disk = sound();
        let (engine, events, job, _) = next_start(&f, &disk);
        let report = go_on(&engine, &events, &job);
        assert_eq!(
            report.outcome,
            Outcome::Completed,
            "{conflict:?} {report:?}"
        );
        assert_eq!(report.failures, []);
        assert_eq!(disk.resumed(), [2 * MIB]);
        assert_eq!(disk.opened_writes(), 1, "{conflict:?}: nothing twice");
        let (whole, at_once) = uncut(conflict);
        assert_eq!(report.done, at_once.done, "{conflict:?}");
        assert_eq!(tree(&f.dst), tree(&whole.dst), "{conflict:?}");
        for name in ["folder", "folder/deep"] {
            assert_eq!(
                mtime(&f.dst.join(name)),
                mtime(&whole.dst.join(name)),
                "{conflict:?} {name}"
            );
        }
        assert!(shutdown_with_grace(&engine, WAIT, WAIT));
        assert_nothing_left(&f);
    }
}

/// A folder the copy was cut off in gets the time of its source once it is whole.
#[test]
fn a_folder_that_was_cut_off_is_finished() {
    let f = fx();
    let folder = f.src.join("folder");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("b.bin"), pattern(LARGE)).unwrap();
    set_mtime(&folder, 1_000_000);
    let job = copy(std::slice::from_ref(&folder), &f.dst);
    killed(&f, &crash(0, 2 * MIB + 10), job, 2);
    let disk = sound();
    let (engine, events, job, _) = next_start(&f, &disk);
    let report = go_on(&engine, &events, &job);
    assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
    assert_eq!(disk.opened_writes(), 1);
    assert_eq!(tree(&f.dst.join("folder")), tree(&folder));
    let made = std::fs::metadata(f.dst.join("folder")).unwrap().created();
    if made.is_ok() {
        assert_eq!(mtime(&f.dst.join("folder")), at(1_000_000));
    }
    assert!(shutdown_with_grace(&engine, WAIT, WAIT));
}

/// A name that is taken in the job itself is no copy of an earlier run: both files are there.
#[test]
fn two_items_of_one_name_stay_two() {
    let f = fx();
    let (one, two) = (f.src.join("one"), f.src.join("two"));
    for folder in [&one, &two] {
        std::fs::create_dir(folder).unwrap();
        std::fs::write(folder.join("same.txt"), "same").unwrap();
        set_mtime(&folder.join("same.txt"), 5_000);
    }
    let items = [
        one.join("same.txt"),
        two.join("same.txt"),
        large(&f, "z.bin"),
    ];
    let job = || {
        spec(
            TransferMode::Copy,
            &items,
            &f.dst,
            options(ConflictPolicy::Overwrite),
        )
    };
    killed(&f, &crash(2, 2 * MIB + 10), job(), 2);
    let disk = sound();
    let (engine, events, recovered, _) = next_start(&f, &disk);
    let report = go_on(&engine, &events, &recovered);
    assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
    assert!(shutdown_with_grace(&engine, WAIT, WAIT));
    let there = tree(&f.dst);
    let whole = fx();
    let JobSpec::Transfer(mut other) = job() else {
        unreachable!()
    };
    for item in &mut other.items {
        let name = item.target.file_name().unwrap().to_owned();
        item.target = v(&whole.dst).join(&name).unwrap();
    }
    assert_eq!(run(&JobSpec::Transfer(other)).outcome, Outcome::Completed);
    assert_eq!(there, tree(&whole.dst));
}

/// A move between two disks, killed as it is about to delete the source `name`.
fn killed_before_the_delete(f: &Fx, names: &[&str], name: &str) {
    let items: Vec<PathBuf> = names.iter().map(|name| f.src.join(name)).collect();
    let disk = FaultyProvider::local(vec![
        Fault::CrossDevice,
        Fault::CrashAt {
            path: v(f.src.join(name)),
        },
    ]);
    let job = spec(
        TransferMode::Move,
        &items,
        &f.dst,
        options(ConflictPolicy::AutoRename),
    );
    killed(f, &disk, job, 0);
}

fn two_disks() -> Arc<FaultyProvider> {
    FaultyProvider::local(vec![Fault::CrossDevice])
}

#[test]
fn a_move_cut_off_before_its_delete_compares_and_deletes() {
    let f = fx();
    std::fs::write(f.src.join("a.txt"), "content").unwrap();
    std::fs::write(f.dst.join("a.txt"), "another, which stays").unwrap();
    killed_before_the_delete(&f, &["a.txt"], "a.txt");
    let disk = two_disks();
    let (engine, events, job, _) = next_start(&f, &disk);
    let copied: Vec<String> = tree(&f.dst).into_keys().collect();
    assert_eq!(copied.len(), 2, "{copied:?}");
    let report = go_on(&engine, &events, &job);
    assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
    assert_eq!(disk.opened_writes(), 0);
    assert_eq!(tree(&f.dst).into_keys().collect::<Vec<_>>(), copied);
    assert!(tree(&f.src).is_empty());
    assert!(shutdown_with_grace(&engine, WAIT, WAIT));
}

#[test]
fn a_move_keeps_a_source_whose_copy_holds_something_else() {
    let f = fx();
    std::fs::write(f.src.join("a.txt"), "content").unwrap();
    set_mtime(&f.src.join("a.txt"), 5_000);
    killed_before_the_delete(&f, &["a.txt"], "a.txt");
    let copied = f.dst.join("a.txt");
    std::fs::write(&copied, "CONTENT").unwrap();
    set_mtime(&copied, 5_000);
    let (engine, events, job, _) = next_start(&f, &two_disks());
    let report = go_on(&engine, &events, &job);
    assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
    assert_eq!(std::fs::read(&copied).unwrap(), b"CONTENT");
    let mut all: Vec<Vec<u8>> = std::fs::read_dir(&f.dst)
        .unwrap()
        .map(|item| std::fs::read(item.unwrap().path()).unwrap())
        .collect();
    all.sort();
    assert_eq!(all, [b"CONTENT".to_vec(), b"content".to_vec()]);
    assert!(tree(&f.src).is_empty());
    assert!(shutdown_with_grace(&engine, WAIT, WAIT));
}

#[test]
fn a_moved_item_is_no_failure_when_the_move_runs_again() {
    let f = fx();
    write_tree(&f.src, &[("a.txt", "a"), ("b.txt", "b"), ("c.txt", "c")]);
    killed_before_the_delete(&f, &["a.txt", "b.txt", "c.txt"], "b.txt");
    let (engine, events, job, _) = next_start(&f, &two_disks());
    assert!(!f.src.join("a.txt").exists());
    let report = go_on(&engine, &events, &job);
    assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
    assert_eq!(report.failures, []);
    assert_eq!(
        report.outputs,
        ["a.txt", "b.txt", "c.txt"].map(|name| v(f.dst.join(name)))
    );
    // Where the first run has put `a.txt` is told too: no record of an undo has it.
    let [before] = report.moved_before.as_slice() else {
        panic!("not one item: {:?}", report.moved_before);
    };
    assert_eq!(before.from, v(f.src.join("a.txt")));
    assert_eq!(before.to, v(f.dst.join("a.txt")));
    assert!(tree(&f.src).is_empty());
    assert!(shutdown_with_grace(&engine, WAIT, WAIT));
}

/// An item that is in neither place is a failure, as in any move.
#[test]
fn an_item_that_is_gone_from_both_places_is_a_failure() {
    let f = fx();
    write_tree(&f.src, &[("a.txt", "a"), ("b.txt", "b")]);
    killed_before_the_delete(&f, &["a.txt", "b.txt"], "b.txt");
    std::fs::remove_file(f.dst.join("a.txt")).unwrap();
    let (engine, events, job, _) = next_start(&f, &two_disks());
    let report = go_on(&engine, &events, &job);
    assert_eq!(report.outcome, Outcome::CompletedWithErrors, "{report:?}");
    assert_eq!(report.failures.len(), 1, "{report:?}");
    assert!(shutdown_with_grace(&engine, WAIT, WAIT));
}

fn move_of(items: &[PathBuf], to: &Path, conflict: ConflictPolicy) -> JobSpec {
    spec(TransferMode::Move, items, to, options(conflict))
}

/// All the files below `root` by what is in them.
fn contents(root: &Path) -> Vec<String> {
    let files = tree(root).into_values().filter_map(|node| match node {
        Node::File(bytes) => Some(String::from_utf8_lossy(&bytes).into_owned()),
        _ => None,
    });
    let mut files: Vec<_> = files.collect();
    files.sort();
    files
}

/// Says "overwrite, and all the others too" to the first question.
#[derive(Debug)]
struct OverwriteAll;

impl Resolver for OverwriteAll {
    fn conflict(&self, _job: JobId, _conflict: &Conflict) -> ConflictAnswer {
        ConflictAnswer {
            action: ConflictAction::Overwrite,
            apply_to_all: true,
        }
    }

    fn error(&self, job: JobId, failure: &ItemFailure) -> ErrorAnswer {
        NonInteractive.error(job, failure)
    }

    fn preflight(&self, job: JobId, issues: &[Issue]) -> PreflightAnswer {
        NonInteractive.preflight(job, issues)
    }
}

/// `a/NAME` and `b/NAME` go to one folder, and the move is cut off between them: what the first run
/// has moved is not replaced by the next, whether the job or an answer says to overwrite.
#[test]
fn what_an_earlier_run_moved_is_not_replaced() {
    for (conflict, inside) in [
        (ConflictPolicy::Overwrite, ""),
        (ConflictPolicy::Overwrite, "folder/"),
        (ConflictPolicy::Ask, ""),
        (ConflictPolicy::Ask, "folder/"),
    ] {
        for other_disk in [true, false] {
            let f = fx();
            for (folder, content) in [("a", "the first"), ("b", "the second")] {
                let into = f.src.join(folder).join(inside);
                std::fs::create_dir_all(&into).unwrap();
                std::fs::write(into.join("report.txt"), content).unwrap();
            }
            write_tree(&f.src, &[("big.txt", "big"), ("notes.txt", "new notes")]);
            write_tree(&f.dst, &[("notes.txt", "old notes")]);
            let name = if inside.is_empty() {
                "report.txt"
            } else {
                "folder"
            };
            let items = ["a", "", "", "b"]
                .iter()
                .zip([name, "big.txt", "notes.txt", name])
                .map(|(folder, name)| f.src.join(folder).join(name))
                .collect::<Vec<_>>();
            let path = v(&items[1]);
            let faults = if other_disk {
                vec![Fault::CrossDevice, Fault::CrashAt { path }]
            } else {
                vec![Fault::CrashAtRename { path }]
            };
            killed(
                &f,
                &FaultyProvider::local(faults),
                move_of(&items, &f.dst, conflict),
                0,
            );
            assert!(
                !items[0]
                    .join(if inside.is_empty() { "" } else { "report.txt" })
                    .exists()
            );
            let disk = if other_disk { two_disks() } else { sound() };
            let mut config =
                EngineConfig::new(disk.vfs(), Arc::new(OverwriteAll)).with_journal(state(&f));
            config.checkpoints = EACH_MIB;
            let (engine, events) = JobEngine::start(config);
            let recovered = wait_for(&events, WAIT, |event| {
                matches!(event, JobEvent::Recovered { .. })
            });
            let JobEvent::Recovered { jobs, .. } = recovered else {
                unreachable!()
            };
            let report = go_on(&engine, &events, &jobs[0]);
            assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
            assert_eq!(
                contents(&f.dst),
                ["big", "new notes", "the first", "the second"],
                "{conflict:?} {inside} {other_disk}"
            );
            assert_eq!(contents(&f.src), Vec::<String>::new());
            assert!(shutdown_with_grace(&engine, WAIT, WAIT));
        }
    }
}

/// A file that was at the target before the job, with the size and the time of the source, is not what
/// the job copied.
#[test]
fn an_old_file_that_only_looks_copied_is_copied_over() {
    for verify in [Verify::No, Verify::Xxh3] {
        let f = fx();
        write_tree(&f.src, &[("1.txt", "first"), ("vault", "new content")]);
        write_tree(&f.dst, &[("vault", "old content")]);
        set_mtime(&f.src.join("vault"), 5_000);
        set_mtime(&f.dst.join("vault"), 5_000);
        // Long before, for the clock that files get their times from.
        std::thread::sleep(Duration::from_millis(100));
        let options = TransferOptions {
            verify,
            ..options(ConflictPolicy::Overwrite)
        };
        let items = ["1.txt", "vault"].map(|name| f.src.join(name));
        let job = spec(TransferMode::Copy, &items, &f.dst, options);
        killed(&f, &crash(0, 0), job, 0);
        let (engine, events, job, _) = next_start(&f, &sound());
        let report = go_on(&engine, &events, &job);
        assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
        assert_eq!(contents(&f.dst), ["first", "new content"], "{verify:?}");
        assert!(shutdown_with_grace(&engine, WAIT, WAIT));
        assert_nothing_left(&f);
    }
}

/// Between the runs the user worked on a file the first had copied.
#[test]
fn a_copy_that_was_edited_is_not_overwritten() {
    let f = fx();
    write_tree(&f.src, &[("letter.txt", "draft"), ("z.txt", "z")]);
    let items = ["letter.txt", "z.txt"].map(|name| f.src.join(name));
    let options = options(ConflictPolicy::Overwrite);
    let job = spec(TransferMode::Copy, &items, &f.dst, options);
    killed(&f, &crash(1, 0), job, 0);
    std::fs::write(f.dst.join("letter.txt"), "a day of work on it").unwrap();
    let (engine, events, job, _) = next_start(&f, &sound());
    let report = go_on(&engine, &events, &job);
    // It asks, and nobody is there to answer.
    assert_eq!(
        (report.skipped, &*report.failures),
        (1, &[][..]),
        "{report:?}"
    );
    assert_eq!(contents(&f.dst), ["a day of work on it", "z"]);
    assert!(shutdown_with_grace(&engine, WAIT, WAIT));
    assert_nothing_left(&f);
}

/// The items are moved into the folder they are in, by another path to it: a share that is mounted
/// twice. That is refused, and just as well when the job goes on, where each item has something at its
/// target that looks like its copy.
#[cfg(unix)]
#[test]
fn a_move_into_its_own_folder_deletes_nothing_when_it_goes_on() {
    for (conflict, identities) in [
        (ConflictPolicy::Overwrite, true),
        (ConflictPolicy::Ask, true),
        (ConflictPolicy::AutoRename, false),
    ] {
        let f = fx();
        write_tree(
            &f.root,
            &[
                ("share/", ""),
                ("share/only.txt", "the only copy"),
                ("share/album/", ""),
                ("share/album/1.jpg", "the only photo"),
                ("src/first.txt", "first"),
            ],
        );
        let (share, twice) = (f.root.join("share"), f.root.join("twice"));
        std::os::unix::fs::symlink(&share, &twice).unwrap();
        let faults = || {
            let as_two = if identities {
                Fault::OtherVolume { under: v(&twice) }
            } else {
                Fault::NoIdentity
            };
            vec![Fault::CrossDevice, as_two]
        };
        let items = [
            f.src.join("first.txt"),
            share.join("only.txt"),
            share.join("album"),
        ];
        let mut first = faults();
        first.push(Fault::Crash { file: 0, after: 0 });
        let first = FaultyProvider::local(first);
        killed(&f, &first, move_of(&items, &twice, conflict), 0);
        let (engine, events, job, _) = next_start(&f, &FaultyProvider::local(faults()));
        go_on(&engine, &events, &job);
        let left = contents(&share);
        for only in ["the only copy", "the only photo"] {
            assert!(left.iter().any(|content| content == only), "{left:?}");
        }
        assert!(shutdown_with_grace(&engine, WAIT, WAIT));
    }
}

/// The drive `f.dst`, which is pulled out while the app is not running.
fn on_a_drive(f: &Fx, crash: Option<Fault>) -> Arc<FaultyProvider> {
    let drive = Fault::Drive {
        under: v(&f.dst),
        after: None,
    };
    FaultyProvider::local([drive].into_iter().chain(crash).collect())
}

/// The user lets a job go on before its drive is plugged in: it waits for it, and then goes on where it
/// was. What the first run left there is removed then.
#[test]
fn a_job_that_goes_on_waits_for_the_drive_it_was_on() {
    let f = fx();
    write_tree(&f.src, &[("a.txt", "a")]);
    let items = [f.src.join("a.txt"), large(&f, "z.bin")];
    // Cut off in the small file, and then in the large one.
    let first = on_a_drive(&f, Some(Fault::Crash { file: 0, after: 0 }));
    killed(&f, &first, copy(&items, &f.dst), 0);
    let left = temp_files(&f.dst);
    assert_eq!(left.len(), 1);
    let second = on_a_drive(
        &f,
        Some(Fault::Crash {
            file: 1,
            after: 3 * MIB + 10,
        }),
    );
    second.unplug();
    let (engine, events, job, removed) = next_start(&f, &second);
    assert_eq!((removed, &*job.unswept), (0, &[v(&f.dst)][..]));
    let away = |event: &JobEvent| matches!(event, JobEvent::State { state, .. } if *state == JobState::Away);
    engine.resubmit_recovered(job.id).expect("resubmitted");
    wait_for(&events, WAIT, away);
    assert_eq!(temp_files(&f.dst), left);
    second.plug_in();
    assert!(second.wait_crashed(WAIT));
    noted(&f, 3);
    let own = temp_files(&f.dst);
    assert!(own.len() == 1 && own != left, "{own:?}");

    let third = on_a_drive(&f, None);
    third.unplug();
    let (engine, events, job, _) = next_start(&f, &third);
    let again = engine.resubmit_recovered(job.id).expect("resubmitted");
    wait_for(&events, WAIT, away);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(temp_files(&f.dst), own);
    third.plug_in();
    let report = wait_finished(&events, again, WAIT);
    assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
    assert_eq!(report.warnings, []);
    assert_eq!((third.resumed(), third.opened_writes()), (vec![3 * MIB], 1));
    assert_eq!(tree(&f.dst), tree(&f.src));
    assert!(shutdown_with_grace(&engine, WAIT, WAIT));
    assert_nothing_left(&f);
}

/// Cancelled while it waits for the drive of the run before, it has done nothing.
#[test]
fn a_job_that_waits_for_the_drive_it_was_on_can_be_cancelled() {
    let f = fx();
    let crash = Fault::Crash {
        file: 0,
        after: 2 * MIB + 10,
    };
    let job = copy(&[large(&f, "a.bin")], &f.dst);
    killed(&f, &on_a_drive(&f, Some(crash)), job, 2);
    let disk = on_a_drive(&f, None);
    disk.unplug();
    let (engine, events, job, _) = next_start(&f, &disk);
    let again = engine.resubmit_recovered(job.id).expect("resubmitted");
    wait_for(
        &events,
        WAIT,
        |event| matches!(event, JobEvent::State { state, .. } if *state == JobState::Away),
    );
    assert!(engine.cancel(again));
    let report = wait_finished(&events, again, WAIT);
    assert_eq!(
        (report.outcome, disk.opened_writes()),
        (Outcome::Cancelled, 0)
    );
    assert!(shutdown_with_grace(&engine, WAIT, WAIT));
}

/// The journal has the new job before it ends the old one: killed in between, the app offers both, and
/// not neither.
#[test]
fn a_job_that_goes_on_is_noted_before_the_old_one_ends() {
    let f = fx();
    let job = copy(&[large(&f, "a.bin")], &f.dst);
    killed(&f, &crash(0, MIB + 10), job, 1);
    let disk = FaultyProvider::local(vec![Fault::Hold { file: 0 }]);
    let (engine, _events, job, _) = next_start(&f, &disk);
    engine.resubmit_recovered(job.id).expect("resubmitted");
    assert!(disk.wait_held(WAIT));
    let journal = std::fs::read_to_string(state(&f).join("jobs.journal")).unwrap();
    let at = |what: &str| {
        journal
            .rfind(what)
            .unwrap_or_else(|| panic!("{what}: {journal}"))
    };
    assert!(at("{\"Submitted\":") < at("{\"Finished\":"), "{journal}");
    disk.release();
    assert!(shutdown_with_grace(&engine, WAIT, WAIT));
}

/// Of two temporary files of one source, the later one is gone on with, and none is left.
#[test]
fn the_last_partial_file_is_gone_on_with() {
    let f = fx();
    let path = large(&f, "a.bin");
    let source = v(&path);
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
    let partial = |number: u64, mib: u64| {
        let end = mib * MIB;
        let temp = f.dst.join(temp_name(JobId::generate(), number));
        let bytes = &pattern(LARGE)[..usize::try_from(end).unwrap()];
        std::fs::write(&temp, bytes).unwrap();
        Partial {
            source: source.clone(),
            size: LARGE,
            modified,
            temp: v(temp),
            end,
            xxh3: xxhash_rust::xxh3::xxh3_64(bytes),
        }
    };
    let JobSpec::Transfer(mut job) = copy(std::slice::from_ref(&path), &f.dst) else {
        unreachable!()
    };
    job.resumes = Some(Box::new(Resumes {
        since: std::time::SystemTime::now(),
        named: Vec::new(),
        partials: vec![partial(0, 1), partial(1, 3)],
        places: Vec::new(),
        unswept: Vec::new(),
    }));
    let disk = sound();
    let report = run_on(&JobSpec::Transfer(job), &disk.vfs(), &NonInteractive);
    assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
    assert_eq!(disk.resumed(), [3 * MIB]);
    assert_eq!(tree(&f.dst), tree(&f.src));
}
