//! Long jobs that share no disk run at the same time, those that share one in order (XFER-02).

mod common;

use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use common::*;
use rf_jobs::testkit::{Fault, FaultyProvider, wait_finished, wait_for};
use rf_jobs::{
    Conflict, ConflictAction, ConflictAnswer, ConflictPolicy, DeleteMethod, DeleteSpec,
    EngineConfig, ErrorAnswer, ErrorPolicy, Issue, ItemFailure, JobEngine, JobEvent, JobId,
    JobSpec, JobState, NonInteractive, Outcome, PreflightAnswer, Resolver, Scheduling,
    TransferMode, TransferOptions,
};

const WAIT: Duration = Duration::from_secs(20);
/// How long a job that must not start is given to start all the same.
const MOMENT: Duration = Duration::from_millis(150);

/// The folder `name` of `f`, which is the disk `name`.
fn disk(f: &Fx, name: &'static str) -> (PathBuf, Fault) {
    let folder = f.root.join(name);
    std::fs::create_dir(&folder).unwrap();
    let under = v(&folder);
    (folder, Fault::Disk { under, id: name })
}

/// A copy of a new small file `name` from the folder `from` into the folder `to`.
fn small(from: &Path, name: &str, to: &Path) -> JobSpec {
    let file = from.join(name);
    std::fs::write(&file, name).unwrap();
    copy(&[file], to)
}

fn delete(path: PathBuf) -> JobSpec {
    JobSpec::Delete(DeleteSpec {
        paths: vec![v(path)],
        method: DeleteMethod::Permanent,
        errors: ErrorPolicy::Continue,
        retried: false,
    })
}

fn start(provider: &Arc<FaultyProvider>) -> (JobEngine, Receiver<JobEvent>) {
    JobEngine::start(EngineConfig::new(provider.vfs(), Arc::new(NonInteractive)))
}

/// The jobs that run, and the ones in the queue.
fn jobs(engine: &JobEngine) -> (Vec<JobId>, Vec<JobId>) {
    let jobs = engine.jobs();
    let (queued, running): (Vec<_>, Vec<_>) =
        jobs.iter().partition(|job| job.state == JobState::Queued);
    let ids = |jobs: Vec<&rf_jobs::JobSnapshot>| jobs.iter().map(|job| job.id).collect();
    (ids(running), ids(queued))
}

fn finished(events: &Receiver<JobEvent>) -> JobId {
    match wait_for(events, WAIT, |event| {
        matches!(event, JobEvent::Finished { .. })
    }) {
        JobEvent::Finished { id, report } => {
            assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
            id
        }
        _ => unreachable!(),
    }
}

#[test]
fn jobs_on_other_disks_go_past_and_the_others_keep_their_order() {
    let f = fx();
    let ((a, on_a), (b, on_b), (c, on_c)) = (disk(&f, "a"), disk(&f, "b"), disk(&f, "c"));
    let into = |folder: &Path| {
        let into = folder.join("into");
        std::fs::create_dir(&into).unwrap();
        into
    };
    let (a2, b2, c2) = (into(&a), into(&b), into(&c));
    let provider = FaultyProvider::local(vec![Fault::Hold { file: 0 }, on_a, on_b, on_c]);
    let (engine, events) = start(&provider);
    let first = engine.submit(small(&a, "1", &a2));
    assert!(provider.wait_held(WAIT));
    // It waits for the first.
    let second = engine.submit(small(&a, "2", &b2));
    // Nothing that runs is on its disk, but one before it is.
    let third = engine.submit(small(&b, "3", &b2));
    let other = engine.submit(small(&c, "4", &c2));
    assert_eq!(finished(&events), other);
    std::thread::sleep(MOMENT);
    assert_eq!(jobs(&engine), (vec![first], vec![second, third]));
    provider.release();
    assert_eq!([(); 3].map(|()| finished(&events)), [first, second, third]);
    assert!(engine.shutdown(WAIT));
}

