//! A drive or a network folder that goes away in the middle of a job: the job waits for it, and goes
//! on when it is back (XFER-10).

mod common;

use std::cell::Cell;
use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::*;
use rf_core::ErrorKind;
use rf_jobs::testkit::{
    Fault, FaultyProvider, shutdown_with_grace, temp_files, tree, wait_finished, wait_for,
    write_tree,
};
use rf_jobs::{
    Checkpoints, Control, DeleteMethod, DeleteSpec, EngineConfig, ErrorPolicy, ExecEnv, ExecEvent,
    JobEngine, JobEvent, JobId, JobReport, JobSpec, JobState, NonInteractive, Outcome, Patience,
    TransferMode, TransferOptions, Verify, execute,
};

const WAIT: Duration = Duration::from_secs(20);
const MIB: u64 = 1 << 20;
const LARGE: u64 = 4 * MIB + 123;
const HASTE: Patience = Patience {
    look: Duration::from_millis(10),
    settle: Duration::from_millis(400),
};

/// Pulled out by the write that takes what is on it past `after` bytes.
fn drive(under: &Path, after: u64) -> Fault {
    Fault::Drive {
        under: v(under),
        after: Some(after),
    }
}

/// Runs `job` over `disk`, calling `away` each time it begins to wait for a drive. Gives how often it
/// did.
fn run_away(
    disk: &Arc<FaultyProvider>,
    job: &JobSpec,
    control: &Control,
    away: &dyn Fn(),
) -> (JobReport, u32) {
    let times = Cell::new(0);
    let waits = Cell::new(false);
    let on_event = |event| {
        if let ExecEvent::Away(missing) = event {
            let begins = missing.is_some();
            assert_ne!(waits.replace(begins), begins, "told twice");
            if begins {
                times.set(times.get() + 1);
                away();
            }
        }
    };
    let vfs = disk.vfs();
    let env = ExecEnv::new(&vfs, &NonInteractive)
        .patience(HASTE)
        .control(control.clone())
        .on_event(&on_event);
    let report = execute(JobId::generate(), job, &env);
    assert!(!waits.get(), "it still waits at its end");
    (report, times.get())
}

/// The same, with a drive that is put back at once.
fn put_back(disk: &Arc<FaultyProvider>, job: &JobSpec) -> (JobReport, u32) {
    run_away(disk, job, &Control::new(), &|| disk.plug_in())
}

fn assert_whole(report: &JobReport) {
    assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
    assert_eq!((&*report.failures, &*report.warnings), (&[][..], &[][..]));
}

fn copy_of(f: &Fx, mode: TransferMode, sources: &[&str]) -> JobSpec {
    let sources: Vec<_> = sources.iter().map(|name| f.src.join(name)).collect();
    spec(mode, &sources, &f.dst, TransferOptions::default())
}

#[test]
fn a_copy_waits_for_its_drive_and_goes_on() {
    let f = fx();
    std::fs::write(f.src.join("a.bin"), pattern(LARGE)).unwrap();
    let disk = FaultyProvider::local(vec![drive(&f.dst, 3 * MIB + 10)]);
    let mut config =
        EngineConfig::new(disk.vfs(), Arc::new(NonInteractive)).with_journal(f.root.join("state"));
    config.checkpoints = Checkpoints {
        from: 2 * MIB,
        bytes: MIB,
        time: Duration::ZERO,
    };
    let (engine, events) = JobEngine::start(config);
    let id = engine.submit(copy_of(&f, TransferMode::Copy, &["a.bin"]));
    let away = |event: &JobEvent| matches!(event, JobEvent::State { state, .. } if *state == JobState::Away);
    wait_for(&events, WAIT, away);
    assert_eq!(engine.jobs()[0].state, JobState::Away);
    assert_eq!(temp_files(&f.dst).len(), 1);
    disk.plug_in();
    let report = wait_finished(&events, id, WAIT);
    assert_whole(&report);
    assert_eq!(report.done.bytes, LARGE);
    assert_eq!(disk.resumed(), [3 * MIB]);
    assert_eq!(std::fs::read(f.dst.join("a.bin")).unwrap(), pattern(LARGE));
    assert_eq!(temp_files(&f.dst), Vec::<String>::new());
    assert!(shutdown_with_grace(&engine, WAIT, WAIT));
}

