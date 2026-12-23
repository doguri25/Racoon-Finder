//! The small files of a copy, or of a move to another disk, which go in groups and through several hands
//! (XFER-04): what comes of them is what comes of files that are copied one after the other.

mod common;

use std::cell::{Cell, RefCell};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::*;
use rf_core::ErrorKind;
use rf_jobs::testkit::{
    Did, Fault, FaultyProvider, ScriptedResolver, temp_files, tree, write_tree,
};
use rf_jobs::{
    Conflict, ConflictAction, ConflictAnswer, ConflictPolicy, Control, ErrorAnswer, ErrorPolicy,
    ExecEnv, ExecEvent, FailureReason, Issue, ItemFailure, JobId, JobReport, JobSpec,
    NonInteractive, Outcome, Patience, PreflightAnswer, Resolver, Stage, TransferItem,
    TransferMode, TransferOptions, TransferSpec, UndoRecord, Verify, execute,
};
use rf_vfs::Medium;

const WAIT: Duration = Duration::from_secs(20);

/// The disks a group is worked on in different ways for: by the job's own thread, and by hands.
const MEDIA: [Medium; 4] = [
    Medium::Unknown,
    Medium::Spinning,
    Medium::Network,
    Medium::Solid,
];

/// Every test runs on each kind of disk, with `faults` besides.
fn on_each(faults: &[Fault], test: impl Fn(&Fx, &Arc<FaultyProvider>)) {
    for medium in MEDIA {
        let mut faults = faults.to_vec();
        faults.push(Fault::Medium(medium));
        test(&fx(), &FaultyProvider::local(faults));
    }
}

fn name(n: usize) -> String {
    format!("{n:03}.txt")
}

/// Puts `count` files into the source folder, and gives their paths, in order.
fn files(f: &Fx, count: usize) -> Vec<PathBuf> {
    let made = (0..count).map(|n| {
        let path = f.src.join(name(n));
        std::fs::write(&path, pattern(n as u64 * 7 + 1)).unwrap();
        path
    });
    made.collect()
}

fn names(folder: &Path) -> Vec<String> {
    tree(folder).into_keys().collect()
}

fn job(sources: &[PathBuf], to: &Path, options: TransferOptions) -> JobSpec {
    spec(TransferMode::Copy, sources, to, options)
}

fn checked() -> TransferOptions {
    TransferOptions {
        verify: Verify::Xxh3,
        ..TransferOptions::default()
    }
}

fn run_over(disk: &Arc<FaultyProvider>, job: &JobSpec) -> JobReport {
    run_on(job, &disk.vfs(), &NonInteractive)
}

fn assert_whole(report: &JobReport) {
    assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
    assert_eq!((&*report.failures, &*report.warnings), (&[][..], &[][..]));
    assert_eq!(report.done, report.planned);
}

#[test]
fn a_tree_of_small_files_arrives_as_it_was() {
    on_each(&[Fault::DriveHasCache], |f, disk| {
        for folder in 0..10 {
            let deep = f.src.join(format!("t/{folder}/deep"));
            std::fs::create_dir_all(&deep).unwrap();
            for n in 0..30 {
                std::fs::write(deep.join(name(n)), pattern(n as u64 * 997)).unwrap();
                std::fs::write(deep.join("..").join(name(n)), "x").unwrap();
            }
            std::fs::create_dir(deep.join("empty")).unwrap();
            set_mtime(&deep, 1_000 + folder);
            set_mtime(&deep.join(".."), 2_000 + folder);
        }
        set_mtime(&f.src.join("t"), 3_000);
        for options in [TransferOptions::default(), checked()] {
            let before = disk.flushes();
            let report = run_over(disk, &job(&[f.src.join("t")], &f.dst, options));
            assert_whole(&report);
            assert_eq!(report.done.files, 600);
            assert_eq!(tree(&f.dst), tree(&f.src));
            for folder in 0..10 {
                let deep = f.dst.join(format!("t/{folder}/deep"));
                assert_eq!(mtime(&deep), at(1_000 + folder));
                assert_eq!(mtime(&deep.join("..")), at(2_000 + folder));
            }
            assert_eq!(mtime(&f.dst.join("t")), at(3_000));
            // The drive is not waited for once for each file.
            let flushes = disk.flushes() - before;
            assert!((1..=60).contains(&flushes), "{flushes}");
            assert_eq!(report.outputs, [v(f.dst.join("t"))]);
            std::fs::remove_dir_all(f.dst.join("t")).unwrap();
        }
        assert_eq!(disk.opened_writes(), 1_200);
        assert_eq!(disk.read_back(), 600);
    });
}