#[test]
fn a_paused_or_cancelled_job_is_in_nobodys_way() {
    let f = fx();
    let ((a, on_a), (b, on_b)) = (disk(&f, "a"), disk(&f, "b"));
    let (a2, b2) = (a.join("into"), b.join("into"));
    std::fs::create_dir(&a2).unwrap();
    std::fs::create_dir(&b2).unwrap();
    let provider = FaultyProvider::local(vec![Fault::Hold { file: 0 }, on_a, on_b]);
    let (engine, events) = start(&provider);
    let first = engine.submit(small(&a, "1", &a2));
    assert!(provider.wait_held(WAIT));
    let paused = engine.submit(small(&a, "2", &b2));
    let behind = engine.submit(small(&b, "3", &b2));
    assert!(engine.pause(paused));
    assert_eq!(finished(&events), behind);
    assert!(engine.resume(paused));
    let behind = engine.submit(small(&b, "4", &b2));
    assert!(engine.cancel(paused));
    let cancelled = wait_finished(&events, paused, WAIT);
    assert_eq!(cancelled.outcome, Outcome::Cancelled);
    assert_eq!(finished(&events), behind);
    let last = engine.submit(small(&a, "5", &b2));
    let moved = engine.submit(small(&b, "6", &b2));
    assert!(engine.move_to(moved, 0));
    assert_eq!(finished(&events), moved);
    provider.release();
    assert_eq!([finished(&events), finished(&events)], [first, last]);
    assert!(engine.shutdown(WAIT));
}

#[test]
fn a_disk_that_does_not_answer_holds_nobody_for_long() {
    let f = fx();
    let (a, on_a) = disk(&f, "a");
    let (mute, _) = disk(&f, "mute");
    let provider = FaultyProvider::local(vec![Fault::DiskIsMute { under: v(&mute) }, on_a]);
    let (engine, events) = start(&provider);
    // It has nothing before it, and starts at once.
    let first = engine.submit(small(&mute, "1", &f.dst));
    // What is behind it waits for it and no longer.
    let second = engine.submit(small(&a, "2", &f.dst));
    assert_eq!([finished(&events), finished(&events)], [first, second]);
    assert!(engine.shutdown(WAIT));
    provider.disks_answer();
}

#[test]
fn a_job_that_waits_for_its_drive_is_in_the_way_of_its_items_only() {
    let f = fx();
    let ((from, on_from), (drive, on_drive)) = (disk(&f, "from"), disk(&f, "drive"));
    let gone = Fault::Drive {
        under: v(&drive),
        after: Some(0),
    };
    let provider = FaultyProvider::local(vec![gone, on_from, on_drive]);
    let (engine, events) = start(&provider);
    let waits = engine.submit(small(&from, "1", &drive));
    wait_until_away(&events);
    // It is on a disk of the job that waits, which does not use it meanwhile.
    let other = engine.submit(small(&from, "2", &from.join("..").join("dst")));
    assert_eq!(finished(&events), other);
    let deleted = engine.submit(delete(from.join("1")));
    std::thread::sleep(MOMENT);
    assert_eq!(jobs(&engine), (vec![waits], vec![deleted]));
    provider.plug_in();
    assert_eq!([finished(&events), finished(&events)], [waits, deleted]);
    assert_eq!(std::fs::read_to_string(drive.join("1")).unwrap(), "1");
    assert!(engine.shutdown(WAIT));
}

fn wait_until_away(events: &Receiver<JobEvent>) {
    let away = |event: &JobEvent| matches!(event, JobEvent::State { state, .. } if *state == JobState::Away);
    wait_for(events, WAIT, away);
}

/// The drive is not there for the next job either, which would fail at once.
#[test]
fn the_next_job_for_a_drive_that_is_away_waits_too() {
    for scheduling in [Scheduling::Auto, Scheduling::Together] {
        let f = fx();
        let (drive, on_drive) = disk(&f, "drive");
        let gone = Fault::Drive {
            under: v(&drive),
            after: Some(0),
        };
        let provider = FaultyProvider::local(vec![gone, on_drive]);
        let (engine, events) = start(&provider);
        engine.set_scheduling(scheduling);
        let first = engine.submit(small(&f.src, "1", &drive));
        wait_until_away(&events);
        let second = engine.submit(small(&f.src, "2", &drive));
        // One that only reads from it.
        std::fs::write(drive.join("3"), "3").unwrap();
        let third = engine.submit(copy(&[drive.join("3")], &f.dst));
        std::thread::sleep(MOMENT);
        assert_eq!(jobs(&engine), (vec![first], vec![second, third]));
        provider.plug_in();
        let mut ended = [(); 3].map(|()| finished(&events));
        ended.sort();
        let mut all = [first, second, third];
        all.sort();
        assert_eq!(ended, all);
        assert_eq!(std::fs::read_to_string(drive.join("2")).unwrap(), "2");
        assert!(engine.shutdown(WAIT));
    }
}

