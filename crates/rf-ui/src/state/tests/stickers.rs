//! What Ctrl+Z and Ctrl+Y do with the labels and tags, among the changes of collections and the jobs.

use rf_jobs::HistoryOrder;

use super::collections::{asks_a_job, delete, kept, notices, saves, showing};
use super::*;
use crate::jobs::History;
use crate::stickers::past::Said;
use crate::stickers::tests::{add, at, give, items, label_at};
use crate::stickers::{Change, Label};

/// The engine's history after `jobs` jobs, the last of which can be undone.
fn after_jobs(jobs: u64) -> History {
    let record = UndoRecord::Renamed {
        from: at("any/old"),
        to: at("any/new"),
    };
    let last = jobs.checked_sub(1);
    History {
        top: last.map(|_| record.clone()),
        undo: last.map(|_| record).into_iter().collect(),
        order: HistoryOrder {
            undo: last,
            redo: None,
            next: jobs,
            jobs,
        },
        ..History::default()
    }
}

/// The window does `change` to the items `names` of the folder `a`.
fn change(state: &mut AppState, names: &[&str], change: &Change, what: Said) {
    let mut all = Arc::clone(state.stickers());
    let (_, step) = Arc::make_mut(&mut all).change_in_step(
        &items("a", names),
        change,
        what,
        state.history.order,
        None,
    );
    assert!(step.is_some());
    state.set_stickers(all);
}

fn label(state: &mut AppState, names: &[&str], label: Label) {
    change(state, names, &give(label), Said::Label);
}

/// Presses `key` with Ctrl, and does to the labels what the window asks for. What it asks for besides, and the
/// notice of how it went.
fn press_and_turn(state: &mut AppState, key: &str) -> Vec<Effect> {
    let mut effects = press(state, key, CTRL).expect("a command of the window");
    let asked = effects.iter().find_map(|effect| match effect {
        Effect::TurnStickers {
            again,
            order,
            stamp,
        } => Some((*again, *order, *stamp)),
        _ => None,
    });
    if let Some((again, order, stamp)) = asked {
        assert_eq!(effects.len(), 1);
        let mut all = Arc::clone(state.stickers());
        let next = if again {
            all.step_to_redo(order)
        } else {
            all.step_to_undo(order)
        };
        assert_eq!(next.map(|step| step.stamp), Some(stamp));
        let turned = Arc::make_mut(&mut all).turn(again, order);
        state.set_stickers(all);
        effects = state.stickers_turned(&turned.expect("a step"), again);
    }
    effects
}

fn undo(state: &mut AppState) -> Vec<Effect> {
    press_and_turn(state, "z")
}

fn redo(state: &mut AppState) -> Vec<Effect> {
    press_and_turn(state, "y")
}

/// Takes the first row of the left pane out of its collection.
fn take_first(state: &mut AppState) {
    state.click_row(LEFT, 0, false, false);
    assert!(saves(&delete(state)));
}

#[test]
fn labels_collections_and_jobs_are_undone_in_their_order() {
    let mut state = showing(&["c/1.txt", "c/2.txt"]);
    let has = |state: &AppState| {
        (
            label_at(state.stickers(), "a/x"),
            kept(state, "모음1").len(),
        )
    };
    assert!(!state.can_undo() && state.undoes().is_none());
    label(&mut state, &["x"], Label::Red);
    take_first(&mut state);
    label(&mut state, &["x"], Label::Blue);
    state.set_history(after_jobs(1));
    change(&mut state, &["x"], &add(&["trip"]), Said::Tags);
    assert_eq!(state.undoes(), Some(Said::Tags));

    let effects = undo(&mut state);
    assert_eq!(
        notices(&effects),
        [words::stickers_turned(Said::Tags, 1, false)]
    );
    assert_eq!(state.undoes(), None);
    assert!(asks_a_job(&undo(&mut state)));
    // The job is undone.
    let mut undone = after_jobs(0);
    undone.can_redo = true;
    undone.order = HistoryOrder {
        undo: None,
        redo: Some(1),
        next: 2,
        jobs: 1,
    };
    state.set_history(undone);
    assert_eq!(state.undoes(), Some(Said::Label));
    undo(&mut state);
    assert_eq!(has(&state), (Some(Label::Red), 1));
    assert!(saves(&undo(&mut state)));
    assert_eq!(has(&state), (Some(Label::Red), 2));
    undo(&mut state);
    assert_eq!(has(&state), (None, 2));
    assert!(!state.can_undo());

    // And all of it again, the other way round.
    let effects = redo(&mut state);
    assert_eq!(
        notices(&effects),
        [words::stickers_turned(Said::Label, 1, true)]
    );
    assert_eq!(has(&state), (Some(Label::Red), 2));
    assert!(saves(&redo(&mut state)));
    assert_eq!(has(&state), (Some(Label::Red), 1));
    redo(&mut state);
    assert_eq!(has(&state), (Some(Label::Blue), 1));
    assert!(asks_a_job(&redo(&mut state)));
}