#[test]
fn what_is_reported_and_undone_is_in_the_order_of_the_items() {
    on_each(&[], |f, disk| {
        let mut sources = files(f, 40);
        // Among the files, folders and one file that is too large to go with them.
        write_tree(&f.src, &[("a/", ""), ("a/in", "1"), ("b/", "")]);
        std::fs::write(f.src.join("large"), pattern(65 << 20)).unwrap();
        for (at, name) in [(5, "a"), (20, "large"), (30, "b")] {
            sources.insert(at, f.src.join(name));
        }
        let report = run_over(disk, &job(&sources, &f.dst, TransferOptions::default()));
        assert_whole(&report);
        let there = |source: &PathBuf| v(f.dst.join(source.file_name().unwrap()));
        let targets: Vec<_> = sources.iter().map(there).collect();
        assert_eq!(report.outputs, targets);
        let Some(UndoRecord::Copied { created, .. }) = &report.undo else {
            panic!("{:?}", report.undo);
        };
        let created: Vec<_> = created.iter().map(|item| item.path.clone()).collect();
        assert_eq!(created, targets);
        assert_eq!(tree(&f.dst), tree(&f.src));
    });
}

#[test]
fn a_file_that_fails_takes_no_other_with_it() {
    let faults = [
        Fault::FailRead {
            name: "003.txt".into(),
        },
        Fault::FailStat {
            name: "007.txt".into(),
        },
    ];
    on_each(&faults, |f, disk| {
        let sources = files(f, 12);
        let report = run_over(disk, &job(&sources, &f.dst, TransferOptions::default()));
        assert_eq!(report.outcome, Outcome::CompletedWithErrors);
        let failed: Vec<_> = report
            .failures
            .iter()
            .map(|failure| failure.stage)
            .collect();
        assert!(failed.contains(&Stage::Read), "{failed:?}");
        assert_eq!(report.done.files, 10);
        let lengths = (0..12).filter(|n| ![3, 7].contains(n));
        let bytes: u64 = lengths.clone().map(|n| n * 7 + 1).sum();
        assert_eq!(report.done.bytes, bytes);
        let left: Vec<_> = lengths.map(|n| name(usize::try_from(n).unwrap())).collect();
        assert_eq!(names(&f.dst), left);
        assert_eq!(temp_files(&f.dst), Vec::<String>::new());
    });
}

/// The disk may have been full of the others of the group, and one that could not be written out may
/// be the next time: each is copied by itself before anybody hears of it.
#[test]
fn a_file_the_group_had_no_luck_with_is_copied_by_itself() {
    let faults: [&[Fault]; 4] = [
        &[Fault::DiskFull { file: 4, after: 3 }],
        &[Fault::FailFinish { file: 4 }],
        &[Fault::DriveHasCache, Fault::FailFlush { call: 0 }],
        &[
            Fault::DiskFull { file: 2, after: 1 },
            Fault::FailFinish { file: 0 },
        ],
    ];
    for faults in faults {
        on_each(faults, |f, disk| {
            let sources = files(f, 9);
            for options in [TransferOptions::default(), checked()] {
                assert_whole(&run_over(disk, &job(&sources, &f.dst, options)));
                assert_eq!(tree(&f.dst), tree(&f.src));
                assert_eq!(temp_files(&f.dst), Vec::<String>::new());
                for n in 0..9 {
                    std::fs::remove_file(f.dst.join(name(n))).unwrap();
                }
            }
        });
    }
}

/// A disk that stays full fails the file as it does a file that is copied by itself.
#[test]
fn a_disk_that_is_full_is_told_of_once_for_each_file() {
    for medium in MEDIA {
        let f = fx();
        let sources = files(&f, 5);
        // The first two fit, with 1 and 8 bytes, and none of the others does.
        let (under, bytes) = (v(&f.dst), 9);
        let room = Fault::Room { under, bytes };
        let disk = FaultyProvider::local(vec![room, Fault::Medium(medium)]);
        let report = run_over(&disk, &job(&sources, &f.dst, TransferOptions::default()));
        let kinds: Vec<_> = report.failures.iter().map(|failure| failure.kind).collect();
        assert_eq!(kinds, [ErrorKind::StorageFull; 3]);
        assert_eq!((report.done.files, names(&f.dst).len()), (2, 2));
        assert_eq!(temp_files(&f.dst), Vec::<String>::new());
    }
}

/// What was written wrong is written again; told of as for a file that is copied by itself.
#[test]
fn a_file_that_reads_back_wrong_is_made_again() {
    on_each(&[Fault::ReadBackOther { times: 1 }], |f, disk| {
        let sources = files(f, 6);
        let report = run_over(disk, &job(&sources, &f.dst, checked()));
        assert_eq!(
            (report.outcome, report.done),
            (Outcome::Completed, report.planned)
        );
        let warned: Vec<_> = report
            .warnings
            .iter()
            .map(|warning| warning.reason.clone())
            .collect();
        assert_eq!(warned, [Some(FailureReason::CopiedAgain)]);
        assert_eq!(tree(&f.dst), tree(&f.src));
        assert_eq!(disk.opened_writes(), 7);
    });
    on_each(&[Fault::ReadBackOther { times: 100 }], |f, disk| {
        let sources = files(f, 3);
        let report = run_over(disk, &job(&sources, &f.dst, checked()));
        assert_eq!(report.done.files + report.done.bytes, 0);
        let reasons = report.failures.iter().map(|failure| failure.reason.clone());
        let reasons: Vec<_> = reasons.collect();
        assert_eq!(reasons, vec![Some(FailureReason::NotTheSame); 3]);
        // Each is tried three times, the one in the group among them.
        assert_eq!(disk.opened_writes(), 9);
        assert_eq!(names(&f.dst), Vec::<String>::new());
    });
}

