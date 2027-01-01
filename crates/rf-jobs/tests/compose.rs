//! Joining the split letters of names (I18N-04): a job of its own, and its undo.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use common::*;
use rf_core::{ErrorKind, Os, VPath};
use rf_jobs::testkit::{
    Fault, FaultyProvider, Node, shutdown_with_grace, tree, wait_finished, write_tree,
};
use rf_jobs::{
    EngineConfig, FailureReason, JobEngine, JobKind, JobReport, JobSpec, NonInteractive, Outcome,
    Stage, Totals, UndoRecord,
};
use rf_vfs::NameFolding;

const WAIT: Duration = Duration::from_secs(20);

/// `한글`, `폴더` and `사진` with their syllables split, as macOS writes them.
const HANGUL: &str = "\u{1112}\u{1161}\u{11ab}\u{1100}\u{1173}\u{11af}";
const FOLDER: &str = "\u{1111}\u{1169}\u{11af}\u{1103}\u{1165}";
const PHOTO: &str = "\u{1109}\u{1161}\u{110c}\u{1175}\u{11ab}";

fn compose(items: &[PathBuf], inside: bool) -> JobSpec {
    JobSpec::ComposeNames {
        items: items.iter().map(v).collect(),
        inside,
        given: Vec::new(),
    }
}

/// The names of everything under `root`, each with the folders it is in.
fn names(root: &Path) -> Vec<String> {
    tree(root).into_keys().collect()
}

fn undo(report: &JobReport) -> JobReport {
    run(&JobSpec::Undo(report.undo.clone().expect("a record")))
}

fn totals(files: u64, dirs: u64) -> Totals {
    Totals {
        files,
        dirs,
        bytes: 0,
    }
}

/// `폴더/사진/한글.txt`, `폴더/사진/a.txt`, `폴더/한글.txt` and `폴더/plain/한글.txt`, all split.
fn split_tree(root: &Path) -> PathBuf {
    write_tree(
        root,
        &[
            (&format!("{FOLDER}/{PHOTO}/{HANGUL}.txt"), "1"),
            (&format!("{FOLDER}/{PHOTO}/a.txt"), "2"),
            (&format!("{FOLDER}/{HANGUL}.txt"), "3"),
            (&format!("{FOLDER}/plain/{HANGUL}.txt"), "4"),
        ],
    );
    root.join(FOLDER)
}

const JOINED: [&str; 7] = [
    "폴더",
    "폴더/plain",
    "폴더/plain/한글.txt",
    "폴더/사진",
    "폴더/사진/a.txt",
    "폴더/사진/한글.txt",
    "폴더/한글.txt",
];

#[test]
fn a_tree_is_composed_from_the_inside() {
    let f = fx();
    let folder = split_tree(&f.src);
    let before: Vec<Node> = tree(&f.src).into_values().collect();
    let job = compose(&[folder], true);
    assert_eq!(job.kind(), JobKind::Rename);
    let report = run(&job);
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    assert_eq!(names(&f.src), JOINED);
    assert_eq!((report.planned, report.done), (totals(3, 2), totals(3, 2)));
    assert_eq!(report.outputs, [v(f.src.join("폴더"))]);
    // Nothing but the names has changed.
    let texts = |nodes: Vec<Node>| {
        let mut files: Vec<_> = nodes
            .into_iter()
            .filter_map(|node| match node {
                Node::File(text) => Some(text),
                _ => None,
            })
            .collect();
        files.sort();
        files
    };
    assert_eq!(texts(tree(&f.src).into_values().collect()), texts(before));

    // There is nothing left to do.
    let report = run(&compose(&[f.src.join("폴더")], true));
    assert_eq!(report.outcome, Outcome::Completed);
    assert_eq!(report.planned, Totals::default());
    assert_eq!(report.undo, None);
    assert_eq!(report.outputs, [v(f.src.join("폴더"))]);
}

