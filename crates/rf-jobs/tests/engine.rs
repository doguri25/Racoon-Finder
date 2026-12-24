#![allow(
    clippy::many_single_char_names,
    reason = "short fixture names in tests"
)]

mod common;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use common::*;
use rf_jobs::testkit::{
    Fault, FaultyProvider, ScriptedResolver, shutdown_with_grace, temp_files, tree, wait_finished,
    wait_for,
};
use rf_jobs::{
    ConflictPolicy, CreateKind, DefaultLanes, DeleteMethod, DeleteSpec, EngineConfig, ErrorAction,
    ErrorAnswer, ErrorPolicy, IncompleteJob, JobEngine, JobEvent, JobId, JobSnapshot, JobSpec,
    JobState, LaneId, LanePolicy, MovedItem, NonInteractive, Outcome, Stage, TransferItem,
    TransferMode, TransferOptions, TransferSpec, UndoRecord, retry_spec,
};
use rf_vfs::Vfs;

const WAIT: Duration = Duration::from_secs(20);

fn engine(vfs: Vfs) -> (JobEngine, Receiver<JobEvent>) {
    JobEngine::start(EngineConfig::new(vfs, Arc::new(NonInteractive)))
}

fn one_file(f: &Fx, name: &str, len: u64) -> JobSpec {
    let p = f.src.join(name);
    std::fs::write(&p, pattern(len)).unwrap();
    copy(&[p], &f.dst)
}

fn finished_id(rx: &Receiver<JobEvent>) -> JobId {
    match wait_for(rx, WAIT, |e| matches!(e, JobEvent::Finished { .. })) {
        JobEvent::Finished { id, .. } => id,
        _ => unreachable!(),
    }
}

#[test]
fn a_submitted_job_runs_and_reports() {
    let f = fx();
    let (e, rx) = engine(Vfs::with_local());
    let id = e.submit(one_file(&f, "a.bin", 1 << 20));
    assert_eq!(wait_finished(&rx, id, WAIT).outcome, Outcome::Completed);
    assert_eq!(
        std::fs::read(f.dst.join("a.bin")).unwrap(),
        pattern(1 << 20)
    );
    assert_eq!(e.jobs(), Vec::<JobSnapshot>::new());
    assert!(e.shutdown(WAIT));
}

#[test]
fn main_lane_runs_jobs_one_at_a_time_in_order() {
    let f = fx();
    let (e, rx) = engine(Vfs::with_local());
    let ids: Vec<_> = (0..3)
        .map(|i| e.submit(one_file(&f, &format!("{i}.bin"), 1 << 20)))
        .collect();
    let (mut finished, mut running, mut max_running) = (Vec::new(), 0, 0);
    while finished.len() < 3 {
        match wait_for(&rx, WAIT, |_| true) {
            JobEvent::State {
                state: JobState::Planning,
                ..
            } => {
                running += 1;
                max_running = max_running.max(running);
            }
            JobEvent::Finished { id, .. } => {
                running -= 1;
                finished.push(id);
            }
            _ => {}
        }
    }
    assert_eq!((finished, max_running), (ids, 1));
    assert!(e.shutdown(WAIT));
}

#[test]
fn reordering_changes_what_runs_next() {
    let f = fx();
    let p = FaultyProvider::local(vec![Fault::Hold { file: 0 }]);
    let (e, rx) = engine(p.vfs());
    let a = e.submit(one_file(&f, "a", 10));
    assert!(p.wait_held(WAIT));
    let b = e.submit(one_file(&f, "b", 10));
    let c = e.submit(one_file(&f, "c", 10));
    assert!(e.move_to(c, 0));
    assert!(!e.move_to(a, 0), "a running job cannot move");
    assert_eq!(e.jobs().iter().map(|j| j.id).collect::<Vec<_>>(), [a, c, b]);
    p.release();
    assert_eq!(
        [finished_id(&rx), finished_id(&rx), finished_id(&rx)],
        [a, c, b]
    );
    assert!(e.shutdown(WAIT));
}

