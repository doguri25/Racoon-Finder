//! Leaving one of the files alike (DUP-03): the others go to the trash or become hard links of it, a
//! file that is not what was found stays, and wherever it fails or is cut off, every name keeps a file.
//! What goes to the trash goes to one of the test's own (on Unix), never to the user's.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
#[cfg(unix)]
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use rf_core::ErrorKind;
use rf_jobs::testkit::{Fault, FaultyProvider, temp_files, tree, write_tree};
use rf_jobs::{
    Alike, CreatedItem, DedupeAct, DedupeSpec, DefaultLanes, ErrorPolicy, FailureReason, JobKind,
    JobReport, JobSpec, LaneId, LanePolicy, NonInteractive, Outcome, Stage,
};
#[cfg(unix)]
use rf_jobs::{
    DeleteMethod, DeleteSpec, EngineConfig, ErrorAction, ErrorAnswer, ExecEnv, ExecEvent,
    JobEngine, JobEvent, JobId, Patience, SyncedBy, UndoRecord, execute, temp_name,
    testkit::{ScriptedResolver, shutdown_with_grace, wait_finished},
};
use rf_vfs::{LocalProvider, Provider};

#[cfg(unix)]
const WAIT: std::time::Duration = std::time::Duration::from_secs(20);

const BOTH: [DedupeAct; 2] = [DedupeAct::Trash, DedupeAct::Link];

/// Three files alike, in two folders, each last changed at a time of its own.
struct Three {
    f: Fx,
    keep: PathBuf,
    go: [PathBuf; 2],
}

fn three() -> Three {
    let f = fx();
    let keep = f.src.join("keep.txt");
    let go = [f.src.join("one.txt"), f.dst.join("two.txt")];
    for (path, seconds) in [(&keep, 1000), (&go[0], 2000), (&go[1], 3000)] {
        std::fs::write(path, "alike").unwrap();
        set_mtime(path, seconds);
    }
    Three { f, keep, go }
}

fn found(path: &Path) -> CreatedItem {
    CreatedItem::from_entry(v(path), &LocalProvider::new().stat(&v(path)).unwrap())
}

fn spec_of(keep: &Path, go: &[PathBuf], act: DedupeAct) -> DedupeSpec {
    DedupeSpec {
        alike: vec![Alike {
            keep: found(keep),
            go: go.iter().map(|path| found(path)).collect(),
        }],
        act,
        errors: ErrorPolicy::Continue,
        resumed: false,
    }
}

fn job_of(keep: &Path, go: &[PathBuf], act: DedupeAct) -> JobSpec {
    JobSpec::Dedupe(Box::new(spec_of(keep, go, act)))
}

impl Three {
    fn job(&self, act: DedupeAct) -> JobSpec {
        job_of(&self.keep, &self.go, act)
    }

    /// How many files are in the trash of the test.
    fn trashed(&self) -> usize {
        let files = self.f.root.join("Trash").join("files");
        std::fs::read_dir(files).map_or(0, Iterator::count)
    }

    /// Every file, as it is now.
    fn now(&self) -> Vec<CreatedItem> {
        let files = [&self.keep, &self.go[0], &self.go[1]];
        files.map(|path| found(path)).to_vec()
    }

    fn temps(&self) -> usize {
        temp_files(&self.f.src).len() + temp_files(&self.f.dst).len()
    }

    /// Whether `path` is another name of the one that stays.
    #[cfg(unix)]
    fn is_linked(&self, path: &Path) -> bool {
        found(path).identity == found(&self.keep).identity
    }
}

/// The local disk with a trash of the test's own; where there can be none, what would go to the user's is
/// deleted for good.
fn disk(f: &Fx, faults: Vec<Fault>) -> Arc<FaultyProvider> {
    #[cfg(unix)]
    let trash = Fault::TrashInto {
        root: f.root.join("Trash"),
    };
    #[cfg(not(unix))]
    let trash = {
        let _ = f;
        Fault::TrashDeletesForGood
    };
    FaultyProvider::local(faults.into_iter().chain([trash]).collect())
}

fn run_with(f: &Fx, job: &JobSpec, faults: Vec<Fault>) -> JobReport {
    run_on(job, &disk(f, faults).vfs(), &NonInteractive)
}

/// Runs `job` and checks that everything it was to do was done.
#[cfg(unix)]
fn run_whole(f: &Fx, job: &JobSpec) -> JobReport {
    let done = run_with(f, job, Vec::new());
    assert_eq!(done.outcome, Outcome::Completed, "{:?}", done.failures);
    assert_eq!(done.warnings, []);
    done
}