/// A job that stops on an error has done what comes before it, and nothing that comes after.
#[test]
fn a_job_that_stops_has_the_files_before_that() {
    let faults = [
        (
            Fault::FailRead {
                name: "005.txt".into(),
            },
            false,
        ),
        // This one shows before the others are written.
        (
            Fault::FailStat {
                name: "005.txt".into(),
            },
            true,
        ),
    ];
    for (fault, at_target) in faults {
        on_each(&[fault], |f, disk| {
            let sources = files(f, 12);
            let options = TransferOptions {
                errors: ErrorPolicy::Abort,
                ..TransferOptions::default()
            };
            let mut items: Vec<_> = sources
                .iter()
                .map(|source| item(source, &f.dst.join(source.file_name().unwrap())))
                .collect();
            if at_target {
                // Its source is planned, and nobody can tell what is at its target.
                items[5] = item(&sources[5], &f.dst.join("005.txt"));
                std::fs::rename(&sources[5], f.src.join("other")).unwrap();
                items[5].source = v(f.src.join("other"));
            }
            let report = run_over(disk, &transfer(items, options));
            assert_eq!(report.outcome, Outcome::Aborted);
            assert_eq!((report.failures.len(), report.done.files), (1, 5));
            let before: Vec<_> = (0..5).map(name).collect();
            assert_eq!(names(&f.dst), before);
            assert_eq!(temp_files(&f.dst), Vec::<String>::new());
        });
    }
}

fn item(source: &Path, target: &Path) -> TransferItem {
    TransferItem {
        source: v(source),
        target: v(target),
    }
}

fn transfer(items: Vec<TransferItem>, options: TransferOptions) -> JobSpec {
    JobSpec::Transfer(TransferSpec {
        mode: TransferMode::Copy,
        items,
        options,
        retried: false,
        to_open: false,
        resumes: None,
    })
}

/// A name that a file of the group is about to get is taken.
#[test]
fn no_file_takes_the_name_another_is_about_to_get() {
    on_each(&[], |f, disk| {
        std::fs::write(f.dst.join("a.txt"), "old").unwrap();
        let numbered = |n: u32| {
            let name = if cfg!(target_os = "macos") {
                format!("a {n}.txt")
            } else {
                format!("a ({n}).txt")
            };
            (f.src.join(&name), name)
        };
        let (second, second_name) = numbered(2);
        std::fs::write(&second, "second").unwrap();
        std::fs::write(f.src.join("a.txt"), "new").unwrap();
        let sources = [second, f.src.join("a.txt")];
        let ask = TransferOptions {
            conflict: ConflictPolicy::Ask,
            ..TransferOptions::default()
        };
        let rename = ConflictAnswer {
            action: ConflictAction::Rename,
            apply_to_all: false,
        };
        // It is asked about once.
        let resolver = ScriptedResolver::new().on_conflict(rename);
        let report = run_on(&job(&sources, &f.dst, ask), &disk.vfs(), &resolver);
        assert_whole(&report);
        assert_eq!(resolver.calls().len(), 1);
        let read = |name: &str| std::fs::read_to_string(f.dst.join(name)).unwrap();
        assert_eq!(read("a.txt"), "old");
        assert_eq!(read(&second_name), "second");
        assert_eq!(read(&numbered(3).1), "new");
    });
}

/// One item is copied to where another one is copied from.
#[test]
fn an_item_that_is_made_by_the_job_is_read_as_it_is_then() {
    on_each(&[], |f, disk| {
        let (first, second) = (f.dst.join("first"), f.dst.join("second"));
        write_tree(
            &f.root,
            &[("src/new", "new"), ("dst/first", "old!"), ("dst/t/", "")],
        );
        write_tree(&f.root, &[("src/deep", "deep"), ("other/", "")]);
        let items = vec![
            item(&f.src.join("new"), &first),
            item(&first, &second),
            item(&f.src.join("deep"), &f.dst.join("t/deep")),
            item(&f.dst.join("t"), &f.root.join("other/t")),
        ];
        let options = TransferOptions {
            conflict: ConflictPolicy::Overwrite,
            ..TransferOptions::default()
        };
        let report = run_over(disk, &transfer(items, options));
        assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
        assert_eq!(std::fs::read(&first).unwrap(), b"new");
        assert_eq!(std::fs::read(&second).unwrap(), b"new");
        assert_eq!(std::fs::read(f.root.join("other/t/deep")).unwrap(), b"deep");
    });
}