#[test]
fn only_the_items_when_not_inside() {
    let f = fx();
    let folder = split_tree(&f.src);
    write_tree(
        &f.src,
        &[(&format!("{HANGUL}.txt"), "5"), ("plain.txt", "")],
    );
    let items = [
        f.src.join("plain.txt"),
        folder,
        f.src.join(format!("{HANGUL}.txt")),
    ];
    let report = run(&compose(&items, false));
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    // Every item is among the outputs, in the order they were given.
    assert_eq!(
        report.outputs,
        ["plain.txt", "폴더", "한글.txt"].map(|name| v(f.src.join(name)))
    );
    assert_eq!(report.done, totals(1, 1));
    let inside = names(&f.src.join("폴더"));
    assert!(inside.contains(&format!("{HANGUL}.txt")), "{inside:?}");
    assert!(inside.contains(&format!("{PHOTO}/{HANGUL}.txt")));
}

/// Items of which one is in another, as a search finds them: whatever comes first.
#[test]
fn an_item_in_another_is_joined_too() {
    for inside in [false, true] {
        for turned in [false, true] {
            let f = fx();
            let folder = split_tree(&f.src);
            let deep = folder.join(PHOTO).join(format!("{HANGUL}.txt"));
            let mut items = vec![folder, deep];
            let mut ends = vec![
                v(f.src.join("폴더")),
                v(f.src
                    .join("폴더")
                    .join(if inside { "사진" } else { PHOTO })
                    .join("한글.txt")),
            ];
            if turned {
                items.reverse();
                ends.reverse();
            }
            let report = run(&compose(&items, inside));
            assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
            assert_eq!(report.outputs, ends);
            for end in &ends {
                assert!(end.as_local().unwrap().exists());
            }
            let count = if inside { totals(3, 2) } else { totals(1, 1) };
            assert_eq!(report.done, count);
        }
    }
}

/// Whether the disk of the tests takes the two forms of a name for two names.
fn both_forms_fit() -> bool {
    !NameFolding::of(Os::CURRENT).ignores_form()
}

/// Two items that look the same: neither is replaced nor numbered, and the rest goes on.
#[test]
fn both_forms_in_one_folder_are_both_kept() {
    if !both_forms_fit() {
        return;
    }
    let f = fx();
    let folder = split_tree(&f.src);
    std::fs::write(folder.join("한글.txt"), "whole").unwrap();
    let report = run(&compose(std::slice::from_ref(&folder), true));
    assert_eq!(report.outcome, Outcome::CompletedWithErrors);
    let failure = &report.failures[0];
    assert_eq!(
        (report.failures.len(), failure.stage, failure.kind),
        (1, Stage::Rename, ErrorKind::AlreadyExists)
    );
    // The failure says where they are now.
    let split = f.src.join("폴더").join(format!("{HANGUL}.txt"));
    let whole = f.src.join("폴더").join("한글.txt");
    assert_eq!(failure.source, Some(v(&split)));
    assert_eq!(failure.target, Some(v(&whole)));
    assert_eq!(std::fs::read_to_string(&split).unwrap(), "3");
    assert_eq!(std::fs::read_to_string(&whole).unwrap(), "whole");
    assert_eq!(report.done, totals(2, 2));
    // Tried again once the other is out of the way, only that one is left to do.
    std::fs::rename(&whole, f.dst.join("한글.txt")).unwrap();
    let report = run(&report.retry_spec().expect("it can be tried again"));
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    assert_eq!(report.done, totals(1, 0));
    assert_eq!(names(&f.src), JOINED);
}

/// A folder whose joined name is taken keeps its own, and what is in it is joined all the same.
#[test]
fn a_name_that_is_taken_is_left_and_told() {
    if !both_forms_fit() {
        return;
    }
    let f = fx();
    let folder = split_tree(&f.src);
    std::fs::create_dir(f.src.join("폴더")).unwrap();
    let report = run(&compose(std::slice::from_ref(&folder), true));
    assert_eq!(report.outcome, Outcome::CompletedWithErrors);
    assert_eq!(report.failures[0].kind, ErrorKind::AlreadyExists);
    assert_eq!(report.failures[0].source, Some(v(&folder)));
    assert_eq!(report.outputs, [v(&folder)]);
    assert!(folder.join("사진").join("한글.txt").exists());
    assert_eq!(names(&f.src.join("폴더")), Vec::<String>::new());
    let back = undo(&report);
    assert_eq!(back.outcome, Outcome::Completed, "{:?}", back.failures);
    assert!(folder.join(PHOTO).join(format!("{HANGUL}.txt")).exists());
}

