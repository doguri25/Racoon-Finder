//! What the lists know of labels and tags: the filter by them, its menu and its chips, and the worker that
//! looks them up for very many.

use super::*;
use crate::pane::INLINE_SORT_ROWS;
use crate::state::{WornChip, WornLine};
use crate::stickers::tests::{add, give, items, seen};
use crate::stickers::{Label, Stickers};

/// A window over the folders `a`, with `names` in it, and `b`, which wears what `known` says, each folder with
/// its items.
fn wearing(names: &[&str], known: &[(&str, &[&str], Label)]) -> AppState {
    let mut state = ready(names.iter().map(|name| file(name)).collect(), vec![]);
    let mut all = Stickers::default();
    for (folder, names, label) in known {
        all.change(&items(folder, names), &give(*label));
    }
    wear(&mut state, all);
    state
}

/// The window hears of `all`, on disks that are here.
fn wear(state: &mut AppState, all: Stickers) -> Vec<Effect> {
    state.set_stickers(Arc::new(seen(all)));
    let mut effects = Vec::new();
    state.settle_views(&mut effects);
    effects
}

fn menu(state: &AppState) -> Vec<(String, bool)> {
    let lines = state.worn_menu().lines.into_iter();
    lines.map(|line| (line.title, line.chosen)).collect()
}

fn chips(state: &AppState) -> Vec<String> {
    let chips = state.worn_chips().into_iter();
    chips.map(|chip| chip.text).collect()
}

fn line(title: &str, chosen: bool) -> (String, bool) {
    (title.to_owned(), chosen)
}

const RED: &str = "filter-worn:label:red";
const TRIP: &str = "filter-worn:tag:여행";

#[test]
fn the_filter_s_menu_chooses_the_labels_and_tags_of_the_folder() {
    let mut state = wearing(&["1", "2", "3", "4"], &[]);
    assert_eq!(state.worn_menu().lines, []);
    let mut all = Stickers::default();
    all.change(&items("a", &["1", "2", "gone"]), &give(Label::Red));
    all.change(&items("a", &["2", "3"]), &add(&["여행"]));
    all.change(&items("b", &["5"]), &give(Label::Blue));
    let mut names = [const { None }; 7];
    names[0] = Some("중요".to_owned());
    all.name_labels(names);
    assert_eq!(wear(&mut state, all), []);
    let menu_now = state.worn_menu();
    assert!(!menu_now.any);
    assert_eq!(
        menu_now.lines,
        [(RED, "중요 (2)"), (TRIP, "여행 (2)")].map(|(id, title)| WornLine {
            id: id.to_owned(),
            title: title.to_owned(),
            chosen: false,
        }),
        "what the rows have, and nothing of elsewhere"
    );

    // The list scrolls to its cursor, and the box takes the keys again, whose Esc clears it all.
    let effects = state.filter_by_worn(RED).expect("an item of it");
    let to_cursor = Effect::ScrollTo { side: LEFT, row: 0 };
    assert_eq!(effects, [to_cursor.clone(), Effect::FocusFilter]);
    assert_eq!(rows(&state, LEFT), ["1", "2"]);
    assert_eq!(
        state.worn_chips(),
        [WornChip {
            text: "라벨 중요".into(),
            says: "라벨 중요로 거르는 중".into(),
            drops: "라벨 중요 거르기 끄기".into(),
        }]
    );
    // One more brings more rows, and the text takes some of them.
    state.filter_by_worn(TRIP);
    assert_eq!(rows(&state, LEFT), ["1", "2", "3"]);
    assert_eq!(chips(&state), ["라벨 중요", "태그 여행"]);
    assert_eq!(
        menu(&state),
        [line("중요 (2)", true), line("여행 (2)", true)]
    );
    state.filter_edited("3");
    assert_eq!(rows(&state, LEFT), ["3"]);
    assert!(state.drop_worn_chip(1).iter().eq([&to_cursor]));
    assert_eq!(rows(&state, LEFT), [""; 0]);
    assert_eq!(chips(&state), ["라벨 중요"]);
    assert_eq!(state.drop_worn_chip(1), [], "there is none");

    // Esc clears the text and the chips.
    assert_eq!(state.filter_cleared(), [to_cursor]);
    assert_eq!(rows(&state, LEFT), ["1", "2", "3", "4"]);
    assert!(state.worn_chips().is_empty() && state.filter_text().is_empty());

    // Whatever has one.
    state.filter_by_worn("filter-worn-any");
    assert!(state.worn_menu().any);
    assert_eq!(rows(&state, LEFT), ["1", "2", "3"]);
    assert_eq!(chips(&state), ["라벨·태그 있음"]);
    state.filter_by_worn("filter-worn-any");
    assert_eq!(rows(&state, LEFT), ["1", "2", "3", "4"]);

    // What was not in the menu, or is no longer, chooses nothing.
    assert_eq!(state.filter_by_worn("filter-worn:label:blue"), Some(vec![]));
    assert_eq!(state.filter_by_worn("filter-regex"), None);
    assert_eq!(state.worn_chips(), []);
}