#[test]
fn a_paused_queued_job_waits_until_resumed() {
    let f = fx();
    let p = FaultyProvider::local(vec![Fault::Hold { file: 0 }]);
    let (e, rx) = engine(p.vfs());
    let a = e.submit(one_file(&f, "a", 10));
    assert!(p.wait_held(WAIT));
    let b = e.submit(one_file(&f, "b", 10));
    assert!(e.pause(b));
    p.release();
    wait_finished(&rx, a, WAIT);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        e.jobs().iter().map(|j| (j.id, j.state)).collect::<Vec<_>>(),
        [(b, JobState::Paused)]
    );
    assert!(!f.dst.join("b").exists());
    assert!(e.resume(b));
    assert_eq!(wait_finished(&rx, b, WAIT).outcome, Outcome::Completed);
    assert!(e.shutdown(WAIT));
}

#[test]
fn a_running_job_pauses_at_the_next_checkpoint() {
    let f = fx();
    let p = FaultyProvider::local(vec![Fault::Hold { file: 0 }]);
    let (e, rx) = engine(p.vfs());
    let a = e.submit(one_file(&f, "a.bin", 4 << 20));
    assert!(p.wait_held(WAIT));
    assert!(e.pause(a));
    p.release();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(e.jobs()[0].state, JobState::Paused);
    assert!(!f.dst.join("a.bin").exists());
    assert!(e.resume(a));
    assert_eq!(wait_finished(&rx, a, WAIT).outcome, Outcome::Completed);
    assert_eq!(
        std::fs::read(f.dst.join("a.bin")).unwrap(),
        pattern(4 << 20)
    );
    assert!(e.shutdown(WAIT));
}

#[test]
fn cancel_works_for_queued_and_running_jobs() {
    let f = fx();
    let p = FaultyProvider::local(vec![Fault::Hold { file: 0 }]);
    let (e, rx) = engine(p.vfs());
    let a = e.submit(one_file(&f, "a.bin", 4 << 20));
    assert!(p.wait_held(WAIT));
    let b = e.submit(one_file(&f, "b.bin", 10));
    assert!(e.cancel(b));
    assert_eq!(wait_finished(&rx, b, WAIT).outcome, Outcome::Cancelled);
    assert!(e.cancel(a));
    p.release();
    assert_eq!(wait_finished(&rx, a, WAIT).outcome, Outcome::Cancelled);
    assert_eq!(tree(&f.dst), BTreeMap::new());
    assert!(!e.cancel(a));
    assert!(e.shutdown(WAIT));
}

#[test]
fn renames_run_while_the_main_lane_is_busy() {
    let f = fx();
    let p = FaultyProvider::local(vec![Fault::Hold { file: 0 }]);
    let (e, rx) = engine(p.vfs());
    let a = e.submit(one_file(&f, "a.bin", 10));
    assert!(p.wait_held(WAIT));
    std::fs::write(f.src.join("r1"), "r").unwrap();
    let r = e.submit(JobSpec::Rename {
        from: v(f.src.join("r1")),
        to: v(f.src.join("r2")),
    });
    assert_eq!(wait_finished(&rx, r, WAIT).outcome, Outcome::Completed);
    assert!(f.src.join("r2").exists());
    p.release();
    wait_finished(&rx, a, WAIT);
    assert!(e.shutdown(WAIT));
}

#[test]
fn engine_calls_return_while_providers_block() {
    let f = fx();
    let p = FaultyProvider::local(vec![Fault::Hold { file: 0 }]);
    let (e, _rx) = engine(p.vfs());
    let a = e.submit(one_file(&f, "a.bin", 10));
    assert!(p.wait_held(WAIT));
    let spec_b = one_file(&f, "b.bin", 10);
    let started = Instant::now();
    let b = e.submit(spec_b);
    let _rx2 = e.subscribe();
    assert!(e.pause(b) && e.resume(b) && e.move_to(b, 0));
    let _ = e.jobs();
    assert!(e.pause(a) && e.cancel(b));
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "{:?}",
        started.elapsed()
    );
    p.release();
    assert!(e.resume(a));
    assert!(e.shutdown(WAIT));
}