#[test]
fn what_a_drive_did_not_keep_of_a_file_is_copied_again() {
    let f = fx();
    std::fs::write(f.src.join("a.bin"), pattern(LARGE)).unwrap();
    let disk = FaultyProvider::local(vec![drive(&f.dst, 3 * MIB)]);
    let job = copy_of(&f, TransferMode::Copy, &["a.bin"]);
    let lose = || {
        let temp = f.dst.join(&temp_files(&f.dst)[0]);
        std::fs::write(temp, b"nothing of it").unwrap();
        disk.plug_in();
    };
    let (report, times) = run_away(&disk, &job, &Control::new(), &lose);
    assert_whole(&report);
    assert_eq!(report.done.bytes, LARGE);
    assert_eq!((times, disk.resumed()), (1, vec![0]));
    assert_eq!(std::fs::read(f.dst.join("a.bin")).unwrap(), pattern(LARGE));
    assert_eq!(temp_files(&f.dst), Vec::<String>::new());
}

/// The drive goes before the name of a copy is on it, as a move is about to delete the source. When it
/// is back, the copy has no name there, or is not there at all.
#[test]
fn a_move_deletes_its_source_only_for_a_copy_that_is_there() {
    for verify in [Verify::No, Verify::Xxh3] {
        for keeps_the_bytes in [true, false] {
            let f = fx();
            write_tree(&f.src, &[("a.txt", "precious")]);
            let disk = FaultyProvider::local(vec![
                Fault::CrossDevice,
                Fault::Drive {
                    under: v(&f.dst),
                    after: None,
                },
                Fault::DriveGoesAtSyncDir,
            ]);
            let options = TransferOptions {
                verify,
                ..TransferOptions::default()
            };
            let job = spec(TransferMode::Move, &[f.src.join("a.txt")], &f.dst, options);
            let lose = || {
                let lost = f.root.join("lost");
                std::fs::rename(f.dst.join("a.txt"), &lost).unwrap();
                if keeps_the_bytes {
                    std::fs::rename(lost, f.dst.join("FOUND.000")).unwrap();
                }
                disk.plug_in();
            };
            let (report, times) = run_away(&disk, &job, &Control::new(), &lose);
            assert_whole(&report);
            assert_eq!((times, report.done.files, report.done.bytes), (1, 1, 8));
            assert_eq!(std::fs::read(f.dst.join("a.txt")).unwrap(), b"precious");
            assert_eq!(tree(&f.src).len(), 0);
            assert_eq!(temp_files(&f.dst), Vec::<String>::new());
        }
    }
}

/// What a drive had not written yet when it was pulled out is made again: folders, files, and the
/// names of files, whose content it had.
#[test]
fn what_a_drive_did_not_keep_of_what_was_done_is_made_again() {
    let copied = |what: &str| {
        let f = fx();
        write_tree(
            &f.src,
            &[
                ("t/", ""),
                ("t/deep/", ""),
                ("t/deep/1", "one"),
                ("t/2", "two"),
            ],
        );
        set_mtime(&f.src.join("t/deep"), 1_000);
        set_mtime(&f.src.join("t"), 2_000);
        // Too large to go with the others.
        std::fs::write(f.src.join("z.bin"), pattern(17 << 20)).unwrap();
        let disk = FaultyProvider::local(vec![drive(&f.dst, 3 * MIB)]);
        let job = copy_of(&f, TransferMode::Copy, &["t", "z.bin"]);
        let whole = tree(&f.src);
        let lose = || {
            let lost = f.dst.join(what);
            if lost.is_dir() {
                std::fs::remove_dir_all(lost).unwrap();
            } else if what == "t/2" {
                // It has the bytes, under the name they were written to: the first of the job, or
                // the second when the disk lists the folder beside it first.
                let mut listed = std::fs::read_dir(f.src.join("t")).unwrap();
                let first = listed.next().unwrap().unwrap().file_name();
                let last = &temp_files(&f.dst)[0];
                let end = last.rfind('-').unwrap() + 1;
                let temp = format!("{}{}.rfpart", &last[..end], u8::from(first != "2"));
                std::fs::rename(lost, f.dst.join("t").join(temp)).unwrap();
            } else {
                std::fs::remove_file(lost).unwrap();
            }
            disk.plug_in();
        };
        let (report, times) = run_away(&disk, &job, &Control::new(), &lose);
        assert_whole(&report);
        assert_eq!((times, report.done), (1, report.planned), "{what}");
        assert_eq!(tree(&f.dst), whole, "{what}");
        assert_eq!(temp_files(&f.dst), Vec::<String>::new(), "{what}");
        if std::fs::metadata(f.dst.join("t"))
            .unwrap()
            .created()
            .is_ok()
        {
            assert_eq!(mtime(&f.dst.join("t")), at(2_000), "{what}");
            assert_eq!(mtime(&f.dst.join("t/deep")), at(1_000), "{what}");
        }
        disk.opened_writes()
    };
    // Three files, and the large one gone on with.
    assert_eq!(copied("t/deep/1"), 5);
    assert_eq!(copied("t/2"), 5);
    assert_eq!(copied("t/deep"), 5);
    assert_eq!(copied("t"), 6);
}

