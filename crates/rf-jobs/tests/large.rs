//! Large files, which are read ahead of being written and go around the memory of the system (XFER-03):
//! what comes of them is what comes of any file.

mod common;

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use common::*;
use rf_jobs::testkit::{Fault, FaultyProvider, temp_files};
use rf_jobs::{
    Control, ExecEnv, ExecEvent, JobId, JobReport, LargeFiles, NonInteractive, Outcome, Stage,
    TransferMode, TransferOptions, Verify, execute,
};
use rf_vfs::Medium;

const MIB: usize = 1 << 20;

/// The disks a large file goes to in different ways.
const MEDIA: [Medium; 3] = [Medium::Unknown, Medium::Spinning, Medium::Solid];

/// Every file is a large one: it is read ahead or not, and goes around the memory of the system or not,
/// in blocks as large as the disk likes or in small ones.
const RULES: [LargeFiles; 4] = [
    LargeFiles {
        ahead: 0,
        direct: u64::MAX,
        block: None,
    },
    LargeFiles {
        ahead: u64::MAX,
        direct: 0,
        block: None,
    },
    LargeFiles {
        ahead: 0,
        direct: 0,
        block: None,
    },
    LargeFiles {
        ahead: 0,
        direct: 0,
        block: Some(64 << 10),
    },
];

/// Every test runs with each of the rules on each kind of disk, with `faults` besides.
fn on_each(faults: &[Fault], test: impl Fn(&Fx, &Arc<FaultyProvider>, LargeFiles)) {
    for rule in RULES {
        for medium in MEDIA {
            let mut faults = faults.to_vec();
            faults.push(Fault::Medium(medium));
            test(&fx(), &FaultyProvider::local(faults), rule);
        }
    }
}

/// What a file of `length` bytes has in it: the beginning of one pattern, which is made only once.
fn content(length: usize) -> &'static [u8] {
    static ALL: OnceLock<Vec<u8>> = OnceLock::new();
    &ALL.get_or_init(|| pattern(40 * MIB as u64))[..length]
}

fn file(f: &Fx, length: usize) -> PathBuf {
    let path = f.src.join("a.bin");
    std::fs::write(&path, content(length)).unwrap();
    set_mtime(&path, 1_000_000);
    path
}

/// Copies or moves `source`, with `during` told of everything that happens.
fn run_with(
    disk: &Arc<FaultyProvider>,
    rule: LargeFiles,
    (mode, verify): (TransferMode, Verify),
    (f, source): (&Fx, PathBuf),
    control: &Control,
    during: &dyn Fn(ExecEvent),
) -> JobReport {
    let options = TransferOptions {
        verify,
        ..TransferOptions::default()
    };
    let vfs = disk.vfs();
    let env = ExecEnv::new(&vfs, &NonInteractive)
        .large_files(rule)
        .control(control.clone())
        .on_event(during);
    execute(
        JobId::generate(),
        &spec(mode, &[source], &f.dst, options),
        &env,
    )
}

fn copy(disk: &Arc<FaultyProvider>, rule: LargeFiles, f: &Fx, source: PathBuf) -> JobReport {
    let how = (TransferMode::Copy, Verify::No);
    run_with(disk, rule, how, (f, source), &Control::new(), &|_| {})
}

#[test]
fn a_large_file_arrives_with_every_byte() {
    // The blocks are of 64 KiB, and of 1, 8 and 16 MiB.
    let lengths = [
        0,
        1,
        4095,
        4096,
        4097,
        (64 << 10) - 1,
        64 << 10,
        (64 << 10) + 1,
        MIB,
        3 * MIB + 77,
        8 * MIB,
        17 * MIB + 77,
    ];
    on_each(&[], |f, disk, rule| {
        for length in lengths {
            for verify in [Verify::No, Verify::Xxh3] {
                let source = file(f, length);
                let how = (TransferMode::Copy, verify);
                let report = run_with(disk, rule, how, (f, source), &Control::new(), &|_| {});
                assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
                assert_eq!((&*report.failures, &*report.warnings), (&[][..], &[][..]));
                assert_eq!(report.done, report.planned);
                let there = f.dst.join("a.bin");
                assert!(
                    std::fs::read(&there).unwrap() == content(length),
                    "{length} {rule:?} {disk:?}"
                );
                assert_eq!(mtime(&there), at(1_000_000));
                std::fs::remove_file(there).unwrap();
            }
        }
    });
}

#[test]
fn a_large_file_is_moved_to_another_disk() {
    on_each(&[Fault::CrossDevice], |f, disk, rule| {
        let source = file(f, 9 * MIB + 3);
        let how = (TransferMode::Move, Verify::No);
        let report = run_with(
            disk,
            rule,
            how,
            (f, source.clone()),
            &Control::new(),
            &|_| {},
        );
        assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
        assert!(!source.exists());
        assert!(std::fs::read(f.dst.join("a.bin")).unwrap() == content(9 * MIB + 3));
    });
}

/// The file is another one by the time it is read: what is there then is what is copied.
#[test]
fn a_source_that_grows_or_shrinks_is_copied_as_it_is() {
    for length in [3 * MIB + 5, 20 * MIB + 5] {
        on_each(&[], |f, disk, rule| {
            let source = file(f, 10 * MIB + 1);
            let change = |event| {
                if matches!(event, ExecEvent::Planned { .. }) {
                    std::fs::write(&source, content(length)).unwrap();
                }
            };
            let how = (TransferMode::Copy, Verify::Xxh3);
            let job = (f, source.clone());
            let report = run_with(disk, rule, how, job, &Control::new(), &change);
            assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
            assert!(std::fs::read(f.dst.join("a.bin")).unwrap() == content(length));
        });
    }
}

#[test]
fn a_large_file_that_cannot_be_read_or_written_leaves_nothing() {
    let read = Fault::FailRead {
        name: "a.bin".into(),
    };
    let full = Fault::DiskFull {
        file: 0,
        after: 2 * MIB as u64,
    };
    for (fault, stage) in [(read, Stage::Read), (full, Stage::Write)] {
        on_each(&[fault], |f, disk, rule| {
            let report = copy(disk, rule, f, file(f, 40 * MIB));
            let stages: Vec<_> = report.failures.iter().map(|failed| failed.stage).collect();
            assert_eq!(stages, [stage]);
            assert_eq!(report.done.bytes, 0);
            assert_eq!(std::fs::read_dir(&f.dst).unwrap().count(), 0);
        });
    }
}

/// The first block is told of at once, and a cancel then is heard before the next one is written.
#[test]
fn a_cancel_stops_a_large_file_at_the_next_block() {
    on_each(&[], |f, disk, rule| {
        let source = file(f, 40 * MIB);
        let control = Control::new();
        let done = Cell::new(0);
        let cancel = |event| {
            if let ExecEvent::Progress(now) = event
                && now.done.bytes > 0
                && done.get() == 0
            {
                done.set(now.done.bytes);
                control.cancel();
            }
        };
        let how = (TransferMode::Copy, Verify::No);
        let report = run_with(disk, rule, how, (f, source), &control, &cancel);
        assert_eq!(report.outcome, Outcome::Cancelled);
        assert!(
            (1..=16 * MIB as u64).contains(&done.get()),
            "{}",
            done.get()
        );
        assert_eq!(temp_files(&f.dst), Vec::<String>::new());
        assert_eq!(std::fs::read_dir(&f.dst).unwrap().count(), 0);
    });
}
