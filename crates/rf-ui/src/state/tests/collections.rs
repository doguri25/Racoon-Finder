//! The collections (모음, FIND-07): what goes in and out of one, what its rows do, what follows the
//! jobs of the app, and what the other windows and the tabs of one that is renamed or removed show.

use rf_core::Missing;
use rf_jobs::{
    DeleteMethod, DeleteSpec, HistoryOrder, JobReport, JobSpec, MovedItem, TransferMode,
    TransferOptions, TransferSpec, UndoRecord,
};
use rf_platform::clipboard::DropEffect;
use rf_platform::shell::{AppVerb, SystemMenuChoice};
use rf_vfs::Change;

use super::clipboard::{files, the_work};
use super::drag::{RIGHT_LIST, the_submit, two_panes};
use super::jobs::finish;
use super::outside::{both, items, plain};
use super::*;
use crate::collections::{Added, Collections, Kept, collection_path, row_name};
use crate::dialogs::{Modal, NameDialog};
use crate::history::Way;
use crate::jobs::{History, JobEffect};
use crate::keys::Command;
use crate::pick::Validity;
use crate::settings::Settings;
use crate::state::{Collecting, Renamed};
use crate::words::{Blocked, JobWork};

/// `path` with `/` between its folders, in the folder of the tests.
pub(super) fn at(path: &str) -> VPath {
    let mut parts = path.split('/');
    let first = folder(parts.next().expect("a name"));
    parts.fold(first, |path, name| path.join(name).expect("a name"))
}

/// The item at `path`; a folder when it ends in `/`.
pub(super) fn item(path: &str) -> Kept {
    Kept {
        path: at(path.trim_end_matches('/')),
        dir: path.ends_with('/'),
    }
}

/// The row of `item` in the list of a collection.
pub(super) fn row(item: &Kept) -> Entry {
    let kind = if item.dir {
        EntryKind::Dir
    } else {
        EntryKind::File
    };
    let mut row = Entry::new(row_name(&item.path), kind);
    row.label = item.path.file_name().map(OsString::from);
    row
}

fn missing(path: &str, why: Missing) -> Entry {
    let mut row = row(&item(path));
    row.missing = Some(why);
    row
}

/// The panes of [`two_panes`] with the collection `모음1` of `paths`, which the left one shows.
pub(super) fn showing(paths: &[&str]) -> AppState {
    let mut state = two_panes();
    let mut all = Collections::default();
    all.create("모음1").expect("a name");
    let items: Vec<Kept> = paths.iter().copied().map(item).collect();
    let added = all.add("모음1", items);
    assert_eq!(added.added, paths.len());
    state.start_collections(Arc::new(all));
    let effects = state.go_to(collection_path("모음1"));
    answer(&mut state, &effects);
    state
}

/// Answers the load of a collection among `effects` with its items.
pub(super) fn answer(state: &mut AppState, effects: &[Effect]) {
    let request = the_load(effects);
    let collection = state.collections().at(&request.path).expect("it is there");
    let entries = collection.items().list().iter().map(row).collect();
    let _ = state.loaded(LoadEvent::Listed {
        generation: request.generation,
        entries,
    });
}

pub(super) fn kept(state: &AppState, name: &str) -> Vec<VPath> {
    let items = state.collections().get(name).expect("it is there").items();
    items.list().iter().map(|item| item.path.clone()).collect()
}

/// The labels of the rows of the left pane.
fn labels(state: &AppState) -> Vec<String> {
    let shown = state.panes()[LEFT].active_tab().visible();
    let labels = shown.iter().map(|row| row.shown_name());
    labels
        .map(|name| name.to_string_lossy().into_owned())
        .collect()
}