/// As many jobs as run at once wait for drives, and nothing else waits with them: another copy, and
/// the undo of one.
#[test]
fn jobs_that_wait_for_their_drives_keep_no_other_from_running() {
    let f = fx();
    let names = ["w", "x", "y", "z"];
    let mut faults = Vec::new();
    for name in names {
        let (drive, on_drive) = disk(&f, name);
        std::fs::write(drive.join("a"), "old").unwrap();
        let under = v(&drive);
        let after = Some(0);
        faults.extend([on_drive, Fault::Drive { under, after }]);
    }
    let (other, on_other) = disk(&f, "other");
    std::fs::create_dir(other.join("into")).unwrap();
    faults.extend([on_other, Fault::TrashDeletesForGood]);
    let provider = FaultyProvider::local(faults);
    let gate = Arc::new(Gate::default());
    let config = EngineConfig::new(provider.vfs(), Arc::clone(&gate) as _);
    let (engine, events) = JobEngine::start(config);
    let undone = engine.submit(small(&other, "1", &other.join("into")));
    assert_eq!(finished(&events), undone);
    engine.set_scheduling(Scheduling::Together);
    std::fs::write(f.src.join("a"), "new").unwrap();
    // They all run and ask before the first of them writes, which pulls all the drives out.
    let waiting = names.map(|name| engine.submit(copy(&[f.src.join("a")], &f.root.join(name))));
    gate.wait_for(names.len());
    gate.open();
    let begun = Instant::now();
    while engine.jobs().iter().any(|job| job.state != JobState::Away) {
        assert!(begun.elapsed() < WAIT, "{:?}", engine.jobs());
        std::thread::sleep(Duration::from_millis(5));
    }
    engine.set_scheduling(Scheduling::Auto);
    let undo = engine.undo().expect("something to undo");
    assert_eq!(finished(&events), undo);
    assert!(!other.join("into/1").exists());
    let more = engine.submit(small(&other, "2", &other.join("into")));
    assert_eq!(finished(&events), more);
    assert_eq!(engine.jobs().len(), names.len());
    provider.plug_in();
    for _ in waiting {
        finished(&events);
    }
    for name in names {
        assert_eq!(std::fs::read_dir(f.root.join(name)).unwrap().count(), 2);
    }
    assert!(engine.shutdown(WAIT));
}

/// A folder has two paths, and what is copied by one is not deleted by the other before.
#[cfg(unix)]
#[test]
fn an_item_is_the_same_by_every_path_to_it() {
    let f = fx();
    let real = f.root.join("real");
    std::fs::create_dir(&real).unwrap();
    let link = f.root.join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    for (waits_for_drive, scheduling) in [
        (false, Scheduling::Together),
        (true, Scheduling::Together),
        (true, Scheduling::Auto),
    ] {
        let fault = if waits_for_drive {
            Fault::Drive {
                under: v(&f.dst),
                after: Some(0),
            }
        } else {
            Fault::Hold { file: 0 }
        };
        let provider = FaultyProvider::local(vec![fault]);
        let (engine, events) = start(&provider);
        engine.set_scheduling(scheduling);
        let copied = engine.submit(small(&link, "1", &f.dst));
        if waits_for_drive {
            wait_until_away(&events);
        } else {
            assert!(provider.wait_held(WAIT));
        }
        let deleted = engine.submit(delete(real.join("1")));
        std::thread::sleep(MOMENT);
        assert_eq!(jobs(&engine), (vec![copied], vec![deleted]));
        provider.plug_in();
        provider.release();
        assert_eq!([finished(&events), finished(&events)], [copied, deleted]);
        assert_eq!(std::fs::read_to_string(f.dst.join("1")).unwrap(), "1");
        std::fs::remove_file(f.dst.join("1")).unwrap();
        assert!(engine.shutdown(WAIT));
    }
}

#[test]
fn a_job_of_unknown_disks_runs_alone() {
    let f = fx();
    let ((a, on_a), (b, on_b)) = (disk(&f, "a"), disk(&f, "b"));
    let (unknown, _) = disk(&f, "unknown");
    let provider = FaultyProvider::local(vec![
        Fault::Hold { file: 0 },
        Fault::DiskIsMute { under: v(&unknown) },
        on_a,
        on_b,
    ]);
    provider.disks_answer();
    let (engine, events) = start(&provider);
    let first = engine.submit(small(&unknown, "1", &a));
    assert!(provider.wait_held(WAIT));
    let second = engine.submit(small(&b, "2", &b.join("..").join("dst")));
    std::thread::sleep(MOMENT);
    assert_eq!(jobs(&engine), (vec![first], vec![second]));
    // Told to, it does not wait.
    engine.set_scheduling(Scheduling::Together);
    assert_eq!(finished(&events), second);
    provider.release();
    assert_eq!(finished(&events), first);
    assert!(engine.shutdown(WAIT));
}

