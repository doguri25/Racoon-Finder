use std::sync::Mutex;
use std::time::Instant;

use rf_core::FileId;
use rf_jobs::{
    DeleteMethod, DeleteSpec, ErrorPolicy, JobEvent, JobId, JobSpec, MovedItem, Outcome, UndoRecord,
};

use super::super::super::testkit::Bench;
use super::super::{FILE, file};
use super::*;
use crate::jobs::Started;
use crate::state::AppState;
use crate::stickers::disks::DiskSeen;
use crate::stickers::file::Loaded;
use crate::stickers::meet::Met;
use crate::stickers::tests::{at, give, items, label_at, whole};
use crate::stickers::{Label, Proof, Targets};
use crate::words::JobWork;

const WAIT: Duration = Duration::from_secs(20);

/// What the workers of one test hand to the thread of the windows.
type Handed = Mutex<Vec<Posted>>;

/// A window over the folder `dir`, with no labels at all.
fn bench(dir: &tempfile::TempDir) -> Bench {
    i_slint_backend_testing::init_no_event_loop();
    let dir = dir.path();
    Bench::new(dir, dir, dir, &[], (1280.0, 800.0))
}

/// Does what the workers hand over, until `is_done`.
fn take_until(c: &Controller, handed: &Handed, is_done: impl Fn() -> bool) {
    let asked = Instant::now();
    while !is_done() {
        assert!(asked.elapsed() < WAIT, "nothing more comes");
        let work = std::mem::take(&mut *handed.lock().expect("no test panicked"));
        for work in work {
            work(c);
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// When the end of a job was heard of: after all labels were given, whatever the clock of the system tells
/// apart.
fn later() -> SystemTime {
    SystemTime::now() + Duration::from_secs(3_600)
}

/// Whether a worker has looked at the item at `path`.
fn is_looked_at(c: &Controller, path: &VPath) -> bool {
    let all = c.stickers.all();
    let folder = path.parent().and_then(|folder| all.folder(&folder));
    let item = folder.and_then(|folder| folder.get(path.file_name()?));
    item.is_some_and(|item| item.proof.is_some())
}

/// The report of a move of `moves`, which has just ended.
fn moved(moves: impl Iterator<Item = (VPath, VPath)>) -> Arc<JobReport> {
    let moves: Vec<MovedItem> = moves.map(|(from, to)| MovedItem { from, to }).collect();
    let spec = JobSpec::Rename {
        from: at("any"),
        to: at("other"),
    };
    let mut report = JobReport::new(JobId::generate(), &spec);
    report.undo = Some(UndoRecord::Moved {
        moves,
        created_dirs: Vec::new(),
        removed_dirs: Vec::new(),
        overwritten: 0,
        copied_dirs: Vec::new(),
    });
    Arc::new(report)
}

fn a_move(from: &str, to: &str) -> Arc<JobReport> {
    moved(std::iter::once((at(from), at(to))))
}

/// A move of `a/x` to `b/x`, and of more files than a window follows itself.
fn a_long_move() -> Arc<JobReport> {
    let more = (0..3_000).map(|number| format!("{number}.txt"));
    let names = std::iter::once("x".to_owned()).chain(more);
    moved(names.map(|name| (at(&format!("a/{name}")), at(&format!("b/{name}")))))
}

fn label(c: &Controller, folder: &'static str, name: &'static str, label: Label) {
    c.stickers
        .change(move |all| all.change(&items(folder, &[name]), &give(label)));
    c.share_stickers();
}

fn labels(c: &Controller, paths: [&str; 2]) -> [Option<Label>; 2] {
    let all = c.stickers.all();
    paths.map(|path| label_at(&all, path))
}

/// What the window knows, as its state has it.
fn shown(c: &Controller, path: &str) -> Option<Label> {
    let state = c.state.borrow();
    label_at(state.as_ref().expect("a state").stickers(), path)
}

#[test]
fn a_job_before_the_file_is_read_is_followed_then() {
    static HANDED: Handed = Mutex::new(Vec::new());
    let dir = tempfile::tempdir().expect("a temp dir");
    let bench = bench(&dir);
    let c = bench.controller();
    c.stickers
        .back
        .set(|_, work| HANDED.lock().expect("no test panicked").push(work));
    *c.stickers.held.borrow_mut() = Held::Waiting(Vec::new());
    // A label that was given before the job ended, and one for a file that came to the place since.
    label(c, "a", "y", Label::Green);
    c.labels_follow(a_move("a/x", "b/x"), later());
    c.labels_follow(a_move("a/y", "b/y"), later());
    c.labels_follow(a_move("a/z", "b/z"), SystemTime::now());
    label(c, "a", "z", Label::Blue);
    assert_eq!(c.stickers.turns.borrow().len(), 3);

    let mut all = Stickers::default();
    all.disk_seen(&DiskSeen::new(None, at(""), false));
    all.change(&items("a", &["x"]), &give(Label::Red));
    c.stickers_came(Loaded {
        stickers: all,
        writable: true,
        ..Loaded::default()
    });

    assert_eq!(
        labels(c, ["b/x", "b/y"]),
        [Some(Label::Red), Some(Label::Green)]
    );
    assert_eq!(labels(c, ["a/x", "a/y"]), [None, None]);
    assert_eq!(labels(c, ["a/z", "b/z"]), [Some(Label::Blue), None]);
    assert_eq!(shown(c, "b/x"), Some(Label::Red));
    assert!(c.stickers.turns.borrow().is_empty());
    bench.finish();
}

#[test]
fn a_long_job_is_followed_by_a_worker() {
    static HANDED: Handed = Mutex::new(Vec::new());
    let dir = tempfile::tempdir().expect("a temp dir");
    let bench = bench(&dir);
    let c = bench.controller();
    c.stickers
        .back
        .set(|_, work| HANDED.lock().expect("no test panicked").push(work));
    label(c, "a", "x", Label::Red);
    c.labels_follow(a_long_move(), later());
    assert_eq!(labels(c, ["a/x", "b/x"]), [Some(Label::Red), None]);
    assert!(c.stickers.working.get());
    // The next one waits, short as it is, and the user goes on.
    c.labels_follow(a_move("b/x", "c/x"), later());
    assert_eq!(c.stickers.turns.borrow().len(), 2);
    label(c, "a", "late", Label::Blue);

    take_until(c, &HANDED, || c.stickers.turns.borrow().is_empty());

    assert_eq!(labels(c, ["a/x", "b/x"]), [None, None]);
    assert_eq!(
        labels(c, ["c/x", "a/late"]),
        [Some(Label::Red), Some(Label::Blue)]
    );
    assert_eq!(shown(c, "c/x"), Some(Label::Red));
    assert!(!c.stickers.working.get());

    // A user who never stops does not hold it up.
    c.labels_follow(
        moved((0..3_000).map(|n| (at(&format!("c/{n}")), at(&format!("d/{n}"))))),
        later(),
    );
    for number in 0.. {
        if c.stickers.turns.borrow().is_empty() {
            break;
        }
        assert!(number <= usize::from(MOST_IN_VAIN), "it is done at last");
        let color = [Label::Red, Label::Blue][number % 2];
        label(c, "e", "busy", color);
        let was = c.stickers.in_vain.get();
        take_until(c, &HANDED, || {
            c.stickers.in_vain.get() != was || c.stickers.turns.borrow().is_empty()
        });
    }
    bench.finish();
}

#[test]
fn the_end_does_what_a_worker_had_not_done() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let bench = bench(&dir);
    let c = bench.controller();
    // What the worker makes comes too late.
    c.stickers.back.set(|_, work| drop(work));
    let data = tempfile::tempdir().expect("a temp dir");
    let kept = Rc::new(KeptStickers::empty(data.path().to_owned(), true));
    let all = || file::load(data.path()).stickers;
    kept.change(|all| all.change(&items("a", &["x"]), &give(Label::Red)));
    kept.end().expect("not written").save_within(WAIT);
    assert!(kept.end().is_none());
    let job = Turn::Job {
        report: a_long_move(),
        heard: later(),
    };
    kept.queue(job.clone());
    kept.working.set(true);

    // Asked again, when the first end could not write it.
    assert!(kept.end().is_some());
    kept.end().expect("not written").save_within(WAIT);
    assert!(kept.end().is_none(), "the file has it");
    let shows = |path: &str| {
        let mut all = all();
        all.disk_seen(&DiskSeen::new(None, at(""), false));
        label_at(&all, path)
    };
    assert_eq!((shows("a/x"), shows("b/x")), (None, Some(Label::Red)));
    // The worker was in time after all.
    let mut next = Stickers::clone(&kept.all());
    let did = job.do_to(&mut next);
    let made = Made {
        of: kept.all().serial(),
        all: Arc::new(next),
        ejected: 0,
        seen: Vec::new(),
        did,
    };
    // To let go of it all takes long: nothing of it is left to the thread of the windows.
    let (old, turn, did) = kept
        .take_made(Box::new(made))
        .expect("nothing else was done");
    assert_eq!(label_at(&old, "a/x"), Some(Label::Red));
    assert!(matches!(turn, Some(Turn::Job { .. })));
    assert!(matches!(did, Did::Followed { .. }));
    let late = Made {
        all: Arc::clone(&old),
        of: old.serial(),
        ejected: 0,
        seen: Vec::new(),
        did: Did::Nothing,
    };
    let late = kept.take_made(Box::new(late)).expect_err("it is of others");
    assert!(Arc::ptr_eq(&late.all, &old));
    kept.end().expect("it may be another one").save_within(WAIT);
    assert_eq!((shows("a/x"), shows("b/x")), (None, Some(Label::Red)));

    // A file that was not read before the app ends.
    let kept = Rc::new(KeptStickers::new(data.path().to_owned()));
    kept.queue(Turn::Job {
        report: a_move("b/x", "c/x"),
        heard: later(),
    });
    kept.end().expect("one waits").save_within(WAIT);
    assert!(FILE.read(data.path()).is_ok());
    assert!(all().follows());
    bench.finish();
}

/// Gives the files `names` of the folder `a` the label `label` as the user does it in a window.
fn step(c: &Controller, names: &[&str], label: Label) -> u64 {
    let names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
    let stamp = c.stickers.change(move |all| {
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let targets = items("a", &names);
        let order = HistoryOrder::default();
        let (_, stamp) = all.change_in_step(&targets, &give(label), Said::Label, order, None);
        stamp
    });
    c.share_stickers();
    stamp.flatten().expect("a step")
}

#[test]
fn a_window_undoes_a_change_of_labels_and_does_it_again() {
    static HANDED: Handed = Mutex::new(Vec::new());
    let dir = tempfile::tempdir().expect("a temp dir");
    let bench = bench(&dir);
    let c = bench.controller();
    c.stickers
        .back
        .set(|_, work| HANDED.lock().expect("no test panicked").push(work));
    let undo = || c.update(AppState::undo);
    let redo = || c.update(AppState::redo);
    step(c, &["x", "y"], Label::Red);
    assert_eq!(c.undoes(), Some(Said::Label));
    undo();
    assert_eq!(labels(c, ["a/x", "a/y"]), [None, None]);
    assert_eq!((shown(c, "a/x"), c.undoes()), (None, None));
    redo();
    assert_eq!(labels(c, ["a/x", "a/y"]), [Some(Label::Red); 2]);
    assert_eq!(c.undoes(), Some(Said::Label));

    // With nothing left to change it is done with all the same.
    c.stickers
        .change(|all| all.change(&items("a", &["x", "y"]), &give(Label::Blue)));
    c.share_stickers();
    undo();
    assert_eq!(labels(c, ["a/x", "a/y"]), [Some(Label::Blue); 2]);
    assert_eq!(c.undoes(), None);

    // Very many go by a worker; a second wish meanwhile is refused, and nothing of it is done twice.
    let names: Vec<String> = (0..=MUCH_TO_TURN)
        .map(|number| number.to_string())
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    step(c, &["z"], Label::Red);
    step(c, &names, Label::Green);
    undo();
    undo();
    assert_eq!(c.stickers.turns.borrow().len(), 1);
    assert_eq!(
        labels(c, ["a/0", "a/z"]),
        [Some(Label::Green), Some(Label::Red)]
    );
    take_until(c, &HANDED, || c.stickers.turns.borrow().is_empty());
    assert_eq!(labels(c, ["a/0", "a/z"]), [None, Some(Label::Red)]);
    assert_eq!(c.undoes(), Some(Said::Label));
    bench.finish();
}

/// A worker tells of a place what was there before a job moved something to it.
#[test]
fn what_was_found_before_a_job_is_not_taken_for_what_came() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let bench = bench(&dir);
    let c = bench.controller();
    // Nothing comes from the disks but what the test tells.
    c.stickers.back.set(|_, work| drop(work));
    label(c, "a", "x", Label::Red);
    label(c, "a", "y", Label::Red);
    label(c, "a", "z", Label::Red);
    let before = c.stickers.now();
    let proof = |number| Proof {
        file: Some(FileId(number)),
        made: None,
    };
    let told = |since, name: &str| {
        let proved = Proved {
            seen: vec![DiskSeen::new(Some("one".to_owned()), at(""), true)],
            met: vec![Met::Renewed {
                path: at(name),
                proof: proof(7),
                as_of: None,
            }],
        };
        c.stickers.learned(since, proved);
    };
    let is_proved = |name: &str| {
        let all = c.stickers.all();
        let (folder, name) = name.split_once('/').expect("a folder");
        let folder = all.folder(&at(folder)).expect("labels");
        folder.get(name.as_ref()).expect("a label").proof == Some(proof(7))
    };
    c.labels_follow(a_move("a/x", "b/x"), later());
    told(before, "b/x");
    told(before, "a/y");
    assert!(!is_proved("b/x") && is_proved("a/y"));
    told(c.stickers.now(), "b/x");
    assert!(is_proved("b/x"));

    // Nobody knows of which places a very long one was.
    let before = c.stickers.now();
    let changed: Vec<VPath> = (0..=MOST_PLACES)
        .map(|number| at(&format!("far/{number}")))
        .collect();
    c.stickers.followed.borrow_mut().note(&changed);
    told(before, "a/z");
    assert!(!is_proved("a/z"));
    // Nor of those that were long ago.
    for _ in 0..=MOST_JOBS {
        c.stickers.followed.borrow_mut().note(&[]);
    }
    told(before, "a/z");
    assert!(!is_proved("a/z"));
    told(c.stickers.now(), "a/z");
    assert!(is_proved("a/z"));

    // While a worker is at a job, it waits with the others.
    c.stickers.working.set(true);
    told(c.stickers.now(), "b/x");
    assert_eq!(c.stickers.turns.borrow().len(), 1);
    c.stickers.working.set(false);
    c.go_on_with_stickers();
    assert!(c.stickers.turns.borrow().is_empty());
    bench.finish();
}

/// A delete for good that did not end well says of none of the files whether it is gone.
#[test]
fn what_a_delete_has_left_keeps_its_label() {
    static HANDED: Handed = Mutex::new(Vec::new());
    let dir = tempfile::tempdir().expect("a temp dir");
    let bench = bench(&dir);
    let c = bench.controller();
    c.stickers
        .back
        .set(|_, work| HANDED.lock().expect("no test panicked").push(work));
    let folder = VPath::local(dir.path()).expect("local");
    let [left, gone] = ["left.txt", "gone.txt"].map(|name| folder.join(name).expect("a name"));
    std::fs::write(dir.path().join("left.txt"), "left").expect("written");
    std::fs::write(dir.path().join("gone.txt"), "gone").expect("written");
    let targets = [Targets {
        folder,
        names: vec![("left.txt".into(), false), ("gone.txt".into(), false)],
    }];
    c.stickers
        .change(move |all| all.change(&targets, &give(Label::Red)));
    let has = |path: &VPath| c.stickers.all().at(path).is_some();
    c.prove_stickers(vec![left.clone(), gone.clone()]);
    take_until(c, &HANDED, || is_looked_at(c, &gone));
    std::fs::remove_file(dir.path().join("gone.txt")).expect("deleted");

    let spec = JobSpec::Delete(DeleteSpec {
        paths: vec![left.clone(), gone.clone()],
        method: DeleteMethod::Permanent,
        errors: ErrorPolicy::default(),
        retried: false,
    });
    let mut report = JobReport::new(JobId::generate(), &spec);
    report.outcome = Outcome::CompletedWithErrors;
    c.labels_follow(Arc::new(report), later());
    assert!(has(&left) && has(&gone), "nobody knows yet");
    take_until(c, &HANDED, || !has(&gone));
    assert!(has(&left));
    bench.finish();
}

/// Does what a worker hands over next.
fn take_next(c: &Controller, handed: &Handed) {
    let has_come = || !handed.lock().expect("no test panicked").is_empty();
    take_until(c, &Mutex::default(), has_come);
    let work = std::mem::take(&mut *handed.lock().expect("no test panicked"));
    for work in work {
        work(c);
    }
}

/// What a delete for good has left is looked for while another job has taken some of it away, and has not
/// said so yet: it `runs`, or what it did waits for a worker. The workers give `back` what they have `handed`.
fn taken_by_another(runs: bool, handed: &Handed, back: fn(WindowId, Posted)) {
    let dir = tempfile::tempdir().expect("a temp dir");
    let bench = bench(&dir);
    let c = bench.controller();
    c.stickers.back.set(back);
    let folder = VPath::local(dir.path()).expect("local");
    let names = ["from.txt", "gone.txt", "to.txt"];
    let [from, gone, to] = names.map(|name| folder.join(name).expect("a name"));
    for name in &names[..2] {
        std::fs::write(dir.path().join(name), name).expect("written");
    }
    let targets = [Targets {
        folder,
        names: names[..2].iter().map(|name| (name.into(), false)).collect(),
    }];
    c.stickers
        .change(move |all| all.change(&targets, &give(Label::Red)));
    let has = |path: &VPath| c.stickers.all().at(path).is_some();
    c.prove_stickers(vec![from.clone(), gone.clone()]);
    take_until(c, handed, || {
        is_looked_at(c, &from) && is_looked_at(c, &gone)
    });

    let move_it = moved(std::iter::once((from.clone(), to.clone())));
    let id = move_it.id;
    if runs {
        c.update(|state| {
            state.track(Started {
                id,
                spec: Some(Arc::new(move_it.spec.clone())),
                work: JobWork::Rename,
                origin: None,
                via_history: false,
            });
            Vec::new()
        });
    }
    std::fs::rename(dir.path().join("from.txt"), dir.path().join("to.txt")).expect("moved");
    std::fs::remove_file(dir.path().join("gone.txt")).expect("deleted");
    let spec = JobSpec::Delete(DeleteSpec {
        paths: vec![from.clone(), gone.clone()],
        method: DeleteMethod::Permanent,
        errors: ErrorPolicy::default(),
        retried: false,
    });
    let mut delete = JobReport::new(JobId::generate(), &spec);
    delete.outcome = Outcome::CompletedWithErrors;
    c.labels_follow(Arc::new(delete), later());
    if !runs {
        c.stickers.working.set(true);
        c.labels_follow(Arc::clone(&move_it), later());
    }
    take_next(c, handed);
    assert!(has(&from) && has(&gone), "nobody knows yet");

    if runs {
        c.labels_follow(Arc::clone(&move_it), later());
        c.job_event(JobEvent::Finished {
            id,
            report: move_it,
        });
    } else {
        c.stickers.working.set(false);
        c.go_on_with_stickers();
    }
    take_until(c, handed, || !has(&gone));
    assert!(has(&to) && !has(&from));
    assert!(c.stickers.turns.borrow().is_empty());
    bench.finish();
}

#[test]
fn what_a_running_job_has_taken_is_not_gone() {
    static HANDED: Handed = Mutex::new(Vec::new());
    taken_by_another(true, &HANDED, |_, work| {
        HANDED.lock().expect("no test panicked").push(work);
    });
}

#[test]
fn what_a_job_has_taken_that_waits_for_its_turn_is_not_gone() {
    static HANDED: Handed = Mutex::new(Vec::new());
    taken_by_another(false, &HANDED, |_, work| {
        HANDED.lock().expect("no test panicked").push(work);
    });
}

/// A job that goes on with one of the last run may be done before any folder was listed: what its disk is has
/// to be asked first.
#[test]
fn the_disk_of_a_job_is_asked_when_nobody_has_seen_it() {
    static HANDED: Handed = Mutex::new(Vec::new());
    let dir = tempfile::tempdir().expect("a temp dir");
    let bench = bench(&dir);
    let c = bench.controller();
    c.stickers
        .back
        .set(|_, work| HANDED.lock().expect("no test panicked").push(work));
    let folder = VPath::local(dir.path()).expect("local");
    let [from, to] = ["from.txt", "to.txt"].map(|name| folder.join(name).expect("a name"));
    std::fs::write(dir.path().join("from.txt"), "text").expect("written");
    let targets = [Targets {
        folder,
        names: vec![("from.txt".into(), false)],
    }];
    c.stickers
        .change(move |all| all.change(&targets, &give(Label::Red)));
    c.prove_stickers(vec![from.clone()]);
    let has = |path: &VPath| c.stickers.all().at(path).is_some();
    take_until(c, &HANDED, || is_looked_at(c, &from));
    // As the next run reads it.
    let text = file::to_text(&c.stickers.all());
    c.stickers.change(move |all| *all = whole(&text));
    assert!(!has(&from), "its disk was not seen");
    std::fs::rename(dir.path().join("from.txt"), dir.path().join("to.txt")).expect("moved");

    let report = moved(std::iter::once((from.clone(), to.clone())));
    let unseen = c.stickers.all();
    c.labels_follow(Arc::clone(&report), later());
    assert!(c.stickers.working.get());
    take_until(c, &HANDED, || c.stickers.turns.borrow().is_empty());
    assert!(has(&to) && !has(&from));

    // A user who never stops, as when a worker makes it all for nothing, does not keep the answer away.
    c.stickers
        .change(move |all| *all = Stickers::clone(&unseen));
    c.labels_follow(report, later());
    for number in 0.. {
        if c.stickers.turns.borrow().is_empty() {
            break;
        }
        assert!(number <= usize::from(MOST_IN_VAIN), "it is done at last");
        let color = [Label::Red, Label::Blue][number % 2];
        label(c, "e", "busy", color);
        take_next(c, &HANDED);
    }
    assert!(has(&to) && !has(&from));
    bench.finish();
}

/// What a worker has seen for nothing is taken, unless the disk was ejected meanwhile.
#[test]
fn a_disk_that_was_ejected_since_was_not_seen() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let bench = bench(&dir);
    let c = bench.controller();
    c.stickers.back.set(|_, work| drop(work));
    let disk = || DiskSeen::new(Some("one".to_owned()), at(""), true);
    c.stickers.change(move |all| all.disk_seen(&disk()));
    label(c, "a", "x", Label::Red);
    c.stickers.disks_gone(&[at("")]);
    assert_eq!(labels(c, ["a/x", "a/y"]), [None, None]);
    for (ejected, label) in [(0, None), (1, Some(Label::Red))] {
        c.turn_made(Box::new(Made {
            all: Arc::default(),
            of: 0,
            ejected,
            seen: vec![disk()],
            did: Did::Nothing,
        }));
        assert_eq!(labels(c, ["a/x", "a/y"]), [label, None]);
    }
    bench.finish();
}