#[test]
fn one_undo_brings_every_name_back() {
    let f = fx();
    let folder = split_tree(&f.src);
    let before = tree(&f.src);
    let report = run(&compose(&[folder], true));
    let record = report.undo.as_ref().expect("a record");
    assert!(matches!(record, UndoRecord::RenamedMany { .. }));
    assert_eq!(record.item_count(), 5);

    let back = undo(&report);
    assert_eq!(back.outcome, Outcome::Completed, "{:?}", back.failures);
    assert_eq!((back.planned, back.done), (totals(3, 2), totals(3, 2)));
    assert_eq!(tree(&f.src), before);
    // And the redo joins them again.
    let again = undo(&back);
    assert_eq!(again.outcome, Outcome::Completed, "{:?}", again.failures);
    assert_eq!((again.planned, again.done), (totals(3, 2), totals(3, 2)));
    assert_eq!(names(&f.src), JOINED);
    assert_eq!(tree(&f.src).len(), before.len());
    // Of the same names, in whatever order they were given.
    let ends = |report: &JobReport| {
        let Some(UndoRecord::RenamedMany { items }) = &report.undo else {
            panic!("no names: {:?}", report.undo);
        };
        let ends = items
            .iter()
            .map(|item| (item.from.to_uri(), item.to.to_uri()));
        ends.collect::<std::collections::BTreeSet<_>>()
    };
    assert_eq!(ends(&again), ends(&report));
}

/// What has changed since stays as it is and is told; the rest gets its name back.
#[test]
fn an_undo_leaves_what_has_changed_since() {
    let f = fx();
    let folder = split_tree(&f.src);
    let report = run(&compose(&[folder], true));
    let joined = f.src.join("폴더");
    std::fs::remove_file(joined.join("한글.txt")).unwrap();
    std::fs::rename(joined.join("사진"), joined.join("그림")).unwrap();
    let back = undo(&report);
    assert_eq!(back.outcome, Outcome::CompletedWithErrors);
    // The file, the folder, and what was in that folder.
    let kinds: Vec<_> = back.failures.iter().map(|failure| failure.kind).collect();
    assert_eq!(kinds, [ErrorKind::NotFound; 3], "{:?}", back.failures);
    let folder = f.src.join(FOLDER);
    assert!(folder.join("그림").join("한글.txt").exists());
    assert!(folder.join("plain").join(format!("{HANGUL}.txt")).exists());
    assert_eq!(back.done, totals(1, 1));
}

/// A folder that cannot get its old name back does not hold up what is in it.
#[test]
fn an_undo_goes_on_in_a_folder_that_keeps_its_new_name() {
    if !both_forms_fit() {
        return;
    }
    let f = fx();
    let folder = split_tree(&f.src);
    let report = run(&compose(std::slice::from_ref(&folder), true));
    std::fs::create_dir(&folder).unwrap();
    let back = undo(&report);
    assert_eq!(back.failures.len(), 1, "{:?}", back.failures);
    assert_eq!(back.failures[0].kind, ErrorKind::AlreadyExists);
    let kept = f.src.join("폴더");
    assert!(kept.join(PHOTO).join(format!("{HANGUL}.txt")).exists());
    assert!(kept.join("plain").join(format!("{HANGUL}.txt")).exists());
    // The redo of what was undone.
    let again = undo(&back);
    assert_eq!(again.outcome, Outcome::Completed, "{:?}", again.failures);
    assert!(kept.join("사진").join("한글.txt").exists());
}

/// An engine over `disk` with its journal in the fixture.
fn engine(
    f: &Fx,
    disk: &Arc<FaultyProvider>,
) -> (JobEngine, std::sync::mpsc::Receiver<rf_jobs::JobEvent>) {
    let config = EngineConfig::new(disk.vfs(), Arc::new(NonInteractive));
    JobEngine::start(config.with_journal(f.root.join("state")))
}