fn reasons(report: &JobReport) -> Vec<Option<FailureReason>> {
    let failures = report.failures.iter();
    failures.map(|failure| failure.reason.clone()).collect()
}

#[test]
fn a_job_of_files_alike_is_a_job_of_its_own() {
    let t = three();
    for act in BOTH {
        let job = t.job(act);
        assert_eq!(job.kind(), JobKind::Dedupe);
        assert_eq!(DefaultLanes.lane(&job), LaneId::MAIN);
        assert!(job.journaled() && job.can_run_again() && job.undoable());
        for folder in [&t.f.src, &t.f.dst, &t.f.root] {
            assert!(job.works_in(&v(folder)));
        }
        assert!(!job.works_in(&v(t.f.root.join("other"))));
    }
    assert_eq!(JobKind::Dedupe.name(), "dedupe");
}

#[cfg(unix)]
#[test]
fn the_others_go_to_the_trash_and_come_back() {
    let t = three();
    let before = t.now();
    let done = run_whole(&t.f, &t.job(DedupeAct::Trash));
    assert_eq!((done.done.files, done.planned.files), (2, 2));
    assert!(t.keep.exists() && t.go.iter().all(|path| !path.exists()));
    assert_eq!(t.trashed(), 2);
    let Some(undo @ UndoRecord::Trashed { .. }) = done.undo else {
        panic!("{:?}", done.undo);
    };
    let undone = run_whole(&t.f, &JobSpec::Undo(undo));
    assert_eq!(t.now(), before);
    run_whole(&t.f, &JobSpec::Undo(undone.undo.expect("a record")));
    assert!(t.keep.exists() && t.go.iter().all(|path| !path.exists()));
}

#[cfg(unix)]
#[test]
fn the_others_become_links_and_themselves_again() {
    let t = three();
    let before = t.now();
    let done = run_whole(&t.f, &t.job(DedupeAct::Link));
    assert_eq!((done.done.files, done.planned.files), (2, 2));
    let kept = found(&t.keep);
    for path in &t.go {
        // Its content, its time and its identity are those of the one that stays.
        let path = v(path);
        assert_eq!(
            found(path.as_local().unwrap()),
            CreatedItem {
                path,
                ..kept.clone()
            }
        );
    }
    assert_eq!((t.trashed(), t.temps()), (2, 0));
    let Some(undo) = done.undo else {
        panic!("no record");
    };
    let by = |record: &UndoRecord| match record {
        UndoRecord::Synced { by, items, .. } => (*by, *items),
        other => panic!("{other:?}"),
    };
    assert_eq!(by(&undo).0, SyncedBy::Links);
    let undone = run_whole(&t.f, &JobSpec::Undo(undo));
    assert_eq!(t.now(), before);
    let redo = undone.undo.expect("a record");
    assert_eq!(by(&redo).0, SyncedBy::Links);
    // The links in the trash are names of a file that somebody may have to do with.
    std::thread::sleep(std::time::Duration::from_millis(50));
    set_mtime(&t.keep, 1000);
    run_whole(&t.f, &JobSpec::Undo(redo));
    assert!(t.go.iter().all(|path| t.is_linked(path)));
}

/// The user stops an undo, or an undo of it, at any of its looks at the files: every name has a file, and
/// what is undone next has all of them as they were before.
#[cfg(unix)]
#[test]
fn a_stopped_undo_leaves_a_file_at_every_name() {
    let mut halfway = 0;
    for (redo, at) in [(false, 0), (false, 1), (true, 0), (true, 1)] {
        for call in 0.. {
            let t = three();
            let mut undo = run_whole(&t.f, &t.job(DedupeAct::Link)).undo;
            if redo {
                undo = run_whole(&t.f, &JobSpec::Undo(undo.expect("a record"))).undo;
            }
            let before = t.now();
            let disk = disk(
                &t.f,
                vec![Fault::HoldAtStat {
                    path: v(&t.go[at]),
                    call,
                }],
            );
            let job = JobSpec::Undo(undo.expect("a record"));
            let Some(stopped) = stop_when_held(&disk, &job) else {
                assert!(call > 0);
                break;
            };
            assert_eq!(stopped.failures, []);
            let is_linked = t.go.each_ref().map(|path| t.is_linked(path));
            halfway += usize::from(is_linked[0] != is_linked[1]);
            if let Some(undo) = stopped.undo {
                run_whole(&t.f, &JobSpec::Undo(undo));
            }
            assert_eq!(t.now(), before, "{redo} {at} {call}");
        }
    }
    assert!(halfway > 1, "{halfway}");
}

