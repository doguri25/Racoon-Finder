//! Making two folders alike (SYNC-03, SYNC-04): what the job does of a plan, what it leaves alone
//! because it changed since the comparison, and the undo of it all. What goes to the trash goes to
//! one of the test's own (on Unix), never to the user's.

mod common;

use std::collections::BTreeMap;
use std::path::Path;
#[cfg(unix)]
use std::sync::Arc;

use common::*;
use rf_core::VPath;
#[cfg(unix)]
use rf_jobs::JobReport;
use rf_jobs::testkit::{Fault, FaultyProvider, Node, tree, write_tree};
use rf_jobs::{
    DefaultLanes, ErrorPolicy, FailureReason, IssueKind, JobId, JobKind, JobSpec, LaneId,
    LanePolicy, NonInteractive, Outcome, SyncSpec, UndoRecord, Verify, aside_name, temp_name,
};
#[cfg(unix)]
use rf_jobs::{
    EngineConfig, JobEngine, JobEvent,
    testkit::{shutdown_with_grace, wait_finished},
};
use rf_sync::{Ask, Compared, Mode, Plan};
#[cfg(unix)]
use rf_sync::{Choice, State};
use rf_vfs::{CancelToken, DiskSpace, NameFolding, Vfs};

#[cfg(unix)]
const WAIT: std::time::Duration = std::time::Duration::from_secs(20);

/// The left folder is `src`, the right one `dst`.
fn compared(f: &Fx) -> Compared {
    let ask = Ask {
        left: v(&f.src),
        right: v(&f.dst),
        folding: NameFolding::Exact,
        content: false,
    };
    rf_sync::compare(&ask, &Vfs::with_local(), &CancelToken::new(), &|_| {}).unwrap()
}

fn job_of(f: &Fx, compared: &Compared, plan: &Plan, trash: bool) -> JobSpec {
    JobSpec::Sync(Box::new(SyncSpec {
        left: v(&f.src),
        right: v(&f.dst),
        work: plan.work(compared),
        trash: [trash; 2],
        errors: ErrorPolicy::Continue,
        verify: Verify::No,
    }))
}

fn job(f: &Fx, mode: Mode, trash: bool) -> JobSpec {
    let compared = compared(f);
    job_of(f, &compared, &Plan::of(&compared, mode), trash)
}

fn put(root: &Path, path: &str, text: &str, seconds: u64) {
    write_tree(root, &[(path, text)]);
    set_mtime(&root.join(path), seconds);
}

/// Two folders with an item of every state, folders that one of them alone has, and a folder in which
/// only something differs.
fn two() -> Fx {
    let f = fx();
    for root in [&f.src, &f.dst] {
        put(root, "same.txt", "the same", 1000);
        put(root, "in/same.txt", "the same", 1000);
    }
    put(&f.src, "newer.txt", "new left", 2000);
    put(&f.dst, "newer.txt", "old right", 1000);
    put(&f.src, "older.txt", "old left", 1000);
    put(&f.dst, "older.txt", "new right", 2000);
    put(&f.src, "in/newer.txt", "new left, inside", 2000);
    put(&f.dst, "in/newer.txt", "old right, inside", 1000);
    put(&f.src, "left/deep/a.txt", "left a", 1000);
    put(&f.src, "left/b.txt", "left b", 1000);
    write_tree(&f.src, &[("left/empty/", "")]);
    put(&f.dst, "right/deep/a.txt", "right a", 1000);
    put(&f.dst, "right/b.txt", "right b", 1000);
    put(&f.src, "in/only left.txt", "only left", 1000);
    put(&f.dst, "in/only right.txt", "only right", 1000);
    f
}

/// What is below `root`, the files with their times.
fn picture(root: &Path) -> BTreeMap<String, (Node, Option<std::time::SystemTime>)> {
    let nodes = tree(root).into_iter();
    let nodes = nodes.map(|(path, node)| {
        let time = matches!(node, Node::File(_)).then(|| mtime(&root.join(&path)));
        (path, (node, time))
    });
    nodes.collect()
}

type Both = [BTreeMap<String, (Node, Option<std::time::SystemTime>)>; 2];

fn both(f: &Fx) -> Both {
    [picture(&f.src), picture(&f.dst)]
}

fn name_of(path: &VPath) -> String {
    path.file_name().unwrap().to_string_lossy().into_owned()
}

#[cfg(unix)]
fn reasons(report: &JobReport) -> Vec<(String, Option<FailureReason>)> {
    let failed = report.failures.iter().map(|failure| {
        let path = failure.target.as_ref().or(failure.source.as_ref()).unwrap();
        (name_of(path), failure.reason.clone())
    });
    let mut failed: Vec<_> = failed.collect();
    failed.sort_by(|a, b| a.0.cmp(&b.0));
    failed
}

#[cfg(unix)]
fn with_trash(f: &Fx, faults: Vec<Fault>) -> Arc<FaultyProvider> {
    let trash = Fault::TrashInto {
        root: f.root.join("Trash"),
    };
    FaultyProvider::local(faults.into_iter().chain([trash]).collect())
}

