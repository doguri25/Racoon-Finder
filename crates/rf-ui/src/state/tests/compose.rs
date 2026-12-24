//! Joining the split letters of names, from the state's side: when the menu offers it, what the
//! window asks, and what is selected and said at the end.

use rf_jobs::{JobSpec, MovedItem, Outcome, UndoRecord};
use rf_vfs::Change;

use super::deep::{a_file, choose as choose_below, flat};
use super::drag::the_submit;
use super::jobs::finish;
use super::*;
use crate::dialogs::Confirm;
use crate::words::JobWork;

/// 한글 as macOS writes it, each letter by itself.
const SPLIT: &str = "\u{1112}\u{1161}\u{11ab}\u{1100}\u{1173}\u{11af}";

fn at(name: &str) -> VPath {
    folder("a").join(name).expect("a name")
}

fn joining(items: Vec<VPath>, inside: bool) -> JobSpec {
    JobSpec::ComposeNames {
        items,
        inside,
        given: Vec::new(),
    }
}

/// Two files with split names, one with a whole name, and a folder.
fn window() -> (AppState, [String; 2]) {
    let split = [format!("{SPLIT} 1.txt"), format!("{SPLIT} 2.txt")];
    let left = vec![dir("docs"), file(&split[0]), file(&split[1]), file("whole")];
    let state = ready(left, vec![]);
    assert_eq!(rows(&state, LEFT).len(), 4);
    (state, split)
}

/// Selects the rows of `names`.
fn choose(state: &mut AppState, names: &[&str]) {
    for (i, name) in names.iter().enumerate() {
        let row = rows(state, LEFT).iter().position(|row| row == name);
        state.click_row(LEFT, row.expect("the item shows"), i > 0, false);
    }
}

fn window_asked(state: &AppState) -> &Confirm {
    match state.modal() {
        Some(Modal::Confirm(confirm)) => confirm,
        other => panic!("a question, got {other:?}"),
    }
}

/// In a list of what is below a folder the name of a row has the folders it is in too.
#[test]
fn only_the_items_own_name_counts_in_a_list_of_what_is_below() {
    let [whole, split] = [format!("{SPLIT}/whole.txt"), format!("docs/{SPLIT}.txt")];
    let mut state = flat(vec![a_file(&whole), a_file(&split)]);
    let models = crate::ui_bridge::PaneModels::default();
    models.set_mark_split_names(true);
    let view = models.view(&state.panes()[LEFT], true);
    let marked: Vec<(String, bool)> = slint::Model::iter(&view.rows)
        .map(|row| (row.name.to_string(), row.tag == 1))
        .collect();
    assert_eq!(marked.len(), 2);
    for (name, split) in marked {
        assert_eq!(split, name != "whole.txt", "{name}");
    }
    for (name, offered) in [(&whole, false), (&split, true)] {
        choose_below(&mut state, &[name]);
        let entries = state.target_entries(LEFT);
        assert_eq!(state.joins_names(LEFT, &entries), offered, "{name}");
    }
}

#[test]
fn the_command_shows_only_when_there_is_something_to_join() {
    let (mut state, split) = window();
    let mut offers = |names: &[&str]| {
        choose(&mut state, names);
        let row = rows(&state, LEFT).iter().position(|row| *row == names[0]);
        state.row_menu(LEFT, row.expect("the item shows"));
        state.item_menu().joins
    };
    assert!(offers(&[&split[0]]));
    assert!(offers(&["docs"]));
    assert!(offers(&["whole", &split[1]]));
    assert!(!offers(&["whole"]));
    // Nothing opens for what has nothing to join.
    assert_eq!(state.compose_asked(), []);
    assert_eq!(state.modal(), None);
}

#[test]
fn the_window_says_how_many() {
    let (mut state, split) = window();
    choose(&mut state, &["whole", &split[0], &split[1]]);
    assert_eq!(state.compose_asked(), []);
    let window = window_asked(&state);
    assert_eq!(window.title, "풀어진 이름 합치기");
    assert!(window.message.contains("이름 2개"), "{}", window.message);
    assert_eq!((window.check.as_str(), window.checked), ("", false));
    let (spec, side) = the_submit(&state.confirm_accepted());
    let items = vec![at(&split[0]), at(&split[1]), at("whole")];
    let inside = false;
    assert_eq!(spec, joining(items, inside));
    assert_eq!((side, state.modal()), (Some(LEFT), None));
}