#[test]
fn a_cancelled_job_can_be_undone() {
    let f = fx();
    let folder = split_tree(&f.src);
    let before = tree(&f.src);
    // The folder itself is the last.
    let disk = FaultyProvider::local(vec![Fault::HoldAtRename { path: v(&folder) }]);
    let (engine, events) = engine(&f, &disk);
    let id = engine.submit(compose(std::slice::from_ref(&folder), true));
    assert!(disk.wait_held(WAIT));
    assert!(folder.join("사진").join("한글.txt").exists());
    engine.pause(id);
    engine.cancel(id);
    disk.release();
    let report = wait_finished(&events, id, WAIT);
    // The rename that was under way may still be done.
    let done = report.done;
    assert!([totals(3, 1), totals(3, 2)].contains(&done), "{done:?}");
    let undo = engine.undo().expect("there is something to undo");
    let back = wait_finished(&events, undo, WAIT);
    assert_eq!(back.outcome, Outcome::Completed, "{:?}", back.failures);
    assert_eq!(tree(&f.src), before);
    assert!(shutdown_with_grace(&engine, WAIT, WAIT));
}

/// A crash with only the outermost name left, then one with that name given and not noted.
#[test]
fn a_job_that_was_cut_off_does_the_rest() {
    let f = fx();
    let folder = split_tree(&f.src);
    let disk = FaultyProvider::local(vec![Fault::CrashAtRename { path: v(&folder) }]);
    let (killed, _events) = engine(&f, &disk);
    let id = killed.submit(compose(std::slice::from_ref(&folder), true));
    assert!(disk.wait_crashed(WAIT));
    std::mem::forget(killed);
    assert!(folder.join("사진").join("한글.txt").exists());

    let (engine, events, jobs, _) = restart(&f.root.join("state"), WAIT);
    assert_eq!(jobs.len(), 1);
    let again = engine.resubmit_recovered(id).expect("it can go on");
    let report = wait_finished(&events, again, WAIT);
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    assert_eq!(report.done, totals(0, 1));
    assert_eq!(names(&f.src), JOINED);
    assert!(shutdown_with_grace(&engine, WAIT, WAIT));

    // As if it had been cut off right after the last name: there is nothing by the old one, but on a
    // disk that takes both for one name, where the folder is given it again.
    let report = run(&compose(&[folder], true));
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    let folders = u64::from(!both_forms_fit());
    assert_eq!(report.done, totals(0, folders));
    let now = names(&f.src);
    assert_eq!(now, JOINED);
}

/// The undo of a job that went on after a crash gives back the names the run before the crash gave
/// too, wherever that was: before the first name, among them, and with a name left that was taken.
#[test]
fn the_undo_of_a_job_that_was_cut_off_is_of_all_its_names() {
    let points = [
        format!("{FOLDER}/{PHOTO}/{HANGUL}.txt"),
        format!("{FOLDER}/{PHOTO}"),
        format!("{FOLDER}/plain/{HANGUL}.txt"),
        FOLDER.to_owned(),
    ];
    for taken in [false, true] {
        if taken && !both_forms_fit() {
            return;
        }
        for point in &points {
            let f = fx();
            let folder = split_tree(&f.src);
            if taken {
                std::fs::write(folder.join("한글.txt"), "whole").unwrap();
            }
            let before = tree(&f.src);
            let path = v(f.src.join(point));
            let disk = FaultyProvider::local(vec![Fault::CrashAtRename { path }]);
            let (killed, _events) = engine(&f, &disk);
            let id = killed.submit(compose(std::slice::from_ref(&folder), true));
            assert!(disk.wait_crashed(WAIT));
            std::mem::forget(killed);

            let (engine, events, _, _) = restart(&f.root.join("state"), WAIT);
            let again = engine.resubmit_recovered(id).expect("it can go on");
            let report = wait_finished(&events, again, WAIT);
            assert_eq!(report.failures.len(), usize::from(taken));
            let record = report.undo.as_ref().expect("a record");
            assert_eq!(record.item_count(), 5 - usize::from(taken), "{point}");
            // It tells which of them the run before had given.
            let UndoRecord::RenamedMany { items } = record else {
                panic!("no names: {record:?}");
            };
            let told = &report.done_before;
            let now = usize::try_from(report.done.files + report.done.dirs).unwrap();
            assert_eq!(told.len(), items.len() - now, "{point}");
            let first = items.iter().take(told.len()).map(|item| &item.from);
            assert!(told.iter().eq(first), "{point}: {told:?}");
            assert!(shutdown_with_grace(&engine, WAIT, WAIT));
            let back = undo(&report);
            assert_eq!(back.outcome, Outcome::Completed, "{:?}", back.failures);
            assert_eq!(tree(&f.src), before, "{point} {taken}");
        }
    }
}

