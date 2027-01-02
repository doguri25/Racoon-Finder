use std::slice;
use std::sync::Mutex;
use std::time::Instant;

use i_slint_backend_testing::ElementHandle;
use rf_core::{Entry, EntryKind, FileId};
use rf_jobs::{
    DeleteMethod, DeleteSpec, ErrorPolicy, JobEvent, JobId, JobSpec, MovedItem, Outcome, UndoRecord,
};
use slint::Model as _;

use super::super::super::testkit::Bench;
use super::super::{FILE, file};
use super::*;
use crate::gathered::wearing_path;
use crate::jobs::{History, JobEffect, Started};
use crate::keys::{Command, Mods};
use crate::state::{AppState, Effect, InList, LEFT, Paging, StickerAsk, ToAll, ToGive, Told};
use crate::stickers::disks::DiskSeen;
use crate::stickers::file::Loaded;
use crate::stickers::meet::Met;
use crate::stickers::tests::{add, at, give, items, label_at, tag, whole};
use crate::stickers::{self, Change, Label, MOST_TAGS, Proof, Targets};
use crate::windows::with_window;
use crate::words::JobWork;

mod measure;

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

/// A window over the folder `dir` with the files `names`.
fn bench_with(dir: &tempfile::TempDir, names: &[String]) -> Bench {
    i_slint_backend_testing::init_no_event_loop();
    let files = names.iter().map(|name| Entry::new(name, EntryKind::File));
    let dir = dir.path();
    let files: Vec<Entry> = files.collect();
    Bench::new(dir, dir, dir, &files, (1280.0, 800.0))
}

/// Asks for `ask` as the keys and the menu do, for what is chosen on the left.
fn ask(c: &Controller, ask: StickerAsk) {
    c.update(|state| state.sticker_ask(LEFT, ask));
}

/// How many items have the label `label`, as the window knows it.
fn count(c: &Controller, label: Label) -> usize {
    let state = c.state.borrow();
    let all = state.as_ref().expect("a state").stickers();
    all.used().label(label)
}

/// The thread of the windows does not make very many wait: a worker gives them their label, in one step that
/// one undo takes back.
#[test]
fn very_many_are_labelled_in_parts_and_undone_at_once() {
    static HANDED: Mutex<Vec<Posted>> = Mutex::new(Vec::new());
    let dir = tempfile::tempdir().expect("a temp dir");
    let files = (0..12_000).map(|number| format!("{number}.txt"));
    let bench = bench_with(&dir, &files.collect::<Vec<_>>());
    let c = bench.controller();
    c.stickers
        .back
        .set(|_, work| HANDED.lock().expect("no test panicked").push(work));
    let red_are = |number: usize| take_until(c, &HANDED, || count(c, Label::Red) == number);
    c.update(|state| {
        let (all, paging) = (Command::SelectAll, Paging { line: 1, page: 10 });
        let effects = state.key(all, Mods::NONE, paging, Instant::now());
        effects.unwrap_or_default()
    });
    ask(c, StickerAsk::Label(Some(Label::Red)));
    assert_eq!(count(c, Label::Red), 0, "the window goes on meanwhile");
    // A wish for one of them meanwhile comes after it, as the user had it.
    c.update(|state| state.click_row(LEFT, 0, false, false));
    ask(c, StickerAsk::Label(Some(Label::Blue)));
    red_are(11_999);
    assert_eq!(count(c, Label::Blue), 1);
    assert_eq!(c.undoes(), Some(Said::Label));
    c.update(AppState::undo);
    assert_eq!((count(c, Label::Red), count(c, Label::Blue)), (12_000, 0));
    c.update(AppState::undo);
    red_are(0);
    assert_eq!(c.undoes(), None, "one step for all of them");
    bench.finish();
}

/// The engine has one job that can be undone, and one that can be done again.
fn with_jobs(c: &Controller) {
    let record = |name: &str| UndoRecord::Renamed {
        from: at("any"),
        to: at(name),
    };
    c.update(|state| {
        state.set_history(History {
            top: Some(record("one")),
            can_redo: true,
            undo: vec![record("one")],
            redo: vec![record("two")],
            order: HistoryOrder {
                undo: Some(0),
                redo: Some(1),
                next: 2,
                jobs: 2,
            },
            ..History::default()
        });
        Vec::new()
    });
}

/// What `key` does in the window, which is not done.
fn asks(c: &Controller, key: fn(&mut AppState) -> Vec<Effect>) -> Vec<Effect> {
    key(c.state.borrow_mut().as_mut().expect("a state"))
}