/// The item of the menu is looked for again when it is chosen.
#[test]
fn a_label_that_only_a_hidden_row_has_chooses_nothing() {
    let mut hidden = ["3", "4"].map(file);
    for row in &mut hidden {
        row.attributes |= Attributes::HIDDEN;
    }
    let rows_of_a = ["1", "2"].map(file).into_iter().chain(hidden);
    let mut state = ready(rows_of_a.collect(), vec![]);
    let mut all = Stickers::default();
    all.change(&items("a", &["3"]), &give(Label::Red));
    all.change(&items("a", &["1", "4"]), &give(Label::Blue));
    wear(&mut state, all);
    assert_eq!(menu(&state), [line("파랑 (1)", false)]);
    assert_eq!(state.filter_by_worn(RED), Some(vec![]));
    assert_eq!(state.worn_chips(), []);
    assert!(state.filter_by_worn("filter-worn:label:blue").is_some());
    assert_eq!(rows(&state, LEFT), ["1"]);
    // Neither is there an item for what no label or tag is called.
    for odd in [
        "filter-worn:label:",
        "filter-worn:label:sky",
        "filter-worn:tag:",
    ] {
        assert_eq!(state.filter_by_worn(odd), Some(vec![]));
        assert_eq!(chips(&state), ["라벨 파랑"]);
    }
}

#[test]
fn each_tab_has_its_own_filter_and_drops_it_with_the_folder() {
    let mut state = wearing(&["1", "2"], &[("a", &["1"], Label::Red)]);
    state.filter_by_worn(RED);
    assert_eq!(chips(&state), ["라벨 빨강"]);
    // The chips and the menu are of the pane that has the keys.
    state.activate(RIGHT);
    assert!(state.worn_chips().is_empty() && menu(&state).is_empty());
    state.activate(LEFT);
    assert_eq!(chips(&state), ["라벨 빨강"]);
    let effects = state.go_to(folder("c"));
    assert_eq!(the_load(&effects).path, folder("c"));
    assert_eq!(state.worn_chips(), []);
}

#[test]
fn a_chosen_label_that_no_item_has_any_more_can_be_taken_off() {
    let mut state = wearing(&["1", "2"], &[("a", &["1"], Label::Red)]);
    state.filter_by_worn(RED);
    assert_eq!(rows(&state, LEFT), ["1"]);
    let mut all = Stickers::default();
    all.change(&items("a", &["2"]), &give(Label::Orange));
    wear(&mut state, all);
    assert_eq!(rows(&state, LEFT), [""; 0]);
    assert_eq!(
        menu(&state),
        [line("빨강 (0)", true), line("주황 (1)", false)]
    );
    assert!(state.filter_by_worn(RED).is_some());
    assert_eq!(rows(&state, LEFT), ["1", "2"]);
    assert_eq!(menu(&state), [line("주황 (1)", false)]);
}

#[test]
fn the_cursor_and_the_selection_stay_on_rows_that_show() {
    let names = ["1", "2", "3", "4", "5"];
    let mut state = wearing(&names, &[("a", &["2", "4"], Label::Red)]);
    state.click_row(LEFT, 3, false, false);
    state.click_row(LEFT, 4, true, false);
    assert_eq!(selected(&state, LEFT), [3, 4]);
    let effects = state.filter_by_worn(RED).expect("an item of it");
    // 4 still shows and is selected; the cursor was on 5, and is on a row that shows.
    assert_eq!(rows(&state, LEFT), ["2", "4"]);
    assert_eq!(selected(&state, LEFT), [1]);
    assert_eq!(cursor(&state, LEFT), Some(1));
    assert_eq!(effects[0], Effect::ScrollTo { side: LEFT, row: 1 });
    state.filter_cleared();
    assert_eq!(
        selected(&state, LEFT),
        [3],
        "what was hidden is not chosen again"
    );
}

#[test]
fn a_worker_looks_up_the_labels_of_a_list_of_very_many() {
    let mut state = wearing(&[], &[]);
    let names: Vec<String> = (0..=INLINE_SORT_ROWS).map(|i| format!("{i:05}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut all = Stickers::default();
    all.change(&items("a/c", &names), &give(Label::Red));
    // They are below the folder that is listed: nothing is to be looked up for its own items.
    assert_eq!(wear(&mut state, all.clone()), []);
    let mut effects = state.toggle_flat_view(LEFT);
    let request = the_load(&effects);
    state.settle_views(&mut effects);
    let asked = effects.iter().find_map(|effect| match effect {
        Effect::Dress(request) => Some(request.clone()),
        _ => None,
    });
    let asked = asked.expect("a worker looks them up");
    assert_eq!(asked.generation, request.generation);
    let mut again = Vec::new();
    state.settle_views(&mut again);
    assert_eq!(again, [], "once");
    assert!(state.panes()[LEFT].active_tab().worn().is_empty());
    assert_eq!(state.dressed(asked.clone().run()), []);
    assert!(!state.panes()[LEFT].active_tab().worn().is_empty());

    // Another label while the worker is at it, and a worker that could not do it.
    all.change(&items("a/c", &["00001"]), &give(Label::Blue));
    let effects = wear(&mut state, all);
    assert!(matches!(effects[..], [Effect::Dress(_)]), "{effects:?}");
    assert_eq!(
        state.dressed(asked.clone().run()),
        [],
        "the old one comes too late"
    );
    let Effect::Dress(newer) = &effects[0] else {
        unreachable!("it was just looked at");
    };
    assert_ne!(newer.serial(), asked.serial());
    assert_eq!(state.dress_failed(newer.generation, newer.serial()), []);
    let mut again = Vec::new();
    state.settle_views(&mut again);
    assert_eq!(again, []);
}