#[test]
fn jobs_finish_with_no_window_listening() {
    let f = fx();
    let (e, rx) = engine(Vfs::with_local());
    drop(rx);
    e.submit(one_file(&f, "a.bin", 1 << 20));
    let deadline = Instant::now() + WAIT;
    while !f.dst.join("a.bin").exists() || !e.jobs().is_empty() {
        assert!(Instant::now() < deadline, "the job never finished");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(e.shutdown(WAIT));
}

#[test]
fn progress_events_carry_totals() {
    let f = fx();
    let (e, rx) = engine(Vfs::with_local());
    let id = e.submit(one_file(&f, "a.bin", 8 << 20));
    let mut last = None;
    loop {
        match wait_for(&rx, WAIT, |_| true) {
            JobEvent::Progress { id: pid, progress } if pid == id => last = Some(progress),
            JobEvent::Finished { id: fid, .. } if fid == id => break,
            _ => {}
        }
    }
    let last = last.expect("progress");
    assert_eq!((last.done.bytes, last.total.bytes), (8 << 20, 8 << 20));
    assert!(e.shutdown(WAIT));
}

#[test]
fn shutdown_cancels_running_and_queued_jobs() {
    let f = fx();
    let p = FaultyProvider::local(vec![Fault::Hold { file: 0 }]);
    let (e, rx) = engine(p.vfs());
    let a = e.submit(one_file(&f, "a.bin", 4 << 20));
    assert!(p.wait_held(WAIT));
    let b = e.submit(one_file(&f, "b.bin", 10));
    let releaser = {
        let p = Arc::clone(&p);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            p.release();
        })
    };
    assert!(e.shutdown(WAIT));
    releaser.join().unwrap();
    let mut outcomes = BTreeMap::new();
    while let Ok(ev) = rx.try_recv() {
        if let JobEvent::Finished { id, report } = ev {
            outcomes.insert(id, report.outcome);
        }
    }
    assert_eq!(
        (outcomes.get(&a), outcomes.get(&b)),
        (Some(&Outcome::Cancelled), Some(&Outcome::Cancelled))
    );
    assert!(temp_files(&f.dst).is_empty() && !f.dst.join("a.bin").exists());
}

/// The first engine is abandoned on purpose: its worker never returns, like a killed process.
fn crash_mid_file(f: &Fx, journal: &Path) -> JobId {
    let p = FaultyProvider::local(vec![Fault::Crash {
        file: 0,
        after: 1 << 20,
    }]);
    let (e, _rx) = JobEngine::start(
        EngineConfig::new(p.vfs(), Arc::new(NonInteractive)).with_journal(journal),
    );
    let id = e.submit(one_file(f, "a.bin", 4 << 20));
    assert!(p.wait_crashed(WAIT));
    assert!(!f.dst.join("a.bin").exists());
    assert_eq!(temp_files(&f.dst).len(), 1);
    id
}

#[test]
fn a_crash_mid_file_is_recovered_on_the_next_start() {
    let f = fx();
    let journal = f.root.join("state");
    let id = crash_mid_file(&f, &journal);
    let (e, rx, jobs, removed) = restart(&journal, WAIT);
    assert_eq!(
        jobs.iter().map(|j| (j.id, j.started)).collect::<Vec<_>>(),
        [(id, true)]
    );
    assert_eq!(removed, 1);
    assert_eq!(temp_files(&f.dst), Vec::<String>::new());
    assert_eq!(
        std::fs::read(f.src.join("a.bin")).unwrap(),
        pattern(4 << 20)
    );
    assert_eq!(e.recovered().len(), 1);
    let again = e.resubmit_recovered(id).expect("resubmitted");
    assert_eq!(wait_finished(&rx, again, WAIT).outcome, Outcome::Completed);
    assert_eq!(
        std::fs::read(f.dst.join("a.bin")).unwrap(),
        pattern(4 << 20)
    );
    assert_eq!(e.recovered(), Vec::<IncompleteJob>::new());
    assert!(shutdown_with_grace(&e, WAIT, WAIT));
    let (e3, _, jobs3, _) = restart(&journal, WAIT);
    assert_eq!(jobs3, Vec::<IncompleteJob>::new());
    assert!(shutdown_with_grace(&e3, WAIT, WAIT));
}