/// While what the user has asked for waits for a worker, the window does not show it yet. Ctrl+Z means that,
/// and not the job before it, whose files would go back.
#[test]
fn an_undo_while_labels_are_given_undoes_no_job() {
    static HANDED: Handed = Mutex::new(Vec::new());
    let dir = tempfile::tempdir().expect("a temp dir");
    let files = (0..=MUCH_TO_TURN).map(|number| format!("{number}.txt"));
    let bench = bench_with(&dir, &files.collect::<Vec<_>>());
    let c = bench.controller();
    c.stickers
        .back
        .set(|_, work| HANDED.lock().expect("no test panicked").push(work));
    with_jobs(c);
    let job = |effect| vec![Effect::Job(effect)];
    assert_eq!(asks(c, AppState::undo), job(JobEffect::Undo));
    assert_eq!(asks(c, AppState::redo), job(JobEffect::Redo));
    let busy = vec![Effect::Notice(words::stickers_busy().to_owned())];
    let is_busy = || {
        assert_eq!(asks(c, AppState::undo), busy);
        assert_eq!(asks(c, AppState::redo), busy);
    };
    let is_done = || c.stickers.turns.borrow().is_empty();
    let all_red = || count(c, Label::Red) == MUCH_TO_TURN + 1;

    c.update(|state| {
        let (all, paging) = (Command::SelectAll, Paging { line: 1, page: 10 });
        let effects = state.key(all, Mods::NONE, paging, Instant::now());
        effects.unwrap_or_default()
    });
    ask(c, StickerAsk::Label(Some(Label::Red)));
    is_busy();
    take_until(c, &HANDED, is_done);
    assert!(all_red());
    assert_eq!(c.undoes(), Some(Said::Label));

    // The same while it is undone, and done again.
    c.update(AppState::undo);
    is_busy();
    take_until(c, &HANDED, is_done);
    assert_eq!(count(c, Label::Red), 0);
    assert_eq!(asks(c, AppState::undo), job(JobEffect::Undo));
    c.update(AppState::redo);
    is_busy();
    take_until(c, &HANDED, is_done);
    assert!(all_red());
    bench.finish();
}

/// Nor does one before the file of the labels was read, in any window.
#[test]
fn an_undo_before_the_file_is_read_undoes_no_job() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let bench = bench_with(&dir, &["a.txt".to_owned()]);
    let c = bench.controller();
    with_jobs(c);
    *c.stickers.held.borrow_mut() = Held::Waiting(Vec::new());
    let before = bench.beside();
    c.update(|state| state.click_row(LEFT, 0, false, false));
    ask(c, StickerAsk::Label(Some(Label::Red)));
    let since = bench.beside();
    let in_all = || {
        let undo = |c: &Controller| asks(c, AppState::undo);
        let others = [&before.window, &since.window].map(|other| with_window(other, undo));
        others.into_iter().flatten().chain([undo(c)])
    };
    let busy = vec![Effect::Notice(words::stickers_busy().to_owned())];
    assert!(in_all().all(|undoes| undoes == busy));
    c.stickers_came(Loaded {
        writable: true,
        ..Loaded::default()
    });
    assert_eq!(in_all().count(), 3);
    for undoes in in_all() {
        assert!(
            matches!(undoes[..], [Effect::TurnStickers { again: false, .. }]),
            "{undoes:?}"
        );
    }
    bench.finish();
}

/// The files show at their new place while a worker follows the move: what the user gives one of them there
/// takes none of its tags.
#[test]
fn a_label_given_before_the_job_was_followed_leaves_the_tags() {
    static HANDED: Handed = Mutex::new(Vec::new());
    let dir = tempfile::tempdir().expect("a temp dir");
    let bench = bench_with(&dir, &["x".to_owned()]);
    let c = bench.controller();
    c.stickers
        .back
        .set(|_, work| HANDED.lock().expect("no test panicked").push(work));
    let tags = Change {
        add: vec![tag("trip"), tag("work")],
        ..Change::default()
    };
    c.stickers
        .change(move |all| all.change(&items("a", &["x"]), &tags));
    let here = VPath::local(dir.path().join("x")).expect("local");
    let many = (0..3_000).map(|n| (at(&format!("a/{n}")), at(&format!("b/{n}"))));
    c.labels_follow(
        moved(std::iter::once((at("a/x"), here.clone())).chain(many)),
        later(),
    );
    assert!(c.stickers.working.get());
    c.update(|state| state.click_row(LEFT, 0, false, false));
    ask(c, StickerAsk::Label(Some(Label::Red)));
    let worn = || c.stickers.all().at(&here).cloned().unwrap_or_default();
    assert_eq!((worn().label, worn().tags.len()), (Some(Label::Red), 0));

    take_until(c, &HANDED, || c.stickers.turns.borrow().is_empty());
    assert_eq!(worn().label, Some(Label::Red));
    assert_eq!(worn().tags, [tag("trip"), tag("work")]);
    c.update(AppState::undo);
    assert_eq!(worn().label, None);
    assert_eq!(worn().tags, [tag("trip"), tag("work")]);
    bench.finish();
}

