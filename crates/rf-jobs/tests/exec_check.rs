//! A copy that is checked (XFER-08): it is read back before it gets its name.
#![allow(
    clippy::many_single_char_names,
    reason = "short fixture names in tests"
)]

mod common;

use std::collections::BTreeMap;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use common::*;
use rf_jobs::testkit::{Fault, FaultyProvider, temp_files, tree};
use rf_jobs::{
    Control, ExecEnv, ExecEvent, FailureReason, JobId, JobReport, JobSpec, NonInteractive, Outcome,
    Stage, TransferMode, TransferOptions, Verify, execute,
};

const MIB: u64 = 1 << 20;
const HASHES: [Verify; 3] = [Verify::Xxh3, Verify::Blake3, Verify::Sha256];

fn checked(mode: TransferMode, sources: &[PathBuf], dest: &Path, verify: Verify) -> JobSpec {
    let options = TransferOptions {
        verify,
        ..TransferOptions::default()
    };
    spec(mode, sources, dest, options)
}

/// A file of `bytes` bytes in the source folder.
fn source(f: &Fx, bytes: u64) -> PathBuf {
    let path = f.src.join("a.bin");
    std::fs::write(&path, pattern(bytes)).unwrap();
    path
}

fn reasons(report: &JobReport) -> Vec<Option<FailureReason>> {
    let failures = report.failures.iter();
    failures.map(|failure| failure.reason.clone()).collect()
}

#[test]
fn a_checked_copy_reads_its_file_back() {
    for verify in HASHES {
        for bytes in [0, 1, 4_095, 4_097, 3 * MIB + 1] {
            let f = fx();
            let a = source(&f, bytes);
            let p = FaultyProvider::local(Vec::new());
            let job = checked(TransferMode::Copy, &[a], &f.dst, verify);
            let r = run_on(&job, &p.vfs(), &NonInteractive);
            assert_eq!(r.outcome, Outcome::Completed, "{:?}", r.failures);
            assert_eq!((r.done.files, r.done.bytes), (1, bytes));
            assert_eq!(r.warnings, []);
            assert_eq!(p.read_back(), 1, "{verify:?}, {bytes} bytes");
            assert_eq!(tree(&f.dst), tree(&f.src));
        }
    }
}

#[test]
fn a_copy_nobody_asked_to_check_is_not_read_back() {
    let f = fx();
    let a = source(&f, MIB);
    let p = FaultyProvider::local(vec![Fault::ReadBackOther { times: 9 }]);
    let r = run_on(&copy(&[a], &f.dst), &p.vfs(), &NonInteractive);
    assert_eq!((r.outcome, p.read_back()), (Outcome::Completed, 0));
}

#[test]
fn a_copy_that_reads_back_wrong_is_made_again() {
    let f = fx();
    let a = source(&f, 2 * MIB + 5);
    let p = FaultyProvider::local(vec![Fault::ReadBackOther { times: 2 }]);
    let job = checked(TransferMode::Copy, &[a], &f.dst, Verify::Xxh3);
    let r = run_on(&job, &p.vfs(), &NonInteractive);
    assert_eq!(r.outcome, Outcome::Completed, "{:?}", r.failures);
    assert_eq!((r.done.files, r.done.bytes), (1, 2 * MIB + 5));
    assert_eq!((p.opened_writes(), p.read_back()), (3, 3));
    let warned = r.warnings.iter().map(|w| (w.stage, w.reason.clone()));
    assert_eq!(
        warned.collect::<Vec<_>>(),
        [(Stage::Verify, Some(FailureReason::CopiedAgain))]
    );
    assert_eq!(tree(&f.dst), tree(&f.src));
}

#[test]
fn three_wrong_copies_fail_and_the_source_of_a_move_stays() {
    let f = fx();
    let a = source(&f, 2 * MIB);
    let before = tree(&f.src);
    let p = FaultyProvider::local(vec![Fault::CrossDevice, Fault::ReadBackOther { times: 3 }]);
    let job = checked(TransferMode::Move, &[a], &f.dst, Verify::Xxh3);
    let r = run_on(&job, &p.vfs(), &NonInteractive);
    assert_eq!(r.outcome, Outcome::CompletedWithErrors);
    assert_eq!(reasons(&r), [Some(FailureReason::NotTheSame)]);
    assert_eq!(r.failures[0].stage, Stage::Verify);
    assert_eq!((r.done.files, r.done.bytes), (0, 0));
    assert_eq!(p.read_back(), 3);
    assert_eq!(tree(&f.src), before);
    assert_eq!(tree(&f.dst), BTreeMap::new());
}