#[test]
fn a_dismissed_recovery_is_forgotten() {
    let f = fx();
    let journal = f.root.join("state");
    let id = crash_mid_file(&f, &journal);
    let (e, _, _, _) = restart(&journal, WAIT);
    assert!(e.dismiss_recovered(id));
    assert!(!e.dismiss_recovered(id));
    assert!(shutdown_with_grace(&e, WAIT, WAIT));
    let (e2, _, jobs, _) = restart(&journal, WAIT);
    assert_eq!(jobs, Vec::<IncompleteJob>::new());
    assert!(shutdown_with_grace(&e2, WAIT, WAIT));
}

#[test]
fn a_panic_in_a_job_does_not_stop_the_lane() {
    let f = fx();
    std::fs::write(f.dst.join("a.bin"), "old").unwrap();
    let (e, rx) = JobEngine::start(EngineConfig::new(
        Vfs::with_local(),
        Arc::new(ScriptedResolver::new()),
    ));
    let first = e.submit(one_file(&f, "a.bin", 10));
    let rep = wait_finished(&rx, first, WAIT);
    assert_eq!(
        (rep.outcome, rep.failures[0].stage),
        (Outcome::Aborted, Stage::Internal)
    );
    let second = e.submit(one_file(&f, "b.bin", 10));
    assert_eq!(wait_finished(&rx, second, WAIT).outcome, Outcome::Completed);
    assert!(e.shutdown(WAIT));
}

#[test]
fn default_lanes_keep_quick_jobs_off_the_main_lane() {
    let f = fx();
    let composing = |count: usize, inside: bool| JobSpec::ComposeNames {
        items: vec![v(&f.dst); count],
        inside,
        given: Vec::new(),
    };
    assert_eq!(
        DefaultLanes.lane(&JobSpec::Rename {
            from: v(&f.src),
            to: v(&f.dst)
        }),
        LaneId::QUICK
    );
    assert_eq!(
        DefaultLanes.lane(&JobSpec::Create {
            parent: v(&f.src),
            name: "x".into(),
            kind: CreateKind::Dir
        }),
        LaneId::QUICK
    );
    assert_eq!(DefaultLanes.lane(&copy(&[], &f.dst)), LaneId::MAIN);
    // Joining the letters of names is quick, unless it has to look for them.
    for (inside, lane) in [(false, LaneId::QUICK), (true, LaneId::MAIN)] {
        assert_eq!(DefaultLanes.lane(&composing(1, inside)), lane);
    }
    // Or many are to be given or given back.
    for (count, lane) in [(100, LaneId::QUICK), (101, LaneId::MAIN)] {
        assert_eq!(DefaultLanes.lane(&composing(count, false)), lane);
        let item = MovedItem {
            from: v(&f.dst),
            to: v(&f.dst),
        };
        let undo = JobSpec::Undo(UndoRecord::RenamedMany {
            items: vec![item; count],
        });
        assert_eq!(DefaultLanes.lane(&undo), lane);
    }
    let del = JobSpec::Delete(DeleteSpec {
        paths: vec![],
        method: DeleteMethod::Trash,
        errors: ErrorPolicy::Continue,
        retried: false,
    });
    assert_eq!(DefaultLanes.lane(&del), LaneId::MAIN);
    let open = TransferSpec::copy_to_open(&v(f.src.join("a.txt")), &v(&f.dst)).unwrap();
    assert_eq!(DefaultLanes.lane(&JobSpec::Transfer(open)), LaneId::OPENING);
}

#[test]
fn a_copy_to_open_leaves_nothing_to_undo_or_to_recover() {
    let f = fx();
    std::fs::write(f.src.join("a.txt"), "a").unwrap();
    let journal = f.root.join("journal");
    let config = EngineConfig::new(Vfs::with_local(), Arc::new(ScriptedResolver::new()))
        .with_journal(&journal);
    let (e, rx) = JobEngine::start(config);
    let spec = TransferSpec::copy_to_open(&v(f.src.join("a.txt")), &v(&f.dst)).unwrap();
    let id = e.submit(JobSpec::Transfer(spec));
    let rep = wait_finished(&rx, id, WAIT);
    assert_eq!(rep.outcome, Outcome::Completed, "{:?}", rep.failures);
    assert_eq!(rep.outputs, [v(f.dst.join("a.txt"))]);
    assert_eq!((rep.undo.as_ref(), e.undo_history().len()), (None, 0));
    assert!(e.shutdown(WAIT));
    // The journal knows nothing of it.
    let written: Vec<String> = std::fs::read_dir(&journal)
        .into_iter()
        .flatten()
        .filter_map(|entry| std::fs::read_to_string(entry.unwrap().path()).ok())
        .collect();
    assert!(!written.concat().contains("a.txt"), "{written:?}");
}