/// A file that takes the place of another does so when it is whole.
#[test]
fn what_is_replaced_stays_until_the_file_is_there() {
    let faults = [Fault::FailRead {
        name: "001.txt".into(),
    }];
    on_each(&faults, |f, disk| {
        let sources = files(f, 4);
        for n in 0..4 {
            std::fs::write(f.dst.join(name(n)), format!("old {n}")).unwrap();
        }
        let options = TransferOptions {
            conflict: ConflictPolicy::Overwrite,
            ..TransferOptions::default()
        };
        let report = run_over(disk, &job(&sources, &f.dst, options));
        assert_eq!((report.failures.len(), report.done.files), (1, 3));
        assert_eq!(std::fs::read(f.dst.join("001.txt")).unwrap(), b"old 1");
        assert_eq!(std::fs::read(f.dst.join("002.txt")).unwrap(), pattern(15));
        let Some(UndoRecord::Copied { overwritten, .. }) = report.undo else {
            panic!("{:?}", report.undo);
        };
        assert_eq!(overwritten, 3);
    });
}

#[test]
fn a_cancelled_group_leaves_nothing() {
    on_each(&[Fault::Hold { file: 5 }], |f, disk| {
        let sources = files(f, 10);
        let (vfs, control) = (disk.vfs(), Control::new());
        let job = job(&sources, &f.dst, TransferOptions::default());
        let report = std::thread::scope(|scope| {
            let running = scope.spawn(|| {
                let env = ExecEnv::new(&vfs, &NonInteractive).control(control.clone());
                execute(JobId::generate(), &job, &env)
            });
            assert!(disk.wait_held(WAIT));
            control.cancel();
            disk.release();
            running.join().unwrap()
        });
        assert_eq!(report.outcome, Outcome::Cancelled);
        assert_eq!((report.done.files, report.done.bytes), (0, 0));
        assert_eq!((report.failures.len(), report.undo), (0, None));
        assert_eq!(names(&f.dst), Vec::<String>::new());
        assert_eq!(temp_files(&f.dst), Vec::<String>::new());
    });
}

#[test]
fn a_paused_group_goes_on() {
    on_each(&[Fault::Hold { file: 5 }], |f, disk| {
        let sources = files(f, 60);
        let (vfs, control) = (disk.vfs(), Control::new());
        let job = job(&sources, &f.dst, checked());
        let report = std::thread::scope(|scope| {
            let running = scope.spawn(|| {
                let env = ExecEnv::new(&vfs, &NonInteractive).control(control.clone());
                execute(JobId::generate(), &job, &env)
            });
            assert!(disk.wait_held(WAIT));
            control.pause();
            disk.release();
            std::thread::sleep(Duration::from_millis(50));
            let named = names(&f.dst).len() - temp_files(&f.dst).len();
            control.resume();
            assert_eq!(named, 0);
            running.join().unwrap()
        });
        assert_whole(&report);
        assert_eq!(tree(&f.dst), tree(&f.src));
    });
}

/// A panic in a hand ends the job as one in its own thread does, and what was written goes.
#[test]
fn a_panic_ends_the_job_and_leaves_nothing_half_done() {
    on_each(&[Fault::Panic { file: 3 }], |f, disk| {
        let sources = files(f, 9);
        let report = run_over(disk, &job(&sources, &f.dst, TransferOptions::default()));
        assert_eq!(report.outcome, Outcome::Aborted);
        let why = &report.failures.last().unwrap().message;
        assert!(why.contains("injected panic"), "{why}");
        assert_eq!(temp_files(&f.dst), Vec::<String>::new());
    });
}

#[test]
fn a_group_whose_drive_went_away_is_copied_when_that_is_back() {
    for medium in MEDIA {
        // At a byte count within the first group, and at one in a later one.
        for after in [900, 60_000] {
            let f = fx();
            let sources = files(&f, 150);
            let disk = FaultyProvider::local(vec![
                Fault::Medium(medium),
                Fault::Drive {
                    under: v(&f.dst),
                    after: Some(after),
                },
            ]);
            let times = Cell::new(0);
            let on_event = |event| {
                if let ExecEvent::Away(Some(_)) = event {
                    times.set(times.get() + 1);
                    disk.plug_in();
                }
            };
            let vfs = disk.vfs();
            let env = ExecEnv::new(&vfs, &NonInteractive)
                .patience(Patience {
                    look: Duration::from_millis(10),
                    settle: Duration::from_millis(400),
                })
                .on_event(&on_event);
            let job = job(&sources, &f.dst, TransferOptions::default());
            let report = execute(JobId::generate(), &job, &env);
            assert_whole(&report);
            assert_eq!(times.get(), 1);
            assert_eq!(tree(&f.dst), tree(&f.src));
            assert_eq!(temp_files(&f.dst), Vec::<String>::new());
        }
    }
}

/// The progress never goes back while all goes well, and it moves while a group is written.
#[test]
fn the_progress_goes_on_and_ends_where_it_should() {
    on_each(&[], |f, disk| {
        let sources: Vec<_> = (0..64)
            .map(|n| {
                let path = f.src.join(name(n));
                std::fs::write(&path, pattern((3 << 20) + n as u64)).unwrap();
                path
            })
            .collect();
        let told = RefCell::new(Vec::new());
        let on_event = |event| {
            if let ExecEvent::Progress(progress) = event {
                told.borrow_mut()
                    .push((progress.done.files, progress.done.bytes));
            }
        };
        let vfs = disk.vfs();
        let env = ExecEnv::new(&vfs, &NonInteractive).on_event(&on_event);
        for options in [TransferOptions::default(), checked()] {
            let report = execute(JobId::generate(), &job(&sources, &f.dst, options), &env);
            assert_whole(&report);
            let mut told = told.borrow_mut();
            assert!(told.is_sorted(), "{told:?}");
            assert!(told.len() > 64, "a file of several chunks is told of");
            told.clear();
            for n in 0..64 {
                std::fs::remove_file(f.dst.join(name(n))).unwrap();
            }
        }
    });
}

