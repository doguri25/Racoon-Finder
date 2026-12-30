//! What the table makes of the jobs as they are done to real files, with a trash of the test's own. There is
//! none of that on Windows, where the trash is the user's.

use rf_jobs::testkit::{Fault, FaultyProvider};
use rf_jobs::{ExecEnv, NonInteractive, SyncedBy};

use super::*;

/// The file `name` of `dir`, as a search finds it.
fn real(dir: &std::path::Path, name: &str) -> File {
    let path = VPath::local(dir.join(name)).expect("a path");
    let entry = rf_vfs::Provider::stat(&rf_vfs::LocalProvider::new(), &path).expect("a file");
    let item = rf_jobs::CreatedItem::from_entry(path.clone(), &entry);
    let identity = item.identity;
    File {
        path,
        size: item.size,
        modified: item.modified,
        identity: identity.map(|(volume, file)| (VolumeId(volume), FileId(file))),
        other_names: 0,
        online: false,
    }
}

/// Does `spec` with the files of `root`, whose trash is a folder in it.
fn run(root: &std::path::Path, spec: &JobSpec) -> JobReport {
    let trash = Fault::TrashInto {
        root: root.join("Trash"),
    };
    let vfs = FaultyProvider::local(vec![trash]).vfs();
    rf_jobs::execute(JobId(7), spec, &ExecEnv::new(&vfs, &NonInteractive))
}

/// The window with three files of a folder that are alike, all but the first of them chosen.
fn three() -> (tempfile::TempDir, Duplicates) {
    let dir = tempfile::tempdir().expect("a folder");
    let names = ["1.txt", "2.txt", "3.txt"];
    for name in names {
        std::fs::write(dir.path().join(name), "alike").expect("a file");
    }
    let files = names.map(|name| real(dir.path(), name));
    let mut window = found(dups(vec![files.to_vec()]));
    window.key(Key::Toggle, 9);
    (dir, window)
}

/// The window's question for `act` is answered with yes, and its job begins.
fn does(window: &mut Duplicates, act: Act, how: DedupeAct) -> JobSpec {
    window.ask(act);
    let effects = window.answered(true);
    let [DupsEffect::Gather { chosen, .. }] = &effects[..] else {
        panic!("{effects:?}");
    };
    let asked = chosen.thin(how);
    window.gathered(Some(asked.clone()));
    let spec = dedupe(asked);
    window.job_started(&spec, JobId(7));
    spec
}

/// The names in the table, with `-` before those that are to go.
fn names(window: &Duplicates) -> Vec<String> {
    let table = window.table().expect("a table");
    let name = |line| match table.line(line)? {
        Line::Head(_) => None,
        Line::File { file, going } => {
            let name = file.path.file_name()?.to_string_lossy().into_owned();
            Some(if going { format!("-{name}") } else { name })
        }
    };
    (0..table.len()).filter_map(name).collect()
}

/// A job says only how many files it found gone.
#[test]
fn a_file_gone_before_the_job_leaves_the_table() {
    let (dir, mut window) = three();
    std::fs::remove_file(dir.path().join("2.txt")).expect("removed");
    let spec = does(&mut window, Act::Trash, DedupeAct::Trash);
    window.job_ended(&run(dir.path(), &spec));
    assert_eq!(window.note(), Some(Note::Done));
    assert_eq!(names(&window), Vec::<String>::new());

    // Not when the job stopped before it came to all of them, or could not do one of them.
    let (dir, mut window) = three();
    std::fs::remove_file(dir.path().join("2.txt")).expect("removed");
    let spec = does(&mut window, Act::Trash, DedupeAct::Trash);
    let mut report = run(dir.path(), &spec);
    report.done.files = 0;
    report.undo = None;
    window.job_ended(&report);
    assert_eq!(names(&window), ["1.txt", "-2.txt", "-3.txt"]);

    let (dir, mut window) = three();
    std::fs::remove_file(dir.path().join("2.txt")).expect("removed");
    let spec = does(&mut window, Act::Trash, DedupeAct::Trash);
    std::fs::write(dir.path().join("3.txt"), "another one").expect("a file");
    window.job_ended(&run(dir.path(), &spec));
    assert_eq!(window.note(), Some(Note::Failed(1)));
    assert_eq!(names(&window), ["1.txt", "-3.txt"]);
}

/// Names that are links of one file are no lines, whether the job or a redo of it made them so.
#[test]
fn links_made_again_leave_the_table_again() {
    let (dir, mut window) = three();
    let spec = does(&mut window, Act::Link, DedupeAct::Link);
    let mut report = run(dir.path(), &spec);
    window.job_ended(&report);
    assert_eq!((window.note(), names(&window).len()), (Some(Note::Done), 0));
    for left in [3, 0, 3] {
        let record = report.undo.expect("a record");
        assert!(matches!(
            record,
            UndoRecord::Synced {
                by: SyncedBy::Links,
                ..
            }
        ));
        report = run(dir.path(), &JobSpec::Undo(record));
        assert_eq!(report.outcome, Outcome::Completed);
        window.job_ended(&report);
        assert_eq!(names(&window).len(), left);
    }
}
