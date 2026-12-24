//! Joining the split letters of names as things are copied (I18N-04).

mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, SystemTime};

use common::*;
use rf_core::Os;
use rf_jobs::preflight::{Issue, IssueKind};
use rf_jobs::testkit::{
    Fault, FaultyProvider, Node, ScriptedResolver, shutdown_with_grace, tree, wait_finished,
    wait_for, write_tree,
};
use rf_jobs::{
    ConflictAction, ConflictAnswer, ConflictPolicy, CopyOf, DeleteCopiesSpec, EngineConfig,
    JobEngine, JobEvent, JobReport, JobSpec, NonInteractive, Outcome, PreflightAnswer, Resumes,
    Stage, TransferMode, TransferOptions, UndoRecord,
};
use rf_vfs::NameFolding;

const WAIT: Duration = Duration::from_secs(20);

/// `한글`, `폴더` and `사진` with their syllables split, as macOS writes them.
const HANGUL: &str = "\u{1112}\u{1161}\u{11ab}\u{1100}\u{1173}\u{11af}";
const FOLDER: &str = "\u{1111}\u{1169}\u{11af}\u{1103}\u{1165}";
const PHOTO: &str = "\u{1109}\u{1161}\u{110c}\u{1175}\u{11ab}";

fn joining(conflict: ConflictPolicy) -> TransferOptions {
    TransferOptions {
        conflict,
        compose: true,
        ..TransferOptions::default()
    }
}

fn job(f: &Fx, mode: TransferMode, items: &[PathBuf], conflict: ConflictPolicy) -> JobSpec {
    spec(mode, items, &f.dst, joining(conflict))
}

/// A disk whose file system calls itself `name`; the target is on another volume if `apart`.
fn disk(f: &Fx, name: &str, apart: bool, faults: &[Fault]) -> Arc<FaultyProvider> {
    let mut faults = faults.to_vec();
    faults.push(Fault::FsName(name.to_owned()));
    if apart {
        faults.push(Fault::CrossDevice);
        faults.push(Fault::OtherVolume { under: v(&f.dst) });
    }
    FaultyProvider::local(faults)
}

fn run_with(job: &JobSpec, disk: &Arc<FaultyProvider>) -> JobReport {
    let report = run_on(job, &disk.vfs(), &NonInteractive);
    assert_eq!(report.failures, [], "{report:?}");
    assert_eq!(report.issues, []);
    report
}

/// A folder with split names in two depths, and a file next to it.
fn split_items(f: &Fx) -> Vec<PathBuf> {
    write_tree(
        &f.src,
        &[
            (&format!("{FOLDER}/{PHOTO}/{HANGUL}.txt"), "1"),
            (&format!("{FOLDER}/a.txt"), "2"),
            (&format!("{HANGUL}.txt"), "3"),
        ],
    );
    vec![f.src.join(FOLDER), f.src.join(format!("{HANGUL}.txt"))]
}

fn names(f: &Fx) -> Vec<String> {
    tree(&f.dst).into_keys().collect()
}

const JOINED: [&str; 5] = [
    "폴더",
    "폴더/a.txt",
    "폴더/사진",
    "폴더/사진/한글.txt",
    "한글.txt",
];

fn split_names() -> [String; 5] {
    JOINED.map(|name| {
        name.replace("폴더", FOLDER)
            .replace("사진", PHOTO)
            .replace("한글", HANGUL)
    })
}

/// Whether the disk of the tests takes the two forms of a name for two names.
fn both_forms_fit() -> bool {
    !NameFolding::of(Os::CURRENT).ignores_form()
}

#[test]
fn a_copy_to_a_windows_disk_joins_names() {
    for name in ["NTFS", "ReFS", "FAT32", "exFAT", "smbfs"] {
        for mode in [TransferMode::Copy, TransferMode::Move] {
            let f = fx();
            let items = split_items(&f);
            let before = tree(&f.src);
            let disk = disk(&f, name, true, &[]);
            let report = run_with(&job(&f, mode, &items, ConflictPolicy::Ask), &disk);
            assert_eq!(report.outcome, Outcome::Completed);
            assert_eq!(names(&f), JOINED, "{name} {mode:?}");
            let outputs = ["폴더", "한글.txt"].map(|name| v(f.dst.join(name)));
            assert_eq!(report.outputs, outputs);
            assert_eq!(report.planned, report.done);
            // An undo of the move gives every item its old name back.
            if mode == TransferMode::Move {
                assert_eq!(tree(&f.src).len(), 0);
                let record: UndoRecord = report.undo.unwrap();
                let undone = run_on(&JobSpec::Undo(record), &disk.vfs(), &NonInteractive);
                assert_eq!(undone.failures, []);
                assert_eq!(names(&f), Vec::<String>::new());
            }
            assert_eq!(tree(&f.src), before);
        }
    }
}

