//! Copies for which nothing is read or written here (XFER-05), since the file system or the server can make
//! them by itself: they are otherwise like any copy.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::*;
use rf_jobs::testkit::{Fault, FaultyProvider, temp_files};
use rf_jobs::{
    ConflictPolicy, Control, ExecEnv, ExecEvent, JobId, JobReport, NonInteractive, Outcome, Stage,
    TransferMode, TransferOptions, Verify, execute,
};

/// The files of every test: enough small ones for the hands of a job, one that is for them too but large
/// enough to ask a server for, and one that is copied by itself.
const SMALL: usize = 40;
const LARGE: [u64; 2] = [5 << 20, 17 << 20];

fn files(f: &Fx) -> Vec<PathBuf> {
    files_in(&f.src)
}

fn files_in(folder: &Path) -> Vec<PathBuf> {
    let sizes = (0..SMALL as u64).map(|n| n * 97).chain(LARGE);
    let made = sizes.enumerate().map(|(n, size)| {
        let path = folder.join(format!("{n:02}.bin"));
        fs::write(&path, pattern(size)).unwrap();
        set_mtime(&path, 1_000_000 + n as u64);
        path
    });
    made.collect()
}

fn run_over(
    disk: &Arc<FaultyProvider>,
    mode: TransferMode,
    sources: &[PathBuf],
    to: &Path,
    options: TransferOptions,
) -> JobReport {
    run_on(
        &spec(mode, sources, to, options),
        &disk.vfs(),
        &NonInteractive,
    )
}

fn assert_whole(report: &JobReport) {
    assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
    assert_eq!((&*report.failures, &*report.warnings), (&[][..], &[][..]));
    assert_eq!(report.done, report.planned);
}

/// Whether nobody may write to the file `path`. Windows does not remove one that nobody may write to.
fn set_readonly(path: &Path, readonly: bool) {
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_readonly(readonly);
    fs::set_permissions(path, permissions).unwrap();
}

/// Each of `sources` has a copy in `folder` with the same content and time.
fn assert_copied(sources: &[PathBuf], folder: &Path) {
    for source in sources {
        let copy = folder.join(source.file_name().unwrap());
        assert!(fs::read(source).unwrap() == fs::read(&copy).unwrap());
        assert_eq!(mtime(source), mtime(&copy));
    }
    assert_eq!(fs::read_dir(folder).unwrap().count(), sources.len());
}

#[test]
fn a_clone_is_neither_read_nor_written() {
    for verify in [Verify::No, Verify::Xxh3] {
        let f = fx();
        let disk = FaultyProvider::local(vec![Fault::Clones]);
        let sources = files(&f);
        let options = TransferOptions {
            verify,
            ..TransferOptions::default()
        };
        let report = run_over(&disk, TransferMode::Copy, &sources, &f.dst, options);
        assert_whole(&report);
        assert_copied(&sources, &f.dst);
        assert_eq!(disk.clones(), sources.len());
        assert_eq!((disk.opened_writes(), disk.read_back()), (0, 0));
    }
}

/// It would be in vain for every one of them, and takes as long as reading a small file.
#[test]
fn a_file_system_that_cannot_clone_is_asked_once() {
    let f = fx();
    let disk = FaultyProvider::local(Vec::new());
    let sources = files(&f);
    let options = TransferOptions::default();
    let report = run_over(&disk, TransferMode::Copy, &sources, &f.dst, options);
    assert_whole(&report);
    assert_copied(&sources, &f.dst);
    assert_eq!(disk.opened_writes(), sources.len());
    // Hands that began at the same time have all asked.
    assert!((1..=8).contains(&disk.clones()), "{}", disk.clones());
}

/// What cannot be written to, or is marked, is so again; and the source stays as it was.
#[test]
fn a_clone_gets_the_times_and_marks_of_its_source() {
    let f = fx();
    let disk = FaultyProvider::local(vec![Fault::Clones]);
    let sources = files(&f);
    let (small, large) = (&sources[7], &sources[SMALL]);
    for source in [small, large] {
        set_readonly(source, true);
    }
    let options = TransferOptions::default();
    let report = run_over(&disk, TransferMode::Copy, &sources, &f.dst, options);
    assert_whole(&report);
    assert_copied(&sources, &f.dst);
    for (n, source) in sources.iter().enumerate() {
        let copy = f.dst.join(source.file_name().unwrap());
        for path in [source, &copy] {
            let readonly = fs::metadata(path).unwrap().permissions().readonly();
            assert_eq!(readonly, n == 7 || n == SMALL);
            set_readonly(path, false);
        }
    }
}

/// A file is replaced by a clone, as by any copy, only once that is there.
#[test]
fn a_clone_takes_the_place_of_a_file() {
    for (policy, replaced) in [
        (ConflictPolicy::Overwrite, true),
        (ConflictPolicy::Skip, false),
    ] {
        let f = fx();
        let disk = FaultyProvider::local(vec![Fault::Clones]);
        let sources = files(&f);
        let there: Vec<_> = [3, SMALL].map(|n| f.dst.join(format!("{n:02}.bin"))).into();
        for path in &there {
            fs::write(path, "old").unwrap();
        }
        let options = TransferOptions {
            conflict: policy,
            ..TransferOptions::default()
        };
        let report = run_over(&disk, TransferMode::Copy, &sources, &f.dst, options);
        assert_eq!(report.failures, []);
        if replaced {
            assert_copied(&sources, &f.dst);
        } else {
            for path in &there {
                assert_eq!(fs::read(path).unwrap(), b"old");
            }
        }
        assert_eq!(temp_files(&f.dst), Vec::<String>::new());
    }
}