#[cfg(unix)]
fn run_with_trash(f: &Fx, job: &JobSpec) -> JobReport {
    run_on(job, &with_trash(f, Vec::new()).vfs(), &NonInteractive)
}

#[test]
fn a_sync_is_a_job_of_its_own() {
    let f = two();
    let spec = |mode, trash| job(&f, mode, trash);
    let mirror = spec(Mode::Mirror, true);
    assert_eq!(mirror.kind(), JobKind::Sync);
    assert_eq!(JobKind::Sync.name(), "sync");
    assert_eq!(DefaultLanes.lane(&mirror), LaneId::MAIN);
    assert!(mirror.journaled() && mirror.can_run_again() && mirror.undoable());
    // Without a trash it is not, once something is replaced or deleted.
    assert!(!spec(Mode::Mirror, false).undoable());
    assert!(!spec(Mode::Update, false).undoable());
    std::fs::remove_file(f.dst.join("newer.txt")).unwrap();
    std::fs::remove_file(f.dst.join("in").join("newer.txt")).unwrap();
    assert!(spec(Mode::Update, false).undoable());
    // It works in both folders, and in what they are in.
    for folder in [&f.src, &f.dst, &f.root] {
        assert!(mirror.works_in(&v(folder)));
    }
    assert!(!mirror.works_in(&v(f.root.join("other"))));
}

#[cfg(unix)]
#[test]
fn a_sync_makes_two_folders_alike_and_one_undo_brings_both_back() {
    for mode in [Mode::Update, Mode::Mirror, Mode::Both] {
        let f = two();
        let before = both(&f);
        let done = run_with_trash(&f, &job(&f, mode, true));
        assert_eq!(done.outcome, Outcome::Completed, "{:?}", done.failures);
        assert_eq!(done.warnings, []);
        assert_eq!((done.planned, done.skipped), (done.done, 0), "{mode:?}");
        let after = both(&f);
        let again = compared(&f);
        let left: Vec<_> = again
            .rows
            .iter()
            .filter(|it| it.state != State::Same)
            .collect();
        match mode {
            Mode::Update => {
                assert!(
                    left.iter()
                        .all(|row| { matches!(row.state, State::OnlyRight | State::RightNewer) })
                );
                assert_eq!(after[0], before[0]);
            }
            Mode::Mirror => {
                assert_eq!(left.len(), 0);
                assert_eq!(after[0], before[0]);
                assert_eq!(after[1], before[0]);
            }
            Mode::Both => {
                assert_eq!(left.len(), 0);
                assert_eq!(after[0], after[1]);
                assert_eq!(after[0]["older.txt"].0, Node::File(b"new right".to_vec()));
            }
        }
        assert!(Plan::of(&again, mode).work(&again).is_empty());

        let undone = run_with_trash(&f, &JobSpec::Undo(done.undo.expect("a record")));
        assert_eq!(undone.outcome, Outcome::Completed, "{:?}", undone.failures);
        assert_eq!((undone.planned, undone.warnings.len()), (undone.done, 0));
        assert_eq!(both(&f), before, "{mode:?}");
        let redone = run_with_trash(&f, &JobSpec::Undo(undone.undo.expect("a record")));
        assert_eq!(redone.outcome, Outcome::Completed, "{:?}", redone.failures);
        assert_eq!(both(&f), after, "{mode:?}");
        let undone = run_with_trash(&f, &JobSpec::Undo(redone.undo.expect("a record")));
        assert_eq!(undone.outcome, Outcome::Completed, "{:?}", undone.failures);
        assert_eq!(both(&f), before, "{mode:?}");
    }
}

/// Between the comparison and the job a file to be replaced and one to be deleted are written to,
/// something comes into a folder that is to go, and to a place that was free.
#[cfg(unix)]
#[test]
fn what_changed_since_the_comparison_stays() {
    for trash in [true, false] {
        let f = two();
        let spec = job(&f, Mode::Mirror, trash);
        put(&f.dst, "newer.txt", "written since", 1000);
        put(&f.dst, "in/only right.txt", "only  right", 1000);
        put(&f.dst, "right/deep/new.txt", "", 500);
        put(&f.dst, "left/b.txt", "in the way", 1000);
        put(&f.dst, "in/only left.txt", "of a folder", 3000);
        let changed = both(&f)[1].clone();
        let done = run_with_trash(&f, &spec);
        assert_eq!(done.outcome, Outcome::CompletedWithErrors);
        let stays = [
            "b.txt",
            "newer.txt",
            "only left.txt",
            "only right.txt",
            "right",
        ];
        let reason = |name: &str| match name {
            // Where nothing brings them back these are not looked at, for not everything came.
            "only right.txt" | "right" if !trash => FailureReason::KeptForWhatDidNotCome,
            _ => FailureReason::ChangedSinceCompared,
        };
        assert_eq!(
            reasons(&done),
            stays.map(|it| (it.to_owned(), Some(reason(it))))
        );
        // No retry of it can help.
        assert_eq!(done.retry_spec(), None);
        let now = both(&f)[1].clone();
        for path in [
            "newer.txt",
            "in/only right.txt",
            "right/deep/new.txt",
            "right/deep/a.txt",
            "right/b.txt",
            "left/b.txt",
            "in/only left.txt",
        ] {
            assert_eq!(now[path], changed[path], "{path}");
        }
        // The rest was done.
        assert_eq!(now["older.txt"].0, Node::File(b"old left".to_vec()));
        assert_eq!(now["left/deep/a.txt"].0, Node::File(b"left a".to_vec()));
        // Once it is compared anew, it goes.
        let done = run_with_trash(&f, &job(&f, Mode::Mirror, trash));
        assert_eq!(done.outcome, Outcome::Completed, "{:?}", done.failures);
        assert_eq!(both(&f)[1], both(&f)[0]);
    }
}