/// What is no file goes its own way, in its turn, and is no end of the group.
#[cfg(unix)]
#[test]
fn links_and_odd_items_go_among_the_files() {
    on_each(&[Fault::DriveHasCache], |f, disk| {
        write_tree(&f.src, &[("t/", ""), ("t/a", "a"), ("t/c", "c")]);
        for n in 0..20 {
            std::fs::write(f.src.join("t").join(name(n)), "x").unwrap();
            let link = f.src.join(format!("t/{n:03}"));
            std::os::unix::fs::symlink(name(n), link).unwrap();
        }
        std::os::unix::fs::symlink("a", f.src.join("t/b")).unwrap();
        let report = run_over(disk, &job(&[f.src.join("t")], &f.dst, checked()));
        assert_whole(&report);
        assert_eq!(tree(&f.dst), tree(&f.src));
        assert!(disk.flushes() < 10, "{}", disk.flushes());

        std::fs::remove_dir_all(f.dst.join("t")).unwrap();
        let socket = f.src.join("t/s");
        let _held = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        // A link that finds its name taken gets the next one that is free, and not the one that a
        // file of the group is about to have.
        let numbered = if cfg!(target_os = "macos") {
            "l 2"
        } else {
            "l (2)"
        };
        std::fs::write(f.dst.join("l"), "old").unwrap();
        std::fs::write(f.src.join(numbered), "second").unwrap();
        std::os::unix::fs::symlink("a", f.src.join("l")).unwrap();
        let sources = [f.src.join("t"), f.src.join("l"), f.src.join(numbered)];
        let options = TransferOptions {
            conflict: ConflictPolicy::AutoRename,
            ..checked()
        };
        let report = run_over(disk, &job(&sources, &f.dst, options));
        let reasons: Vec<_> = report
            .failures
            .iter()
            .map(|failure| &failure.reason)
            .collect();
        assert_eq!(reasons, [&Some(FailureReason::NotARegularFile)]);
        assert_eq!(report.done.files, 45);
        assert_eq!(std::fs::read(f.dst.join("l")).unwrap(), b"old");
        assert_eq!(std::fs::read(f.dst.join(numbered)).unwrap(), b"second");
        assert_eq!(names(&f.dst).len(), 1 + 43 + 3);
    });
}

#[test]
fn an_empty_file_is_copied_too() {
    on_each(&[], |f, disk| {
        let sources: Vec<_> = (0..3)
            .map(|n| {
                std::fs::write(f.src.join(name(n)), "").unwrap();
                f.src.join(name(n))
            })
            .collect();
        for options in [TransferOptions::default(), checked()] {
            let to = f.dst.join(format!("{:?}", options.verify));
            std::fs::create_dir(&to).unwrap();
            assert_whole(&run_over(disk, &job(&sources, &to, options)));
            assert_eq!(names(&to).len(), 3);
        }
    });
}

/// [`on_each`], with the target on another disk than the source.
fn on_two(faults: &[Fault], test: impl Fn(&Fx, &Arc<FaultyProvider>)) {
    for medium in MEDIA {
        let f = fx();
        let mut faults = faults.to_vec();
        faults.push(Fault::Medium(medium));
        faults.push(Fault::CrossDevice);
        faults.push(Fault::OtherVolume { under: v(&f.dst) });
        test(&f, &FaultyProvider::local(faults));
    }
}

/// A move, which has to copy to another disk.
fn moving(sources: &[PathBuf], to: &Path, options: TransferOptions) -> JobSpec {
    spec(TransferMode::Move, sources, to, options)
}

/// Runs `job` until `disk` holds it, does `meanwhile`, and lets it go on.
fn run_held(
    disk: &Arc<FaultyProvider>,
    job: &JobSpec,
    control: &Control,
    meanwhile: impl FnOnce(),
) -> JobReport {
    let vfs = disk.vfs();
    std::thread::scope(|scope| {
        let running = scope.spawn(|| {
            let env = ExecEnv::new(&vfs, &NonInteractive).control(control.clone());
            execute(JobId::generate(), job, &env)
        });
        assert!(disk.wait_held(WAIT));
        meanwhile();
        disk.release();
        running.join().unwrap()
    })
}