#[test]
fn a_clone_that_fails_leaves_nothing() {
    let names = ["07.bin".to_owned(), format!("{SMALL:02}.bin")];
    let f = fx();
    let mut faults = vec![Fault::Clones];
    faults.extend(
        names
            .iter()
            .map(|name| Fault::FailClone { name: name.into() }),
    );
    let disk = FaultyProvider::local(faults);
    let sources = files(&f);
    let options = TransferOptions::default();
    let report = run_over(&disk, TransferMode::Copy, &sources, &f.dst, options);
    assert_eq!(report.outcome, Outcome::CompletedWithErrors);
    let failed: Vec<_> = report
        .failures
        .iter()
        .map(|failure| failure.stage)
        .collect();
    assert_eq!(failed, [Stage::Write; 2]);
    assert_eq!(report.done.files, sources.len() as u64 - 2);
    assert_eq!(temp_files(&f.dst), Vec::<String>::new());
    for name in names {
        assert!(!f.dst.join(&name).exists() && f.src.join(&name).exists());
    }
}

/// The same on a real volume that can, and on a real server, where CI says there is one.
#[test]
fn what_a_real_disk_or_server_copies_is_whole() {
    for place in ["RF_TEST_CLONES", "RF_TEST_SERVER"] {
        let Some(folder) = std::env::var_os(place).filter(|folder| !folder.is_empty()) else {
            continue;
        };
        let dir = tempfile::tempdir_in(folder).unwrap();
        let (src, dst) = (dir.path().join("src"), dir.path().join("dst"));
        fs::create_dir(&src).unwrap();
        fs::create_dir(&dst).unwrap();
        let sources = files_in(&src);
        for source in [&sources[7], &sources[SMALL]] {
            set_readonly(source, true);
        }
        let report = run(&copy(&sources, &dst));
        assert_whole(&report);
        assert_copied(&sources, &dst);
        for (n, source) in sources.iter().enumerate() {
            let copy = dst.join(source.file_name().unwrap());
            for path in [source, &copy] {
                let readonly = fs::metadata(path).unwrap().permissions().readonly();
                assert_eq!(readonly, n == 7 || n == SMALL);
                set_readonly(path, false);
            }
        }
    }
}

/// A small file is copied sooner by itself than a server is asked to do it.
#[test]
fn a_server_copies_its_large_files_itself() {
    let f = fx();
    let disk = FaultyProvider::local(vec![Fault::Server]);
    let sources = files(&f);
    let options = TransferOptions::default();
    let report = run_over(&disk, TransferMode::Copy, &sources, &f.dst, options);
    assert_whole(&report);
    assert_copied(&sources, &f.dst);
    assert_eq!(
        (disk.on_server(), disk.opened_writes()),
        (LARGE.len(), SMALL)
    );
}

/// To check it, the copy would have to come here, and nobody here knows what the source had in it.
#[test]
fn a_copy_that_is_checked_is_not_made_by_a_server() {
    let f = fx();
    let disk = FaultyProvider::local(vec![Fault::Server]);
    let sources = files(&f);
    let options = TransferOptions {
        verify: Verify::Xxh3,
        ..TransferOptions::default()
    };
    let report = run_over(&disk, TransferMode::Copy, &sources, &f.dst, options);
    assert_whole(&report);
    assert_copied(&sources, &f.dst);
    assert_eq!((disk.on_server(), disk.read_back()), (0, sources.len()));
}

/// What it had done is not counted twice.
#[test]
fn a_file_the_server_gives_up_on_is_copied_here() {
    let f = fx();
    let disk = FaultyProvider::local(vec![Fault::Server, Fault::ServerGivesUp]);
    let sources = files(&f);
    let options = TransferOptions::default();
    let report = run_over(&disk, TransferMode::Copy, &sources, &f.dst, options);
    assert_whole(&report);
    assert_copied(&sources, &f.dst);
    assert_eq!(disk.opened_writes(), sources.len());
}

#[test]
fn a_cancel_stops_the_server() {
    let f = fx();
    let disk = FaultyProvider::local(vec![Fault::Server]);
    let large = files(&f).pop().unwrap();
    let control = Control::new();
    let stop = |event: ExecEvent| {
        if let ExecEvent::Progress(progress) = event
            && progress.done.bytes > 0
        {
            control.cancel();
        }
    };
    let vfs = disk.vfs();
    let env = ExecEnv::new(&vfs, &NonInteractive)
        .control(control.clone())
        .on_event(&stop);
    let report = execute(JobId::generate(), &copy(&[large], &f.dst), &env);
    assert_eq!((report.outcome, report.done.bytes), (Outcome::Cancelled, 0));
    assert_eq!(fs::read_dir(&f.dst).unwrap().count(), 0);
}