/// The file that gave way does not get its place back: its link does.
#[cfg(unix)]
#[test]
fn a_link_comes_back_when_the_file_before_it_does_not() {
    let t = three();
    let before = t.now();
    let done = run_whole(&t.f, &t.job(DedupeAct::Link));
    let undo = JobSpec::Undo(done.undo.expect("a record"));
    let fails = Fault::FailRestore {
        name: "one.txt".into(),
    };
    // Not even the link comes back with this disk. One failure says so.
    let undone = run_with(&t.f, &undo, vec![fails]);
    assert_eq!(undone.failures.len(), 1, "{:?}", undone.failures);
    assert_eq!(
        (t.go[0].exists(), found(&t.go[1])),
        (false, before[2].clone())
    );
    // Its own undo has both.
    run_whole(&t.f, &JobSpec::Undo(undone.undo.expect("a record")));
    assert!(t.go.iter().all(|path| t.is_linked(path)));
}

/// All the names of one file, sent to the trash together or one after the other, come back.
#[cfg(unix)]
#[test]
fn links_that_were_deleted_come_back() {
    let t = three();
    run_whole(&t.f, &t.job(DedupeAct::Link));
    let delete = |paths: &[PathBuf]| {
        let delete = JobSpec::Delete(DeleteSpec {
            paths: paths.iter().map(v).collect(),
            method: DeleteMethod::Trash,
            errors: ErrorPolicy::Continue,
            retried: false,
        });
        run_whole(&t.f, &delete).undo.expect("a record")
    };
    let together = [delete(&t.go)];
    let [first, second] = t.go.each_ref().map(std::slice::from_ref);
    let bring_back = |undo: UndoRecord| {
        run_whole(&t.f, &JobSpec::Undo(undo));
    };
    together.into_iter().for_each(bring_back);
    assert!(t.go.iter().all(|path| t.is_linked(path)));
    let apart = [delete(first), delete(second)];
    apart.into_iter().for_each(bring_back);
    assert!(t.go.iter().all(|path| t.is_linked(path)));
}

/// The file that stayed was worked on since, and so was every link of it: they stay, and each says once
/// where the file is that it replaced.
#[cfg(unix)]
#[test]
fn an_undo_leaves_the_links_of_a_file_that_was_worked_on() {
    let t = three();
    let done = run_whole(&t.f, &t.job(DedupeAct::Link));
    std::fs::write(&t.keep, "worked on").unwrap();
    let undone = run_with(
        &t.f,
        &JobSpec::Undo(done.undo.expect("a record")),
        Vec::new(),
    );
    let changed = Some(FailureReason::ChangedSinceReplaced);
    assert_eq!(reasons(&undone), [changed.clone(), changed]);
    assert!(t.go.iter().all(|path| t.is_linked(path)));
    assert_eq!((t.trashed(), undone.undo), (2, None));
}

/// The window tells its user to empty the trash to have the room. An undo then takes no link away.
#[cfg(unix)]
#[test]
fn an_undo_leaves_the_links_of_files_that_are_nowhere_else() {
    let t = three();
    let before = t.now();
    let done = run_whole(&t.f, &t.job(DedupeAct::Link));
    let undo = done.undo.expect("a record");
    std::fs::remove_file(t.f.root.join("Trash").join("files").join("one.txt")).unwrap();
    let undone = run_with(&t.f, &JobSpec::Undo(undo), Vec::new());
    let [failure] = &*undone.failures else {
        panic!("{:?}", undone.failures);
    };
    assert_eq!(
        (failure.kind, &failure.target),
        (ErrorKind::NotFound, &Some(v(&t.go[0])))
    );
    assert!(t.is_linked(&t.go[0]));
    assert_eq!(found(&t.go[1]), before[2]);
    // The other way goes the one that came back alone.
    run_whole(&t.f, &JobSpec::Undo(undone.undo.expect("a record")));
    assert!(t.go.iter().all(|path| t.is_linked(path)));
}

/// While the links are in the trash, their file is worked on under its other name: they are what they were
/// no more, and what has their places stays there.
#[cfg(unix)]
#[test]
fn a_redo_takes_nothing_away_for_links_that_are_not_what_they_were() {
    let t = three();
    let before = t.now();
    let done = run_whole(&t.f, &t.job(DedupeAct::Link));
    let undone = run_whole(&t.f, &JobSpec::Undo(done.undo.expect("a record")));
    std::fs::write(&t.keep, "worked on since").unwrap();
    let redo = JobSpec::Undo(undone.undo.expect("a record"));
    let redone = run_with(&t.f, &redo, Vec::new());
    let changed = Some(FailureReason::TrashItemChanged);
    assert_eq!(reasons(&redone), [changed.clone(), changed]);
    assert_eq!(t.now()[1..], before[1..]);
    assert_eq!(redone.undo, None);
}