#[derive(Debug)]
struct EachJobItsOwnLane(AtomicU32);

impl LanePolicy for EachJobItsOwnLane {
    fn lane(&self, _: &JobSpec) -> LaneId {
        LaneId(10 + self.0.fetch_add(1, Ordering::SeqCst))
    }
}

#[test]
fn a_lane_policy_can_run_jobs_in_parallel() {
    let f = fx();
    let p = FaultyProvider::local(vec![Fault::Hold { file: 0 }]);
    let mut config = EngineConfig::new(p.vfs(), Arc::new(NonInteractive));
    config.lanes = Arc::new(EachJobItsOwnLane(AtomicU32::new(0)));
    let (e, rx) = JobEngine::start(config);
    let a = e.submit(one_file(&f, "a", 10));
    assert!(p.wait_held(WAIT));
    let b = e.submit(one_file(&f, "b", 10));
    assert_eq!(wait_finished(&rx, b, WAIT).outcome, Outcome::Completed);
    p.release();
    wait_finished(&rx, a, WAIT);
    assert!(e.shutdown(WAIT));
}

// Final review B.

/// The states of the job `id` and its `Planned`, as they are announced until its end.
fn states_of(rx: &Receiver<JobEvent>, id: JobId) -> Vec<String> {
    let mut seen = Vec::new();
    loop {
        match wait_for(rx, WAIT, |_| true) {
            JobEvent::State { id: of, state } if of == id => seen.push(format!("{state:?}")),
            JobEvent::Planned { id: of, totals, .. } if of == id => {
                seen.push(format!("Planned {}", totals.files));
            }
            JobEvent::Finished { id: of, .. } if of == id => return seen,
            _ => {}
        }
    }
}

#[test]
fn a_question_while_planning_shows_planning_again_once_answered() {
    let f = fx();
    std::fs::write(f.src.join("ok"), "ok").unwrap();
    let options = TransferOptions {
        errors: ErrorPolicy::Ask,
        ..TransferOptions::default()
    };
    let sources = [f.src.join("missing"), f.src.join("ok")];
    let job = spec(TransferMode::Copy, &sources, &f.dst, options);
    let resolver = ScriptedResolver::new().on_error(ErrorAnswer {
        action: ErrorAction::Skip,
        apply_to_all: false,
    });
    let (e, rx) = JobEngine::start(EngineConfig::new(Vfs::with_local(), Arc::new(resolver)));
    let id = e.submit(job);
    // Never `Running` before the plan is made.
    assert_eq!(
        states_of(&rx, id),
        [
            "Queued",
            "Planning",
            "Waiting",
            "Planning",
            "Planned 1",
            "Running"
        ]
    );
    assert_eq!(std::fs::read(f.dst.join("ok")).unwrap(), b"ok");
    assert!(e.shutdown(WAIT));
}

#[test]
fn a_snapshot_shows_what_each_job_is() {
    let f = fx();
    let p = FaultyProvider::local(vec![Fault::Hold { file: 0 }]);
    let (e, rx) = engine(p.vfs());
    let (first, second) = (one_file(&f, "a", 10), one_file(&f, "b", 10));
    let a = e.submit(first.clone());
    assert!(p.wait_held(WAIT));
    let b = e.submit(second.clone());
    let (later, jobs) = e.subscribe_with_jobs();
    let shown: Vec<_> = jobs
        .iter()
        .map(|j| (j.id, j.state, (*j.spec).clone()))
        .collect();
    assert_eq!(
        shown,
        [(a, JobState::Running, first), (b, JobState::Queued, second)]
    );
    assert_eq!(e.jobs(), jobs);
    // Nothing from before the snapshot reaches the new subscriber.
    assert!(later.try_recv().is_err());
    assert!(e.cancel(b));
    assert!(matches!(
        wait_for(&later, WAIT, |_| true),
        JobEvent::Queue { order } if order.is_empty()
    ));
    assert_eq!(wait_finished(&later, b, WAIT).outcome, Outcome::Cancelled);
    p.release();
    assert_eq!(wait_finished(&later, a, WAIT).outcome, Outcome::Completed);
    wait_finished(&rx, a, WAIT);
    assert!(e.shutdown(WAIT));
}

