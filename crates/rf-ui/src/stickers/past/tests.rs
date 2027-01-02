use rf_core::FileId;
use rf_jobs::{JobId, JobReport, JobSpec, MovedItem, UndoRecord};

use super::super::disks::DiskSeen;
use super::super::meet::Met;
use super::super::tests::{add, at, give, items, label_at};
use super::super::{Label, LabelChange, Proof};
use super::*;

/// The engine's history after so many jobs, all of which can be undone.
fn after_jobs(jobs: u64) -> HistoryOrder {
    HistoryOrder {
        undo: jobs.checked_sub(1),
        redo: None,
        next: jobs,
        jobs,
    }
}

/// The user gives the items `names` of `folder` the label `label`: the stamp of the step.
fn labels(all: &mut Stickers, folder: &str, names: &[&str], label: Label) -> u64 {
    let targets = items(folder, names);
    let (changed, stamp) =
        all.change_in_step(&targets, &give(label), Said::Label, after_jobs(0), None);
    assert_eq!(changed.items, names.len());
    stamp.expect("a step")
}

fn undo(all: &mut Stickers) -> Option<Turned> {
    all.turn(false, after_jobs(0))
}

fn redo(all: &mut Stickers) -> Option<Turned> {
    all.turn(true, after_jobs(0))
}

/// The job that gave `from` the name `to`.
fn renamed(from: &str, to: &str) -> JobReport {
    let (from, to) = (at(from), at(to));
    let spec = JobSpec::Rename {
        from: from.clone(),
        to: to.clone(),
    };
    let mut report = JobReport::new(JobId::generate(), &spec);
    report.undo = Some(UndoRecord::Renamed { from, to });
    report
}

#[test]
fn a_step_is_undone_and_done_again() {
    let mut all = Stickers::default();
    labels(&mut all, "a", &["x", "y"], Label::Red);
    labels(&mut all, "a", &["x"], Label::Blue);
    let order = after_jobs(0);
    let change = add(&["trip"]);
    all.change_in_step(&items("a", &["x"]), &change, Said::Tags, order, None);
    assert_eq!(
        all.step_to_undo(order).map(|step| step.what),
        Some(Said::Tags)
    );

    assert_eq!(undo(&mut all).expect("a step").what, Said::Tags);
    assert_eq!(all.at(&at("a/x")).expect("a label").tags.len(), 0);
    let turned = undo(&mut all).expect("a step");
    assert_eq!((turned.what, turned.paths), (Said::Label, vec![at("a/x")]));
    assert_eq!(label_at(&all, "a/x"), Some(Label::Red));
    assert_eq!(undo(&mut all).expect("a step").paths.len(), 2);
    assert!(all.is_empty());
    assert_eq!(all.used().items(), 0);
    assert_eq!(undo(&mut all), None);

    for _ in 0..3 {
        assert!(redo(&mut all).is_some());
    }
    assert_eq!(redo(&mut all), None);
    let x = all.at(&at("a/x")).expect("both");
    assert_eq!((x.label, x.tags.len()), (Some(Label::Blue), 1));
    assert_eq!(label_at(&all, "a/y"), Some(Label::Red));
    assert_eq!(all.used().items(), 2);
}

#[test]
fn what_was_undone_last_has_the_larger_number() {
    let mut all = Stickers::default();
    let first = labels(&mut all, "a", &["x"], Label::Red);
    let second = labels(&mut all, "a", &["x"], Label::Blue);
    assert!(second > first);
    undo(&mut all);
    let order = after_jobs(0);
    let undone = all.step_to_redo(order).expect("a step").stamp;
    assert!(undone > second);
    undo(&mut all);
    assert!(all.step_to_redo(order).expect("a step").stamp > undone);
}