#[test]
fn a_file_that_changed_since_stays() {
    for act in BOTH {
        let changes: [fn(&Path); 3] = [
            |path| std::fs::write(path, "worked on").unwrap(),
            |path| set_mtime(path, 9000),
            // Another file, which looks the same.
            |path| {
                let other = path.with_extension("other");
                std::fs::write(&other, "alike").unwrap();
                set_mtime(&other, 2000);
                std::fs::rename(&other, path).unwrap();
            },
        ];
        for change in changes {
            let t = three();
            let job = job_of(&t.keep, &t.go[..1], act);
            change(&t.go[0]);
            let before = t.now();
            let done = run_with(&t.f, &job, Vec::new());
            assert_eq!(reasons(&done), [Some(FailureReason::ChangedSinceFound)]);
            assert_eq!((t.now(), t.temps(), t.trashed()), (before, 0, 0));
            assert_eq!(done.undo, None);
            // It is not found alike again by another try.
            assert_eq!(done.retry_spec(), None);
        }
    }
}

/// Nothing goes while the one that is to stay is not there as it was found.
#[test]
fn the_others_stay_when_the_one_to_stay_does_not() {
    let changes: [fn(&Path); 5] = [
        |path| std::fs::remove_file(path).unwrap(),
        |path| std::fs::write(path, "other").unwrap(),
        |path| set_mtime(path, 9000),
        |path| {
            std::fs::remove_file(path).unwrap();
            std::fs::create_dir(path).unwrap();
        },
        |path| {
            let other = path.with_extension("other");
            std::fs::write(&other, "alike").unwrap();
            set_mtime(&other, 1000);
            std::fs::rename(&other, path).unwrap();
        },
    ];
    for act in BOTH {
        for change in changes {
            let t = three();
            let job = t.job(act);
            change(&t.keep);
            let before = t.go.each_ref().map(|path| found(path));
            let done = run_with(&t.f, &job, Vec::new());
            let left = Some(FailureReason::NoneWouldBeLeft);
            assert_eq!(reasons(&done), [left.clone(), left], "{act:?}");
            assert_eq!(t.go.each_ref().map(|path| found(path)), before);
            assert_eq!((t.temps(), t.trashed()), (0, 0));
            assert_eq!((done.undo.clone(), done.retry_spec()), (None, None));
        }
    }
}

/// A file never gives way to itself, by its own path or by another name of it.
#[test]
fn a_file_does_not_give_way_to_itself() {
    for act in BOTH {
        let t = three();
        let twin = t.f.dst.join("twin.txt");
        std::fs::hard_link(&t.keep, &twin).unwrap();
        for go in [&t.keep, &twin] {
            let job = job_of(&t.keep, std::slice::from_ref(go), act);
            let done = run_with(&t.f, &job, Vec::new());
            assert_eq!(reasons(&done), [Some(FailureReason::NoneWouldBeLeft)]);
            assert!(t.keep.exists() && twin.exists());
            assert_eq!((t.temps(), t.trashed()), (0, 0));
        }
    }
}

/// The same folder by two paths, on a disk that does not know its files or gives each path others: what
/// went with the one that stays comes back.
#[cfg(unix)]
#[test]
fn a_file_by_another_path_comes_back() {
    for act in BOTH {
        for same in [false, true] {
            let t = three();
            let other = t.f.root.join("share");
            std::os::unix::fs::symlink(&t.f.src, &other).unwrap();
            let fault = if same {
                Fault::NoIdentity
            } else {
                Fault::OtherVolume { under: v(&other) }
            };
            let disk = disk(&t.f, vec![fault]);
            let seen = |path: &Path| {
                let entry = disk.stat(&v(path)).unwrap();
                CreatedItem::from_entry(v(path), &entry)
            };
            let mut spec = spec_of(&t.keep, &[], act);
            spec.alike[0].keep = seen(&t.keep);
            spec.alike[0].go = vec![seen(&other.join("keep.txt"))];
            let before = t.now();
            let job = JobSpec::Dedupe(Box::new(spec));
            let done = run_on(&job, &disk.vfs(), &NonInteractive);
            assert_eq!(reasons(&done), [Some(FailureReason::NoneWouldBeLeft)]);
            assert_eq!((t.now(), t.temps(), t.trashed()), (before, 0, 0));
            assert_eq!(done.undo, None);
        }
    }
}