#[test]
fn a_copy_to_another_disk_keeps_them() {
    for (name, compose) in [("apfs", true), ("ext4", true), ("NTFS", false)] {
        for mode in [TransferMode::Copy, TransferMode::Move] {
            let f = fx();
            let items = split_items(&f);
            let disk = disk(&f, name, true, &[]);
            let options = TransferOptions {
                compose,
                ..TransferOptions::default()
            };
            run_with(&spec(mode, &items, &f.dst, options), &disk);
            let mut kept = split_names();
            kept.sort();
            assert_eq!(names(&f), kept, "{name} {mode:?}");
        }
    }
}

/// A rename changes the place of an item and not its name, also where folders are merged.
#[test]
fn a_move_within_a_disk_keeps_them() {
    let f = fx();
    let items = split_items(&f);
    std::fs::create_dir(f.dst.join(FOLDER)).unwrap();
    let disk = disk(&f, "NTFS", false, &[]);
    run_with(
        &job(&f, TransferMode::Move, &items, ConflictPolicy::Overwrite),
        &disk,
    );
    let mut kept = split_names();
    kept.sort();
    assert_eq!(names(&f), kept);
}

/// A copy put next to its original is told from it by a number, not by the form of its letters.
#[test]
fn a_copy_next_to_its_original_gets_a_number() {
    let f = fx();
    let file = f.src.join(format!("{HANGUL}.txt"));
    std::fs::write(&file, "1").unwrap();
    let disk = disk(&f, "NTFS", false, &[]);
    let options = joining(ConflictPolicy::AutoRename);
    run_with(&spec(TransferMode::Copy, &[file], &f.src, options), &disk);
    let there: Vec<String> = tree(&f.src).into_keys().collect();
    assert_eq!(there.len(), 2, "{there:?}");
    assert!(
        there.iter().all(|name| name.starts_with(HANGUL)),
        "{there:?}"
    );
}

/// The items `한글.txt` in both forms, in a folder or not.
fn both_forms(f: &Fx, in_a_folder: bool) -> Vec<PathBuf> {
    let split = format!("{HANGUL}.txt");
    let files = [("한글.txt", "whole"), (&*split, "split")];
    if in_a_folder {
        let within = files.map(|(name, text)| (format!("both/{name}"), text));
        write_tree(
            &f.src,
            &[(&within[0].0, within[0].1), (&within[1].0, within[1].1)],
        );
        vec![f.src.join("both")]
    } else {
        write_tree(&f.src, &files);
        files.map(|(name, _)| f.src.join(name)).to_vec()
    }
}

/// What a run left that was asked for at `since`, and wrote nothing about what it did.
fn cut_off(since: SystemTime) -> Resumes {
    Resumes {
        since,
        named: Vec::new(),
        partials: Vec::new(),
        places: Vec::new(),
        unswept: Vec::new(),
    }
}

/// The texts of the files at the target, in the order of the texts.
fn texts(f: &Fx, in_a_folder: bool) -> Vec<String> {
    let folder = if in_a_folder {
        f.dst.join("both")
    } else {
        f.dst.clone()
    };
    let mut texts: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect();
    texts.sort();
    texts
}

/// Two items whose names become one: a name that is taken, as any other. What the job has put there
/// itself is never overwritten because the policy says so.
#[test]
fn two_forms_that_become_one_meet_the_rule() {
    if !both_forms_fit() {
        return;
    }
    for in_a_folder in [false, true] {
        for mode in [TransferMode::Copy, TransferMode::Move] {
            for conflict in [ConflictPolicy::Overwrite, ConflictPolicy::AutoRename] {
                let f = fx();
                let items = both_forms(&f, in_a_folder);
                let disk = disk(&f, "NTFS", true, &[]);
                run_with(&job(&f, mode, &items, conflict), &disk);
                assert_eq!(
                    texts(&f, in_a_folder),
                    ["split", "whole"],
                    "{mode:?} {conflict:?} {in_a_folder}"
                );
            }
            // One of them stays where it is.
            let f = fx();
            let items = both_forms(&f, in_a_folder);
            let disk = disk(&f, "NTFS", true, &[]);
            let report = run_with(&job(&f, mode, &items, ConflictPolicy::Skip), &disk);
            assert_eq!(report.skipped, 1);
            let there = texts(&f, in_a_folder);
            assert_eq!(there.len(), 1);
            if mode == TransferMode::Move {
                let is_file = |node: &Node| matches!(node, Node::File(_));
                assert_eq!(tree(&f.src).into_values().filter(is_file).count(), 1);
            }
            // The question names both.
            let f = fx();
            let items = both_forms(&f, in_a_folder);
            let disk = self::disk(&f, "NTFS", true, &[]);
            let asked =
                ScriptedResolver::new().on_conflict(ConflictAnswer::once(ConflictAction::Rename));
            let job = job(&f, mode, &items, ConflictPolicy::Ask);
            let report = run_on(&job, &disk.vfs(), &asked);
            assert_eq!(report.failures, []);
            assert_eq!(asked.calls().len(), 1, "{:?}", asked.calls());
            assert_eq!(texts(&f, in_a_folder), ["split", "whole"]);
        }
    }
}