/// A label that the user gives before the file of them was read is given all the same, and taken off nothing:
/// the window did not know what there was.
#[test]
fn a_label_given_before_the_file_is_read_comes_with_it() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let bench = bench_with(&dir, &["a.txt".to_owned()]);
    let c = bench.controller();
    let worn = || {
        let row = bench.window.get_left_pane().rows.row_data(0);
        row.expect("the row").worn.to_string()
    };
    *c.stickers.held.borrow_mut() = Held::Waiting(Vec::new());
    c.update(|state| state.click_row(LEFT, 0, false, false));
    ask(c, StickerAsk::Label(Some(Label::Red)));
    ask(c, StickerAsk::NameLabels);
    c.update(|state| {
        state.label_name_edited(Label::Red, "중요");
        state.label_names_confirmed()
    });
    assert_eq!(worn(), "");
    c.stickers_came(Loaded {
        writable: true,
        ..Loaded::default()
    });
    assert_eq!(worn(), "라벨 중요");
    assert_eq!(c.undoes(), Some(Said::Label));
    bench.finish();
}

/// What the user wants before the file is read is the label: it does not come off an item that had it all
/// along, which the window did not show yet.
#[test]
fn a_label_that_the_file_has_stays_when_it_was_asked_for() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let bench = bench_with(&dir, &["a.txt".to_owned()]);
    let c = bench.controller();
    *c.stickers.held.borrow_mut() = Held::Waiting(Vec::new());
    c.update(|state| state.click_row(LEFT, 0, false, false));
    ask(c, StickerAsk::Label(Some(Label::Red)));
    let mut stickers = Stickers::default();
    let had = Targets {
        folder: VPath::local(dir.path()).expect("the folder"),
        names: vec![("a.txt".into(), false)],
    };
    stickers.change(&[had], &give(Label::Red));
    c.stickers_came(Loaded {
        stickers,
        writable: true,
        news: None,
    });
    assert_eq!(count(c, Label::Red), 1);
    // Now that it shows, the same takes it off.
    ask(c, StickerAsk::Label(Some(Label::Red)));
    assert_eq!(count(c, Label::Red), 0);
    bench.finish();
}

/// A tag that an item has no room for is not given, and the window says so.
#[test]
fn what_has_no_room_is_told() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let bench = bench_with(&dir, &["a.txt".to_owned(), "b.txt".to_owned()]);
    let c = bench.controller();
    let all = [("a.txt".into(), false)].into();
    let folder = VPath::local(dir.path()).expect("the folder");
    let full = vec![Targets { folder, names: all }];
    let many = (0..MOST_TAGS).map(|number| tag(&format!("t{number}")));
    let add = many.collect();
    c.stickers.change(move |all| {
        let many = Change {
            add,
            ..Change::default()
        };
        all.change(&full, &many)
    });
    c.share_stickers();
    let told = words::stickers_over(Said::Tags, 1);
    let tells = || ElementHandle::find_by_accessible_label(&bench.window, &told).count();
    c.update(|state| state.click_row(LEFT, 1, false, false));
    ask(c, StickerAsk::Tag(tag("one more")));
    assert_eq!(tells(), 0, "there was room");
    c.update(|state| state.click_row(LEFT, 0, false, false));
    ask(c, StickerAsk::Tag(tag("one more")));
    assert!(tells() > 0, "it is told");
    bench.finish();
}

/// A tag that very many items have gets another name by a worker. The windows that list it, and their
/// sidebars, have the new name in the same step as the items, and the old one again with one undo.
#[test]
fn a_tag_that_many_have_is_renamed_by_a_worker_and_its_list_goes_along() {
    static HANDED: Handed = Mutex::new(Vec::new());
    let dir = tempfile::tempdir().expect("a temp dir");
    let bench = bench(&dir);
    let c = bench.controller();
    c.stickers
        .back
        .set(|_, work| HANDED.lock().expect("no test panicked").push(work));
    let many = MUCH_TO_TURN + 1;
    let old = Wears::Tag(tag("old"));
    let new = Wears::Tag(tag("new"));
    c.stickers.change(move |all| {
        let names: Vec<String> = (0..many).map(|number| number.to_string()).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        all.change(&items("a", &names), &add(&["old"]))
    });
    c.share_stickers();
    let list = || {
        let state = c.state.borrow();
        let tab = state.as_ref().expect("a state").panes()[LEFT].active_tab();
        tab.location().clone()
    };
    let listed = || {
        let state = c.state.borrow();
        let worn = state.as_ref().expect("a state").worn_places();
        worn.into_iter().map(|(what, _)| what).collect::<Vec<_>>()
    };
    c.update(|state| state.go_to(wearing_path(&old)));
    assert_eq!((list(), listed()), (wearing_path(&old), vec![old.clone()]));

    let order = HistoryOrder::default();
    let todo = ToAll::Rename {
        from: tag("old"),
        to: tag("new"),
    };
    c.change_everywhere(Everywhere { todo, order });
    assert_eq!(list(), wearing_path(&old), "the window goes on meanwhile");
    take_until(c, &HANDED, || list() == wearing_path(&new));
    assert_eq!(listed(), slice::from_ref(&new));
    assert_eq!(c.stickers.all().count(&new), many);

    c.update(AppState::undo);
    take_until(c, &HANDED, || list() == wearing_path(&old));
    assert_eq!(listed(), [old]);
    assert_eq!(c.undoes(), None);
    bench.finish();
}