#[test]
fn what_is_in_the_folders_is_joined_when_the_user_wants_it() {
    let (mut state, split) = window();
    for inside in [true, false] {
        choose(&mut state, &["docs", &split[0]]);
        let _ = state.compose_asked();
        let window = window_asked(&state);
        assert!(window.message.contains("이름 1개"), "{}", window.message);
        assert_eq!(window.check, "폴더 안의 이름도 합치기");
        assert!(window.checked);
        if !inside {
            state.confirm_check_toggled();
        }
        let (spec, _) = the_submit(&state.confirm_accepted());
        let items = vec![at("docs"), at(&split[0])];
        assert_eq!(spec, joining(items, inside));
    }
    // With folders alone the window is about what is in them, and there is nothing to choose.
    choose(&mut state, &["docs"]);
    let _ = state.compose_asked();
    let window = window_asked(&state);
    assert!(window.message.contains("폴더 1개"), "{}", window.message);
    assert_eq!(window.check, "");
    let (spec, _) = the_submit(&state.confirm_accepted());
    let (items, inside) = (vec![at("docs")], true);
    assert_eq!(spec, joining(items, inside));
}

/// The words of the toast of `effects`, and what its button says.
fn toast(effects: &[Effect]) -> (String, String) {
    let mut toasts = effects.iter().filter_map(|effect| match effect {
        Effect::Toast { text, action, .. } => Some((text.clone(), action.clone())),
        _ => None,
    });
    toasts.next().expect("a toast")
}

#[test]
fn the_joined_items_stay_selected() {
    let (mut state, split) = window();
    choose(&mut state, &[&split[0], &split[1], "whole"]);
    let _ = state.compose_asked();
    let (spec, _) = the_submit(&state.confirm_accepted());
    let joined = ["한글 1.txt", "한글 2.txt"];
    let items = |back: bool| {
        let item = |i: usize| {
            let (from, to) = (at(&split[i]), at(joined[i]));
            if back {
                MovedItem { from: to, to: from }
            } else {
                MovedItem { from, to }
            }
        };
        vec![item(0), item(1)]
    };
    let effects = finish(&mut state, 1, &spec, JobWork::Compose, |report| {
        report.outputs = vec![at(joined[0]), at(joined[1]), at("whole")];
        report.done.files = 2;
        report.undo = Some(UndoRecord::RenamedMany {
            items: items(false),
        });
    });
    assert_eq!(
        toast(&effects),
        ("이름 2개의 자모를 합쳤습니다".into(), "되돌리기".into())
    );
    let relist = |state: &mut AppState, gone: [&str; 2], new: [&str; 2]| {
        let generation = state.panes()[LEFT].active_tab().generation();
        let gone = gone.map(|name| Change::Removed(name.into()));
        let new = new.map(|name| Change::Upsert(file(name)));
        let changes = gone.into_iter().chain(new).collect();
        let _ = state.loaded(LoadEvent::Changes {
            generation,
            changes,
        });
    };
    let chosen = |state: &AppState| -> Vec<String> {
        let rows = rows(state, LEFT);
        let selected = selected(state, LEFT);
        selected.iter().map(|&row| rows[row].to_owned()).collect()
    };
    relist(&mut state, [&split[0], &split[1]], joined);
    assert_eq!(chosen(&state), ["whole", "한글 1.txt", "한글 2.txt"]);

    // The undo splits them again, and selects the two it changed.
    let undo = JobSpec::Undo(UndoRecord::RenamedMany {
        items: items(false),
    });
    let _ = finish(&mut state, 2, &undo, JobWork::Undo, |report| {
        report.undo = Some(UndoRecord::RenamedMany { items: items(true) });
    });
    relist(&mut state, joined, [&split[0], &split[1]]);
    assert_eq!(chosen(&state), split);
}

#[test]
fn a_job_that_found_nothing_to_join_says_so() {
    let (mut state, _) = window();
    let spec = joining(vec![at("docs")], true);
    let effects = finish(&mut state, 1, &spec, JobWork::Compose, |report| {
        report.outputs = vec![at("docs")];
    });
    assert_eq!(toast(&effects).0, "자모가 풀어진 이름이 없습니다");
    // One that was cancelled says nothing, as other jobs do.
    let effects = finish(&mut state, 2, &spec, JobWork::Compose, |report| {
        report.outcome = Outcome::Cancelled;
    });
    assert_eq!(effects, []);
}