#[test]
fn a_file_that_is_gone_is_passed_over() {
    for act in BOTH {
        let t = three();
        let job = job_of(&t.keep, &t.go[..1], act);
        std::fs::remove_file(&t.go[0]).unwrap();
        let done = run_with(&t.f, &job, Vec::new());
        assert_eq!(done.outcome, Outcome::Completed, "{:?}", done.failures);
        assert_eq!((done.skipped, done.done.files), (1, 0));
        // The name is left as it is, too.
        assert!(!t.go[0].exists());
        assert_eq!(done.undo, None);
    }
}

#[test]
fn nothing_changes_when_the_trash_refuses() {
    for act in BOTH {
        let t = three();
        let before = t.now();
        let refuses = Fault::FailDelete {
            name: "one.txt".into(),
        };
        let job = job_of(&t.keep, &t.go[..1], act);
        let done = run_with(&t.f, &job, vec![refuses]);
        let [failure] = &*done.failures else {
            panic!("{:?}", done.failures);
        };
        assert_eq!(
            (failure.stage, failure.kind),
            (Stage::Delete, ErrorKind::PermissionDenied)
        );
        assert_eq!((t.now(), t.trashed()), (before, 0));
        assert_eq!(done.undo, None);
    }
}

/// The link is made before anything goes to the trash.
#[test]
fn nothing_goes_where_there_can_be_no_link() {
    let elsewhere = Some(FailureReason::OtherVolume);
    let full = Some(FailureReason::NoMoreNames);
    for (fault, kind, reason, again) in [
        (Fault::NoHardLinks, ErrorKind::Unsupported, None, true),
        (
            Fault::CrossDevice,
            ErrorKind::CrossesDevices,
            elsewhere,
            false,
        ),
        (Fault::NoMoreNames, ErrorKind::Other, full, false),
    ] {
        let t = three();
        let before = t.now();
        let done = run_with(&t.f, &t.job(DedupeAct::Link), vec![fault]);
        assert_eq!(done.failures.len(), 2);
        for failure in &done.failures {
            assert_eq!(
                (failure.stage, failure.kind, &failure.reason),
                (Stage::Write, kind, &reason)
            );
        }
        assert_eq!((t.now(), t.temps(), t.trashed()), (before, 0, 0));
        assert_eq!((&done.undo, done.retry_spec().is_some()), (&None, again));
    }
}

/// The link took its time, and the file that was to go was worked on meanwhile, or the one to stay was,
/// or something else has the name that the link had: nothing goes.
#[cfg(unix)]
#[test]
fn both_are_looked_at_again_when_the_link_is_made() {
    let changed = FailureReason::ChangedSinceFound;
    let left = FailureReason::NoneWouldBeLeft;
    for (what, reason) in [("go", changed), ("keep", left.clone()), ("temp", left)] {
        let t = three();
        let id = JobId::generate();
        let temp = t.f.src.join(temp_name(id, 0));
        let held = Fault::HoldAt { path: v(&temp) };
        let disk = disk(&t.f, vec![held]);
        let vfs = disk.vfs();
        let job = job_of(&t.keep, &t.go[..1], DedupeAct::Link);
        let done = std::thread::scope(|scope| {
            let run = scope.spawn(|| execute(id, &job, &ExecEnv::new(&vfs, &NonInteractive)));
            assert!(disk.wait_held(WAIT));
            match what {
                "go" => std::fs::write(&t.go[0], "worked on").unwrap(),
                "keep" => std::fs::write(&t.keep, "worked on").unwrap(),
                _ => {
                    std::fs::remove_file(&temp).unwrap();
                    std::fs::write(&temp, "alike").unwrap();
                    set_mtime(&temp, 1000);
                }
            }
            disk.release();
            run.join().unwrap()
        });
        assert_eq!(reasons(&done), [Some(reason)], "{what}");
        assert!(t.go[0].exists() && !t.is_linked(&t.go[0]), "{what}");
        assert_eq!((t.trashed(), t.temps(), done.undo), (0, 0, None), "{what}");
    }
}

/// Neither the link gets the name of the file nor the file its place: it says where the file is, and
/// another try gives the name its link.
#[cfg(unix)]
#[test]
fn a_file_that_cannot_come_back_is_said_to_be_in_the_trash() {
    let t = three();
    let faults = vec![
        Fault::FailRename { call: 0 },
        Fault::FailRestore {
            name: "one.txt".into(),
        },
    ];
    let job = job_of(&t.keep, &t.go[..1], DedupeAct::Link);
    let done = run_with(&t.f, &job, faults);
    assert_eq!(reasons(&done), [Some(FailureReason::OnlyInTrash)]);
    assert_eq!((t.go[0].exists(), t.trashed(), t.temps()), (false, 1, 0));
    assert!(matches!(done.undo, Some(UndoRecord::Synced { .. })));
    run_whole(&t.f, &done.retry_spec().expect("another try"));
    assert!(t.is_linked(&t.go[0]));
}