/// Nothing of the new content follows the old one in one file.
#[test]
fn a_source_that_changed_while_the_job_waited_is_copied_anew() {
    for verify in [Verify::No, Verify::Xxh3] {
        let f = fx();
        let (a, mut new) = (f.src.join("a.bin"), pattern(LARGE));
        std::fs::write(&a, &new).unwrap();
        set_mtime(&a, 1_000);
        for byte in &mut new {
            *byte ^= 1;
        }
        let disk = FaultyProvider::local(vec![drive(&f.dst, 3 * MIB + 10)]);
        let options = TransferOptions {
            verify,
            ..TransferOptions::default()
        };
        let job = spec(
            TransferMode::Copy,
            std::slice::from_ref(&a),
            &f.dst,
            options,
        );
        let change = || {
            std::fs::write(&a, &new).unwrap();
            set_mtime(&a, 2_000);
            disk.plug_in();
        };
        let (report, _) = run_away(&disk, &job, &Control::new(), &change);
        assert_whole(&report);
        assert!(std::fs::read(f.dst.join("a.bin")).unwrap() == new);
        assert_eq!(mtime(&f.dst.join("a.bin")), at(2_000));
        assert_eq!(temp_files(&f.dst), Vec::<String>::new());
    }
}

#[test]
fn an_undo_waits_for_its_drive() {
    let f = fx();
    write_tree(&f.src, &[("a.txt", "a"), ("b.txt", "b")]);
    for mode in [TransferMode::Copy, TransferMode::Move] {
        let done = run(&copy_of(&f, mode, &["a.txt", "b.txt"]));
        assert_whole(&done);
        let disk = FaultyProvider::local(vec![
            Fault::Drive {
                under: v(&f.dst),
                after: None,
            },
            Fault::HoldAtStat {
                path: v(f.dst.join("b.txt")),
                call: 0,
            },
            Fault::TrashDeletesForGood,
        ]);
        let undo = JobSpec::Undo(done.undo.unwrap());
        let (report, times) = std::thread::scope(|scope| {
            let job = scope.spawn(|| put_back(&disk, &undo));
            assert!(disk.wait_held(WAIT));
            disk.unplug();
            disk.release();
            job.join().unwrap()
        });
        // Its warnings say that this trash keeps nothing.
        assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
        assert_eq!((times, &*report.failures), (1, &[][..]), "{mode:?}");
        assert_eq!((tree(&f.src).len(), tree(&f.dst).len()), (2, 0));
    }
}

/// Folders are made, taken away and made again on a drive that is pulled out in the middle: none of them
/// counts as gone, or as one that cannot be made.
#[test]
fn folders_wait_for_their_drive() {
    let f = fx();
    let mut job = JobSpec::MakeFolders {
        parent: v(&f.dst),
        names: vec!["a".into(), "b".into(), "c".into()],
    };
    for left in [3, 0, 3] {
        let disk = FaultyProvider::local(vec![
            Fault::Drive {
                under: v(&f.dst),
                after: None,
            },
            Fault::HoldAtStat {
                path: v(f.dst.join("b")),
                call: 0,
            },
        ]);
        let (report, times) = std::thread::scope(|scope| {
            let run = scope.spawn(|| put_back(&disk, &job));
            assert!(disk.wait_held(WAIT));
            disk.unplug();
            disk.release();
            run.join().unwrap()
        });
        assert_whole(&report);
        assert_eq!((times, report.skipped, report.done.dirs), (1, 0, 3));
        assert_eq!(tree(&f.dst).len(), left);
        job = JobSpec::Undo(report.undo.unwrap());
    }
}

