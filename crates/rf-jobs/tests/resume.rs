//! A transfer that was cut off goes on: it passes over what is done and continues the large file it
//! was in the middle of (XFER-10).

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use common::*;
use rf_jobs::testkit::{
    Fault, FaultyProvider, shutdown_with_grace, temp_files, tree, wait_finished, wait_for,
    write_tree,
};
use rf_jobs::{
    Checkpoints, ConflictPolicy, EngineConfig, IncompleteJob, JobEngine, JobEvent, JobId,
    JobReport, JobSpec, JobState, NonInteractive, Outcome, TransferMode, TransferOptions, Verify,
};

const WAIT: Duration = Duration::from_secs(20);
const MIB: u64 = 1 << 20;
/// A large file here, whose copy is noted after each MiB.
const LARGE: u64 = 4 * MIB + 123;
const EACH_MIB: Checkpoints = Checkpoints {
    from: 2 * MIB,
    bytes: MIB,
    time: Duration::ZERO,
};

/// An engine over `disk`, with its journal in the folder `state` of `f`.
fn start(f: &Fx, disk: &Arc<FaultyProvider>) -> (JobEngine, Receiver<JobEvent>) {
    let mut config = EngineConfig::new(disk.vfs(), Arc::new(NonInteractive)).with_journal(state(f));
    config.checkpoints = EACH_MIB;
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