#[test]
fn a_job_that_came_later_goes_first() {
    let mut all = Stickers::default();
    let change = give(Label::Red);
    let targets = items("a", &["x"]);
    all.change_in_step(&targets, &change, Said::Label, after_jobs(2), None);
    assert!(all.step_to_undo(after_jobs(2)).is_some());
    assert!(all.step_to_undo(after_jobs(3)).is_none());
    assert_eq!(all.turn(false, after_jobs(3)), None);
    // That job was undone.
    let order = HistoryOrder {
        undo: Some(1),
        redo: Some(3),
        next: 4,
        jobs: 3,
    };
    assert!(all.turn(false, order).is_some());
    assert!(all.step_to_redo(order).is_some());
    // And another was done.
    assert!(all.step_to_redo(after_jobs(4)).is_none());
}

#[test]
fn an_undo_leaves_what_was_changed_since() {
    let mut all = Stickers::default();
    labels(&mut all, "a", &["x", "y", "z"], Label::Red);
    // Another window, or a file that went.
    all.change(&items("a", &["y"]), &give(Label::Blue));
    let off = Change {
        label: LabelChange::TakeOff,
        ..Change::default()
    };
    all.change(&items("a", &["z"]), &off);
    assert_eq!(undo(&mut all).expect("a step").paths, [at("a/x")]);
    assert_eq!(label_at(&all, "a/x"), None);
    assert_eq!(label_at(&all, "a/y"), Some(Label::Blue));
    // What it left alone is no part of it any more.
    assert_eq!(redo(&mut all).expect("a step").paths, [at("a/x")]);
    assert_eq!(label_at(&all, "a/z"), None);

    // Nothing is left of it to be done again.
    all.change(&items("a", &["x"]), &give(Label::Green));
    assert_eq!(undo(&mut all).expect("a step").paths, []);
    assert_eq!(redo(&mut all), None);
    assert_eq!(undo(&mut all), None);
}

#[test]
fn a_step_follows_a_rename() {
    let mut all = Stickers::default();
    labels(&mut all, "a/d", &["x"], Label::Red);
    let order = after_jobs(0);
    let off = Change {
        label: LabelChange::TakeOff,
        ..Change::default()
    };
    all.change_in_step(&items("a/d", &["x"]), &off, Said::Label, order, None);
    // Nothing has a label now, and the undo has to know where the file is all the same.
    all.follow(&renamed("a/d", "a/e"));
    assert_eq!(undo(&mut all).expect("a step").paths, [at("a/e/x")]);
    assert_eq!(label_at(&all, "a/e/x"), Some(Label::Red));
    assert_eq!(undo(&mut all).expect("a step").paths, [at("a/e/x")]);
    all.follow(&renamed("a/e", "a/f"));
    assert_eq!(redo(&mut all).expect("a step").paths, [at("a/f/x")]);
}

/// A file took the place of another of the same step, and has left it again: both of the step are of one
/// place now.
#[test]
fn two_items_of_one_place_are_undone_once() {
    let moved = |from: &str, to: &str, overwritten| UndoRecord::Moved {
        moves: vec![MovedItem {
            from: at(from),
            to: at(to),
        }],
        created_dirs: Vec::new(),
        removed_dirs: Vec::new(),
        overwritten,
        copied_dirs: Vec::new(),
    };
    let mut all = Stickers::default();
    let order = after_jobs(0);
    let trip = add(&["trip"]);
    all.change(&items("c", &["y"]), &trip);
    let used = all.used();
    let (_, first) = all.change_in_step(&items("a", &["x"]), &trip, Said::Tags, order, None);
    all.change_in_step(&items("b", &["x"]), &trip, Said::Tags, order, first);

    let mut done = renamed("a/x", "b/x");
    done.undo = Some(moved("a/x", "b/x", 1));
    all.follow(&done);
    let record = done.undo.take().expect("a record");
    let mut back = JobReport::new(JobId::generate(), &JobSpec::Undo(record));
    back.undo = Some(moved("b/x", "a/x", 0));
    all.follow(&back);
    let with_x = all.used();

    assert_eq!(undo(&mut all).expect("a step").paths, [at("a/x")]);
    assert!(all.at(&at("a/x")).is_none());
    assert_eq!(all.used(), used);
    assert_eq!(redo(&mut all).expect("a step").paths, [at("a/x")]);
    assert_eq!(all.used(), with_x);
}