/// Runs `job` on `disk` until that holds it, does `meanwhile`, and lets it go on.
#[cfg(unix)]
fn run_held(disk: &Arc<FaultyProvider>, job: &JobSpec, meanwhile: impl FnOnce()) -> JobReport {
    let vfs = disk.vfs();
    std::thread::scope(|scope| {
        let running = scope.spawn(|| run_on(job, &vfs, &NonInteractive));
        assert!(disk.wait_held(WAIT));
        meanwhile();
        disk.release();
        running.join().unwrap()
    })
}

/// A file is saved while the one that is to take its place is being written.
#[cfg(unix)]
#[test]
fn a_file_that_is_saved_during_its_copy_stays() {
    for trash in [true, false] {
        for size in [10, 5 << 20] {
            let f = fx();
            put(&f.src, "a.txt", &"new ".repeat(size / 4), 2000);
            put(&f.dst, "a.txt", "old", 1000);
            let spec = job(&f, Mode::Update, trash);
            let disk = with_trash(&f, vec![Fault::Hold { file: 0 }]);
            let done = run_held(&disk, &spec, || put(&f.dst, "a.txt", "own", 1500));
            let since = FailureReason::ChangedSinceCompared;
            assert_eq!(reasons(&done), [("a.txt".to_owned(), Some(since))]);
            let there = tree(&f.dst);
            let own = Node::File(b"own".to_vec());
            assert_eq!(
                there.into_iter().collect::<Vec<_>>(),
                [("a.txt".into(), own)]
            );
        }
    }
}

/// A folder is deleted for good, and while that goes on a file in it is saved and another one is made.
#[cfg(unix)]
#[test]
fn only_what_was_looked_at_goes_for_good() {
    let f = two();
    let spec = job(&f, Mode::Mirror, false);
    let path = v(f.dst.join("right"));
    // Counted, looked at, and then taken away.
    let disk = with_trash(&f, vec![Fault::HoldAtStat { path, call: 2 }]);
    let done = run_held(&disk, &spec, || {
        put(&f.dst, "right/b.txt", "Right b", 1001);
        put(&f.dst, "right/new/c.txt", "", 1000);
    });
    let since = Some(FailureReason::ChangedSinceCompared);
    assert_eq!(
        reasons(&done),
        ["b.txt", "new"].map(|it| (it.to_owned(), since.clone()))
    );
    let there = tree(&f.dst.join("right"));
    let there: Vec<_> = there.into_keys().collect();
    assert_eq!(there, ["b.txt", "new", "new/c.txt"]);
    assert_eq!(done.retry_spec(), None);
}

/// A file in it is open in another program: the retry knows what is left of the folder.
#[cfg(unix)]
#[test]
fn a_folder_that_went_in_part_goes_with_a_retry() {
    let f = two();
    let spec = job(&f, Mode::Mirror, false);
    let name = "a.txt".into();
    let disk = with_trash(&f, vec![Fault::FailDeleteOnce { name }]);
    let done = run_on(&spec, &disk.vfs(), &NonInteractive);
    assert_eq!(done.failures.len(), 1, "{:?}", done.failures);
    let left = tree(&f.dst.join("right"));
    assert_eq!(left.into_keys().collect::<Vec<_>>(), ["deep", "deep/a.txt"]);
    let retry = done.retry_spec().expect("a failure a retry gets past");
    let again = run_on(&retry, &disk.vfs(), &NonInteractive);
    assert_eq!(again.outcome, Outcome::Completed, "{:?}", again.failures);
    assert_eq!(both(&f)[1], both(&f)[0]);

    // What came into it since is not the job's to delete.
    let f = two();
    let spec = job(&f, Mode::Mirror, false);
    let name = "a.txt".into();
    let disk = with_trash(&f, vec![Fault::FailDeleteOnce { name }]);
    let done = run_on(&spec, &disk.vfs(), &NonInteractive);
    put(&f.dst, "right/new.txt", "", 1000);
    let retry = done.retry_spec().expect("a failure a retry gets past");
    let again = run_on(&retry, &disk.vfs(), &NonInteractive);
    let since = Some(FailureReason::ChangedSinceCompared);
    assert_eq!(reasons(&again), [("right".to_owned(), since)]);
    assert!(f.dst.join("right/new.txt").exists());
}