/// An item and the folder it is in, both of the job: after the folder has got its name, the item is
/// found where it is now, by a retry and by a run after a crash.
#[test]
fn an_item_in_another_is_found_again() {
    if !both_forms_fit() {
        return;
    }
    let f = fx();
    let folder = split_tree(&f.src);
    let taken = folder.join(format!("{HANGUL}.txt"));
    std::fs::write(folder.join("한글.txt"), "whole").unwrap();
    let items = [folder.clone(), folder.join(PHOTO), taken];
    let report = run(&compose(&items, false));
    assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
    assert_eq!(report.done, totals(0, 2));
    std::fs::remove_file(f.src.join("폴더").join("한글.txt")).unwrap();
    let report = run(&report.retry_spec().expect("it can be tried again"));
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    assert_eq!(report.done, totals(1, 0));

    let f = fx();
    let folder = split_tree(&f.src);
    let items = [folder.clone(), folder.join(PHOTO), folder.join("plain")];
    let last = f.src.join("폴더");
    let disk = FaultyProvider::local(vec![Fault::CrashAtRename { path: v(&folder) }]);
    let (killed, _events) = engine(&f, &disk);
    let id = killed.submit(compose(&items, false));
    assert!(disk.wait_crashed(WAIT));
    std::mem::forget(killed);
    // As if it had been cut off right after the last name.
    std::fs::rename(&folder, &last).unwrap();
    let (engine, events, _, _) = restart(&f.root.join("state"), WAIT);
    let again = engine.resubmit_recovered(id).expect("it can go on");
    let report = wait_finished(&events, again, WAIT);
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    assert_eq!(
        report.outputs,
        [v(&last), v(last.join("사진")), v(last.join("plain"))]
    );
    assert_eq!(report.undo.as_ref().map(UndoRecord::item_count), Some(2));
    assert!(shutdown_with_grace(&engine, WAIT, WAIT));
}

/// An undo that was cut off passes over what it had done.
#[test]
fn an_undo_that_was_cut_off_does_the_rest() {
    if !both_forms_fit() {
        return;
    }
    let f = fx();
    let folder = split_tree(&f.src);
    let before = tree(&f.src);
    let report = run(&compose(std::slice::from_ref(&folder), true));
    // Two names are given back.
    let disk = FaultyProvider::local(vec![Fault::CrashAtRenameNumber { call: 2 }]);
    let (killed, _events) = engine(&f, &disk);
    let id = killed.submit(JobSpec::Undo(report.undo.expect("a record")));
    assert!(disk.wait_crashed(WAIT));
    std::mem::forget(killed);
    let (engine, events, _, _) = restart(&f.root.join("state"), WAIT);
    let again = engine.resubmit_recovered(id).expect("it can go on");
    let back = wait_finished(&events, again, WAIT);
    assert!(shutdown_with_grace(&engine, WAIT, WAIT));
    assert_eq!(back.outcome, Outcome::Completed, "{:?}", back.failures);
    assert_eq!((back.done, back.skipped), (totals(1, 2), 2));
    assert_eq!(tree(&f.src), before);
    // The redo is of all of them.
    let again = undo(&back);
    assert_eq!(again.outcome, Outcome::Completed, "{:?}", again.failures);
    assert_eq!(again.done, totals(3, 2));
    assert_eq!(names(&f.src), JOINED);
}