/// What the job has put there is nowhere else after a move: a retry of the item that failed asks before
/// it goes over it, whatever the policy.
#[test]
fn a_retry_asks_before_it_overwrites_what_the_job_has_put_there() {
    if !both_forms_fit() {
        return;
    }
    for bad in ["한글.txt".to_owned(), format!("{HANGUL}.txt")] {
        for mode in [TransferMode::Copy, TransferMode::Move] {
            let f = fx();
            let items = both_forms(&f, true);
            let fault = Fault::FailRead {
                name: (&bad).into(),
            };
            let faulty = disk(&f, "NTFS", true, &[fault]);
            let job = job(&f, mode, &items, ConflictPolicy::Overwrite);
            let report = run_on(&job, &faulty.vfs(), &NonInteractive);
            assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
            assert_eq!(texts(&f, true).len(), 1);
            let retry = report.retry_spec().expect("it can be tried again");
            let JobSpec::Transfer(again) = &retry else {
                panic!("{retry:?}")
            };
            assert_eq!(again.options.conflict, ConflictPolicy::Ask);
            let sound = disk(&f, "NTFS", true, &[]);
            let asked =
                ScriptedResolver::new().on_conflict(ConflictAnswer::once(ConflictAction::Rename));
            let report = run_on(&retry, &sound.vfs(), &asked);
            assert_eq!(report.failures, []);
            assert_eq!(texts(&f, true), ["split", "whole"], "{mode:?} {bad}");
        }
    }
}

/// A retry of a job whose items all have names of their own keeps to what the user said.
#[test]
fn a_retry_keeps_the_policy_where_no_name_is_there_twice() {
    let f = fx();
    let items = split_items(&f);
    let fault = Fault::FailRead {
        name: "a.txt".into(),
    };
    let faulty = disk(&f, "NTFS", true, &[fault]);
    let job = job(&f, TransferMode::Move, &items, ConflictPolicy::Overwrite);
    let report = run_on(&job, &faulty.vfs(), &NonInteractive);
    let Some(JobSpec::Transfer(retry)) = report.retry_spec() else {
        panic!("{report:?}")
    };
    assert_eq!(retry.items.len(), 1);
    assert_eq!(retry.options.conflict, ConflictPolicy::Overwrite);
}

/// What the disk cannot take is left out, and not the other form, which has the same name there.
#[test]
fn only_the_form_that_does_not_fit_is_left_out() {
    // A file on Windows has its whole length on the disk.
    if !both_forms_fit() || cfg!(windows) {
        return;
    }
    for in_a_folder in [false, true] {
        for mode in [TransferMode::Copy, TransferMode::Move] {
            let f = fx();
            let items = both_forms(&f, in_a_folder);
            let folder = if in_a_folder { "both" } else { "" };
            let split = f.src.join(folder).join(format!("{HANGUL}.txt"));
            let file = std::fs::File::options().write(true).open(split).unwrap();
            file.set_len(5 << 30).unwrap();
            let disk = disk(&f, "FAT32", true, &[]);
            let skip = ScriptedResolver::new().on_preflight(PreflightAnswer::SkipBlocked);
            let job = job(&f, mode, &items, ConflictPolicy::Ask);
            let report = run_on(&job, &disk.vfs(), &skip);
            let failed: Vec<_> = report
                .failures
                .iter()
                .map(|failure| failure.stage)
                .collect();
            assert_eq!(failed, [Stage::Preflight], "{mode:?} {in_a_folder}");
            assert_eq!(texts(&f, in_a_folder), ["whole"]);
        }
    }
}