/// A file was moved to another folder on the left side, and cannot be read there: the one on the right
/// is the last there is.
#[cfg(unix)]
#[test]
fn nothing_goes_for_good_before_everything_has_come() {
    for trash in [true, false] {
        let f = fx();
        put(&f.src, "new/a.txt", "the only one", 1000);
        put(&f.dst, "old/a.txt", "the only one", 1000);
        let spec = job(&f, Mode::Mirror, trash);
        let name = "a.txt".into();
        let disk = with_trash(&f, vec![Fault::FailRead { name }]);
        let done = run_on(&spec, &disk.vfs(), &NonInteractive);
        assert_eq!(f.dst.join("old/a.txt").exists(), !trash);
        let kept = ("old".to_owned(), Some(FailureReason::KeptForWhatDidNotCome));
        let told = [("a.txt".to_owned(), None), kept];
        assert_eq!(reasons(&done), told[..if trash { 1 } else { 2 }]);
        // It does not go by itself either.
        assert_eq!(done.retry_of(&done.failures[1..]), None);
        let retry = done.retry_spec().expect("a failure a retry may get past");
        let again = run_with_trash(&f, &retry);
        assert_eq!(again.outcome, Outcome::Completed, "{:?}", again.failures);
        assert_eq!(both(&f)[1], both(&f)[0]);
    }
}

/// The comparison took two names for two that are one to the disk: here one file has both.
#[cfg(unix)]
#[test]
fn what_was_copied_is_not_deleted_by_its_other_name() {
    for (left, right) in [("Report.txt", "report.txt"), ("Straße", "STRASSE")] {
        for trash in [true, false] {
            for text in ["the same", "another"] {
                let f = fx();
                put(&f.src, left, "the same", 1000);
                put(&f.dst, right, text, 1000);
                let spec = job(&f, Mode::Mirror, trash);
                // Unless the disk does take the two for one.
                if !f.dst.join(left).exists() {
                    std::fs::hard_link(f.dst.join(right), f.dst.join(left)).unwrap();
                }
                let done = run_with_trash(&f, &spec);
                let stays = std::fs::read(f.dst.join(right)).unwrap();
                assert_eq!(stays, text.as_bytes());
                assert_eq!(done.outcome == Outcome::Completed, text == "the same");
            }
        }
    }
}

/// A folder is a link to another place by the time the job comes to it.
#[cfg(unix)]
#[test]
fn nothing_is_done_behind_a_link_that_took_the_place_of_a_folder() {
    for trash in [true, false] {
        let f = two();
        write_tree(&f.src, &[("in/deeper/new.txt", "")]);
        write_tree(&f.dst, &[("in/deeper/old.txt", "")]);
        let spec = job(&f, Mode::Mirror, trash);
        let away = f.root.join("away");
        std::fs::rename(f.dst.join("in"), &away).unwrap();
        std::os::unix::fs::symlink(&away, f.dst.join("in")).unwrap();
        let before = picture(&away);
        let done = run_with_trash(&f, &spec);
        assert_eq!(picture(&away), before);
        let since = Some(FailureReason::ChangedSinceCompared);
        let told = reasons(&done);
        let told = told.iter().filter(|(_, why)| *why == since);
        assert_eq!(told.count(), if trash { 5 } else { 3 });
        assert!(f.dst.join("left/deep/a.txt").exists());
    }
}

/// The copies are done and something is still being deleted when one of them is changed: the undo sees it.
#[cfg(unix)]
#[test]
fn a_copy_that_changed_while_the_rest_was_deleted_stays_with_the_undo() {
    let f = fx();
    put(&f.src, "new/a.txt", "copied", 1000);
    put(&f.dst, "old.txt", "", 1000);
    let spec = job(&f, Mode::Mirror, false);
    let path = v(f.dst.join("old.txt"));
    let disk = with_trash(&f, vec![Fault::HoldAtDelete { path }]);
    let done = run_held(&disk, &spec, || {
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(f.dst.join("new/a.txt"), "changed").unwrap();
    });
    assert_eq!(done.outcome, Outcome::Completed, "{:?}", done.failures);
    run_with_trash(&f, &JobSpec::Undo(done.undo.expect("a record")));
    assert_eq!(std::fs::read(f.dst.join("new/a.txt")).unwrap(), b"changed");
}

/// What a job was to do and what is done already, be it by an earlier run of it.
#[cfg(unix)]
#[test]
fn a_sync_that_runs_again_passes_over_what_is_done() {
    let f = two();
    let spec = job(&f, Mode::Both, true);
    assert_eq!(run_with_trash(&f, &spec).outcome, Outcome::Completed);
    let after = both(&f);
    let again = run_with_trash(&f, &spec);
    assert_eq!(again.outcome, Outcome::Completed, "{:?}", again.failures);
    assert_eq!((again.undo, both(&f)), (None, after));
    assert!(again.skipped > 0);
}