#[test]
fn a_tree_of_small_files_is_moved_and_can_come_back() {
    let faults = [Fault::DriveHasCache];
    on_two(&faults, |f, disk| {
        for folder in 0..6 {
            let deep = f.src.join(format!("t/{folder}/deep"));
            std::fs::create_dir_all(&deep).unwrap();
            for n in 0..30 {
                std::fs::write(deep.join(name(n)), pattern(n as u64 * 997)).unwrap();
                std::fs::write(deep.join("..").join(name(n)), "x").unwrap();
            }
            std::fs::create_dir(deep.join("empty")).unwrap();
            set_mtime(&deep, 1_000 + folder);
            set_mtime(&deep.join(".."), 2_000 + folder);
        }
        let whole = tree(&f.src);
        for options in [TransferOptions::default(), checked()] {
            let before = disk.flushes();
            let report = run_over(disk, &moving(&[f.src.join("t")], &f.dst, options));
            assert_whole(&report);
            assert_eq!(report.done.files, 360);
            assert_eq!(tree(&f.dst), whole);
            assert_eq!(names(&f.src), Vec::<String>::new());
            for folder in 0..6 {
                let deep = f.dst.join(format!("t/{folder}/deep"));
                assert_eq!(mtime(&deep), at(1_000 + folder));
                assert_eq!(mtime(&deep.join("..")), at(2_000 + folder));
            }
            let flushes = disk.flushes() - before;
            assert!((1..=60).contains(&flushes), "{flushes}");
            assert_eq!(report.outputs, [v(f.dst.join("t"))]);

            let undo = run_over(disk, &JobSpec::Undo(report.undo.unwrap()));
            assert_eq!(undo.outcome, Outcome::Completed, "{undo:?}");
            assert_eq!(tree(&f.src), whole);
            assert_eq!(names(&f.dst), Vec::<String>::new());
        }
    });
}

/// After a power loss a source that went must have its copy, under its name. That is waited for once for
/// each folder of a group, and not once for each file.
#[test]
fn no_source_goes_before_its_copy_has_its_name_on_the_disk() {
    on_two(&[], |f, disk| {
        let sources = files(f, 90);
        assert_whole(&run_over(
            disk,
            &moving(&sources, &f.dst, TransferOptions::default()),
        ));
        let did = disk.did();
        let at = |what: &Did| did.iter().position(|did| did == what).unwrap();
        let synced = Did::Synced(v(&f.dst));
        for source in &sources {
            let target = f.dst.join(source.file_name().unwrap());
            let (named, gone) = (at(&Did::Named(v(target))), at(&Did::Deleted(v(source))));
            assert!(did[named..gone].contains(&synced), "{named} {gone}");
        }
        let times = did.iter().filter(|did| **did == synced).count();
        assert!((1..30).contains(&times), "{times}");
    });
}

/// What another program writes while the group is copied is not lost, and the folders above it stay.
#[test]
fn a_source_that_changed_meanwhile_stays() {
    let faults = [Fault::Hold { file: 6 }];
    on_two(&faults, |f, disk| {
        for folder in ["t/a", "t/b"] {
            std::fs::create_dir_all(f.src.join(folder)).unwrap();
            for n in 0..5 {
                std::fs::write(f.src.join(folder).join(name(n)), "as it was").unwrap();
            }
        }
        // The files of whichever folder is listed first are written before the hold.
        let grown = |folder: &str| {
            let path = f.src.join(folder).join(name(2));
            let mut file = std::fs::File::options().append(true).open(path).unwrap();
            file.write_all(b", and more").unwrap();
        };
        let job = moving(&[f.src.join("t")], &f.dst, TransferOptions::default());
        let report = run_held(disk, &job, &Control::new(), || {
            grown("t/a");
            grown("t/b");
        });
        assert_eq!(report.outcome, Outcome::CompletedWithErrors);
        assert_ne!(report.failures, []);
        for failure in &report.failures {
            assert_eq!(failure.reason, Some(FailureReason::ChangedWhileMoved));
        }
        let mut stayed = 0;
        for folder in ["t/a", "t/b"] {
            let path = f.src.join(folder).join(name(2));
            let target = f.dst.join(folder).join(name(2));
            if path.exists() {
                stayed += 1;
                assert_eq!(std::fs::read(&path).unwrap(), b"as it was, and more");
                assert_eq!(names(&f.src.join(folder)), [name(2)]);
            } else {
                // It was read after it had grown.
                assert_eq!(std::fs::read(target).unwrap(), b"as it was, and more");
                assert!(!f.src.join(folder).exists());
            }
        }
        assert_eq!(stayed, report.failures.len());
        assert_eq!(temp_files(&f.dst), Vec::<String>::new());
    });
}