#[test]
fn a_step_does_not_follow_a_job_that_had_ended_before() {
    let mut all = Stickers::default();
    // The end of the job waited for a disk, and the place has another file by now.
    let report = renamed("a/x", "a/y");
    let heard = SystemTime::UNIX_EPOCH;
    labels(&mut all, "a", &["x"], Label::Red);
    all.follow_heard(&report, Some(heard));
    assert_eq!(undo(&mut all).expect("a step").paths, [at("a/x")]);
    assert_eq!(label_at(&all, "a/x"), None);
}

#[test]
fn one_step_for_many_items() {
    let names: Vec<String> = (0..25).map(|number| number.to_string()).collect();
    let mut all = Stickers::default();
    let order = after_jobs(0);
    let mut step = None;
    for (number, part) in names.chunks(10).enumerate() {
        let part: Vec<&str> = part.iter().map(String::as_str).collect();
        let folder = format!("a/{number}");
        let change = give(Label::Red);
        let (_, stamp) =
            all.change_in_step(&items(&folder, &part), &change, Said::Label, order, step);
        assert!(step.is_none() || stamp == step);
        step = stamp;
    }
    // A part that changes nothing ends it not.
    let part = items("a/0", &["0"]);
    let (changed, stamp) = all.change_in_step(&part, &give(Label::Red), Said::Label, order, step);
    assert_eq!((changed.items, stamp), (0, step));
    assert_eq!(all.used().items(), 25);
    assert_eq!(undo(&mut all).expect("a step").paths.len(), 25);
    assert_eq!(all.used().items(), 0);
    assert_eq!(undo(&mut all), None);
    assert_eq!(redo(&mut all).expect("a step").paths.len(), 25);
}

#[test]
fn what_wears_it_again_is_to_be_looked_at() {
    let mut all = Stickers::default();
    all.disk_seen(&DiskSeen::new(Some("one".to_owned()), at(""), true));
    labels(&mut all, "a", &["x"], Label::Red);
    undo(&mut all);
    all.unasked.clear();
    redo(&mut all);
    assert_eq!(all.unasked.len(), 1);
}

#[test]
fn nothing_is_undone_on_another_stick() {
    let stick = |id: &str| DiskSeen::new(Some(id.to_owned()), at("usb"), true);
    let mut all = Stickers::default();
    all.disk_seen(&stick("one"));
    labels(&mut all, "usb", &["x"], Label::Red);
    let order = after_jobs(0);
    let off = Change {
        label: LabelChange::TakeOff,
        ..Change::default()
    };
    all.change_in_step(&items("usb", &["x"]), &off, Said::Label, order, None);
    all.disk_gone(&at("usb"));
    all.disk_seen(&stick("two"));
    let mut same = all.clone();

    assert_eq!(undo(&mut all).expect("a step").paths, []);
    assert!(all.is_empty());

    // It is there again.
    same.disk_gone(&at("usb"));
    same.disk_seen(&stick("one"));
    assert_eq!(undo(&mut same).expect("a step").paths, [at("usb/x")]);
    assert_eq!(label_at(&same, "usb/x"), Some(Label::Red));
}

/// The stick `id` is at `root`, where it was seen before at the roots `left`.
fn stick(id: &str, root: &str, left: &[&str]) -> DiskSeen {
    DiskSeen {
        left: left.iter().map(|root| at(root)).collect(),
        ..DiskSeen::new(Some(id.to_owned()), at(root), true)
    }
}

/// A worker has looked at the item at `path`: it is on the disk that it was given its label on.
fn looked(all: &mut Stickers, path: &str) {
    let proof = Proof {
        file: Some(FileId(7)),
        made: None,
    };
    all.meet_them(vec![Met::Renewed {
        path: at(path),
        proof,
        as_of: None,
    }]);
}

