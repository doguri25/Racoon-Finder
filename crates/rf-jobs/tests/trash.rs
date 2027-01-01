//! The jobs on the trash as a place (NAV-16): putting items back and deleting them for good, the
//! emptying of the trash among them (a delete of the items its question counted). They run
//! against a freedesktop trash in a temporary folder (on Unix), never the user's own.

mod common;

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread::ThreadId;

use common::*;
use rf_core::{Error, ErrorKind, Os, Result};
use rf_jobs::{
    CreateKind, DefaultLanes, DeleteMethod, DeleteSpec, ErrorPolicy, ExecEnv, JobId, JobKind,
    JobReport, JobSpec, LaneId, LanePolicy, NonInteractive, Outcome, Resolver, Stage, SyncedBy,
    TrashedItem, UndoRecord, execute,
};
use rf_platform::TrashItem;
use rf_vfs::{ShellProvider, SystemDrives, TrashSource, Vfs};

fn run_with(spec: &JobSpec, vfs: &Vfs, resolver: &dyn Resolver) -> JobReport {
    execute(
        JobId::generate(),
        spec,
        &ExecEnv::new(vfs, resolver).naming_os(Os::Windows),
    )
}

#[test]
fn the_jobs_on_the_trash_are_of_their_kinds_and_lanes() {
    let item = TrashItem::at(std::env::temp_dir().join("x"), false);
    let restore = JobSpec::RestoreFromTrash {
        items: vec![(item.clone(), std::env::temp_dir().join("y"))],
    };
    let delete = JobSpec::DeleteFromTrash {
        items: vec![item.clone()],
    };
    assert_eq!(restore.kind(), JobKind::Restore);
    assert_eq!(JobKind::Restore.name(), "restore");
    assert_eq!(delete.kind(), JobKind::Delete);
    for spec in [&restore, &delete] {
        assert_eq!(DefaultLanes.lane(spec), LaneId::MAIN);
        assert!(!spec.journaled());
    }
    // Only the restore can be undone; the delete is for good, as a permanent delete is.
    assert!(restore.undoable());
    assert!(!delete.undoable());
    let permanent = JobSpec::Delete(DeleteSpec {
        paths: Vec::new(),
        method: DeleteMethod::Permanent,
        errors: ErrorPolicy::Continue,
        retried: false,
    });
    let trash = JobSpec::Delete(DeleteSpec {
        paths: Vec::new(),
        method: DeleteMethod::Trash,
        errors: ErrorPolicy::Continue,
        retried: false,
    });
    assert!(!permanent.undoable() && trash.undoable());
}

#[test]
fn a_job_on_the_trash_is_stored_and_read_back_whole() {
    let mut item = TrashItem::at(std::env::temp_dir().join("bin").join("문서 a.txt"), false);
    item.original = Some(std::env::temp_dir().join("문서 a.txt"));
    item.deleted = Some(at(1_700_000_000));
    item.size = Some(7);
    #[cfg(unix)]
    let odd = {
        use std::os::unix::ffi::OsStrExt;
        std::env::temp_dir().join(std::ffi::OsStr::from_bytes(b"caf\xE9"))
    };
    #[cfg(not(unix))]
    let odd = std::env::temp_dir().join("café");
    for spec in [
        JobSpec::RestoreFromTrash {
            items: vec![(item.clone(), odd.clone())],
        },
        JobSpec::DeleteFromTrash {
            items: vec![item.clone(), TrashItem::at(odd.clone(), true)],
        },
    ] {
        let text = serde_json::to_string(&spec).unwrap();
        assert_eq!(serde_json::from_str::<JobSpec>(&text).unwrap(), spec);
    }
    // No job empties whatever the trash holds when it runs (it would take what was trashed
    // after the question): a spec that names one does not read.
    assert!(serde_json::from_str::<JobSpec>(r#""EmptyTrash""#).is_err());
}

/// A record of a trash written before stamps were kept still undoes as it did: by the place
/// alone. A stamped record reads back whole, and one without a stamp is stored as before.
#[test]
fn a_trash_record_without_a_stamp_still_undoes_by_its_place() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let (original, location) = (dir.path().join("a.txt"), bin.join("a.txt"));
    std::fs::write(&location, "A").unwrap();
    let uri = |path: &Path| serde_json::to_string(&v(path).to_uri()).unwrap();
    let old = format!(
        r#"{{"Trashed":{{"items":[{{"original":{},"location":{}}}]}}}}"#,
        uri(&original),
        uri(&location)
    );
    let record: UndoRecord = serde_json::from_str(&old).unwrap();
    let UndoRecord::Trashed { items } = &record else {
        panic!("{record:?}");
    };
    assert_eq!(items[0].stamp, None);
    // Stored again, it reads exactly as it was written.
    assert_eq!(serde_json::to_string(&record).unwrap(), old);
    let rep = run_with(&JobSpec::Undo(record), &Vfs::with_local(), &NonInteractive);
    assert_eq!(rep.outcome, Outcome::Completed, "{:?}", rep.failures);
    assert_eq!(std::fs::read_to_string(&original).unwrap(), "A");

    let stamped = UndoRecord::Trashed {
        items: vec![TrashedItem {
            original: v(&original),
            location: Some(v(&location)),
            stamp: Some(rf_platform::TrashStamp {
                identity: Some((7, 9)),
                changed: Some((1, 2)),
                size: Some(1),
                record: None,
            }),
        }],
    };
    let text = serde_json::to_string(&stamped).unwrap();
    assert!(text.contains("\"stamp\""), "{text}");
    assert_eq!(serde_json::from_str::<UndoRecord>(&text).unwrap(), stamped);
}

/// Without a provider of `shell://trash` nothing is done, and each item says so.
#[test]
fn without_the_trash_provider_nothing_is_done() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "A").unwrap();
    let item = TrashItem::at(file.clone(), false);
    let vfs = Vfs::with_local();
    let restore = JobSpec::RestoreFromTrash {
        items: vec![(item.clone(), dir.path().join("b.txt"))],
    };
    let delete = JobSpec::DeleteFromTrash { items: vec![item] };
    for (spec, stage) in [(restore, Stage::Restore), (delete, Stage::Delete)] {
        let rep = run_with(&spec, &vfs, &NonInteractive);
        assert_eq!(rep.outcome, Outcome::CompletedWithErrors);
        assert_eq!(
            (rep.failures[0].stage, rep.failures[0].kind),
            (stage, ErrorKind::Unsupported)
        );
        assert_eq!(rep.failures[0].source, Some(v(&file)));
        assert_eq!(rep.undo, None);
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "A");
    assert!(!dir.path().join("b.txt").exists());
}