/// A folder goes only when all that was in it has gone.
#[test]
fn a_folder_with_a_file_that_stayed_stays() {
    let read = Fault::FailRead {
        name: "007.txt".into(),
    };
    let delete = Fault::FailDelete {
        name: "007.txt".into(),
    };
    for (fault, stage, done) in [(read, Stage::Read, 29), (delete, Stage::DeleteSource, 30)] {
        on_two(&[fault], |f, disk| {
            for (folder, from) in [("t/a", 0), ("t/b", 10), ("t", 20)] {
                std::fs::create_dir_all(f.src.join(folder)).unwrap();
                for n in from..from + 10 {
                    std::fs::write(f.src.join(folder).join(name(n)), "x").unwrap();
                }
            }
            let job = moving(&[f.src.join("t")], &f.dst, TransferOptions::default());
            let report = run_over(disk, &job);
            assert_eq!(report.outcome, Outcome::CompletedWithErrors);
            let failed: Vec<_> = report.failures.iter().map(|failed| failed.stage).collect();
            assert_eq!((&*failed, report.done.files), (&[stage][..], done));
            assert_eq!(names(&f.src), ["t", "t/a", "t/a/007.txt"]);
            assert!(f.dst.join("t/b/010.txt").exists());
            let Some(UndoRecord::Moved {
                moves,
                removed_dirs,
                ..
            }) = report.undo
            else {
                panic!("{:?}", report.undo);
            };
            assert_eq!(moves.len(), 29);
            assert_eq!(removed_dirs, [v(f.src.join("t/b"))]);
        });
    }
}

/// A move that stops has moved what comes before that, all of it, and nothing that comes after.
#[test]
fn a_move_that_stops_leaves_every_file_in_one_place() {
    let read = Fault::FailRead {
        name: "005.txt".into(),
    };
    let options = TransferOptions {
        errors: ErrorPolicy::Abort,
        ..TransferOptions::default()
    };
    on_two(&[read], |f, disk| {
        let sources = files(f, 12);
        let report = run_over(disk, &moving(&sources, &f.dst, options));
        assert_eq!(report.outcome, Outcome::Aborted);
        assert_eq!((report.failures.len(), report.done.files), (1, 5));
        assert_eq!(names(&f.dst), (0..5).map(name).collect::<Vec<_>>());
        assert_eq!(names(&f.src), (5..12).map(name).collect::<Vec<_>>());
    });
    // One that cannot be given its name stops the job with the ones before it in two places: they go.
    let rename = Fault::FailRename { call: 12 + 5 };
    on_two(&[rename], |f, disk| {
        let sources = files(f, 12);
        let report = run_over(disk, &moving(&sources, &f.dst, options));
        assert_eq!(report.outcome, Outcome::Aborted);
        assert_eq!((report.failures.len(), report.done.files), (1, 5));
        assert_eq!(names(&f.dst), (0..5).map(name).collect::<Vec<_>>());
        assert_eq!(names(&f.src), (5..12).map(name).collect::<Vec<_>>());
    });
    // One that cannot be taken away stops it too; the others of its group have their names by then.
    let delete = Fault::FailDelete {
        name: "005.txt".into(),
    };
    on_two(&[delete], |f, disk| {
        let sources = files(f, 12);
        let report = run_over(disk, &moving(&sources, &f.dst, options));
        assert_eq!(report.outcome, Outcome::Aborted);
        assert_eq!((report.failures.len(), report.done.files), (1, 12));
        assert_eq!(names(&f.dst).len(), 12);
        assert_eq!(names(&f.src), [name(5)]);
    });
    on_two(&[Fault::Hold { file: 5 }], |f, disk| {
        let sources = files(f, 12);
        let job = moving(&sources, &f.dst, TransferOptions::default());
        let control = Control::new();
        let report = run_held(disk, &job, &control, || control.cancel());
        assert_eq!(report.outcome, Outcome::Cancelled);
        assert_eq!((names(&f.dst).len(), names(&f.src).len()), (0, 12));
        assert_eq!(report.undo, None);
    });
}

/// An item that is in another one, or has another one in it, is read as the one before it left it.
#[test]
fn what_is_in_another_item_is_moved_once() {
    on_two(&[], |f, disk| {
        write_tree(
            &f.src,
            &[("t/", ""), ("t/a/", ""), ("t/a/x", "x"), ("t/b", "b")],
        );
        let (outer, inner) = (f.src.join("t"), f.src.join("t/a/x"));
        let job = moving(
            &[inner.clone(), outer.clone()],
            &f.dst,
            TransferOptions::default(),
        );
        assert_eq!(run_over(disk, &job).failures, []);
        assert_eq!(names(&f.dst), ["t", "t/a", "t/b", "x"]);
        assert_eq!(names(&f.src), Vec::<String>::new());
    });
    on_two(&[], |f, disk| {
        write_tree(
            &f.src,
            &[("t/", ""), ("t/a/", ""), ("t/a/x", "x"), ("t/b", "b")],
        );
        let (outer, inner) = (f.src.join("t"), f.src.join("t/a/x"));
        let job = moving(&[outer, inner], &f.dst, TransferOptions::default());
        let report = run_over(disk, &job);
        let kinds: Vec<_> = report.failures.iter().map(|failed| failed.kind).collect();
        assert_eq!(kinds, [ErrorKind::NotFound]);
        assert_eq!(names(&f.dst), ["t", "t/a", "t/a/x", "t/b"]);
        assert_eq!(names(&f.src), Vec::<String>::new());
    });
}