/// Nothing goes for good where the trash refuses it: what is new comes, and the rest stays.
#[cfg(target_os = "linux")]
#[test]
fn what_the_trash_refuses_stays() {
    let f = two();
    let before = both(&f);
    let done = run(&job(&f, Mode::Mirror, true));
    assert_eq!(done.outcome, Outcome::CompletedWithErrors);
    let refused = Some(FailureReason::TrashRefused);
    let names = [
        "newer.txt",
        "newer.txt",
        "older.txt",
        "only right.txt",
        "right",
    ];
    assert_eq!(
        reasons(&done),
        names.map(|it| (it.to_owned(), refused.clone()))
    );
    let after = both(&f);
    for (path, was) in &before[1] {
        assert_eq!(after[1].get(path), Some(was), "{path}");
    }
    assert!(after[1].contains_key("left/deep/a.txt"));
    assert_eq!(after[0], before[0]);
    // The retry has these alone, and no temporary file is left.
    let Some(JobSpec::Sync(retry)) = done.retry_spec() else {
        panic!("no retry");
    };
    assert_eq!((retry.work.copies.len(), retry.work.deletes.len()), (3, 2));
    let done = run_with_trash(&f, &JobSpec::Sync(retry));
    assert_eq!(done.outcome, Outcome::Completed, "{:?}", done.failures);
    assert_eq!(both(&f)[1], before[0]);
}

/// The trash of one side keeps what gives way there, though the other side has none.
#[cfg(unix)]
#[test]
fn each_side_has_a_trash_of_its_own_or_none() {
    let f = two();
    let before = both(&f);
    let JobSpec::Sync(mut spec) = job(&f, Mode::Both, true) else {
        panic!("a sync");
    };
    spec.trash = [true, false];
    let spec = JobSpec::Sync(spec);
    assert!(!spec.undoable());
    let done = run_with_trash(&f, &spec);
    assert_eq!(done.outcome, Outcome::Completed, "{:?}", done.failures);
    let Some(UndoRecord::Synced { steps, .. }) = &done.undo else {
        panic!("{:?}", done.undo);
    };
    let [
        UndoRecord::Trashed { items },
        UndoRecord::Copied { overwritten, .. },
    ] = &**steps
    else {
        panic!("{steps:?}");
    };
    let sent: Vec<_> = items.iter().map(|item| name_of(&item.original)).collect();
    assert_eq!((sent, *overwritten), (vec!["older.txt".to_owned()], 2));
    run_with_trash(&f, &JobSpec::Undo(done.undo.expect("a record")));
    assert_eq!(both(&f)[0], before[0]);
}

/// Without a trash what gives way and what is deleted is gone, and the undo says so of each.
#[test]
fn a_sync_without_a_trash_replaces_and_deletes_for_good() {
    let f = two();
    let before = both(&f);
    let done = run(&job(&f, Mode::Mirror, false));
    assert_eq!(done.outcome, Outcome::Completed, "{:?}", done.failures);
    assert_eq!(done.planned, done.done);
    assert_eq!(both(&f)[1], before[0]);
    let Some(UndoRecord::Synced { steps, .. }) = &done.undo else {
        panic!("{:?}", done.undo);
    };
    let [
        UndoRecord::Copied {
            overwritten,
            created,
            ..
        },
    ] = &**steps
    else {
        panic!("{steps:?}");
    };
    // `left` with all that is in it is one of the two.
    assert_eq!((*overwritten, created.len()), (3, 2));
}

/// A trash that keeps nothing (that of a network drive on Windows, say): it is told of each item, and the
/// undo has what it can.
#[test]
fn what_the_trash_does_not_keep_is_told() {
    let f = two();
    let before = both(&f);
    let spec = job(&f, Mode::Mirror, true);
    let disk = FaultyProvider::local(vec![Fault::TrashDeletesForGood]);
    let done = run_on(&spec, &disk.vfs(), &NonInteractive);
    assert_eq!(done.outcome, Outcome::Completed, "{:?}", done.failures);
    assert_eq!(both(&f)[1], before[0]);
    let told = done.warnings.iter().map(|it| {
        let reason = Some(FailureReason::DeletedNotTrashed);
        assert_eq!(it.reason, reason);
        name_of(it.source.as_ref().unwrap())
    });
    let mut told: Vec<_> = told.collect();
    told.sort();
    let names = [
        "newer.txt",
        "newer.txt",
        "older.txt",
        "only right.txt",
        "right",
    ];
    assert_eq!(told, names);
    let Some(UndoRecord::Synced { steps, .. }) = &done.undo else {
        panic!("{:?}", done.undo);
    };
    let [
        UndoRecord::Copied {
            overwritten,
            created,
            ..
        },
    ] = &**steps
    else {
        panic!("{steps:?}");
    };
    // What came in their places is new.
    assert_eq!((*overwritten, created.len()), (0, 5));
}