#[test]
fn only_the_failed_items_of_a_job_on_the_trash_are_tried_again() {
    let dir = std::env::temp_dir();
    let (a, b) = (
        TrashItem::at(dir.join("a"), false),
        TrashItem::at(dir.join("b"), false),
    );
    let failed = rf_jobs::ItemFailure {
        source: Some(v(dir.join("b"))),
        target: None,
        stage: Stage::Restore,
        kind: ErrorKind::NotFound,
        message: String::new(),
        reason: None,
    };
    let restore = JobSpec::RestoreFromTrash {
        items: vec![(a.clone(), dir.join("x")), (b.clone(), dir.join("y"))],
    };
    assert_eq!(
        rf_jobs::retry_spec(&restore, std::slice::from_ref(&failed)),
        Some(JobSpec::RestoreFromTrash {
            items: vec![(b.clone(), dir.join("y"))]
        })
    );
    let delete = JobSpec::DeleteFromTrash {
        items: vec![a, b.clone()],
    };
    assert_eq!(
        rf_jobs::retry_spec(&delete, std::slice::from_ref(&failed)),
        Some(JobSpec::DeleteFromTrash { items: vec![b] })
    );
    assert_eq!(rf_jobs::retry_spec(&delete, &[]), None);
    // A restore that would cross volumes (to a folder the user chose on another one) fails the
    // same way again: it is not offered.
    let crossed = rf_jobs::ItemFailure {
        kind: ErrorKind::CrossesDevices,
        ..failed
    };
    assert_eq!(
        rf_jobs::retry_spec(&restore, std::slice::from_ref(&crossed)),
        None
    );
}

/// A trash that does whatever it is asked, but for an item called `stays.txt`, and notes on which
/// thread it was told that it changed.
#[derive(Debug, Default)]
struct ToldTrash(Mutex<Vec<ThreadId>>);

impl ToldTrash {
    fn answer(item: &TrashItem) -> Result<()> {
        if item.name == "stays.txt" {
            Err(Error::Unsupported("it stays".to_owned()))
        } else {
            Ok(())
        }
    }
}

impl TrashSource for ToldTrash {
    fn list(&self) -> Result<Vec<TrashItem>> {
        Ok(Vec::new())
    }

    fn restore(&self, item: &TrashItem, _to: &Path) -> Result<()> {
        ToldTrash::answer(item)
    }

    fn delete_forever(&self, item: &TrashItem) -> Result<()> {
        ToldTrash::answer(item)
    }

    fn changed(&self) {
        self.0.lock().unwrap().push(std::thread::current().id());
    }
}

/// The system hears that the trash changed once from each job that takes items out of it by
/// itself, however many, on the job's own thread: also from one that failed on the way, whose
/// other items are gone. A job that leaves the trash as it is, or sends items there through the
/// system, which knows then, says nothing.
#[test]
fn the_trash_is_told_once_by_each_job_that_takes_items_out() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let item = |name: &str| TrashItem::at(bin.join(name), false);
    let back = |name: &str| (item(name), dir.path().join(name));
    // What an undo of a trash puts back is really there.
    let (original, location) = (dir.path().join("undone.txt"), bin.join("undone.txt"));
    std::fs::write(&location, "A").unwrap();
    let trashed = UndoRecord::Trashed {
        items: vec![TrashedItem {
            original: v(&original),
            location: Some(v(&location)),
            stamp: None,
        }],
    };
    let made = UndoRecord::Created {
        path: v(dir.path().join("made")),
        kind: CreateKind::Dir,
    };
    std::fs::create_dir(dir.path().join("made")).unwrap();
    let in_a_sync = UndoRecord::Synced {
        items: 1,
        steps: vec![trashed.clone()],
        by: SyncedBy::default(),
    };
    for (spec, times) in [
        (
            JobSpec::DeleteFromTrash {
                items: vec![item("a.txt"), item("b.txt"), item("c.txt")],
            },
            1,
        ),
        (
            JobSpec::DeleteFromTrash {
                items: vec![item("a.txt"), item("stays.txt")],
            },
            1,
        ),
        (
            JobSpec::RestoreFromTrash {
                items: vec![back("a.txt"), back("b.txt")],
            },
            1,
        ),
        (JobSpec::Undo(trashed), 1),
        (JobSpec::Undo(in_a_sync), 1),
        (JobSpec::Undo(made), 0),
        (
            JobSpec::Create {
                parent: v(dir.path()),
                name: "new".into(),
                kind: CreateKind::Dir,
            },
            0,
        ),
    ] {
        let trash = Arc::new(ToldTrash::default());
        let mut vfs = Vfs::with_local();
        vfs.register(Arc::new(ShellProvider::with_sources(
            trash.clone(),
            Arc::new(SystemDrives),
        )));
        let job = std::thread::scope(|scope| {
            let job = scope.spawn(|| {
                run_with(&spec, &vfs, &NonInteractive);
                std::thread::current().id()
            });
            job.join().unwrap()
        });
        assert_eq!(*trash.0.lock().unwrap(), vec![job; times], "{spec:?}");
    }
}