/// It was pulled out without a word, and put in again.
#[test]
fn a_step_comes_along_with_a_stick_that_has_another_letter() {
    let mut all = Stickers::default();
    all.disk_seen(&stick("one", "e", &[]));
    labels(&mut all, "e/doc", &["a", "b"], Label::Red);
    let off = Change {
        label: LabelChange::TakeOff,
        ..Change::default()
    };
    let order = after_jobs(0);
    all.change_in_step(&items("e/doc", &["a"]), &off, Said::Label, order, None);
    all.disk_seen(&stick("one", "f", &["e"]));

    assert_eq!(undo(&mut all).expect("a step").paths, [at("f/doc/a")]);
    assert_eq!(label_at(&all, "f/doc/a"), Some(Label::Red));
    assert_eq!(label_at(&all, "e/doc/a"), None, "nothing is there");
    let both = ["a", "b"];
    let turned = undo(&mut all).expect("a step").paths;
    assert_eq!(turned, both.map(|name| at(&format!("f/doc/{name}"))));

    // It goes back, this time after it was ejected: with what was undone there too.
    all.disk_gone(&at("f"));
    all.disk_seen(&stick("one", "e", &["f"]));
    let turned = redo(&mut all).expect("a step").paths;
    assert_eq!(turned, both.map(|name| at(&format!("e/doc/{name}"))));
    assert_eq!(redo(&mut all).expect("a step").paths, [at("e/doc/a")]);
    assert_eq!(label_at(&all, "e/doc/a"), None);
    assert_eq!(label_at(&all, "e/doc/b"), Some(Label::Red));
}

#[test]
fn what_was_done_on_another_stick_does_not_come_along() {
    let mut all = Stickers::default();
    all.disk_seen(&stick("one", "e", &[]));
    labels(&mut all, "e", &["x"], Label::Red);
    looked(&mut all, "e/x");
    // Another was at the old letter in between, and still is; and a card is in the slot of the first.
    all.disk_seen(&stick("two", "e", &[]));
    labels(&mut all, "e", &["y"], Label::Blue);
    looked(&mut all, "e/y");
    all.disk_seen(&stick("one", "f", &["e"]));
    all.disk_seen(&stick("card", "f/slot", &[]));
    labels(&mut all, "f/slot", &["z"], Label::Green);
    looked(&mut all, "f/slot/z");
    all.disk_seen(&stick("one", "g", &["f"]));

    let turned = undo(&mut all).expect("a step").paths;
    assert!(!turned.contains(&at("g/slot/z")));
    assert_eq!(label_at(&all, "g/slot/z"), None);
    assert_eq!(undo(&mut all).expect("a step").paths, [at("e/y")]);
    assert_eq!(undo(&mut all).expect("a step").paths, [at("g/x")]);
    assert_eq!(label_at(&all, "g/x"), None);
}

#[test]
fn a_new_step_takes_the_place_of_what_was_undone() {
    let mut all = Stickers::default();
    labels(&mut all, "a", &["x"], Label::Red);
    undo(&mut all);
    let undone = all.step_to_redo(after_jobs(0)).expect("a step").stamp;
    assert!(all.newest_step() < undone);
    labels(&mut all, "a", &["y"], Label::Red);
    assert!(all.newest_step() > undone);
    assert_eq!(redo(&mut all), None);
}

#[test]
fn the_oldest_steps_go() {
    let mut all = Stickers::default();
    for number in 0..=MOST_STEPS {
        labels(&mut all, "a", &[&number.to_string()], Label::Red);
    }
    let mut undone = 0;
    while undo(&mut all).is_some() {
        undone += 1;
    }
    assert_eq!(undone, MOST_STEPS);
    assert_eq!(label_at(&all, "a/0"), Some(Label::Red));
}