#[cfg(unix)]
#[test]
fn a_file_comes_back_when_its_link_does_not_get_its_name() {
    let t = three();
    let before = found(&t.go[0]);
    let done = run_with(
        &t.f,
        &t.job(DedupeAct::Link),
        vec![Fault::FailRename { call: 0 }],
    );
    let [failure] = &*done.failures else {
        panic!("{:?}", done.failures);
    };
    assert_eq!(
        (failure.stage, &failure.source),
        (Stage::Commit, &Some(v(&t.go[0])))
    );
    assert_eq!(found(&t.go[0]), before);
    assert!(t.is_linked(&t.go[1]));
    assert_eq!((t.temps(), t.trashed(), done.done.files), (0, 1, 1));
    // Another try is for the one that failed, and does it.
    let retry = done.retry_spec().expect("another try");
    let JobSpec::Dedupe(spec) = &retry else {
        panic!("{retry:?}");
    };
    assert_eq!(spec.alike.len(), 1);
    assert_eq!(spec.alike[0].keep, found(&t.keep));
    assert_eq!(spec.alike[0].go, [before]);
    run_whole(&t.f, &retry);
    assert!(t.is_linked(&t.go[0]));
}

/// The same, when the user says at once that it is to be tried again.
#[cfg(unix)]
#[test]
fn another_try_at_once_begins_anew() {
    let t = three();
    let mut spec = spec_of(&t.keep, &t.go[..1], DedupeAct::Link);
    spec.errors = ErrorPolicy::Ask;
    let again = ErrorAnswer {
        action: ErrorAction::Retry,
        apply_to_all: false,
    };
    let resolver = ScriptedResolver::new().on_error(again);
    let disk = disk(&t.f, vec![Fault::FailRename { call: 0 }]);
    let before = t.now();
    let done = run_on(&JobSpec::Dedupe(Box::new(spec)), &disk.vfs(), &resolver);
    assert_eq!(done.outcome, Outcome::Completed, "{:?}", done.failures);
    assert!(t.is_linked(&t.go[0]));
    assert_eq!((t.temps(), t.trashed()), (0, 1));
    run_whole(&t.f, &JobSpec::Undo(done.undo.expect("a record")));
    assert_eq!(t.now(), before);
}

/// What came to the name while the file was on its way is not replaced: the file is in the trash, and
/// the undo has it.
#[cfg(unix)]
#[test]
fn what_came_to_the_name_meanwhile_stays() {
    let t = three();
    let id = JobId::generate();
    let temp = t.f.src.join(temp_name(id, 0));
    let disk = disk(&t.f, vec![Fault::HoldAtRename { path: v(&temp) }]);
    let vfs = disk.vfs();
    let job = job_of(&t.keep, &t.go[..1], DedupeAct::Link);
    let done = std::thread::scope(|scope| {
        let run = scope.spawn(|| execute(id, &job, &ExecEnv::new(&vfs, &NonInteractive)));
        assert!(disk.wait_held(WAIT));
        std::fs::write(&t.go[0], "came meanwhile").unwrap();
        disk.release();
        run.join().unwrap()
    });
    assert_eq!(done.failures.len(), 1);
    assert_eq!(std::fs::read(&t.go[0]).unwrap(), b"came meanwhile");
    assert_eq!((t.temps(), t.trashed()), (0, 1));
    std::fs::remove_file(&t.go[0]).unwrap();
    run_whole(&t.f, &JobSpec::Undo(done.undo.expect("a record")));
    assert_eq!(std::fs::read(&t.go[0]).unwrap(), b"alike");
    assert!(!t.is_linked(&t.go[0]));
}

/// A server may say that it failed when it did what it was asked.
#[cfg(unix)]
#[test]
fn what_was_done_counts_whatever_the_answer() {
    let t = three();
    let before = t.now();
    let job = t.job(DedupeAct::Link);
    let done = run_with(&t.f, &job, vec![Fault::RenameSaysItFailed { call: 0 }]);
    assert_eq!(done.outcome, Outcome::Completed, "{:?}", done.failures);
    assert!(t.go.iter().all(|path| t.is_linked(path)));
    run_whole(&t.f, &JobSpec::Undo(done.undo.expect("a record")));
    assert_eq!(t.now(), before);

    // Nobody knows where the file is then, but its name has the link, which no undo takes away.
    let t = three();
    let job = t.job(DedupeAct::Link);
    let done = run_with(&t.f, &job, vec![Fault::TrashSaysItFailed]);
    assert_eq!(done.failures, []);
    assert_eq!((done.warnings.len(), t.trashed()), (2, 2));
    assert!(t.go.iter().all(|path| t.is_linked(path)));
    assert_eq!(done.undo, None);
}