pub(super) fn notices(effects: &[Effect]) -> Vec<&str> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Notice(text) | Effect::Toast { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

pub(super) fn asks_a_job(effects: &[Effect]) -> bool {
    effects
        .iter()
        .any(|effect| matches!(effect, Effect::Job(_)))
}

pub(super) fn saves(effects: &[Effect]) -> bool {
    effects
        .iter()
        .any(|effect| matches!(effect, Effect::CollectionsChanged(_)))
}

/// What `effects` ask a worker to look at for a collection.
pub(super) fn collecting(effects: &[Effect]) -> Collecting {
    let mut asked = effects.iter().filter_map(|effect| match effect {
        Effect::Collect(asked) => Some(asked.clone()),
        _ => None,
    });
    let first = asked.next();
    assert!(asked.next().is_none());
    first.unwrap_or_else(|| panic!("nothing to put in: {effects:?}"))
}

pub(super) fn delete(state: &mut AppState) -> Vec<Effect> {
    press(state, &special(Key::Delete), NONE).expect("a command of the window")
}

/// The token of the notice with a button that puts back.
fn the_toast(effects: &[Effect]) -> u64 {
    let token = effects.iter().find_map(|effect| match effect {
        Effect::Toast { token, action, .. } => {
            assert_eq!(action, words::undo_action());
            Some(*token)
        }
        _ => None,
    });
    token.expect("a notice with a button")
}

fn undo(state: &mut AppState) -> Vec<Effect> {
    press(state, "z", CTRL).expect("a command of the window")
}

fn redo(state: &mut AppState) -> Vec<Effect> {
    press(state, "y", CTRL).expect("a command of the window")
}

/// The history of the engine after `jobs` jobs of the user, the last of which can be undone.
fn after_jobs(jobs: u64) -> History {
    let record = UndoRecord::Renamed {
        from: at("a/old"),
        to: at("a/new"),
    };
    History {
        top: Some(record.clone()),
        undo: vec![record],
        order: HistoryOrder {
            undo: jobs.checked_sub(1),
            redo: None,
            next: jobs,
            jobs,
        },
        ..History::default()
    }
}

/// Takes the first row of the left pane out of its collection.
fn take_first(state: &mut AppState) -> Vec<Effect> {
    state.click_row(LEFT, 0, false, false);
    delete(state)
}

#[test]
fn delete_takes_out_and_leaves_the_original() {
    let mut state = showing(&["c/1.txt", "c/2.txt", "d/3.txt"]);
    assert_eq!(labels(&state), ["1.txt", "2.txt", "3.txt"]);
    state.click_row(LEFT, 0, false, false);
    state.click_row(LEFT, 1, true, false);

    let effects = delete(&mut state);

    assert!(!asks_a_job(&effects), "{effects:?}");
    assert!(saves(&effects));
    assert!(loads(&effects).is_empty(), "the rows go without a listing");
    assert_eq!(kept(&state, "모음1"), [at("d/3.txt")]);
    assert_eq!(labels(&state), ["3.txt"]);
    assert_eq!(
        notices(&effects),
        [words::collection_taken_out("모음1", 2, false)]
    );
    // For good it deletes nothing at all.
    state.click_row(LEFT, 0, false, false);
    let effects = press(&mut state, &special(Key::Delete), SHIFT).expect("a command");
    assert_eq!(
        effects,
        [Effect::Notice(
            words::collection_deletes_nothing().to_owned()
        )]
    );
    // Nor from the menu of the system.
    state.offer_system_menu(true);
    let menu = Command::SystemMenu;
    let effects = state.key(menu, NONE, Paging::rows(10), Instant::now());
    let effects = effects.expect("a command of the window");
    let Some(Effect::SystemMenu(ask)) = effects.last() else {
        panic!("no menu: {effects:?}");
    };
    let verb = SystemMenuChoice::App(AppVerb::Delete { permanent: true });
    assert_eq!(
        state.system_menu_chosen(ask.token, verb),
        [Effect::Notice(
            words::collection_deletes_nothing().to_owned()
        )]
    );
    assert_eq!(state.modal(), None);
    assert_eq!(kept(&state, "모음1"), [at("d/3.txt")]);
    // Nothing chosen, nothing out.
    let _ = state.key(
        Command::ClearSelection,
        NONE,
        Paging::rows(10),
        Instant::now(),
    );
    assert_eq!(kept(&state, "모음1").len(), 1);
}

#[test]
fn undo_after_taking_out_puts_it_back_and_undoes_no_job() {
    let mut state = showing(&["c/1.txt", "c/2.txt", "d/3.txt"]);
    // A job that can be undone.
    state.set_history(History {
        top: Some(UndoRecord::Renamed {
            from: at("a/old"),
            to: at("a/new"),
        }),
        ..History::default()
    });
    state.click_row(LEFT, 1, false, false);
    let _ = delete(&mut state);
    assert!(state.can_undo());

    let effects = undo(&mut state);

    assert!(!asks_a_job(&effects), "{effects:?}");
    // At the place it had.
    assert_eq!(
        kept(&state, "모음1"),
        [at("c/1.txt"), at("c/2.txt"), at("d/3.txt")]
    );
    assert_eq!(notices(&effects), [words::collection_put_back("모음1", 1)]);
    answer(&mut state, &effects);
    assert_eq!(labels(&state), ["1.txt", "2.txt", "3.txt"]);
    assert_eq!(selected(&state, LEFT), [1]);
    // The next one undoes the job.
    assert!(asks_a_job(&undo(&mut state)));
}

#[test]
fn undo_goes_through_all_that_was_taken_out() {
    let mut state = showing(&["c/1.txt", "c/2.txt", "d/3.txt"]);
    state.set_history(after_jobs(1));
    let first = the_toast(&take_first(&mut state));
    let second = take_first(&mut state);
    assert_eq!(kept(&state, "모음1"), [at("d/3.txt")]);
    // The notice of the first one is gone, and its button with it.
    state.toast_closed(the_toast(&second));
    assert_eq!(state.toast_clicked(first), []);

    for left in [2, 3] {
        let effects = undo(&mut state);
        assert!(!asks_a_job(&effects), "{effects:?}");
        assert_eq!(kept(&state, "모음1").len(), left);
        answer(&mut state, &effects);
    }
    assert_eq!(
        kept(&state, "모음1"),
        [at("c/1.txt"), at("c/2.txt"), at("d/3.txt")]
    );
    // And out again, in the order they went.
    assert!(state.can_redo());
    let effects = redo(&mut state);
    assert_eq!(kept(&state, "모음1"), [at("c/2.txt"), at("d/3.txt")]);
    assert_eq!(
        notices(&effects),
        [words::collection_taken_out("모음1", 1, false)]
    );
    let _ = redo(&mut state);
    assert_eq!(kept(&state, "모음1"), [at("d/3.txt")]);
    assert!(!state.can_redo());
    // Only then the job.
    for _ in 0..2 {
        assert!(!asks_a_job(&undo(&mut state)));
    }
    assert!(asks_a_job(&undo(&mut state)));
}

#[test]
fn undo_takes_a_job_and_a_change_of_a_collection_in_their_turn() {
    let mut state = showing(&["c/1.txt", "c/2.txt"]);
    let toast = the_toast(&take_first(&mut state));
    // A job that was done since goes first, and the button of the notice does not jump over it.
    state.set_history(after_jobs(1));
    assert!(!asks_a_job(&state.toast_clicked(toast)));
    assert_eq!(kept(&state, "모음1").len(), 1);
    assert!(asks_a_job(&undo(&mut state)));
    assert_eq!(kept(&state, "모음1").len(), 1);

    // It is undone: what can be done again now is the job, and what can be undone the collection.
    let mut undone = after_jobs(1);
    undone.top = None;
    undone.redo = std::mem::take(&mut undone.undo);
    undone.can_redo = true;
    undone.order = HistoryOrder {
        undo: None,
        redo: Some(1),
        next: 2,
        jobs: 1,
    };
    state.set_history(undone);
    let effects = undo(&mut state);
    assert!(!asks_a_job(&effects), "{effects:?}");
    assert_eq!(kept(&state, "모음1").len(), 2);
    // The collection was undone last, so it is done again first, and then the job.
    assert!(!asks_a_job(&redo(&mut state)));
    assert_eq!(kept(&state, "모음1").len(), 1);
    assert!(asks_a_job(&redo(&mut state)));
}

/// As with the jobs, nothing that was undone is done again after something new.
#[test]
fn a_new_job_leaves_nothing_of_a_collection_to_do_again() {
    let mut state = showing(&["c/1.txt", "c/2.txt"]);
    let _ = take_first(&mut state);
    let _ = undo(&mut state);
    assert!(state.can_redo());
    state.set_history(after_jobs(1));
    assert!(!state.can_redo());
    assert!(!asks_a_job(&redo(&mut state)));
    assert_eq!(kept(&state, "모음1").len(), 2);
}

#[test]
fn undo_after_putting_in_takes_it_out_and_undoes_no_job() {
    let mut state = showing(&["c/1.txt"]);
    state.set_history(after_jobs(1));
    let asked = Collecting {
        name: "모음1".to_owned(),
        paths: vec![at("d/x"), at("c/1.txt")],
        left_out: 0,
        into: None,
    };
    let effects = state.collected(&asked, vec![item("d/x/"), item("c/1.txt")], 0);
    let _ = the_toast(&effects);

    let effects = undo(&mut state);

    assert!(!asks_a_job(&effects), "{effects:?}");
    // What was in it before stays.
    assert_eq!(kept(&state, "모음1"), [at("c/1.txt")]);
    let _ = redo(&mut state);
    assert_eq!(kept(&state, "모음1"), [at("c/1.txt"), at("d/x")]);
    // Nothing went in: there is nothing to undo but the job.
    let _ = undo(&mut state);
    let _ = state.collected(&asked, vec![item("c/1.txt")], 0);
    assert!(asks_a_job(&undo(&mut state)));
}

#[test]
fn what_can_come_back_follows_the_names() {
    let mut state = showing(&["c/1.txt", "c/2.txt"]);
    let _ = take_first(&mut state);
    let _ = moved(&mut state, &[("c/1.txt", "z/one.txt")]);
    state
        .rename_collection("모음1", "여행")
        .expect("a new name");
    let effects = undo(&mut state);
    assert_eq!(kept(&state, "여행"), [at("z/one.txt"), at("c/2.txt")]);
    assert_eq!(notices(&effects), [words::collection_put_back("여행", 1)]);

    // Nothing comes back to a collection that is no more.
    let _ = take_first(&mut state);
    let _ = state.remove_collection("여행");
    assert!(!state.can_undo());
}

#[test]
fn an_undo_that_finds_it_done_says_so() {
    let mut state = showing(&["c/1.txt", "c/2.txt"]);
    let _ = take_first(&mut state);
    // The same item comes back another way.
    let mut all = Collections::clone(state.collections());
    all.add("모음1", vec![item("c/1.txt")]);
    let _ = state.set_collections(Arc::new(all), None);
    let effects = undo(&mut state);
    assert_eq!(
        notices(&effects),
        [words::collection_changed_since("모음1")]
    );
    assert_eq!(kept(&state, "모음1").len(), 2);
    assert!(!state.can_undo() && !state.can_redo());
}

/// Items on their way to a new collection, whose name is asked for.
#[test]
fn what_waits_for_a_name_is_followed() {
    let mut state = two_panes();
    let new = NameDialog::new_collection("새 모음", vec![item("c/1.txt")]);
    state.modal = Some(Modal::Name(new));
    let _ = moved(&mut state, &[("c/1.txt", "z/1.txt")]);
    let _ = state.name_confirmed("여행");
    assert_eq!(kept(&state, "여행"), [at("z/1.txt")]);
}

#[test]
fn what_is_pasted_is_kept_and_the_cut_stays() {
    let mut state = showing(&["c/1.txt"]);
    let read = |state: &mut AppState| {
        let effects = press(state, "v", CTRL).expect("a command of the window");
        match the_work(&effects) {
            ClipboardWork::ReadFiles { token } => token,
            other => panic!("expected a read, got {other:?}"),
        }
    };
    let token = read(&mut state);
    let clipboard = files(&[at("d/x"), at("c/1.txt")], Some(DropEffect::Move), 4);

    let effects = state.clipboard_read(token, Ok(Some(clipboard)));

    assert!(!asks_a_job(&effects));
    assert!(!effects.iter().any(|e| matches!(e, Effect::Clipboard(_))));
    let asked = collecting(&effects);
    assert_eq!(asked.name, "모음1");
    assert_eq!(asked.paths, [at("d/x"), at("c/1.txt")]);
    // The worker found a folder and a file.
    let effects = state.collected(&asked, vec![item("d/x/"), item("c/1.txt")], 0);
    assert_eq!(kept(&state, "모음1"), [at("c/1.txt"), at("d/x")]);
    assert!(saves(&effects));
    let added = Added {
        added: 1,
        already: 1,
        over: 0,
    };
    assert_eq!(notices(&effects), [words::collected("모음1", added, 0)]);
    answer(&mut state, &effects);
    // Both are chosen: they are what was pasted.
    assert_eq!(selected(&state, LEFT).len(), 2);
    // A paste that is to move is refused.
    assert_eq!(
        state
            .key(Command::PasteMove, NONE, Paging::rows(10), Instant::now())
            .expect("a command of the window"),
        [Effect::Notice(words::collection_moves_nothing().to_owned())]
    );
}

#[test]
fn a_drop_keeps_and_moves_nothing() {
    let mut state = showing(&["c/1.txt"]);
    let list = DropSpot::Pane {
        side: LEFT,
        row: None,
    };
    state.press_row(RIGHT, 1, false, false);
    let id = state.drag_id();
    let dragged = state.panes()[RIGHT].active_tab().visible()[1].name.clone();
    let source = at("b")
        .join(dragged.to_str().expect("text"))
        .expect("a name");
    let takes = Hover::Collects {
        name: "모음1".to_owned(),
    };
    assert_eq!(state.drop_hover(id, list), takes);

    let effects = state.drop_items(id, list);

    assert!(!asks_a_job(&effects), "{effects:?}");
    let asked = collecting(&effects);
    assert_eq!(asked.paths, std::slice::from_ref(&source));
    let _ = state.collected(
        &asked,
        vec![Kept {
            path: source.clone(),
            dir: false,
        }],
        0,
    );
    assert_eq!(kept(&state, "모음1"), [at("c/1.txt"), source]);
    // It is in there now.
    state.press_row(RIGHT, 1, false, false);
    let id = state.drag_id();
    assert_eq!(
        state.drop_hover(id, list),
        Hover::Refused(Validity::InCollection)
    );
    let effects = state.drop_items(id, list);
    assert_eq!(
        notices(&effects),
        [words::drop_refused(Validity::InCollection)]
    );

    // Another app's files, with whatever it allows: it is never told of a move.
    let files = items(&[at("e/9.txt")]);
    let over = state.outside_over(Some(list), &files, plain(), both());
    assert_eq!(over, Some(rf_platform::dnd::DropEffect::Copy));
    let (done, effects) = state.outside_drop(Some(list), files, plain(), both(), false);
    assert_eq!(done, None);
    assert_eq!(collecting(&effects).paths, [at("e/9.txt")]);
}

/// Delete takes a row out, and the menu trashes the original: a drop on the trash says neither.
#[test]
fn a_row_of_a_collection_is_not_dropped_on_the_trash() {
    let mut state = showing(&["c/1.txt"]);
    let [_, bin] = crate::places::shell_places();
    let label = bin.label.clone();
    state.set_places(&[bin]);
    let rows = state.tree().rows();
    let row = rows.iter().position(|row| row.label == label);
    let spot = DropSpot::Tree {
        tree: 0,
        row: row.expect("the trash"),
    };
    state.press_row(LEFT, 0, false, false);
    let id = state.drag_id();
    let refused = Validity::FromCollection;
    assert_eq!(state.drop_hover(id, spot), Hover::Refused(refused));
    let effects = state.drop_items(id, spot);
    assert_eq!(effects, [Effect::Notice(words::drop_refused(refused))]);
    // Nor on that of another window.
    let _ = state.drag_leaves_window();
    let windows = &mut crate::state::windows::WindowList::default();
    let flight = state.flight(windows.open()).expect("the drag went out");
    let mut other = two_panes();
    let [_, bin] = crate::places::shell_places();
    other.set_places(&[bin]);
    other.drag_in_flight(Some(&flight));
    // The only row there.
    let spot = DropSpot::Tree { tree: 0, row: 0 };
    assert_eq!(other.drop_hover(id, spot), Hover::Refused(refused));
}

/// The row of a folder in a collection is that folder: what is dropped on it goes there.
#[test]
fn a_drop_on_a_folder_of_a_collection_goes_into_the_folder() {
    let mut state = showing(&["c/sub/"]);
    state.press_row(RIGHT, 1, false, false);
    let id = state.drag_id();
    let row = DropSpot::Pane {
        side: LEFT,
        row: Some(0),
    };
    match state.drop_hover(id, row) {
        Hover::Takes(offer) => assert_eq!(offer.folder, at("c/sub")),
        other => panic!("{other:?}"),
    }
    // One that is not there takes nothing itself.
    let request = the_load(&state.window_focused());
    let _ = state.loaded(LoadEvent::Listed {
        generation: request.generation,
        entries: vec![missing("c/sub/", Missing::Gone)],
    });
    assert!(matches!(state.drop_hover(id, row), Hover::Collects { .. }));
}

#[test]
fn a_row_dragged_out_of_a_collection_is_the_original() {
    let mut state = showing(&["c/1.txt", "d/2.txt"]);
    state.click_row(LEFT, 0, false, false);
    state.click_row(LEFT, 1, true, false);
    state.press_row(LEFT, 0, false, false);
    let id = state.drag_id();
    let effects = state.drop_items(id, RIGHT_LIST);
    let (spec, _) = the_submit(&effects);
    let JobSpec::Transfer(transfer) = spec else {
        panic!("a transfer: {spec:?}");
    };
    let sources: Vec<VPath> = transfer.items.into_iter().map(|item| item.source).collect();
    assert_eq!(sources, [at("c/1.txt"), at("d/2.txt")]);
}

#[test]
fn what_cannot_be_kept_is_told() {
    let mut state = showing(&[]);
    let asked = Collecting {
        name: "모음1".to_owned(),
        paths: vec![at("no"), at("c/1.txt")],
        left_out: 1,
        into: None,
    };
    // Nothing of it is there.
    let effects = state.collected(&asked, Vec::new(), 2);
    assert!(!saves(&effects));
    let none = Added::default();
    assert_eq!(notices(&effects), [words::collected("모음1", none, 3)]);
    // Some of it is.
    let effects = state.collected(&asked, vec![item("c/1.txt")], 1);
    let one = Added { added: 1, ..none };
    assert_eq!(notices(&effects), [words::collected("모음1", one, 2)]);
    // The collection is gone by then.
    let _ = state.remove_collection("모음1");
    let effects = state.collected(&asked, vec![item("c/1.txt")], 1);
    assert_eq!(notices(&effects), [words::collection_gone()]);
}

/// Ends the job of `spec` with the record that `moves` were moved.
fn moved(state: &mut AppState, moves: &[(&str, &str)]) -> Vec<Effect> {
    let sources: Vec<VPath> = moves.iter().map(|(from, _)| at(from)).collect();
    let spec = TransferSpec::into_dir(
        TransferMode::Move,
        &sources,
        &folder("z"),
        TransferOptions::default(),
    )
    .expect("a transfer");
    finish(
        state,
        3,
        &JobSpec::Transfer(spec),
        JobWork::Move,
        |report: &mut JobReport| {
            report.undo = Some(UndoRecord::Moved {
                moves: moves
                    .iter()
                    .map(|(from, to)| MovedItem {
                        from: at(from),
                        to: at(to),
                    })
                    .collect(),
                created_dirs: Vec::new(),
                removed_dirs: Vec::new(),
                overwritten: 0,
                copied_dirs: Vec::new(),
            });
        },
    )
}

#[test]
fn a_renamed_original_is_followed() {
    let mut state = showing(&["c/1.txt", "c/sub/2.txt"]);
    state.click_row(LEFT, 0, false, false);
    let spec = JobSpec::Rename {
        from: at("c/1.txt"),
        to: at("c/one.txt"),
    };
    let effects = finish(&mut state, 1, &spec, JobWork::Rename, |report| {
        report.outputs = vec![at("c/one.txt")];
        report.undo = Some(UndoRecord::Renamed {
            from: at("c/1.txt"),
            to: at("c/one.txt"),
        });
    });
    assert_eq!(kept(&state, "모음1"), [at("c/one.txt"), at("c/sub/2.txt")]);
    assert!(saves(&effects));
    answer(&mut state, &effects);
    assert_eq!(labels(&state), ["one.txt", "2.txt"]);
    // It is still chosen.
    assert_eq!(selected(&state, LEFT), [0]);
}

#[test]
fn a_moved_original_is_followed() {
    let mut state = showing(&["c/1.txt", "c/sub/2.txt"]);
    // With the folder it is in, too.
    let effects = moved(&mut state, &[("c/1.txt", "z/1.txt"), ("c/sub", "z/sub")]);
    assert_eq!(kept(&state, "모음1"), [at("z/1.txt"), at("z/sub/2.txt")]);
    assert!(saves(&effects));
    assert_eq!(the_load(&effects).path, collection_path("모음1"));
}

#[test]
fn a_deleted_original_shows_as_missing() {
    let mut state = showing(&["c/1.txt", "c/2.txt", "d/3.txt"]);
    let spec = JobSpec::Delete(DeleteSpec {
        paths: vec![at("c")],
        method: DeleteMethod::Trash,
        errors: rf_jobs::ErrorPolicy::Continue,
        retried: false,
    });
    let effects = finish(&mut state, 1, &spec, JobWork::Trash, |_| {});
    // The list says so once it is read again; nothing left the collection.
    assert_eq!(kept(&state, "모음1").len(), 3);
    assert!(!saves(&effects));
    let request = the_load(&effects);
    assert_eq!(request.path, collection_path("모음1"));
    let rows = vec![
        missing("c/1.txt", Missing::Gone),
        missing("c/2.txt", Missing::Offline),
        row(&item("d/3.txt")),
    ];
    let _ = state.loaded(LoadEvent::Listed {
        generation: request.generation,
        entries: rows,
    });
    // It does not open.
    assert_eq!(
        state.open_row(LEFT, 0),
        [Effect::Notice(
            words::original_missing(Missing::Gone).to_owned()
        )]
    );
    assert_eq!(
        state.open_row(LEFT, 1),
        [Effect::Notice(
            words::original_missing(Missing::Offline).to_owned()
        )]
    );
    assert!(state.lists_missing(LEFT));
    // All that are gone go at once, not what is on a drive that is away.
    let effects = state.take_out_missing(LEFT);
    assert_eq!(kept(&state, "모음1"), [at("c/2.txt"), at("d/3.txt")]);
    assert_eq!(
        notices(&effects),
        [words::collection_taken_out("모음1", 1, true)]
    );
    assert_eq!(
        state.take_out_missing(LEFT),
        [Effect::Notice(words::collection_nothing_gone().to_owned())]
    );
    assert!(!state.lists_missing(LEFT));
    let _ = undo(&mut state);
    assert_eq!(kept(&state, "모음1").len(), 3);
}

/// A row that comes late, for an item that was taken out while its drive was asked.
#[test]
fn a_late_row_of_an_item_taken_out_does_not_come_back() {
    let mut state = showing(&["c/1.txt", "c/2.txt"]);
    let generation = state.panes()[LEFT].active_tab().generation();
    state.click_row(LEFT, 0, false, false);
    let _ = delete(&mut state);
    let _ = state.loaded(LoadEvent::Changes {
        generation,
        changes: vec![
            Change::Upsert(row(&item("c/1.txt"))),
            Change::Upsert(row(&item("c/2.txt"))),
        ],
    });
    assert_eq!(labels(&state), ["2.txt"]);
}

#[test]
fn another_window_shows_the_same() {
    let mut one = showing(&["c/1.txt", "c/2.txt"]);
    let mut other = showing(&["c/1.txt", "c/2.txt"]);
    let share = |one: &AppState, other: &mut AppState, renamed: Option<&Renamed>| {
        other.set_collections(Arc::clone(one.collections()), renamed)
    };
    one.click_row(LEFT, 0, false, false);
    let _ = delete(&mut one);
    let effects = share(&one, &mut other, None);
    assert!(!saves(&effects), "it goes around no more");
    assert_eq!(labels(&other), ["2.txt"]);

    let effects = undo(&mut one);
    answer(&mut one, &effects);
    let effects = share(&one, &mut other, None);
    answer(&mut other, &effects);
    assert_eq!(labels(&other), ["1.txt", "2.txt"]);

    let effects = one.rename_collection("모음1", "일").expect("a name");
    let renamed = effects.iter().find_map(|effect| match effect {
        Effect::CollectionsChanged(renamed) => renamed.clone(),
        _ => None,
    });
    let _ = share(&one, &mut other, renamed.as_ref());
    let shown = other.panes()[LEFT].active_tab();
    assert_eq!(*shown.location(), collection_path("일"));
    assert_eq!(shown.visible().len(), 2);
}

#[test]
fn a_renamed_collection_keeps_its_tabs_and_view() {
    let mut state = showing(&["c/1.txt", "c/2.txt"]);
    state.set_views(Settings::default().views());
    state.click_row(LEFT, 1, false, false);
    let mut effects = state.set_view_mode(LEFT, ViewMode::LargeIcons);
    state.settle_views(&mut effects);
    let own = |state: &AppState, name: &str| {
        let own = state.views().own(&collection_path(name));
        own.map(|own| own.view.mode)
    };
    assert_eq!(own(&state, "모음1"), Some(ViewMode::LargeIcons));

    let effects = state.rename_collection("모음1", "일").expect("a name");

    let shown = state.panes()[LEFT].active_tab();
    assert_eq!(*shown.location(), collection_path("일"));
    assert_eq!(labels(&state), ["1.txt", "2.txt"]);
    assert_eq!(selected(&state, LEFT), [1]);
    assert_eq!(own(&state, "일"), Some(ViewMode::LargeIcons));
    assert_eq!(own(&state, "모음1"), None);
    answer(&mut state, &effects);
    assert_eq!(selected(&state, LEFT), [1]);
    // A name that is taken, and none at all.
    state.new_collection("이").expect("a name");
    assert!(state.rename_collection("일", "이").is_err());
    assert!(state.rename_collection("일", "  ").is_err());
}

#[test]
fn the_tabs_of_a_removed_collection_go_back() {
    let mut state = showing(&["c/1.txt"]);
    let back = |state: &AppState, way| {
        let tab = state.panes()[LEFT].active_tab();
        tab.history().list(way).count()
    };
    assert_eq!(back(&state, Way::Back), 1);

    let effects = state.remove_collection("모음1");

    // To the folder it showed before, and no way leads to the collection.
    assert_eq!(the_load(&effects).path, folder("a"));
    assert_eq!(back(&state, Way::Back) + back(&state, Way::Forward), 0);
    assert!(state.collections().is_empty());
    assert!(saves(&effects));

    // Between two visits of one folder it leaves no step from the folder to itself.
    let mut state = showing(&["c/1.txt"]);
    let _ = state.go_to(folder("a"));
    assert_eq!(back(&state, Way::Back), 2);
    let _ = state.remove_collection("모음1");
    assert_eq!(back(&state, Way::Back), 0);

    // A tab that never was anywhere else goes home, and a closed one does not come back.
    let mut state = showing(&["c/1.txt"]);
    for _ in 0..2 {
        let effects = state.add_tab(LEFT);
        answer(&mut state, &effects);
    }
    let _ = state.close_tab(LEFT, 2);
    let effects = state.remove_collection("모음1");
    let mut to: Vec<VPath> = loads(&effects).iter().map(|r| r.path.clone()).collect();
    to.sort();
    assert_eq!(to, [folder("a"), folder("home")]);
    let _ = state.reopen_tab(LEFT);
    assert_eq!(state.panes()[LEFT].tabs().len(), 2);
}

#[test]
fn a_collection_makes_nothing_in_itself() {
    let mut state = showing(&["c/1.txt"]);
    let said = |what| [Effect::Notice(words::collection_blocked(what))];
    let new_folder = press(&mut state, "N", CTRL_SHIFT).expect("a command");
    assert_eq!(new_folder, said(Blocked::NewFolder));
    assert_eq!(state.toggle_flat_view(LEFT), said(Blocked::FlatView));
    assert_eq!(
        state.favorite_add(&collection_path("모음1")),
        said(Blocked::Favorite)
    );
    // An item can have another name: it is the original that gets it.
    state.click_row(LEFT, 0, false, false);
    let effects = state.rename(LEFT);
    assert!(notices(&effects).is_empty(), "{effects:?}");
    // The trash of the menu takes the original.
    let mut state = showing(&["c/1.txt"]);
    state.click_row(LEFT, 0, false, false);
    let effects = state.trash(LEFT);
    let deletes = effects.iter().any(|effect| {
        matches!(effect, Effect::Job(JobEffect::Submit { spec: JobSpec::Delete(spec), .. })
            if spec.paths == [at("c/1.txt")])
            || matches!(effect, Effect::CheckTrash { paths } if paths == &[at("c/1.txt")])
    });
    assert!(deletes, "{effects:?}");
}

/// A tab of the last run at a collection that is no more says so, and is no folder to go on from.
#[test]
fn a_tab_at_a_collection_that_is_gone_says_so() {
    let mut state = two_panes();
    let effects = state.go_to(collection_path("없음"));
    let request = the_load(&effects);
    let _ = state.loaded(LoadEvent::Failed {
        generation: request.generation,
        kind: ErrorKind::NotFound,
    });
    let tab = state.panes()[LEFT].active_tab();
    assert_eq!(tab.status(), LoadStatus::Failed(ErrorKind::NotFound));
    assert_eq!(*tab.location(), collection_path("없음"));

    // One that comes back with the app goes home, as a tab at a folder that is gone.
    let _ = state.new_collection("여행").expect("a name");
    let effects = state.go_to(collection_path("여행"));
    answer(&mut state, &effects);
    let effects = state.add_tab(LEFT);
    answer(&mut state, &effects);
    let _ = state.close_tab(LEFT, 0);
    state.collections = Arc::default();
    let effects = state.reopen_tab(LEFT);
    let generation = the_load(&effects).generation;
    let effects = state.loaded(LoadEvent::Failed {
        generation,
        kind: ErrorKind::NotFound,
    });
    let path = collection_path("여행");
    let look = Effect::FindExisting {
        generation,
        path: path.clone(),
    };
    assert_eq!(effects, [look]);
    let effects = state.found_existing(generation, &path, None, Instant::now());
    assert_eq!(the_load(&effects).path, folder("home"));
    assert_eq!(notices(&effects), [words::collection_gone()]);
}