#[test]
fn a_checked_move_across_volumes_takes_the_source_away_last() {
    let f = fx();
    let a = source(&f, MIB + 1);
    let before = tree(&f.src);
    let p = FaultyProvider::local(vec![Fault::CrossDevice]);
    let job = checked(TransferMode::Move, &[a], &f.dst, Verify::Blake3);
    let r = run_on(&job, &p.vfs(), &NonInteractive);
    assert_eq!(r.outcome, Outcome::Completed, "{:?}", r.failures);
    assert_eq!(p.read_back(), 1);
    assert_eq!(tree(&f.dst), before);
    assert_eq!(tree(&f.src), BTreeMap::new());
}

#[test]
fn a_move_within_a_volume_has_nothing_to_check() {
    let f = fx();
    let a = source(&f, MIB);
    let p = FaultyProvider::local(Vec::new());
    let job = checked(TransferMode::Move, &[a], &f.dst, Verify::Xxh3);
    let r = run_on(&job, &p.vfs(), &NonInteractive);
    assert_eq!((r.outcome, p.read_back()), (Outcome::Completed, 0));
}

#[test]
fn the_holes_of_a_sparse_file_count_in_its_hash() {
    for fault in [None, Some(Fault::NoHoles)] {
        let f = fx();
        let a = f.src.join("disk.img");
        let mut file = std::fs::File::create(&a).unwrap();
        rf_platform::mark_sparse(&file).unwrap();
        file.write_all(&pattern(100)).unwrap();
        file.seek(SeekFrom::Start(9 * MIB)).unwrap();
        file.write_all(&pattern(100)).unwrap();
        file.set_len(20 * MIB + 3).unwrap();
        drop(file);
        let p = FaultyProvider::local(fault.into_iter().collect());
        let job = checked(TransferMode::Copy, &[a], &f.dst, Verify::Xxh3);
        let r = run_on(&job, &p.vfs(), &NonInteractive);
        assert_eq!(r.outcome, Outcome::Completed, "{:?}", r.failures);
        assert_eq!((r.done.bytes, r.warnings.len()), (20 * MIB + 3, 0));
        assert_eq!(p.read_back(), 1);
        assert_eq!(tree(&f.dst), tree(&f.src));
    }
}

#[test]
fn a_cancel_while_checking_leaves_nothing() {
    let f = fx();
    let a = source(&f, 3 * MIB);
    let p = FaultyProvider::local(vec![Fault::HoldAtReadBack]);
    let job = checked(TransferMode::Copy, &[a], &f.dst, Verify::Xxh3);
    let (vfs, control) = (p.vfs(), Control::new());
    let r = std::thread::scope(|scope| {
        let held = control.clone();
        let run = scope.spawn(|| {
            let env = ExecEnv::new(&vfs, &NonInteractive).control(held);
            execute(JobId::generate(), &job, &env)
        });
        assert!(p.wait_held(Duration::from_secs(20)));
        assert_eq!(temp_files(&f.dst).len(), 1);
        control.cancel();
        p.release();
        run.join().unwrap()
    });
    assert_eq!((r.outcome, r.done.bytes), (Outcome::Cancelled, 0));
    assert_eq!(tree(&f.dst), BTreeMap::new());
}

#[test]
fn the_progress_says_when_it_checks_and_never_goes_back() {
    let f = fx();
    let a = source(&f, 5 * MIB + 1);
    let seen = Mutex::new(Vec::new());
    let note = |event: ExecEvent| {
        if let ExecEvent::Progress(progress) = event {
            let entry = (progress.done.bytes, progress.checking);
            seen.lock().unwrap().push(entry);
        }
    };
    // A clone is not checked.
    let vfs = FaultyProvider::local(Vec::new()).vfs();
    let env = ExecEnv::new(&vfs, &NonInteractive).on_event(&note);
    let job = checked(TransferMode::Copy, &[a], &f.dst, Verify::Xxh3);
    let r = execute(JobId::generate(), &job, &env);
    assert_eq!(r.done.bytes, 5 * MIB + 1);
    let seen = seen.into_inner().unwrap();
    assert!(seen.is_sorted_by_key(|&(bytes, _)| bytes), "{seen:?}");
    let half = (5 * MIB).div_ceil(2);
    // The last event may be that of the finished file.
    for &(bytes, checking) in seen.iter().filter(|&&(bytes, _)| bytes <= 5 * MIB) {
        assert_eq!(checking, bytes > half, "{bytes} of {half}: {seen:?}");
    }
    assert!(seen.iter().any(|&(_, checking)| checking), "{seen:?}");
}