/// The copies of a copy job as `report` has them, to be deleted for good, each with its original.
fn copies_of(report: &JobReport, originals: &[PathBuf]) -> JobSpec {
    let Some(UndoRecord::Copied { created, at, .. }) = report.undo.clone() else {
        panic!("{:?}", report.undo)
    };
    assert_eq!(created.len(), originals.len());
    let originals = originals.iter().map(v);
    let copies = created.into_iter().zip(originals);
    JobSpec::DeleteCopies(DeleteCopiesSpec {
        copies: copies
            .map(|(made, original)| CopyOf { made, original })
            .collect(),
        at,
        resumed: false,
    })
}

/// A copy whose names were joined holds what its original holds, and can go where there is no trash.
#[test]
fn copies_with_joined_names_can_be_deleted() {
    let f = fx();
    let items = split_items(&f);
    let before = tree(&f.src);
    let disk = disk(&f, "NTFS", true, &[]);
    let copied = run_with(
        &job(&f, TransferMode::Copy, &items, ConflictPolicy::Ask),
        &disk,
    );
    let gone = run_on(&copies_of(&copied, &items), &disk.vfs(), &NonInteractive);
    assert_eq!(gone.failures, []);
    assert_eq!(names(&f), Vec::<String>::new());
    assert_eq!(tree(&f.src), before);
}

/// With both forms in the original a copy is that of the one with its very name, or of none.
#[test]
fn a_copy_that_may_be_of_two_items_stays() {
    if !both_forms_fit() {
        return;
    }
    let f = fx();
    let items = both_forms(&f, true);
    let disk = disk(&f, "NTFS", true, &[]);
    let job = job(&f, TransferMode::Copy, &items, ConflictPolicy::AutoRename);
    let copied = run_on(&job, &disk.vfs(), &NonInteractive);
    assert_eq!(texts(&f, true).len(), 2);
    let kept = run_on(&copies_of(&copied, &items), &disk.vfs(), &NonInteractive);
    assert_eq!(kept.failures.len(), 1, "{:?}", kept.failures);
    assert_eq!(texts(&f, true), ["split", "whole"]);
}

/// What is there already under the joined name is a name that is taken.
#[test]
fn a_joined_name_that_is_taken_meets_the_rule() {
    for (conflict, text) in [
        (ConflictPolicy::Overwrite, "3"),
        (ConflictPolicy::Skip, "there"),
    ] {
        let f = fx();
        let items = split_items(&f);
        std::fs::write(f.dst.join("한글.txt"), "there").unwrap();
        let disk = disk(&f, "NTFS", true, &[]);
        run_with(&job(&f, TransferMode::Copy, &items, conflict), &disk);
        assert_eq!(names(&f), JOINED);
        let there = std::fs::read_to_string(f.dst.join("한글.txt")).unwrap();
        assert_eq!(there, text);
    }
}

/// The check before the job is of the names it will give: two that differ in case alone once their
/// letters are joined.
#[test]
fn the_joined_names_are_the_ones_that_are_checked() {
    if !both_forms_fit() {
        return;
    }
    let f = fx();
    let split = format!("both/{HANGUL}.TXT");
    write_tree(&f.src, &[(&split, "1"), ("both/한글.txt", "2")]);
    for (compose, count) in [(true, 1), (false, 0)] {
        let disk = disk(&f, "NTFS", true, &[]);
        let options = TransferOptions {
            compose,
            ..joining(ConflictPolicy::AutoRename)
        };
        let to = f.dst.join(count.to_string());
        std::fs::create_dir(&to).unwrap();
        let job = spec(TransferMode::Copy, &[f.src.join("both")], &to, options);
        let report = run_on(&job, &disk.vfs(), &NonInteractive);
        assert_eq!(report.issues.len(), count, "{:?}", report.issues);
        let collide = |issue: &Issue| matches!(issue.kind, IssueKind::CaseCollision { .. });
        assert!(report.issues.iter().all(collide));
    }
}

fn engine(f: &Fx, disk: &Arc<FaultyProvider>) -> (JobEngine, Receiver<JobEvent>) {
    let config = EngineConfig::new(disk.vfs(), Arc::new(NonInteractive));
    JobEngine::start(config.with_journal(f.root.join("state")))
}