#[test]
fn a_tree_is_copied_and_moved_whole_wherever_its_drive_is_pulled_out() {
    let names: Vec<String> = (0..12).map(|i| format!("t/{}/{i}.txt", i % 3)).collect();
    let text = "0123456789".repeat(100);
    let files: Vec<(&str, &str)> = names.iter().map(|name| (&**name, &*text)).collect();
    for mode in [TransferMode::Copy, TransferMode::Move] {
        for after in [0, 1, 999, 1000, 5500, 11_999] {
            let f = fx();
            write_tree(&f.src, &files);
            let whole = tree(&f.src);
            let disk = FaultyProvider::local(vec![Fault::CrossDevice, drive(&f.dst, after)]);
            let (report, times) = put_back(&disk, &copy_of(&f, mode, &["t"]));
            assert_whole(&report);
            assert_eq!(times, 1, "{mode:?} {after}");
            assert_eq!(tree(&f.dst), whole, "{mode:?} {after}");
            let left = usize::from(mode == TransferMode::Copy) * whole.len();
            assert_eq!(tree(&f.src).len(), left, "{mode:?} {after}");
        }
    }
}

#[test]
fn a_job_waits_for_the_drive_it_reads_from() {
    let f = fx();
    write_tree(&f.src, &[("a.bin", "first"), ("b.bin", "second")]);
    let disk = FaultyProvider::local(vec![
        Fault::Hold { file: 0 },
        Fault::Drive {
            under: v(&f.src),
            after: None,
        },
        Fault::CrossDevice,
    ]);
    let job = copy_of(&f, TransferMode::Move, &["a.bin", "b.bin"]);
    let (report, times) = std::thread::scope(|scope| {
        let job = scope.spawn(|| put_back(&disk, &job));
        assert!(disk.wait_held(WAIT));
        disk.unplug();
        disk.release();
        job.join().unwrap()
    });
    assert_whole(&report);
    assert_eq!(times, 1);
    assert_eq!(std::fs::read(f.dst.join("a.bin")).unwrap(), b"first");
    assert_eq!(std::fs::read(f.dst.join("b.bin")).unwrap(), b"second");
    assert_eq!(tree(&f.src).len(), 0);
}

#[test]
fn a_delete_waits_for_its_drive() {
    let f = fx();
    write_tree(&f.src, &[("a", "1"), ("b", "2")]);
    let disk = FaultyProvider::local(vec![Fault::Drive {
        under: v(&f.src),
        after: None,
    }]);
    let job = JobSpec::Delete(DeleteSpec {
        paths: vec![v(f.src.join("a")), v(f.src.join("b"))],
        method: DeleteMethod::Permanent,
        errors: ErrorPolicy::Continue,
        retried: false,
    });
    let vfs = disk.vfs();
    let times = Cell::new(0);
    // It is pulled out when the plan is made.
    let on_event = |event| match event {
        ExecEvent::Planned { .. } => disk.unplug(),
        ExecEvent::Away(Some(_)) => {
            times.set(times.get() + 1);
            assert_eq!(tree(&f.src).len(), 2);
            disk.plug_in();
        }
        _ => {}
    };
    let env = ExecEnv::new(&vfs, &NonInteractive);
    let env = env.patience(HASTE).on_event(&on_event);
    let report = execute(JobId::generate(), &job, &env);
    assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
    assert_eq!((times.get(), tree(&f.src).len()), (1, 0));
}

#[test]
fn a_job_that_waits_can_be_cancelled() {
    let f = fx();
    std::fs::write(f.src.join("a.bin"), pattern(LARGE)).unwrap();
    let disk = FaultyProvider::local(vec![Fault::CrossDevice, drive(&f.dst, MIB)]);
    let job = copy_of(&f, TransferMode::Move, &["a.bin"]);
    let control = Control::new();
    let (report, times) = run_away(&disk, &job, &control, &|| control.cancel());
    assert_eq!((report.outcome, times), (Outcome::Cancelled, 1));
    assert_eq!(report.failures, []);
    // The source is as it was. On the drive, which is not there, is only the temporary file.
    assert_eq!(std::fs::read(f.src.join("a.bin")).unwrap(), pattern(LARGE));
    assert_eq!(temp_files(&f.dst).len(), 1);
    assert_eq!(tree(&f.dst).len(), 1);
}

