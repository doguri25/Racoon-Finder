//! A job that is stopped in the middle of an archive. A program of its own: it looks for the threads
//! the archives leave behind.

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{at, gzip, noise, provider, put};
use rf_core::VPath;
use rf_jobs::testkit::{tree, wait_finished, wait_for};
use rf_jobs::{
    EngineConfig, JobEngine, JobEvent, JobSpec, NonInteractive, Outcome, TransferMode,
    TransferOptions, TransferSpec,
};
use rf_vfs::Vfs;

const WAIT: Duration = Duration::from_secs(20);

/// The threads that unpack, where the system tells of them.
#[cfg(target_os = "linux")]
fn unpacking() -> usize {
    std::fs::read_dir("/proc/self/task")
        .expect("Linux has it")
        .filter_map(|task| std::fs::read_to_string(task.ok()?.path().join("comm")).ok())
        .filter(|name| name.trim_end() == "archive")
        .count()
}

#[cfg(not(target_os = "linux"))]
fn unpacking() -> usize {
    0
}

#[test]
fn stopping_leaves_no_part_and_no_thread() {
    let dir = tempfile::tempdir().expect("a folder");
    let mut tar = tar::Builder::new(Vec::new());
    // Few of them are made: that takes longer than to unpack them.
    let bytes = noise(1 << 20).repeat(8);
    for name in ["docs/a", "docs/b", "docs/c"] {
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o644);
        header.set_size(bytes.len() as u64);
        tar.append_data(&mut header, name, &bytes[..])
            .expect("added");
    }
    let root = put(
        dir.path(),
        "a.tgz",
        &gzip(&tar.into_inner().expect("a tar")),
    );
    let kept = tempfile::tempdir().expect("a folder");
    let out = tempfile::tempdir().expect("a folder");

    let mut vfs = Vfs::with_local();
    vfs.register(Arc::new(provider(kept.path())));
    let (engine, events) = JobEngine::start(EngineConfig::new(vfs, Arc::new(NonInteractive)));
    let to = VPath::local(out.path()).expect("a path");
    let options = TransferOptions::default();
    let spec = TransferSpec::into_dir(TransferMode::Copy, &[at(&root, "docs")], &to, options);
    let id = engine.submit(JobSpec::Transfer(spec.expect("a job")));
    wait_for(
        &events,
        WAIT,
        |event| matches!(event, JobEvent::Progress { progress, .. } if progress.done.bytes > 0),
    );
    let stopped = Instant::now();
    engine.cancel(id);
    let report = wait_finished(&events, id, WAIT);
    assert!(stopped.elapsed() < Duration::from_secs(5), "it stops soon");
    assert_eq!(report.outcome, Outcome::Cancelled, "{:?}", report.failures);
    let left = tree(out.path());
    assert!(!left.contains_key("docs/c"), "it was stopped before that");
    assert!(
        left.keys()
            .all(|name| ["docs", "docs/a", "docs/b"].contains(&name.as_str())),
        "{:?}",
        left.keys()
    );
    let started = Instant::now();
    while unpacking() > 0 {
        assert!(started.elapsed() < WAIT, "a thread is left");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(std::fs::read_dir(kept.path()).expect("there").count(), 0);
    assert!(engine.shutdown(WAIT));
}