#[test]
fn an_item_that_is_not_there_is_told_and_the_rest_goes_on() {
    let f = fx();
    write_tree(&f.src, &[(&format!("{HANGUL}.txt"), "")]);
    let gone = f.src.join(PHOTO);
    let items = [gone.clone(), f.src.join(format!("{HANGUL}.txt"))];
    let report = run(&compose(&items, true));
    assert_eq!(report.outcome, Outcome::CompletedWithErrors);
    assert_eq!(
        (report.failures[0].stage, report.failures[0].kind),
        (Stage::Plan, ErrorKind::NotFound)
    );
    assert_eq!(report.failures[0].source, Some(v(gone)));
    assert_eq!(names(&f.src), ["한글.txt"]);
}

#[test]
fn an_item_of_an_archive_is_refused() {
    let f = fx();
    std::fs::write(f.src.join("a.zip"), "").unwrap();
    let item = VPath::archive(&v(f.src.join("a.zip")))
        .join(HANGUL)
        .unwrap();
    let spec = JobSpec::ComposeNames {
        items: vec![item.clone()],
        inside: true,
        given: Vec::new(),
    };
    let report = run(&spec);
    assert_eq!(report.outcome, Outcome::CompletedWithErrors);
    assert_eq!(
        (report.failures[0].stage, report.failures[0].kind),
        (Stage::Plan, ErrorKind::Unsupported)
    );
    assert_eq!(report.failures[0].source, Some(item));
    assert_eq!((report.undo, report.outputs), (None, Vec::new()));
}

/// What another disk is mounted on is not entered, and is told.
#[test]
fn another_volume_is_not_entered() {
    let f = fx();
    let folder = split_tree(&f.src);
    let under = v(folder.join("plain"));
    let disk = FaultyProvider::local(vec![Fault::OtherVolume {
        under: under.clone(),
    }]);
    let report = run_on(&compose(&[folder], true), &disk.vfs(), &NonInteractive);
    assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
    assert_eq!(report.failures[0].reason, Some(FailureReason::OtherVolume));
    let plain = f.src.join("폴더").join("plain");
    assert_eq!(names(&plain), [format!("{HANGUL}.txt")]);
    assert!(f.src.join("폴더").join("사진").join("한글.txt").exists());
}

/// A link is renamed itself, and what it leads to stays as it is.
#[cfg(unix)]
#[test]
fn a_link_is_not_followed() {
    let f = fx();
    let elsewhere = split_tree(&f.dst);
    let link = f.src.join(PHOTO);
    std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
    let before = tree(&f.dst);
    let report = run(&compose(&[link], true));
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    assert_eq!(names(&f.src), ["사진"]);
    assert_eq!(std::fs::read_link(f.src.join("사진")).unwrap(), elsewhere);
    assert_eq!(tree(&f.dst), before);
}

/// A name that is no text is left, and what else is there is joined.
#[cfg(target_os = "linux")]
#[test]
fn a_name_that_is_no_text_is_left() {
    use std::os::unix::ffi::OsStringExt;
    let f = fx();
    let mut bytes = HANGUL.as_bytes().to_vec();
    bytes.push(0xff);
    let odd = f.src.join(std::ffi::OsString::from_vec(bytes));
    std::fs::write(&odd, "").unwrap();
    write_tree(&f.src, &[(&format!("{HANGUL}.txt"), "")]);
    let report = run(&compose(
        &[odd.clone(), f.src.join(format!("{HANGUL}.txt"))],
        false,
    ));
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    assert!(odd.exists() && f.src.join("한글.txt").exists());
}

/// On APFS the two forms are one name: the item is there under both, and its name changes all the
/// same.
#[cfg(target_os = "macos")]
#[test]
fn the_letters_change_on_a_disk_that_takes_both_for_one() {
    let f = fx();
    let folder = split_tree(&f.src);
    assert!(f.src.join("폴더").exists(), "one name");
    let report = run(&compose(&[folder], true));
    assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
    let mut seen: Vec<_> = std::fs::read_dir(&f.src)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    seen.sort();
    assert_eq!(seen, ["폴더"]);
    assert_eq!(names(&f.src), JOINED);
    let back = undo(&report);
    assert_eq!(back.outcome, Outcome::Completed, "{:?}", back.failures);
    assert!(names(&f.src).contains(&format!("{FOLDER}/{PHOTO}/{HANGUL}.txt")));
}