/// Runs `job` until its call number `call` of those that change the disk, where the app is killed, and
/// lets the next start go on with it; `None` when it ended before.
#[cfg(unix)]
fn cut_off(f: &Fx, job: JobSpec, call: usize) -> Option<Arc<JobReport>> {
    cut_off_and(f, job, call, &|| {})
}

/// The same, with something done before the next start.
#[cfg(unix)]
fn cut_off_and(f: &Fx, job: JobSpec, call: usize, meanwhile: &dyn Fn()) -> Option<Arc<JobReport>> {
    let start = |disk: &Arc<FaultyProvider>| {
        let config = EngineConfig::new(disk.vfs(), Arc::new(NonInteractive));
        JobEngine::start(config.with_journal(f.root.join("state")))
    };
    let killed = disk(f, vec![Fault::CrashAtChange { call }]);
    let (engine, events) = start(&killed);
    engine.submit(job);
    loop {
        if killed.wait_crashed(std::time::Duration::from_millis(2)) {
            break;
        }
        let ended = |event| matches!(event, JobEvent::Finished { .. });
        if events.try_iter().any(ended) {
            assert!(shutdown_with_grace(&engine, WAIT, WAIT));
            return None;
        }
    }
    std::mem::forget(engine);
    meanwhile();
    let (engine, events) = start(&disk(f, Vec::new()));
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

/// The app is killed before each thing the job does to the disk. At the next start it goes on: every name
/// has its file, what went is in the trash, and nothing of the job is left. An undo of what the second
/// run did takes no name its file.
#[cfg(unix)]
#[test]
fn a_job_that_is_cut_off_anywhere_goes_on() {
    for act in BOTH {
        for call in 0.. {
            let t = three();
            let done = cut_off(&t.f, t.job(act), call);
            assert!(t.keep.exists());
            assert_eq!((t.temps(), t.trashed()), (0, 2), "{act:?} {call}");
            for path in &t.go {
                match act {
                    DedupeAct::Trash => assert!(!path.exists(), "{call}"),
                    DedupeAct::Link => assert!(t.is_linked(path), "{call}"),
                }
            }
            let Some(done) = done else {
                assert_eq!(call, if act == DedupeAct::Trash { 2 } else { 6 });
                break;
            };
            let failures = &done.failures;
            assert_eq!(done.outcome, Outcome::Completed, "{call}: {failures:?}");
            if let Some(undo) = &done.undo
                && act == DedupeAct::Link
            {
                run_whole(&t.f, &JobSpec::Undo(undo.clone()));
                assert!(t.go.iter().all(|path| path.exists()), "{call}");
            }
        }
    }
}

/// The app is killed between the file and its link, and the one that stays is worked on before the next
/// start: the file is in the trash alone, and that is what is said.
#[cfg(unix)]
#[test]
fn a_file_whose_link_never_came_is_said_to_be_in_the_trash() {
    let mut said = 0;
    for call in 0..3 {
        let t = three();
        let job = job_of(&t.keep, &t.go[..1], DedupeAct::Link);
        let work = || std::fs::write(&t.keep, "worked on").unwrap();
        let done = cut_off_and(&t.f, job, call, &work).expect("it was cut off");
        let there = t.go[0].exists();
        let reason = if there {
            FailureReason::NoneWouldBeLeft
        } else {
            said += 1;
            FailureReason::OnlyInTrash
        };
        assert_eq!(reasons(&done), [Some(reason)], "{call}");
        assert_eq!((t.trashed(), t.temps()), (usize::from(!there), 0));
        assert_eq!(done.retry_spec(), None);
    }
    assert_eq!(said, 1);
}

/// An undo of links that is cut off gives every file its place back at the next start, and an undo of
/// that every link.
#[cfg(unix)]
#[test]
fn an_undo_that_is_cut_off_anywhere_goes_on() {
    for redo in [false, true] {
        for call in 0.. {
            let t = three();
            let before = t.now();
            let mut undo = run_whole(&t.f, &t.job(DedupeAct::Link)).undo;
            if redo {
                undo = run_whole(&t.f, &JobSpec::Undo(undo.expect("a record"))).undo;
            }
            let undone = cut_off(&t.f, JobSpec::Undo(undo.expect("a record")), call);
            if let Some(undone) = &undone {
                let failures = &undone.failures;
                assert_eq!(undone.outcome, Outcome::Completed, "{call}: {failures:?}");
            }
            if redo {
                assert!(t.go.iter().all(|path| t.is_linked(path)), "{call}");
            } else {
                assert_eq!(t.now(), before, "{call}");
            }
            if undone.is_none() {
                assert_eq!(call, 4, "{redo}");
                break;
            }
        }
    }
}

/// Makes links on a drive that goes as the second one is to get its name. `meanwhile` is done before it is
/// back.
#[cfg(unix)]
fn with_a_drive_that_goes(t: &Three, meanwhile: &(dyn Fn() + Sync)) -> JobReport {
    let id = JobId::generate();
    let temp = t.f.dst.join(temp_name(id, 1));
    let drive = |under: &Path| Fault::Drive {
        under: v(under),
        after: None,
    };
    let hold = Fault::HoldAtRename { path: v(&temp) };
    let disk = disk(&t.f, vec![hold, drive(&t.f.src), drive(&t.f.dst)]);
    let vfs = disk.vfs();
    let job = t.job(DedupeAct::Link);
    let waits = AtomicUsize::new(0);
    let back = |event| {
        if let ExecEvent::Away(Some(_)) = event {
            waits.fetch_add(1, Ordering::Relaxed);
            meanwhile();
            disk.plug_in();
        }
    };
    let haste = Patience {
        look: std::time::Duration::from_millis(10),
        settle: std::time::Duration::from_millis(400),
    };
    let done = std::thread::scope(|scope| {
        let run = scope.spawn(|| {
            let env = ExecEnv::new(&vfs, &NonInteractive)
                .patience(haste)
                .on_event(&back);
            execute(id, &job, &env)
        });
        assert!(disk.wait_held(WAIT));
        disk.unplug();
        disk.release();
        run.join().unwrap()
    });
    assert_eq!(waits.into_inner(), 1);
    done
}

/// It has not kept the first link when it is back, which is made again.
#[cfg(unix)]
#[test]
fn a_drive_that_goes_away_is_waited_for() {
    let t = three();
    let before = t.now();
    let done = with_a_drive_that_goes(&t, &|| std::fs::remove_file(&t.go[0]).unwrap());
    assert_eq!(done.outcome, Outcome::Completed, "{:?}", done.failures);
    assert_eq!(done.done.files, 2);
    assert!(t.go.iter().all(|path| t.is_linked(path)));
    assert_eq!((t.temps(), t.trashed()), (0, 2));
    run_whole(&t.f, &JobSpec::Undo(done.undo.expect("a record")));
    assert_eq!(t.now(), before);
}

/// The one that stays was worked on while the drive was gone: the file that was on its way comes back.
#[cfg(unix)]
#[test]
fn a_file_comes_back_when_the_one_to_stay_changed_on_the_way() {
    let t = three();
    let before = t.now();
    let done = with_a_drive_that_goes(&t, &|| std::fs::write(&t.keep, "worked on").unwrap());
    assert_eq!(reasons(&done), [Some(FailureReason::NoneWouldBeLeft)]);
    assert_eq!(found(&t.go[1]), before[2]);
    assert_eq!((t.temps(), t.trashed()), (0, 1));
}

/// Groups are apart: what fails in one does not hold up another, and only what failed is tried again.
#[test]
fn another_try_is_for_what_failed_alone() {
    let t = three();
    write_tree(&t.f.root, &[("more/a.txt", "more"), ("more/b.txt", "more")]);
    let more = t.f.root.join("more");
    let mut spec = spec_of(&t.keep, &t.go, DedupeAct::Trash);
    let others = spec_of(&more.join("a.txt"), &[more.join("b.txt")], DedupeAct::Trash);
    spec.alike.extend(others.alike);
    let refuses = Fault::FailDelete {
        name: "two.txt".into(),
    };
    let job = JobSpec::Dedupe(Box::new(spec.clone()));
    let done = run_with(&t.f, &job, vec![refuses]);
    assert_eq!((done.done.files, done.failures.len()), (2, 1));
    assert_eq!(tree(&more).into_keys().collect::<Vec<_>>(), ["a.txt"]);
    let Some(JobSpec::Dedupe(retry)) = done.retry_spec() else {
        panic!("another try");
    };
    let left = Alike {
        keep: spec.alike[0].keep.clone(),
        go: vec![spec.alike[0].go[1].clone()],
    };
    assert_eq!(retry.alike, [left]);
    assert_eq!((retry.act, retry.errors), (spec.act, spec.errors));
    // What the first try left in the trash is not taken for gone.
    assert!(retry.resumed);
}