/// To take a label off the rows of a disk that is not there, all items that have it are gone through: when they
/// are very many, a worker does that, be it for one row.
#[test]
fn a_label_that_many_have_comes_off_what_is_away_by_a_worker() {
    static HANDED: Handed = Mutex::new(Vec::new());
    let dir = tempfile::tempdir().expect("a temp dir");
    let bench = bench(&dir);
    let c = bench.controller();
    c.stickers
        .back
        .set(|_, work| HANDED.lock().expect("no test panicked").push(work));
    // One more than that, as the first of them goes alone.
    let away = MUCH_TO_TURN + 2;
    c.stickers.change(move |all| {
        let disk = |id: &str| DiskSeen::new(Some(id.to_owned()), at("e"), true);
        all.disk_seen(&disk("one"));
        let names: Vec<String> = (0..away).map(|number| number.to_string()).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        all.change(&items("e", &names), &give(Label::Red));
        all.change(&items("e", &["blue"]), &give(Label::Blue));
        // A worker has looked at them, and then another stick came to the place.
        let met = names.iter().chain(&["blue"]).map(|name| Met::Renewed {
            path: at("e").join(name).expect("a name"),
            proof: Proof::default(),
            as_of: None,
        });
        all.meet_them(met.collect());
        all.disk_seen(&disk("two"));
    });
    c.share_stickers();
    let take_off = |label: Label, most: usize| {
        let (all, what) = (c.stickers.all(), Wears::Label(label));
        let rows = all.wearers(&what).into_iter().take(most);
        let away = rows.map(|wearer| all.away_name(&wearer)).collect();
        let change = Change {
            label: LabelChange::TakeOff,
            ..Change::default()
        };
        let told = Told {
            what,
            off: true,
            gone: true,
            left_out: 0,
        };
        c.give_stickers(Giving {
            targets: Arc::default(),
            change,
            what: Said::Label,
            order: HistoryOrder::default(),
            at: Some(InList { told, away }),
        });
    };
    // A few take no time.
    take_off(Label::Blue, 1);
    assert_eq!(count(c, Label::Blue), 0);
    assert!(!c.stickers.working.get());

    for (rows, left) in [(1, away - 1), (away, 0)] {
        let before = count(c, Label::Red);
        take_off(Label::Red, rows);
        assert!(c.stickers.working.get(), "{rows} rows");
        assert_eq!(count(c, Label::Red), before, "the window goes on meanwhile");
        take_until(c, &HANDED, || c.stickers.turns.borrow().is_empty());
        assert_eq!(count(c, Label::Red), left);
    }
    bench.finish();
}

/// What a worker found to be there gets the label of the list that it was dropped on, where it is.
#[test]
fn what_is_dropped_on_a_label_gets_it_where_it_is() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "a").expect("a file");
    let bench = bench(&dir);
    let c = bench.controller();
    c.stickers.back.set(|_, work| drop(work));
    let [there, gone] =
        [file, dir.path().join("gone.txt")].map(|path| VPath::local(path).expect("a local path"));
    let asked = ToGive {
        what: Wears::Label(Label::Red),
        paths: vec![there.clone(), gone.clone()],
        left_out: 0,
    };
    // As the worker does.
    let (items, lost) = c.loader.items_to_keep(&asked.paths, stickers::MOST_ITEMS);
    assert_eq!((items.len(), lost), (1, 1));
    c.update(|state| state.looked_to_give(asked, items, lost));

    let all = c.stickers.all();
    let label = |path| all.at(path).and_then(|sticker| sticker.label);
    assert_eq!((label(&there), label(&gone)), (Some(Label::Red), None));
    assert_eq!(c.undoes(), Some(Said::Label));
    bench.finish();
}