/// Where nothing tells that the target folder is the source's own under another path, the copy is found
/// next to its source before it gets a name, and nothing goes.
#[cfg(unix)]
#[test]
fn a_group_is_not_moved_onto_itself() {
    let faults = [Fault::NoIdentity];
    on_two(&faults, |f, disk| {
        let sources = files(f, 6);
        let whole = tree(&f.src);
        let same = f.root.join("same");
        std::os::unix::fs::symlink(&f.src, &same).unwrap();
        let options = TransferOptions {
            conflict: ConflictPolicy::AutoRename,
            ..TransferOptions::default()
        };
        let report = run_over(disk, &moving(&sources, &same, options));
        assert_eq!(report.failures.len(), 6);
        for failure in &report.failures {
            assert_eq!(failure.stage, Stage::Commit);
        }
        assert_eq!(tree(&f.src), whole);
    });
}

/// Links go among the files, and only the links.
#[cfg(unix)]
#[test]
fn links_are_moved_among_the_files() {
    let faults = [Fault::DriveHasCache];
    on_two(&faults, |f, disk| {
        std::fs::create_dir(f.src.join("t")).unwrap();
        for n in 0..20 {
            std::fs::write(f.src.join("t").join(name(n)), "x").unwrap();
            std::os::unix::fs::symlink(name(n), f.src.join(format!("t/{n:03}"))).unwrap();
        }
        let whole = tree(&f.src);
        let report = run_over(disk, &moving(&[f.src.join("t")], &f.dst, checked()));
        assert_whole(&report);
        assert_eq!(tree(&f.dst), whole);
        assert_eq!(names(&f.src), Vec::<String>::new());
        assert!(disk.flushes() < 10, "{}", disk.flushes());
    });
}

/// A drive that goes away between the names and the deletes, or before: nothing is lost, and all of it
/// is moved once the drive is back.
#[test]
fn a_moved_group_whose_drive_went_away_is_moved_when_that_is_back() {
    for medium in MEDIA {
        for (after, faults) in [
            (Some(900), vec![]),
            (Some(60_000), vec![]),
            (None, vec![Fault::DriveGoesAtSyncDir]),
        ] {
            let f = fx();
            let sources = files(&f, 150);
            let whole = tree(&f.src);
            let drive = Fault::Drive {
                under: v(&f.dst),
                after,
            };
            let other = Fault::OtherVolume { under: v(&f.dst) };
            let usual = vec![Fault::Medium(medium), Fault::CrossDevice, other, drive];
            let disk = FaultyProvider::local([usual, faults].concat());
            let on_event = |event| {
                if let ExecEvent::Away(Some(_)) = event {
                    disk.plug_in();
                }
            };
            let vfs = disk.vfs();
            let env = ExecEnv::new(&vfs, &NonInteractive)
                .patience(Patience {
                    look: Duration::from_millis(10),
                    settle: Duration::from_millis(400),
                })
                .on_event(&on_event);
            let job = moving(&sources, &f.dst, TransferOptions::default());
            let report = execute(JobId::generate(), &job, &env);
            assert_whole(&report);
            assert_eq!(tree(&f.dst), whole);
            assert_eq!(names(&f.src), Vec::<String>::new());
        }
    }
}

/// Skips what it is asked about, and notes which files were at the target then.
struct Looking<'a> {
    at: &'a Path,
    seen: Mutex<Vec<Vec<String>>>,
}

impl Looking<'_> {
    fn look(&self) {
        let temps = temp_files(self.at);
        let mut there = names(self.at);
        there.retain(|name| !temps.contains(name));
        self.seen.lock().unwrap().push(there);
    }
}

impl Resolver for Looking<'_> {
    fn conflict(&self, job: JobId, conflict: &Conflict) -> ConflictAnswer {
        self.look();
        NonInteractive.conflict(job, conflict)
    }

    fn error(&self, job: JobId, failure: &ItemFailure) -> ErrorAnswer {
        self.look();
        NonInteractive.error(job, failure)
    }

    fn preflight(&self, job: JobId, issues: &[Issue]) -> PreflightAnswer {
        NonInteractive.preflight(job, issues)
    }
}

/// The user looks at the folder while a question is up: what was copied before it is there, under its
/// name.
#[test]
fn what_comes_before_a_question_is_done_by_then() {
    let read = Fault::FailRead {
        name: "004.txt".into(),
    };
    for (faults, conflict) in [(vec![read], false), (vec![], true)] {
        for mode in [TransferMode::Copy, TransferMode::Move] {
            on_two(&faults, |f, disk| {
                let sources = files(f, 8);
                if conflict {
                    std::fs::write(f.dst.join(name(4)), "old").unwrap();
                }
                let options = TransferOptions {
                    errors: ErrorPolicy::Ask,
                    conflict: ConflictPolicy::Ask,
                    ..TransferOptions::default()
                };
                let seen = Mutex::new(Vec::new());
                let resolver = Looking { at: &f.dst, seen };
                let report = run_on(
                    &spec(mode, &sources, &f.dst, options),
                    &disk.vfs(),
                    &resolver,
                );
                let before: Vec<_> = (0..if conflict { 5 } else { 4 }).map(name).collect();
                assert_eq!(*resolver.seen.lock().unwrap(), [before]);
                assert_eq!(report.done.files, 7);
                assert_eq!(names(&f.dst).len(), if conflict { 8 } else { 7 });
            });
        }
    }
}