/// All of it needs room on one disk, however many folders it goes to.
#[test]
fn the_room_is_asked_for_once() {
    let f = fx();
    for folder in ["a", "b", "c"] {
        put(&f.src, &format!("{folder}/new.txt"), "four", 1000);
        std::fs::create_dir(f.dst.join(folder)).unwrap();
    }
    let spec = job(&f, Mode::Update, true);
    let space = DiskSpace {
        total: 100,
        free: 11,
        available: 11,
    };
    let disk = FaultyProvider::local(vec![Fault::Space(space)]);
    let done = run_on(&spec, &disk.vfs(), &NonInteractive);
    let [issue] = &*done.issues else {
        panic!("{:?}", done.issues);
    };
    assert_eq!(issue.target, v(&f.dst));
    let needed = IssueKind::NotEnoughSpace {
        needed: 12,
        available: 11,
    };
    assert_eq!(issue.kind, needed);
}

/// What a comparison leaves out: the file a copy is writing just now. The other names of the app are
/// those of items a job gives names, which are the user's own.
#[test]
fn a_comparison_knows_the_name_of_a_file_that_is_being_written() {
    let job = JobId::generate();
    for on_top in [true, false] {
        assert!(rf_sync::leaves_out(temp_name(job, 7).as_ref(), on_top));
        assert!(!rf_sync::leaves_out(aside_name(job, 7).as_ref(), on_top));
    }
}

/// The old file is in the trash already as its place cannot be taken: it comes back.
#[cfg(unix)]
#[test]
fn a_file_that_gave_way_for_nothing_comes_back() {
    let f = fx();
    put(&f.src, "a.txt", "new", 2000);
    put(&f.dst, "a.txt", "old", 1000);
    let before = both(&f);
    let spec = job(&f, Mode::Update, true);
    let disk = with_trash(&f, vec![Fault::FailRename { call: 0 }]);
    let failed = run_on(&spec, &disk.vfs(), &NonInteractive);
    assert_eq!(failed.outcome, Outcome::CompletedWithErrors);
    assert_eq!((failed.failures.len(), &failed.undo), (1, &None));
    assert_eq!(both(&f), before);
    let retry = failed.retry_spec().expect("a failure a retry may get past");
    let done = run_with_trash(&f, &retry);
    assert_eq!(done.outcome, Outcome::Completed, "{:?}", done.failures);
    assert_eq!(both(&f)[1], before[0]);
}

/// Of a folder that one side alone has only a part goes: it is made, with the time it has.
#[cfg(unix)]
#[test]
fn a_folder_that_goes_in_part_has_the_time_of_its_own() {
    let f = fx();
    put(&f.src, "new/a.txt", "a", 1000);
    put(&f.src, "new/b.txt", "b", 1000);
    put(&f.src, "new/in/c.txt", "c", 1000);
    put(&f.src, "new/in/d.txt", "d", 1000);
    for folder in ["new/in", "new"] {
        set_mtime(&f.src.join(folder), 1500);
    }
    let compared = compared(&f);
    let mut plan = Plan::of(&compared, Mode::Update);
    for name in ["b.txt", "d.txt"] {
        let at = compared.rows.iter().position(|row| row.name == *name);
        plan.choose(&compared, at.unwrap(), Choice::Leave);
    }
    let spec = job_of(&f, &compared, &plan, true);
    let done = run_with_trash(&f, &spec);
    assert_eq!(done.outcome, Outcome::Completed, "{:?}", done.failures);
    assert_eq!(done.planned, done.done);
    let made = tree(&f.dst);
    let names: Vec<_> = made.keys().map(String::as_str).collect();
    assert_eq!(names, ["new", "new/a.txt", "new/in", "new/in/c.txt"]);
    for folder in ["new/in", "new"] {
        assert_eq!(mtime(&f.dst.join(folder)), at(1500), "{folder}");
    }
    let undone = run_with_trash(&f, &JobSpec::Undo(done.undo.expect("a record")));
    assert_eq!(undone.outcome, Outcome::Completed, "{:?}", undone.failures);
    assert_eq!(tree(&f.dst).len(), 0);
}

#[cfg(unix)]
#[test]
fn a_link_gives_way_to_a_link() {
    use std::os::unix::fs::symlink;

    let f = fx();
    for (root, target) in [(&f.src, "there"), (&f.dst, "elsewhere")] {
        symlink(target, root.join("link")).unwrap();
        std::fs::create_dir(root.join("there")).unwrap();
        symlink("the same", root.join("same")).unwrap();
    }
    let done = run_with_trash(&f, &job(&f, Mode::Mirror, true));
    assert_eq!(done.outcome, Outcome::Completed, "{:?}", done.failures);
    assert_eq!(done.done.files, 1);
    let leads = |root: &Path| std::fs::read_link(root.join("link")).unwrap();
    assert_eq!(leads(&f.dst), Path::new("there"));
    let undone = run_with_trash(&f, &JobSpec::Undo(done.undo.expect("a record")));
    assert_eq!(undone.outcome, Outcome::Completed, "{:?}", undone.failures);
    assert_eq!(leads(&f.dst), Path::new("elsewhere"));
}