#[test]
fn a_new_step_clears_what_both_could_redo() {
    let undone = || {
        let mut state = showing(&["c/1.txt", "c/2.txt", "c/3.txt"]);
        label(&mut state, &["x"], Label::Red);
        take_first(&mut state);
        undo(&mut state);
        undo(&mut state);
        assert!(state.can_redo());
        state
    };
    let mut state = undone();
    label(&mut state, &["y"], Label::Red);
    assert!(!state.can_redo());
    assert_eq!(redo(&mut state), []);

    let mut state = undone();
    take_first(&mut state);
    assert!(!state.can_redo());
    assert_eq!(redo(&mut state), []);
    // What was done anew can be undone, and done again.
    undo(&mut state);
    assert!(saves(&redo(&mut state)));
    assert!(!state.can_redo());

    // So does a job, as it does for the collections.
    let mut state = undone();
    state.set_history(after_jobs(1));
    assert!(!state.can_redo());
}

#[test]
fn an_undo_leaves_what_was_changed_since() {
    let mut state = ready(Vec::new(), Vec::new());
    label(&mut state, &["x", "y"], Label::Red);
    let mut all = Arc::clone(state.stickers());
    Arc::make_mut(&mut all).change(&items("a", &["y"]), &give(Label::Blue));
    state.set_stickers(Arc::clone(&all));
    let effects = undo(&mut state);
    assert_eq!(
        notices(&effects),
        [words::stickers_turned(Said::Label, 1, false)]
    );
    assert_eq!(label_at(state.stickers(), "a/x"), None);
    assert_eq!(label_at(state.stickers(), "a/y"), Some(Label::Blue));

    // Both are others by now.
    Arc::make_mut(&mut all).change(&items("a", &["x"]), &give(Label::Blue));
    state.set_stickers(all);
    let effects = undo(&mut state);
    assert_eq!(
        notices(&effects),
        [words::stickers_turned(Said::Label, 0, false)]
    );
    assert_eq!(label_at(state.stickers(), "a/x"), Some(Label::Blue));
    assert!(!state.can_undo() && !state.can_redo());
}

#[test]
fn a_step_follows_a_rename() {
    let mut state = ready(Vec::new(), Vec::new());
    label(&mut state, &["x"], Label::Red);
    let (from, to) = (at("a/x"), at("a/z"));
    let spec = JobSpec::Rename {
        from: from.clone(),
        to: to.clone(),
    };
    let mut report = JobReport::new(JobId::generate(), &spec);
    report.undo = Some(UndoRecord::Renamed { from, to });
    let mut all = Arc::clone(state.stickers());
    Arc::make_mut(&mut all).follow(&report);
    state.set_stickers(all);
    // The job goes first.
    state.set_history(after_jobs(1));
    assert!(asks_a_job(&undo(&mut state)));
    // It was not: another window had it done by now, and there is nothing of it to undo any more.
    let mut history = after_jobs(0);
    history.order.jobs = 1;
    history.order.next = 1;
    state.set_history(history);
    undo(&mut state);
    assert_eq!(label_at(state.stickers(), "a/z"), None);
    redo(&mut state);
    assert_eq!(label_at(state.stickers(), "a/z"), Some(Label::Red));
    assert_eq!(label_at(state.stickers(), "a/x"), None);
}

#[test]
fn one_step_for_many_items() {
    let mut state = ready(Vec::new(), Vec::new());
    let names: Vec<String> = (0..300).map(|number| format!("{number}.txt")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    label(&mut state, &names, Label::Red);
    let effects = undo(&mut state);
    assert_eq!(
        notices(&effects),
        [words::stickers_turned(Said::Label, 300, false)]
    );
    assert!(state.stickers().is_empty());
    assert!(!state.can_undo());
    redo(&mut state);
    assert_eq!(state.stickers().used().label(Label::Red), 300);
}