/// Answers each conflict with a numbered name, but only once it is opened.
#[derive(Debug, Default)]
struct Gate {
    /// How many wait, and whether it is open.
    state: Mutex<(usize, bool)>,
    changed: Condvar,
}

impl Gate {
    fn open(&self) {
        self.state.lock().unwrap().1 = true;
        self.changed.notify_all();
    }

    fn wait_for(&self, waiting: usize) {
        let begun = Instant::now();
        while self.state.lock().unwrap().0 < waiting {
            assert!(begun.elapsed() < WAIT, "fewer than {waiting} wait");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Resolver for Gate {
    fn conflict(&self, _job: JobId, _conflict: &Conflict) -> ConflictAnswer {
        let mut state = self.state.lock().unwrap();
        state.0 += 1;
        while !state.1 {
            state = self.changed.wait(state).unwrap();
        }
        ConflictAnswer {
            action: ConflictAction::Rename,
            apply_to_all: false,
        }
    }

    fn error(&self, job: JobId, failure: &ItemFailure) -> ErrorAnswer {
        NonInteractive.error(job, failure)
    }

    fn preflight(&self, job: JobId, issues: &[Issue]) -> PreflightAnswer {
        NonInteractive.preflight(job, issues)
    }
}

/// Six copies into one folder, each of which asks a question, with `scheduling`: how many of them run
/// at the same time.
fn at_once(scheduling: Scheduling, runs: usize) {
    let f = fx();
    let gate = Arc::new(Gate::default());
    let config = EngineConfig::new(rf_vfs::Vfs::with_local(), Arc::clone(&gate) as _);
    let (engine, events) = JobEngine::start(config);
    engine.set_scheduling(scheduling);
    let options = TransferOptions {
        conflict: ConflictPolicy::Ask,
        ..TransferOptions::default()
    };
    for i in 0..6 {
        let name = format!("{i}.txt");
        std::fs::write(f.src.join(&name), "new").unwrap();
        std::fs::write(f.dst.join(&name), "old").unwrap();
        let sources = [f.src.join(&name)];
        engine.submit(spec(TransferMode::Copy, &sources, &f.dst, options));
    }
    gate.wait_for(runs);
    std::thread::sleep(MOMENT);
    let (running, queued) = jobs(&engine);
    assert_eq!(
        (running.len(), queued.len()),
        (runs, 6 - runs),
        "{scheduling:?}"
    );
    gate.open();
    for _ in 0..6 {
        finished(&events);
    }
    assert_eq!(std::fs::read_dir(&f.dst).unwrap().count(), 12);
    assert!(engine.shutdown(WAIT));
}

#[test]
fn together_runs_four_at_once() {
    at_once(Scheduling::Together, 4);
}

#[test]
fn one_disk_and_in_order_run_one_at_a_time() {
    at_once(Scheduling::Auto, 1);
    at_once(Scheduling::InOrder, 1);
}

#[test]
fn what_is_copied_is_not_deleted_before() {
    let f = fx();
    let provider = FaultyProvider::local(vec![Fault::Hold { file: 0 }]);
    let (engine, events) = start(&provider);
    engine.set_scheduling(Scheduling::Together);
    let copied = engine.submit(small(&f.src, "1", &f.dst));
    assert!(provider.wait_held(WAIT));
    let deleted = engine.submit(delete(f.src.join("1")));
    let of_the_copy = engine.submit(delete(f.dst.join("1")));
    std::fs::write(f.src.join("2"), "2").unwrap();
    let other = engine.submit(delete(f.src.join("2")));
    assert_eq!(finished(&events), other);
    std::thread::sleep(MOMENT);
    assert_eq!(jobs(&engine), (vec![copied], vec![deleted, of_the_copy]));
    provider.release();
    assert_eq!(finished(&events), copied);
    let both = [finished(&events), finished(&events)];
    assert!(both.contains(&deleted) && both.contains(&of_the_copy));
    assert_eq!(std::fs::read_dir(&f.dst).unwrap().count(), 0);
    assert!(engine.shutdown(WAIT));
}