/// Every content of a file below `root`, in order.
#[cfg(unix)]
fn contents(root: &Path) -> Vec<Vec<u8>> {
    let nodes = tree(root).into_values();
    let files = nodes.filter_map(|node| match node {
        Node::File(content) => Some(content),
        _ => None,
    });
    let mut files: Vec<_> = files.collect();
    files.sort();
    files
}

/// Runs `job` until its rename number `call`, where the app is killed, and lets the next start go on with
/// it; `None` when it ended before.
#[cfg(unix)]
fn cut_off(f: &Fx, job: JobSpec, call: usize) -> Option<Arc<JobReport>> {
    let start = |disk: &Arc<FaultyProvider>| {
        let config = EngineConfig::new(disk.vfs(), Arc::new(NonInteractive));
        JobEngine::start(config.with_journal(f.root.join("state")))
    };
    let disk = with_trash(f, vec![Fault::CrashAtRenameNumber { call }]);
    let (engine, events) = start(&disk);
    engine.submit(job);
    loop {
        if disk.wait_crashed(std::time::Duration::from_millis(2)) {
            break;
        }
        let ended = |event| matches!(event, JobEvent::Finished { .. });
        if events.try_iter().any(ended) {
            assert!(shutdown_with_grace(&engine, WAIT, WAIT));
            return None;
        }
    }
    std::mem::forget(engine);
    let (engine, events) = start(&with_trash(f, Vec::new()));
    let jobs = loop {
        if let JobEvent::Recovered { jobs, .. } = events.recv_timeout(WAIT).unwrap() {
            break jobs;
        }
    };
    let [job] = &*jobs else {
        panic!("{jobs:?}");
    };
    let again = engine.resubmit_recovered(job.id).expect("a job to go on");
    let done = wait_finished(&events, again, WAIT);
    assert!(shutdown_with_grace(&engine, WAIT, WAIT));
    Some(done)
}

/// The app is killed at each of the renames of a sync. At the next start the job goes on, both folders
/// end alike, and every file that gave way or was deleted is in the trash.
#[cfg(unix)]
#[test]
fn a_sync_that_is_cut_off_anywhere_goes_on() {
    for call in 0.. {
        let f = two();
        let (alike, old) = (both(&f)[0].clone(), contents(&f.dst));
        let done = cut_off(&f, job(&f, Mode::Mirror, true), call);
        if let Some(done) = &done {
            let failures = &done.failures;
            assert_eq!(done.outcome, Outcome::Completed, "{call}: {failures:?}");
        }
        assert_eq!(both(&f), [alike.clone(), alike], "{call}");
        // Nothing that was there is lost.
        let mut kept = contents(&f.root.join("Trash").join("files"));
        kept.extend(contents(&f.dst));
        for content in old {
            assert!(kept.contains(&content), "{call}: {content:?}");
        }
        if done.is_none() {
            assert!(call > 5, "{call}");
            break;
        }
    }
}

/// An undo that was cut off has undone some of the steps, from the last. The next start runs it from its
/// beginning: both folders are as they were. Its own undo takes nothing from its place that it has
/// nothing to put there for, and one that was cut off goes on as well.
#[cfg(unix)]
#[test]
fn an_undo_that_was_cut_off_goes_on() {
    for undone in 0..=3 {
        let f = two();
        let before = both(&f);
        let done = run_with_trash(&f, &job(&f, Mode::Mirror, true));
        let undo = done.undo.expect("a record");
        let UndoRecord::Synced { steps, .. } = &undo else {
            panic!("{undo:?}");
        };
        assert_eq!(steps.len(), 3);
        for step in steps.iter().rev().take(undone) {
            let report = run_with_trash(&f, &JobSpec::Undo(step.clone()));
            let failures = &report.failures;
            assert_eq!(report.outcome, Outcome::Completed, "{undone}: {failures:?}");
            assert_eq!(report.done_before, [], "{undone}");
        }
        let back = steps.iter().rev().take(undone).flat_map(|step| match step {
            UndoRecord::Trashed { items } => items.as_slice(),
            _ => &[],
        });
        let mut back: Vec<_> = back.map(|item| item.original.clone()).collect();
        let done = run_with_trash(&f, &JobSpec::Undo(undo));
        assert_eq!(
            done.outcome,
            Outcome::Completed,
            "{undone}: {:?}",
            done.failures
        );
        // It tells what was back before it.
        let mut told = done.done_before.clone();
        told.sort_by_key(ToString::to_string);
        back.sort_by_key(ToString::to_string);
        assert_eq!(told, back, "{undone}");
        assert_eq!(both(&f), before, "{undone}");
        let redone = run_with_trash(&f, &JobSpec::Undo(done.undo.expect("a record")));
        let failures = &redone.failures;
        assert_eq!(redone.outcome, Outcome::Completed, "{undone}: {failures:?}");
        let names = |root: &Path| tree(root).into_keys().collect::<Vec<_>>();
        for name in ["newer.txt", "older.txt", "in/newer.txt"] {
            assert!(
                names(&f.dst).iter().any(|it| it == name),
                "{undone}: {name}"
            );
        }
    }
}