/// A freedesktop trash in a temporary folder, the local disk whose trash it is, and the trash as
/// `shell://trash`.
#[cfg(unix)]
mod in_a_trash_of_its_own {
    use std::path::PathBuf;
    use std::sync::mpsc::Receiver;
    use std::time::Duration;

    use rf_jobs::testkit::{Fault, FaultyProvider, ScriptedResolver, wait_finished};
    use rf_jobs::{
        ConflictAction, ConflictAnswer, EngineConfig, FailureReason, JobEngine, JobEvent,
    };
    use rf_platform::FreedesktopTrash;

    use super::*;

    const WAIT: Duration = Duration::from_secs(30);

    struct Bin {
        _dir: tempfile::TempDir,
        /// Where the test keeps the items it trashes.
        home: PathBuf,
        /// What lies beside the trash, which nothing may touch.
        outside: PathBuf,
        trash: FreedesktopTrash,
        vfs: Vfs,
    }

    fn bin() -> Bin {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let (home, outside) = (base.join("home"), base.join("outside"));
        std::fs::create_dir(&home).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("keep.txt"), "K").unwrap();
        let root = base.join("data").join("Trash");
        let trash = FreedesktopTrash::new(&root);
        let mut vfs = Vfs::new();
        vfs.register(FaultyProvider::local(vec![Fault::TrashInto {
            root: root.clone(),
        }]));
        vfs.register(Arc::new(ShellProvider::with_sources(
            Arc::new(FreedesktopTrash::new(&root)),
            Arc::new(SystemDrives),
        )));
        Bin {
            _dir: dir,
            home,
            outside,
            trash,
            vfs,
        }
    }

    impl Bin {
        /// Trashes a new file `name` with `text` from the home folder, and gives its item.
        fn trashed(&self, name: &str, text: &str) -> TrashItem {
            let path = self.home.join(name);
            std::fs::write(&path, text).unwrap();
            let location = self.trash.move_to_trash(&v(&path)).unwrap().unwrap();
            self.item_at(&location)
        }

        fn item_at(&self, location: &Path) -> TrashItem {
            self.trash
                .list()
                .unwrap()
                .into_iter()
                .find(|item| item.location == location)
                .expect("the item is in the trash")
        }

        fn records(&self) -> Vec<String> {
            names(&self.trash.info_dir())
        }

        fn kept_outside(&self) -> bool {
            names(&self.outside) == ["keep.txt"]
                && std::fs::read_to_string(self.outside.join("keep.txt")).unwrap() == "K"
        }
    }

    /// The names in the folder `dir`, sorted.
    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn engine(vfs: Vfs) -> (JobEngine, Receiver<JobEvent>) {
        JobEngine::start(EngineConfig::new(vfs, Arc::new(NonInteractive)))
    }

    /// The names the trash holds, sorted.
    fn in_bin(b: &Bin) -> Vec<String> {
        let items = b.trash.list().unwrap().into_iter();
        let mut names: Vec<_> = items
            .map(|item| item.name.to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// Items of the trash whose folder went there after them come back after it, in whatever order
    /// they are asked for. The undo sends each to the trash by itself again, the folder last, and
    /// not with them in it; so do the redo and its undo.
    #[test]
    fn what_was_in_a_trashed_folder_comes_back_after_it_and_leaves_before_it() {
        let b = bin();
        let work = b.home.join("work");
        std::fs::create_dir_all(work.join("assets")).unwrap();
        std::fs::write(work.join("assets/a.png"), "A").unwrap();
        std::fs::write(work.join("assets/b.png"), "B").unwrap();
        let mut items = Vec::new();
        for path in ["assets/b.png", "assets", ""] {
            let path = work.join(path);
            let location = b.trash.move_to_trash(&v(&path)).unwrap().unwrap();
            let item = b.item_at(&location);
            let to = item.original.clone().unwrap();
            items.push((item, to));
        }
        assert!(!work.exists());
        let all = ["assets", "b.png", "work"];
        assert_eq!(in_bin(&b), all);

        let restored = run_with(
            &JobSpec::RestoreFromTrash { items },
            &b.vfs,
            &NonInteractive,
        );
        let is_back = || {
            assert_eq!(names(&work.join("assets")), ["a.png", "b.png"]);
            assert_eq!(in_bin(&b), [] as [&str; 0]);
        };
        assert_eq!(restored.failures, []);
        assert_eq!((restored.done.files, restored.done.dirs), (1, 2));
        is_back();

        let mut record = restored.undo.unwrap();
        for _ in 0..2 {
            let undone = run_with(&JobSpec::Undo(record), &b.vfs, &NonInteractive);
            assert_eq!(undone.failures, []);
            assert_eq!(undone.skipped, 0);
            assert!(!work.exists());
            assert_eq!(in_bin(&b), all);
            let redone = run_with(
                &JobSpec::Undo(undone.undo.unwrap()),
                &b.vfs,
                &NonInteractive,
            );
            assert_eq!(redone.failures, []);
            is_back();
            record = redone.undo.unwrap();
        }
    }

    #[test]
    fn a_restore_comes_back_and_its_undo_sends_it_to_the_trash_again() {
        let b = bin();
        let item = b.trashed("a.txt", "A");
        let original = item.original.clone().unwrap();
        assert_eq!(original, b.home.join("a.txt"));
        let (e, rx) = engine(b.vfs.clone());

        let spec = JobSpec::RestoreFromTrash {
            items: vec![(item.clone(), original.clone())],
        };
        let rep = wait_finished(&rx, e.submit(spec), WAIT);
        assert_eq!(rep.outcome, Outcome::Completed, "{:?}", rep.failures);
        assert_eq!(std::fs::read_to_string(&original).unwrap(), "A");
        assert_eq!(b.records(), Vec::<String>::new());
        assert_eq!(rep.outputs, [v(&original)]);
        assert_eq!((rep.planned.files, rep.done.files), (1, 1));
        assert_eq!(
            rep.undo,
            Some(UndoRecord::Restored {
                items: vec![TrashedItem {
                    original: v(&original),
                    location: Some(v(&item.location)),
                    stamp: None,
                }]
            })
        );

        // Undo: back to the trash, with a record of its own.
        let undone = wait_finished(&rx, e.undo().expect("the restore can be undone"), WAIT);
        assert_eq!(undone.outcome, Outcome::Completed, "{:?}", undone.failures);
        assert!(!original.exists());
        assert_eq!(b.records(), ["a.txt.trashinfo"]);
        let [again] = b.trash.list().unwrap().try_into().unwrap();
        assert_eq!(again.original.as_deref(), Some(original.as_path()));

        // Redo: out again, and the record goes with it.
        let redone = wait_finished(&rx, e.redo().expect("the undo can be redone"), WAIT);
        assert_eq!(redone.outcome, Outcome::Completed, "{:?}", redone.failures);
        assert_eq!(std::fs::read_to_string(&original).unwrap(), "A");
        assert_eq!(b.records(), Vec::<String>::new());
        assert!(b.kept_outside());
        assert!(e.shutdown(WAIT));
    }

    /// A restore to a place the user chose; the folder there must exist.
    #[test]
    fn an_item_goes_where_the_user_chose() {
        let b = bin();
        let (item, stays) = (b.trashed("a.txt", "A"), b.trashed("b.txt", "B"));
        let chosen = b.home.join("chosen.txt");
        let missing = b.home.join("no-such-folder").join("b.txt");
        let spec = JobSpec::RestoreFromTrash {
            items: vec![(stays, missing.clone()), (item, chosen.clone())],
        };
        let rep = run_with(&spec, &b.vfs, &NonInteractive);
        assert_eq!(rep.outcome, Outcome::CompletedWithErrors);
        // The folder is gone, not the item: a reason of its own, for "choose a place".
        assert_eq!(
            (
                rep.failures[0].stage,
                rep.failures[0].kind,
                rep.failures[0].reason.clone()
            ),
            (
                Stage::Restore,
                ErrorKind::NotFound,
                Some(FailureReason::OriginalFolderGone)
            )
        );
        assert_eq!(rep.failures[0].target, Some(v(&missing)));
        assert_eq!(std::fs::read_to_string(&chosen).unwrap(), "A");
        assert_eq!(rep.outputs, [v(&chosen)]);
        assert!(!b.home.join("a.txt").exists());
        assert_eq!(in_bin(&b), ["b.txt"]);
    }

    /// An item that left the trash (another app restored or deleted it) is said to be no longer
    /// there, whether or not its folder is gone too: never "choose another place" for it, and no
    /// retry, which would find it gone again.
    #[test]
    fn an_item_that_left_the_trash_is_gone() {
        let b = bin();
        let item = b.trashed("a.txt", "A");
        std::fs::remove_file(&item.location).unwrap();
        let gone_folder = b.home.join("removed").join("a.txt");
        for to in [b.home.join("a.txt"), gone_folder] {
            let spec = JobSpec::RestoreFromTrash {
                items: vec![(item.clone(), to.clone())],
            };
            let rep = run_with(&spec, &b.vfs, &NonInteractive);
            assert_eq!(
                (
                    rep.failures[0].stage,
                    rep.failures[0].kind,
                    rep.failures[0].reason.clone()
                ),
                (
                    Stage::Restore,
                    ErrorKind::NotFound,
                    Some(FailureReason::LeftTheTrash)
                ),
                "{}",
                to.display()
            );
            assert_eq!(rep.retry_spec(), None);
            assert!(!to.exists());
        }
    }

    /// A taken place is a conflict, and the answer decides; nothing is ever written over.
    #[test]
    fn a_taken_place_follows_the_conflict_answer() {
        let answers = [
            (ConflictAction::Skip, "skip"),
            (ConflictAction::Rename, "rename"),
            (ConflictAction::Overwrite, "overwrite"),
            (ConflictAction::Cancel, "cancel"),
        ];
        for (action, what) in answers {
            let b = bin();
            let item = b.trashed("a.txt", "old");
            let original = b.home.join("a.txt");
            std::fs::write(&original, "new").unwrap();
            let resolver = ScriptedResolver::new().on_conflict(ConflictAnswer::once(action));
            let spec = JobSpec::RestoreFromTrash {
                items: vec![(item.clone(), original.clone())],
            };
            let rep = run_with(&spec, &b.vfs, &resolver);
            assert_eq!(resolver.calls().len(), 1, "{what}");
            // What took the place is never touched.
            assert_eq!(std::fs::read_to_string(&original).unwrap(), "new", "{what}");
            let in_trash = item.location.exists();
            match action {
                ConflictAction::Skip => {
                    assert_eq!((rep.outcome, rep.skipped), (Outcome::Completed, 1));
                    assert!(in_trash);
                    assert_eq!(rep.undo, None);
                }
                ConflictAction::Rename => {
                    assert_eq!(rep.outcome, Outcome::Completed, "{:?}", rep.failures);
                    let numbered = b.home.join("a (2).txt");
                    assert_eq!(std::fs::read_to_string(&numbered).unwrap(), "old");
                    assert_eq!(rep.outputs, [v(&numbered)]);
                    assert!(!in_trash);
                    assert_eq!(b.records(), Vec::<String>::new());
                    let Some(UndoRecord::Restored { items }) = &rep.undo else {
                        panic!("{:?}", rep.undo);
                    };
                    assert_eq!(items[0].original, v(&numbered));
                }
                ConflictAction::Overwrite => {
                    assert_eq!(rep.outcome, Outcome::CompletedWithErrors);
                    let failure = &rep.failures[0];
                    assert_eq!(
                        (failure.stage, failure.kind, failure.reason.clone()),
                        (
                            Stage::Conflict,
                            ErrorKind::AlreadyExists,
                            Some(FailureReason::RestoreNeverReplaces)
                        )
                    );
                    assert!(in_trash);
                }
                ConflictAction::Cancel => {
                    assert_eq!(rep.outcome, Outcome::Cancelled);
                    assert!(in_trash);
                }
                _ => unreachable!(),
            }
            if in_trash {
                assert_eq!(b.records(), ["a.txt.trashinfo"], "{what}");
            }
            assert!(b.kept_outside());
        }
    }

    /// One answer for all settles every later conflict of the job.
    #[test]
    fn an_answer_for_all_settles_the_other_conflicts() {
        let b = bin();
        let first = b.trashed("a.txt", "1");
        let second = b.trashed("b.txt", "2");
        for name in ["a.txt", "b.txt"] {
            std::fs::write(b.home.join(name), "taken").unwrap();
        }
        let resolver =
            ScriptedResolver::new().on_conflict(ConflictAnswer::all(ConflictAction::Rename));
        let spec = JobSpec::RestoreFromTrash {
            items: vec![
                (first, b.home.join("a.txt")),
                (second, b.home.join("b.txt")),
            ],
        };
        let rep = run_with(&spec, &b.vfs, &resolver);
        assert_eq!(rep.outcome, Outcome::Completed, "{:?}", rep.failures);
        assert_eq!(resolver.calls().len(), 1);
        assert_eq!(names(&b.home), ["a (2).txt", "a.txt", "b (2).txt", "b.txt"]);
    }

    /// What was back before an undo of a delete, as one that was cut off leaves it, is in its record with
    /// the rest, and the report tells which that was.
    #[test]
    fn an_undo_tells_what_was_back_before_it() {
        let b = bin();
        let paths = ["a.txt", "b.txt"].map(|name| b.home.join(name));
        for path in &paths {
            std::fs::write(path, "A").unwrap();
        }
        let delete = JobSpec::Delete(DeleteSpec {
            paths: paths.iter().map(v).collect(),
            method: DeleteMethod::Trash,
            errors: ErrorPolicy::Continue,
            retried: false,
        });
        let deleted = run_with(&delete, &b.vfs, &NonInteractive);
        let Some(UndoRecord::Trashed { items }) = deleted.undo else {
            panic!("{:?}", deleted.undo);
        };
        let undo = |items: &[TrashedItem]| {
            let items = items.to_vec();
            let job = JobSpec::Undo(UndoRecord::Trashed { items });
            let report = run_with(&job, &b.vfs, &NonInteractive);
            assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
            report
        };
        assert_eq!(undo(&items[1..]).done_before, []);
        let report = undo(&items);
        assert_eq!((report.done.files, report.skipped), (1, 1));
        assert_eq!(report.done_before, [v(&paths[1])]);
        assert_eq!(report.undo, Some(UndoRecord::Restored { items }));
    }

    /// Deleting for good takes the item and its record, and nothing else: not what a link in it
    /// leads to, not another item of the trash.
    #[test]
    fn delete_forever_removes_only_the_item_and_its_record() {
        let b = bin();
        let folder = b.home.join("folder");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("inner.txt"), "I").unwrap();
        std::os::unix::fs::symlink(&b.outside, folder.join("link")).unwrap();
        let location = b.trash.move_to_trash(&v(&folder)).unwrap().unwrap();
        let folder_item = b.item_at(&location);
        let other = b.trashed("other.txt", "O");

        let spec = JobSpec::DeleteFromTrash {
            items: vec![folder_item],
        };
        let rep = run_with(&spec, &b.vfs, &NonInteractive);
        assert_eq!(rep.outcome, Outcome::Completed, "{:?}", rep.failures);
        assert_eq!((rep.planned.dirs, rep.done.dirs), (1, 1));
        assert_eq!(rep.undo, None);
        assert_eq!(names(&b.trash.files_dir()), ["other.txt"]);
        assert_eq!(b.records(), ["other.txt.trashinfo"]);
        assert!(other.location.exists());
        assert!(b.kept_outside());

        // Gone already: skipped, not failed.
        let again = run_with(&spec, &b.vfs, &NonInteractive);
        assert_eq!((again.outcome, again.skipped), (Outcome::Completed, 1));
    }

    /// Emptying the trash is a delete of what its question listed: it leaves nothing outside the
    /// trash touched, whatever the links in it lead to.
    #[test]
    fn an_emptying_leaves_nothing_outside_the_trash_touched() {
        let b = bin();
        b.trashed("a.txt", "A");
        let folder = b.home.join("folder");
        std::fs::create_dir(&folder).unwrap();
        std::os::unix::fs::symlink(&b.outside, folder.join("link")).unwrap();
        b.trash.move_to_trash(&v(&folder)).unwrap();
        std::os::unix::fs::symlink(&b.outside, b.home.join("top-link")).unwrap();
        b.trash.move_to_trash(&v(b.home.join("top-link"))).unwrap();
        std::fs::write(b.home.join("stays.txt"), "S").unwrap();

        let empty = JobSpec::DeleteFromTrash {
            items: b.trash.list().unwrap(),
        };
        let rep = run_with(&empty, &b.vfs, &NonInteractive);
        assert_eq!(rep.outcome, Outcome::Completed, "{:?}", rep.failures);
        assert_eq!((rep.planned.files, rep.planned.dirs), (2, 1));
        assert_eq!(rep.done, rep.planned);
        assert_eq!(rep.undo, None);
        assert_eq!(names(&b.trash.files_dir()), Vec::<String>::new());
        assert_eq!(b.records(), Vec::<String>::new());
        assert!(b.kept_outside());
        assert_eq!(names(&b.home), ["stays.txt"]);
    }

    /// A row of an old listing whose name another trashed item took since is refused, for a
    /// delete and a restore and for their retries: the other item is never touched.
    #[test]
    fn a_stale_item_never_touches_the_item_that_took_its_place() {
        let b = bin();
        let stale = b.trashed("a.txt", "first");
        let first = b.home.join("a.txt");
        let back = JobSpec::RestoreFromTrash {
            items: vec![(stale.clone(), first.clone())],
        };
        assert_eq!(
            run_with(&back, &b.vfs, &NonInteractive).outcome,
            Outcome::Completed
        );
        let other = b.home.join("other");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join("a.txt"), "second").unwrap();
        let location = b
            .trash
            .move_to_trash(&v(other.join("a.txt")))
            .unwrap()
            .unwrap();
        assert_eq!(location, stale.location, "the name is taken again");

        let delete = JobSpec::DeleteFromTrash {
            items: vec![stale.clone()],
        };
        let restore = JobSpec::RestoreFromTrash {
            items: vec![(stale.clone(), b.home.join("elsewhere.txt"))],
        };
        for (spec, stage) in [(delete, Stage::Delete), (restore, Stage::Restore)] {
            let rep = run_with(&spec, &b.vfs, &NonInteractive);
            assert_eq!(rep.outcome, Outcome::CompletedWithErrors);
            let failure = &rep.failures[0];
            assert_eq!(
                (failure.stage, failure.reason.clone()),
                (stage, Some(FailureReason::TrashItemChanged))
            );
            assert_eq!(failure.source, Some(v(&stale.location)));
            // Nothing a retry could change.
            assert_eq!(rep.retry_spec(), None);
        }
        assert_eq!(std::fs::read_to_string(&location).unwrap(), "second");
        assert_eq!(b.records(), ["a.txt.trashinfo"]);
        assert!(!b.home.join("elsewhere.txt").exists());
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "first");
    }

    /// Emptying the trash goes item by item, through what its question listed: an item that
    /// cannot be deleted is a failure of its own, and the retry deletes that item alone, as it was
    /// listed, never what was trashed since.
    #[test]
    fn an_emptying_that_fails_on_an_item_is_retried_as_a_delete_of_that_item() {
        let b = bin();
        let a = b.trashed("a.txt", "A");
        let kept = b.trashed("b.txt", "B");
        let c = b.trashed("c.txt", "C");
        let mut vfs = Vfs::new();
        vfs.register(FaultyProvider::local(Vec::new()));
        let shell = ShellProvider::with_sources(Arc::new(b.trash.clone()), Arc::new(SystemDrives));
        let faulty = FaultyProvider::new(
            Arc::new(shell),
            vec![Fault::FailDelete {
                name: "b.txt".into(),
            }],
        );
        vfs.register(Arc::new(faulty));

        let empty = JobSpec::DeleteFromTrash {
            items: b.trash.list().unwrap(),
        };
        let rep = run_with(&empty, &vfs, &NonInteractive);
        assert_eq!(rep.outcome, Outcome::CompletedWithErrors);
        assert_eq!((rep.planned.files, rep.done.files), (3, 2));
        let [failure] = rep.failures.as_slice() else {
            panic!("one failure: {:?}", rep.failures);
        };
        assert_eq!(
            (failure.stage, failure.kind, failure.source.clone()),
            (
                Stage::Delete,
                ErrorKind::PermissionDenied,
                Some(v(&kept.location))
            )
        );
        assert!(!a.location.exists() && !c.location.exists());
        assert!(kept.location.exists());
        assert_eq!(b.records(), ["b.txt.trashinfo"]);

        // Something trashed after the empty is never taken by its retry.
        let later = b.trashed("later.txt", "L");
        let retry = rep.retry_spec().expect("the failed item is tried again");
        assert_eq!(
            retry,
            JobSpec::DeleteFromTrash {
                items: vec![b.item_at(&kept.location)]
            }
        );
        let again = run_with(&retry, &b.vfs, &NonInteractive);
        assert_eq!(again.outcome, Outcome::Completed, "{:?}", again.failures);
        assert!(!kept.location.exists());
        assert_eq!(std::fs::read_to_string(&later.location).unwrap(), "L");
        assert_eq!(b.records(), ["later.txt.trashinfo"]);
        assert!(b.kept_outside());
    }

    /// A trash and the retry of what it could not send are two jobs of the engine, each with
    /// an undo record of its own: the first undo puts back what the retry sent alone, the next
    /// one what the trash itself sent.
    #[test]
    fn a_trash_and_its_retry_leave_two_undo_records() {
        let b = bin();
        let (a, locked) = (b.home.join("a.txt"), b.home.join("b.txt"));
        std::fs::write(&a, "A").unwrap();
        std::fs::write(&locked, "B").unwrap();
        let root = b.trash.root().to_path_buf();
        let mut vfs = Vfs::new();
        // b.txt is held for a moment: its first trash fails, a later one goes.
        vfs.register(FaultyProvider::local(vec![
            Fault::TrashInto { root },
            Fault::FailDeleteOnce {
                name: "b.txt".into(),
            },
        ]));
        let (e, rx) = engine(vfs);

        let trash = JobSpec::Delete(DeleteSpec {
            paths: vec![v(&a), v(&locked)],
            method: DeleteMethod::Trash,
            errors: ErrorPolicy::Continue,
            retried: false,
        });
        let first = wait_finished(&rx, e.submit(trash), WAIT);
        assert_eq!(first.outcome, Outcome::CompletedWithErrors);
        assert!(!a.exists() && locked.exists());
        let retry = first.retry_spec().expect("the item held is tried again");
        assert_eq!(
            retry,
            JobSpec::Delete(DeleteSpec {
                paths: vec![v(&locked)],
                method: DeleteMethod::Trash,
                errors: ErrorPolicy::Continue,
                retried: true,
            })
        );
        let second = wait_finished(&rx, e.submit(retry), WAIT);
        assert_eq!(second.outcome, Outcome::Completed, "{:?}", second.failures);
        assert!(!locked.exists());
        let (first, second) = (first.undo.clone().unwrap(), second.undo.clone().unwrap());
        assert_ne!(first, second);
        assert_eq!(e.undo_history(), [first.clone(), second]);

        // The first undo brings back b.txt alone; a.txt stays in the trash for the next one.
        let undone = wait_finished(&rx, e.undo().expect("the retry can be undone"), WAIT);
        assert_eq!(undone.outcome, Outcome::Completed, "{:?}", undone.failures);
        assert_eq!(std::fs::read_to_string(&locked).unwrap(), "B");
        assert!(!a.exists());
        assert_eq!(e.undo_history(), [first]);
        let undone = wait_finished(&rx, e.undo().expect("the trash can be undone"), WAIT);
        assert_eq!(undone.outcome, Outcome::Completed, "{:?}", undone.failures);
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "A");
        assert_eq!(b.records(), Vec::<String>::new());
        assert!(b.kept_outside());
        assert!(e.shutdown(WAIT));
    }

    /// The undo of a trash puts back only the item that job sent: once that item is out and
    /// another of the same name took its place in the trash, the undo is refused and touches
    /// neither.
    #[test]
    fn the_undo_of_a_trash_never_puts_back_another_item_of_the_name() {
        let b = bin();
        for folder in ["x", "y", "elsewhere"] {
            std::fs::create_dir(b.home.join(folder)).unwrap();
        }
        let first = b.home.join("x").join("a.txt");
        std::fs::write(&first, "first").unwrap();
        let trash = |path: &Path| {
            JobSpec::Delete(DeleteSpec {
                paths: vec![v(path)],
                method: DeleteMethod::Trash,
                errors: ErrorPolicy::Continue,
                retried: false,
            })
        };
        let sent = run_with(&trash(&first), &b.vfs, &NonInteractive);
        assert_eq!(sent.outcome, Outcome::Completed, "{:?}", sent.failures);
        let first_record = sent.undo.clone().expect("the trash can be undone");
        let location = b.trash.files_dir().join("a.txt");

        // Out of the trash to another place, and another a.txt trashed under the same name.
        let restored = b.home.join("elsewhere").join("a.txt");
        let back = JobSpec::RestoreFromTrash {
            items: vec![(b.item_at(&location), restored.clone())],
        };
        assert_eq!(
            run_with(&back, &b.vfs, &NonInteractive).outcome,
            Outcome::Completed
        );
        let second = b.home.join("y").join("a.txt");
        std::fs::write(&second, "second").unwrap();
        let sent = run_with(&trash(&second), &b.vfs, &NonInteractive);
        assert_eq!(sent.outcome, Outcome::Completed, "{:?}", sent.failures);
        assert_eq!(std::fs::read_to_string(&location).unwrap(), "second");

        let undo = run_with(&JobSpec::Undo(first_record), &b.vfs, &NonInteractive);
        assert_eq!(undo.outcome, Outcome::CompletedWithErrors);
        let failure = &undo.failures[0];
        assert_eq!(
            (failure.stage, failure.reason.clone()),
            (Stage::Undo, Some(FailureReason::TrashItemChanged))
        );
        assert_eq!(undo.undo, None);
        assert!(!first.exists());
        assert_eq!(std::fs::read_to_string(&location).unwrap(), "second");
        assert_eq!(b.records(), ["a.txt.trashinfo"]);
        assert_eq!(std::fs::read_to_string(&restored).unwrap(), "first");
    }

    /// The time an item last changed state tells it from another one, though all else is the same and the
    /// trash has no record of it. With one it says nothing: another name of the file may have changed it.
    #[test]
    fn the_undo_of_a_trash_looks_at_the_time_too() {
        let b = bin();
        let original = b.home.join("a.txt");
        std::fs::write(&original, "A").unwrap();
        let trash = JobSpec::Delete(DeleteSpec {
            paths: vec![v(&original)],
            method: DeleteMethod::Trash,
            errors: ErrorPolicy::Continue,
            retried: false,
        });
        let sent = run_with(&trash, &b.vfs, &NonInteractive);
        let Some(UndoRecord::Trashed { mut items }) = sent.undo else {
            panic!("{:?}", sent.undo);
        };
        let stamp = items[0].stamp.as_mut().expect("a stamp");
        let (seconds, _) = stamp.changed.as_mut().expect("the time");
        *seconds -= 1;
        let undo = JobSpec::Undo(UndoRecord::Trashed {
            items: items.clone(),
        });
        let mut unknown = items;
        unknown[0].stamp.as_mut().expect("a stamp").record = None;
        let info = b.trash.info_dir().join("a.txt.trashinfo");
        let kept = std::fs::read(&info).unwrap();
        std::fs::remove_file(&info).unwrap();
        let without = JobSpec::Undo(UndoRecord::Trashed { items: unknown });
        let undone = run_with(&without, &b.vfs, &NonInteractive);
        let changed = Some(FailureReason::TrashItemChanged);
        if cfg!(target_os = "macos") {
            assert_eq!(undone.failures, []);
            return;
        }
        assert_eq!(undone.failures[0].reason, changed);
        assert!(!original.exists());
        std::fs::write(&info, kept).unwrap();
        let undone = run_with(&undo, &b.vfs, &NonInteractive);
        assert_eq!(undone.failures, []);
        assert!(original.exists());
    }

    /// An item that does not lie in the trash is refused, whatever it says: nothing is moved or
    /// deleted.
    #[test]
    fn a_location_outside_the_trash_is_refused() {
        let b = bin();
        let kept = b.trashed("a.txt", "A");
        let victim = b.outside.join("keep.txt");
        let records = [
            TrashItem::at(victim.clone(), false),
            TrashItem::at(b.trash.info_dir().join("a.txt.trashinfo"), false),
            TrashItem::at(b.trash.files_dir(), true),
            TrashItem::at(b.outside.clone(), true),
        ];
        for item in records {
            let restore = JobSpec::RestoreFromTrash {
                items: vec![(item.clone(), b.home.join("back"))],
            };
            let delete = JobSpec::DeleteFromTrash {
                items: vec![item.clone()],
            };
            for (spec, stage) in [(restore, Stage::Restore), (delete, Stage::Delete)] {
                let rep = run_with(&spec, &b.vfs, &NonInteractive);
                assert_eq!(rep.outcome, Outcome::CompletedWithErrors, "{item:?}");
                assert_eq!(
                    (rep.failures[0].stage, rep.failures[0].kind),
                    (stage, ErrorKind::Unsupported),
                    "{item:?}"
                );
            }
        }
        assert!(b.kept_outside());
        assert!(!b.home.join("back").exists());
        assert!(kept.location.exists());
        assert_eq!(b.records(), ["a.txt.trashinfo"]);
    }
}