/// A server that does not even say that it is not there: looking for it takes forever, and the job is
/// cancelled at once all the same.
#[test]
fn a_look_that_gets_no_answer_does_not_hold_a_cancel_up() {
    let f = fx();
    std::fs::write(f.src.join("a.bin"), pattern(LARGE)).unwrap();
    let disk = FaultyProvider::local(vec![drive(&f.dst, MIB), Fault::DriveIsMute]);
    let job = copy_of(&f, TransferMode::Copy, &["a.bin"]);
    let control = Control::new();
    let begun = Instant::now();
    let report = std::thread::scope(|scope| {
        let job = scope.spawn(|| run_away(&disk, &job, &control, &|| {}).0);
        std::thread::sleep(Duration::from_millis(300));
        control.cancel();
        job.join().unwrap()
    });
    assert_eq!(report.outcome, Outcome::Cancelled);
    assert_eq!(report.failures, []);
    assert!(begun.elapsed() < Duration::from_secs(3));
    // Lets go of the threads that look.
    disk.plug_in();
}

#[test]
fn a_missing_file_is_no_lost_drive() {
    let f = fx();
    write_tree(&f.src, &[("a.bin", "first"), ("b.bin", "second")]);
    let disk = FaultyProvider::local(vec![
        Fault::Hold { file: 0 },
        Fault::Drive {
            under: v(&f.src),
            after: None,
        },
    ]);
    let job = copy_of(&f, TransferMode::Copy, &["a.bin", "b.bin"]);
    let (report, times) = std::thread::scope(|scope| {
        let job = scope.spawn(|| put_back(&disk, &job));
        assert!(disk.wait_held(WAIT));
        std::fs::remove_file(f.src.join("b.bin")).unwrap();
        disk.release();
        job.join().unwrap()
    });
    assert_eq!(report.outcome, Outcome::CompletedWithErrors);
    let kinds: Vec<_> = report.failures.iter().map(|failure| failure.kind).collect();
    assert_eq!((kinds, times), (vec![ErrorKind::NotFound], 0));
}

/// Copies `names`, reading which fails with the error `code` of the system on a drive that is there.
fn unreadable(names: &[&str], code: i32) -> (JobReport, u32, usize) {
    let f = fx();
    let files: Vec<(&str, &str)> = names.iter().map(|name| (*name, "content")).collect();
    write_tree(&f.src, &files);
    let fail = |name: &&str| Fault::FailReadAs {
        name: OsString::from(*name),
        code,
    };
    let disk = FaultyProvider::local(names.iter().map(fail).collect());
    let (report, times) = put_back(&disk, &copy_of(&f, TransferMode::Copy, names));
    assert_eq!(temp_files(&f.dst), Vec::<String>::new());
    assert_eq!(report.failures.len(), names.len());
    (report, times, disk.opened_writes())
}

/// The error of a disk with a bad spot is the one of a drive that is just being pulled out. It is
/// waited out once, not for each of the files a dying disk cannot read any more.
#[test]
fn a_bad_disk_is_waited_out_once() {
    let begun = Instant::now();
    // ERROR_IO_DEVICE, EIO.
    let code = if cfg!(windows) { 1117 } else { 5 };
    let (report, times, writes) = unreadable(&["a", "b", "c", "d", "e", "f"], code);
    assert!((HASTE.settle..HASTE.settle * 5).contains(&begun.elapsed()));
    assert_eq!((report.failures[0].kind, times), (ErrorKind::Other, 0));
    assert_eq!(writes, 6);
}

/// A drive that is there and says that it is not is asked again a few times, and then believed.
#[test]
fn a_drive_that_is_there_and_says_it_is_not_fails_in_the_end() {
    // ERROR_DEVICE_NOT_CONNECTED, ENXIO.
    let code = if cfg!(windows) { 1167 } else { 6 };
    let (report, times, writes) = unreadable(&["a"], code);
    assert_eq!(
        (report.failures[0].kind, times),
        (ErrorKind::Disconnected, 0)
    );
    assert_eq!(writes, 4);
}