#[test]
fn shutdown_says_false_while_a_worker_is_stuck() {
    let f = fx();
    // The worker stops for good in the middle of the file, like a call into a hung share.
    let p = FaultyProvider::local(vec![Fault::Crash {
        file: 0,
        after: 1 << 20,
    }]);
    let (e, _rx) = engine(p.vfs());
    e.submit(one_file(&f, "a.bin", 4 << 20));
    assert!(p.wait_crashed(WAIT));
    let started = Instant::now();
    assert!(!e.shutdown(Duration::from_millis(300)));
    assert!(started.elapsed() >= Duration::from_millis(300));
}

#[test]
fn shutdown_gives_the_journal_time_of_its_own() {
    let f = fx();
    let journal = f.root.join("state");
    let (e, rx) = JobEngine::start(
        EngineConfig::new(Vfs::with_local(), Arc::new(NonInteractive)).with_journal(&journal),
    );
    wait_for(&rx, WAIT, |ev| matches!(ev, JobEvent::Recovered { .. }));
    // No worker to wait for and no time left: the journal still gets time of its own to
    // write what it has and end (the app's `shutdown` gives it `JOURNAL_GRACE`).
    assert!(shutdown_with_grace(&e, Duration::ZERO, WAIT));
}

#[test]
fn wait_for_looks_at_every_event_that_is_ready_past_its_deadline() {
    let (tx, rx) = std::sync::mpsc::channel();
    for message in ["a", "b"] {
        let message = message.to_owned();
        tx.send(JobEvent::JournalError { message }).unwrap();
    }
    tx.send(JobEvent::Queue { order: Vec::new() }).unwrap();
    let found = wait_for(&rx, Duration::ZERO, |ev| {
        matches!(ev, JobEvent::Queue { .. })
    });
    assert!(matches!(found, JobEvent::Queue { .. }));
}

/// The items of `spec`, a transfer, as `(source, target)`.
fn items_of(spec: &JobSpec) -> Vec<TransferItem> {
    match spec {
        JobSpec::Transfer(transfer) => transfer.items.clone(),
        other => panic!("a transfer: {other:?}"),
    }
}

/// The paths each record of the engine's undo list says its copy made, the oldest job first.
fn copies_recorded(e: &JobEngine) -> Vec<Vec<rf_core::VPath>> {
    e.undo_history()
        .iter()
        .map(|record| match record {
            UndoRecord::Copied { created, .. } => {
                created.iter().map(|item| item.path.clone()).collect()
            }
            other => panic!("the record of a copy: {other:?}"),
        })
        .collect()
}