/// The same for an undo of the undo.
#[cfg(unix)]
#[test]
fn a_redo_that_was_cut_off_goes_on() {
    for redone in 0..=3 {
        let f = two();
        let done = run_with_trash(&f, &job(&f, Mode::Mirror, true));
        let after = both(&f);
        let undone = run_with_trash(&f, &JobSpec::Undo(done.undo.expect("a record")));
        let redo = undone.undo.expect("a record");
        let UndoRecord::Synced { steps, .. } = &redo else {
            panic!("{redo:?}");
        };
        assert_eq!(steps.len(), 3);
        for step in steps.iter().rev().take(redone) {
            let report = run_with_trash(&f, &JobSpec::Undo(step.clone()));
            let failures = &report.failures;
            assert_eq!(report.outcome, Outcome::Completed, "{redone}: {failures:?}");
        }
        let done = run_with_trash(&f, &JobSpec::Undo(redo));
        let failures = &done.failures;
        assert_eq!(done.outcome, Outcome::Completed, "{redone}: {failures:?}");
        assert_eq!(both(&f), after, "{redone}");
    }
}

/// Who empties the trash keeps the copies: an undo takes none from a name that it has nothing else for.
#[cfg(unix)]
#[test]
fn an_undo_of_a_sync_after_the_trash_was_emptied() {
    let f = two();
    let done = run_with_trash(&f, &job(&f, Mode::Mirror, true));
    let after = both(&f);
    std::fs::remove_dir_all(f.root.join("Trash")).unwrap();
    let undone = run_with_trash(&f, &JobSpec::Undo(done.undo.expect("a record")));
    assert_eq!(undone.outcome, Outcome::CompletedWithErrors);
    let now = both(&f)[1].clone();
    for name in ["newer.txt", "older.txt", "in/newer.txt"] {
        assert_eq!(now[name], after[1][name], "{name}");
    }
}

/// The undo of a sync is stopped at any of its looks at what gives way: each has a file at its name.
#[cfg(unix)]
#[test]
fn a_stopped_undo_of_a_sync_leaves_a_file_at_every_name() {
    let names = ["newer.txt", "older.txt", "in/newer.txt"];
    for name in names {
        for call in 0.. {
            let f = two();
            let done = run_with_trash(&f, &job(&f, Mode::Mirror, true));
            let hold = Fault::HoldAtStat {
                path: v(f.dst.join(name)),
                call,
            };
            let undo = JobSpec::Undo(done.undo.expect("a record"));
            let after = both(&f);
            let Some(stopped) = stop_when_held(&with_trash(&f, vec![hold]), &undo) else {
                assert!(call > 0);
                break;
            };
            assert_eq!(stopped.failures, []);
            let now = both(&f)[1].clone();
            for name in names {
                assert!(now.contains_key(name), "{call}: {name}");
            }
            if let Some(undo) = stopped.undo {
                let redone = run_with_trash(&f, &JobSpec::Undo(undo));
                assert_eq!(redone.failures, []);
            }
            assert_eq!(both(&f), after, "{name} {call}");
        }
    }
}

/// A copy that changed since stays with its undo, and what it replaced stays in the trash; all the rest
/// is as it was.
#[cfg(unix)]
#[test]
fn an_undo_leaves_a_copy_that_changed_since() {
    let f = two();
    let before = both(&f);
    let done = run_with_trash(&f, &job(&f, Mode::Mirror, true));
    put(&f.dst, "newer.txt", "worked on since", 5000);
    let undone = run_with_trash(&f, &JobSpec::Undo(done.undo.expect("a record")));
    assert_eq!(undone.outcome, Outcome::CompletedWithErrors);
    let names: Vec<_> = reasons(&undone).into_iter().map(|(name, _)| name).collect();
    assert_eq!(names, ["newer.txt"], "{:?}", undone.failures);
    assert_eq!(
        undone.failures[0].reason,
        Some(FailureReason::ChangedSinceReplaced)
    );
    let mut now = both(&f)[1].clone();
    let kept = now.insert("newer.txt".to_owned(), before[1]["newer.txt"].clone());
    let (content, _) = kept.unwrap();
    assert_eq!(content, Node::File(b"worked on since".to_vec()));
    assert_eq!(now, before[1]);
    let kept = contents(&f.root.join("Trash").join("files"));
    assert!(kept.contains(&b"old right".to_vec()));
}