/// The files that were done are found under their joined names, and nothing is done twice.
#[test]
fn a_job_that_was_cut_off_knows_its_files() {
    for mode in [TransferMode::Copy, TransferMode::Move] {
        let f = fx();
        let mut items = split_items(&f);
        let last = f.src.join("last");
        std::fs::create_dir(&last).unwrap();
        std::fs::write(last.join("b.bin"), pattern(20 << 20)).unwrap();
        items.push(last);
        let crash = Fault::Crash {
            file: 3,
            after: 1 << 20,
        };
        let killer = disk(&f, "NTFS", true, &[crash]);
        let (killed, _events) = engine(&f, &killer);
        let id = killed.submit(job(&f, mode, &items, ConflictPolicy::AutoRename));
        assert!(killer.wait_crashed(WAIT));
        std::mem::forget(killed);
        assert!(f.dst.join("한글.txt").exists());

        let sound = disk(&f, "NTFS", true, &[]);
        let (engine, events) = engine(&f, &sound);
        wait_for(&events, WAIT, |event| {
            matches!(event, JobEvent::Recovered { .. })
        });
        let again = engine.resubmit_recovered(id).expect("it can go on");
        let report = wait_finished(&events, again, WAIT);
        assert_eq!(report.outcome, Outcome::Completed, "{report:?}");
        let mut all = JOINED.to_vec();
        all.splice(0..0, ["last", "last/b.bin"]);
        assert_eq!(names(&f), all, "{mode:?}");
        assert_eq!(sound.opened_writes(), 1, "{mode:?}: nothing twice");
        assert!(shutdown_with_grace(&engine, WAIT, WAIT));
    }
}

/// Of two items that go to one name the first run moved one, and was cut off. The next sees the other
/// alone, and does not put it over the first because the policy says so, on a disk that does not say
/// when a file came there either.
#[test]
fn what_an_earlier_run_moved_is_never_written_over() {
    for change_times in [true, false] {
        let f = fx();
        let split = f.src.join("both").join(format!("{HANGUL}.txt"));
        let moved = f.dst.join("both").join("한글.txt");
        let since = SystemTime::now();
        for (path, text) in [(&split, "split"), (&moved, "whole")] {
            std::fs::create_dir(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
            set_mtime(path, 1_000_000);
        }
        let items = [f.src.join("both")];
        let job = job(&f, TransferMode::Move, &items, ConflictPolicy::Overwrite);
        let JobSpec::Transfer(mut transfer) = job else {
            unreachable!()
        };
        transfer.resumes = Some(Box::new(cut_off(since)));
        let fault = if change_times {
            Vec::new()
        } else {
            vec![Fault::NoChangeTimes]
        };
        let disk = disk(&f, "exFAT", true, &fault);
        let asked =
            ScriptedResolver::new().on_conflict(ConflictAnswer::once(ConflictAction::Rename));
        let report = run_on(&JobSpec::Transfer(transfer), &disk.vfs(), &asked);
        assert_eq!(report.failures, []);
        assert_eq!(asked.calls().len(), 1);
        assert_eq!(texts(&f, true), ["split", "whole"]);
    }
}

/// An item that is gone was moved by the run that was cut off: to its joined name if that run copied it,
/// and as it was with one rename. The other form there is another item.
#[test]
fn a_move_that_goes_on_finds_the_form_it_has_moved() {
    if !both_forms_fit() {
        return;
    }
    let split = format!("{HANGUL}.txt");
    for (apart, moved) in [(true, "한글.txt"), (false, &split)] {
        let f = fx();
        let source = f.src.join(&split);
        std::fs::write(&source, "moved").unwrap();
        let job = job(&f, TransferMode::Move, &[source], ConflictPolicy::Ask);
        let JobSpec::Transfer(mut transfer) = job else {
            unreachable!()
        };
        transfer.resumes = Some(Box::new(cut_off(SystemTime::now())));
        std::fs::remove_file(f.src.join(&split)).unwrap();
        write_tree(&f.dst, &[("한글.txt", "1"), (&split, "2")]);
        let disk = disk(&f, "NTFS", apart, &[]);
        let report = run_with(&JobSpec::Transfer(transfer), &disk);
        assert_eq!(report.outputs, [v(f.dst.join(moved))], "{apart}");
    }
}

#[test]
fn a_small_file_in_a_group_is_joined_too() {
    let f = fx();
    let many: Vec<String> = (0..300).map(|n| format!("{HANGUL}{n:03}.txt")).collect();
    let files: Vec<(&str, &str)> = many.iter().map(|name| (&**name, "text")).collect();
    write_tree(&f.src.join(FOLDER), &files);
    for mode in [TransferMode::Copy, TransferMode::Move] {
        let disk = disk(&f, "exFAT", true, &[]);
        let items = [f.src.join(FOLDER)];
        run_with(&job(&f, mode, &items, ConflictPolicy::Overwrite), &disk);
        let there = names(&f);
        assert_eq!(there.len(), 301);
        for (n, name) in there.iter().skip(1).enumerate() {
            assert_eq!(*name, format!("폴더/한글{n:03}.txt"));
        }
    }
}