#[test]
fn retrying_the_failures_redoes_only_what_failed() {
    let f = fx();
    let item = |name: &str| TransferItem {
        source: v(f.src.join(name)),
        target: v(f.dst.join(name)),
    };
    // `a` and `c` are there; `b` and `d` are not.
    std::fs::write(f.src.join("a"), "a1").unwrap();
    std::fs::write(f.src.join("c"), "c1").unwrap();
    // The policy that would do the most harm if a retry asked for a done item again.
    let options = TransferOptions {
        conflict: ConflictPolicy::Overwrite,
        ..TransferOptions::default()
    };
    let sources: Vec<_> = ["a", "b", "c", "d"].iter().map(|n| f.src.join(n)).collect();
    let original = spec(TransferMode::Copy, &sources, &f.dst, options);
    let (e, rx) = engine(Vfs::with_local());
    let first = wait_finished(&rx, e.submit(original.clone()), WAIT);
    assert_eq!(
        (first.outcome, first.done.files, first.failures.len()),
        (Outcome::CompletedWithErrors, 2, 2)
    );

    // The retry asks for the failed items alone, as the original asked for them: the same kind
    // of job, the same targets, the same policies.
    let retry = retry_spec(&original, &first.failures).expect("something to retry");
    assert_eq!(items_of(&retry), [item("b"), item("d")]);
    let JobSpec::Transfer(asked) = &retry else {
        unreachable!("`items_of` took a transfer")
    };
    assert_eq!((asked.mode, asked.options), (TransferMode::Copy, options));
    assert_eq!(first.retry_spec(), Some(retry.clone()));

    // What the first run copied changes meanwhile, at the source and at the target. A retry
    // that asked for those items again would write over both under this policy.
    std::fs::write(f.src.join("a"), "a2").unwrap();
    set_mtime(&f.dst.join("a"), 1_000_000_000);
    std::fs::write(f.dst.join("c"), "edited").unwrap();
    // `b` has come since; `d` is still not there.
    std::fs::write(f.src.join("b"), "b1").unwrap();
    let second = wait_finished(&rx, e.submit(retry), WAIT);
    assert_eq!(
        (second.outcome, second.done.files, second.planned.files),
        (Outcome::CompletedWithErrors, 1, 1)
    );
    assert_eq!(std::fs::read_to_string(f.dst.join("b")).unwrap(), "b1");
    // The done items were not copied a second time: content and time are as they were left.
    assert_eq!(std::fs::read_to_string(f.dst.join("a")).unwrap(), "a1");
    assert_eq!(mtime(&f.dst.join("a")), at(1_000_000_000));
    assert_eq!(std::fs::read_to_string(f.dst.join("c")).unwrap(), "edited");
    // The item whose source is gone fails again, and is what the next retry holds.
    assert_eq!(
        second
            .failures
            .iter()
            .map(|failure| failure.source.clone())
            .collect::<Vec<_>>(),
        [Some(v(f.src.join("d")))]
    );
    let again = retry_spec(&second.spec, &second.failures).expect("`d` is still to do");
    assert_eq!(items_of(&again), [item("d")]);
    assert!(!f.dst.join("d").exists());

    // The undo history keeps the two jobs apart: what the original made, then what the retry
    // made. Undoing the retry would take `b` alone.
    assert_eq!(
        copies_recorded(&e),
        [
            vec![v(f.dst.join("a")), v(f.dst.join("c"))],
            vec![v(f.dst.join("b"))]
        ]
    );
    assert!(e.shutdown(WAIT));
}

#[test]
fn a_retried_move_moves_only_what_stayed_behind() {
    let f = fx();
    // `a` moves; `b` cannot: a folder has its name at the target, which no file replaces.
    std::fs::write(f.src.join("a"), "a").unwrap();
    std::fs::write(f.src.join("b"), "b").unwrap();
    std::fs::create_dir(f.dst.join("b")).unwrap();
    let options = TransferOptions {
        conflict: ConflictPolicy::Overwrite,
        ..TransferOptions::default()
    };
    let original = spec(
        TransferMode::Move,
        &[f.src.join("a"), f.src.join("b")],
        &f.dst,
        options,
    );
    let (e, rx) = engine(Vfs::with_local());
    let first = wait_finished(&rx, e.submit(original.clone()), WAIT);
    assert_eq!(first.outcome, Outcome::CompletedWithErrors);
    assert_eq!(first.failures[0].stage, Stage::Conflict);
    assert!(!f.src.join("a").exists() && f.src.join("b").exists());

    // The folder in the way goes; the retry holds `b` alone, so `a`, which is no longer at its
    // source, is not asked for (and does not fail) a second time.
    std::fs::remove_dir(f.dst.join("b")).unwrap();
    let retry = retry_spec(&original, &first.failures).expect("something to retry");
    assert_eq!(
        items_of(&retry),
        [TransferItem {
            source: v(f.src.join("b")),
            target: v(f.dst.join("b")),
        }]
    );
    let second = wait_finished(&rx, e.submit(retry), WAIT);
    assert_eq!(
        (second.outcome, second.failures.len()),
        (Outcome::Completed, 0)
    );
    assert_eq!(std::fs::read_to_string(f.dst.join("a")).unwrap(), "a");
    assert_eq!(std::fs::read_to_string(f.dst.join("b")).unwrap(), "b");
    assert!(!f.src.join("b").exists());
    assert_eq!(retry_spec(&second.spec, &second.failures), None);
    // Each job left its own record: undoing the retry moves `b` back, and `a` stays moved.
    assert_eq!(e.undo_history().len(), 2);
    assert!(e.shutdown(WAIT));
}
