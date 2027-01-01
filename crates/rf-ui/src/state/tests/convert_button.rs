//! The toolbar's 파일 바꾸기: files dropped on it, from a pane, another window or another app, and those
//! chosen as it is pressed, are asked about by the menu under it and made into what it says.

use rf_jobs::{ConvertSpec, JobSpec};
use rf_platform::dnd::{DragMods, DropEffect, DroppedItems, Effects};
use rf_vfs::convert::{PictureFormat, What};

use super::between_windows::{take_off, two_windows};
use super::deep::{choose, notices};
use super::drag::{RIGHT_LIST, in_a, in_b, the_submit};
use super::outside::{both, in_c, items, plain};
use super::*;
use crate::dialogs::Modal;

const MENU: [Effect; 1] = [Effect::ShowMenu(MenuShown::Convert)];

/// A window whose left pane at `a` holds the folder `그림` and files, and whose right one at `b` holds a
/// photo.
fn window() -> AppState {
    let names = ["가.png", "나.jpg", "노래.mp3", "메모.txt", "문서.pdf"];
    let mut entries = vec![dir("그림")];
    entries.extend(names.map(file));
    ready(entries, vec![file("다.webp")])
}

/// The row of `name` in the left pane.
fn row(state: &AppState, name: &str) -> usize {
    let at = rows(state, LEFT).iter().position(|row| *row == name);
    at.expect("a row")
}

/// `names` of the left pane are dragged.
fn drag(state: &mut AppState, names: &[&str]) -> u64 {
    choose(state, names);
    let first = row(state, names[0]);
    state.press_row(LEFT, first, false, false);
    state.drag_id()
}

/// The one job of `effects`, which makes files, and the pane that asked for it.
fn the_job(effects: &[Effect]) -> (ConvertSpec, Option<usize>) {
    match the_submit(effects) {
        (JobSpec::Convert(spec), origin) => (spec, origin),
        other => panic!("files to convert, got {other:?}"),
    }
}

fn png() -> What {
    What::Pictures {
        format: PictureFormat::Png,
        long_side: None,
    }
}

#[test]
fn rows_dropped_on_the_button_are_asked_about_and_then_made_into_others() {
    let mut state = window();
    let id = drag(&mut state, &["가.png", "나.jpg"]);
    // Whatever the keys: nothing is copied, moved or linked.
    for mods in [
        plain(),
        DragMods {
            ctrl: true,
            shift: true,
            ..plain()
        },
    ] {
        state.modifiers_changed(mods);
        assert_eq!(state.drop_hover(id, DropSpot::Convert), Hover::Converts);
    }
    assert_eq!(state.drop_items(id, DropSpot::Convert), MENU);
    let offer = state.convert_menu_offer(false).expect("ways");
    assert!(offer.ways.contains(&png()) && offer.ways.contains(&What::Pdf));
    // What was chosen since is not what the menu is about.
    choose(&mut state, &["문서.pdf"]);
    let (spec, origin) = the_job(&state.convert_menu_chosen("convert:png", false));
    assert_eq!(spec.sources, [in_a("가.png"), in_a("나.jpg")]);
    assert_eq!(
        (spec.what, spec.together, origin),
        (png(), false, Some(LEFT))
    );
    // One answer each, and one drop.
    assert_eq!(state.convert_menu_chosen("convert:png", false), []);
    assert_eq!(state.convert_menu_offer(false), None);
    assert_eq!(state.drop_items(id, DropSpot::Convert), []);
}

#[test]
fn a_menu_closed_with_no_choice_leaves_the_files_as_they_are() {
    let mut state = window();
    let id = drag(&mut state, &["가.png"]);
    assert_eq!(state.drop_items(id, DropSpot::Convert), MENU);
    state.convert_menu_closed();
    assert_eq!(state.convert_menu_chosen("convert:png", false), []);
    // So does a name that is none of the menu's.
    let id = drag(&mut state, &["가.png"]);
    assert_eq!(state.drop_items(id, DropSpot::Convert), MENU);
    let effects = state.convert_menu_chosen("convert:unlock", false);
    assert_eq!(notices(&effects), ["바꿀 수 있는 파일을 선택해 주세요"]);
}

#[test]
fn a_way_that_needs_more_opens_its_window_for_the_files_dropped() {
    let mut state = window();
    let id = drag(&mut state, &["문서.pdf"]);
    assert_eq!(state.drop_items(id, DropSpot::Convert), MENU);
    choose(&mut state, &["가.png"]);
    assert_eq!(state.convert_menu_chosen("convert:lock", false), []);
    let Some(Modal::Convert(draft)) = state.modal() else {
        panic!("the window for a password, got {:?}", state.modal());
    };
    assert_eq!(
        (&draft.sources[..], draft.origin),
        (&[in_a("문서.pdf")][..], Some(LEFT))
    );
    // Nothing is taken while it shows.
    let hover = state.outside_hover(
        Some(DropSpot::Convert),
        &items(&[in_c("라.png")]),
        plain(),
        both(),
    );
    assert_eq!(hover, Hover::Nothing);
    assert_eq!(state.convert_pressed(), []);
}

#[test]
fn what_can_not_become_anything_is_refused_and_told_why() {
    let mut state = window();
    for (names, why) in [
        (&["가.png", "그림"][..], NoConvert::NotFiles),
        (&["메모.txt"], NoConvert::Kind),
        (&["가.png", "메모.txt"], NoConvert::Kind),
        (&["가.png", "노래.mp3"], NoConvert::Mixed),
    ] {
        let id = drag(&mut state, names);
        let hover = state.drop_hover(id, DropSpot::Convert);
        assert_eq!(hover, Hover::NoConvert(why), "{names:?}");
        assert_eq!(hover.effect(both()), None);
        let told = [words::not_converted(why)];
        assert_eq!(notices(&state.drop_items(id, DropSpot::Convert)), told);
        // The same files chosen, and the button pressed.
        choose(&mut state, names);
        assert_eq!(notices(&state.convert_pressed()), told);
        assert_eq!(state.convert_menu_offer(false), None);
    }
    // A song may have no program that converts it: its menu says so.
    let id = drag(&mut state, &["노래.mp3"]);
    assert_eq!(state.drop_items(id, DropSpot::Convert), MENU);
    assert!(
        state
            .convert_menu_offer(false)
            .is_some_and(|offer| offer.ways.is_empty())
    );
    assert!(
        state
            .convert_menu_offer(true)
            .is_some_and(|offer| !offer.ways.is_empty())
    );
}

#[test]
fn the_button_asks_about_the_files_chosen_in_the_active_pane() {
    let mut state = window();
    let how = "바꿀 파일을 선택하고 누르거나, 파일을 ‘파일 바꾸기’ 버튼에 끌어 놓으세요";
    choose(&mut state, &[]);
    assert_eq!(notices(&state.convert_pressed()), [how]);
    choose(&mut state, &["나.jpg"]);
    assert_eq!(state.convert_pressed(), MENU);
    let (spec, origin) = the_job(&state.convert_menu_chosen("convert:png", false));
    assert_eq!((spec.sources, origin), (vec![in_a("나.jpg")], Some(LEFT)));
    state.press_row(RIGHT, 0, false, false);
    assert_eq!(state.convert_pressed(), MENU);
    let (spec, origin) = the_job(&state.convert_menu_chosen("convert:png", false));
    assert_eq!((spec.sources, origin), (vec![in_b("다.webp")], Some(RIGHT)));
}

/// The other app is told that nothing was done with its files, or it might delete them.
#[test]
fn files_of_another_app_are_taken_and_stay_where_they_are() {
    let mut state = window();
    let spot = Some(DropSpot::Convert);
    let dragged = items(&[in_c("라.png"), in_c("마.jpg")]);
    for (allowed, shown) in [
        (both(), Some(DropEffect::Copy)),
        (Effects::LINK | Effects::MOVE, Some(DropEffect::Link)),
        (Effects::MOVE, Some(DropEffect::Move)),
    ] {
        assert_eq!(state.outside_over(spot, &dragged, plain(), allowed), shown);
    }
    // With the right button too, which asks the same.
    for right in [false, true] {
        assert_eq!(
            state.outside_drop(spot, dragged.clone(), plain(), both(), right),
            (None, MENU.to_vec())
        );
        let (spec, _) = the_job(&state.convert_menu_chosen("convert:png", false));
        assert_eq!(spec.sources, [in_c("라.png"), in_c("마.jpg")]);
    }
    // What the system left out is told of, as elsewhere.
    let some = DroppedItems {
        skipped: 2,
        ..items(&[in_c("라.png")])
    };
    let (done, effects) = state.outside_drop(spot, some, plain(), both(), false);
    assert_eq!((done, &effects[..1]), (None, &MENU[..]));
    assert_eq!(notices(&effects).len(), 1);
    state.convert_menu_closed();

    let text = items(&[in_c("메모.txt")]);
    assert_eq!(
        state.outside_hover(spot, &text, plain(), both()),
        Hover::NoConvert(NoConvert::Kind)
    );
    let (done, effects) = state.outside_drop(spot, text, plain(), both(), false);
    assert_eq!(done, None);
    assert_eq!(notices(&effects), [words::not_converted(NoConvert::Kind)]);
    let none = DroppedItems {
        skipped: 1,
        ..DroppedItems::default()
    };
    assert_eq!(
        state.outside_hover(spot, &none, plain(), both()),
        Hover::NoPaths
    );
}

#[test]
fn rows_of_another_window_are_taken() {
    let (a_id, _) = two_windows();
    let (mut a, mut b) = (window(), window());
    let photo = row(&a, "가.png");
    let (flight, carried) = take_off(&mut a, a_id, photo);
    b.activate(RIGHT);
    b.drag_in_flight(Some(&flight));
    let spot = Some(DropSpot::Convert);
    assert_eq!(
        b.outside_hover(spot, &carried, plain(), both()),
        Hover::Converts
    );
    let (done, effects) = b.outside_drop(spot, carried, plain(), both(), false);
    assert_eq!((done, effects), (None, MENU.to_vec()));
    let (spec, origin) = the_job(&b.convert_menu_chosen("convert:webp", false));
    assert_eq!((spec.sources, origin), (vec![in_a("가.png")], Some(RIGHT)));
}

/// The button is no folder: a rest on it opens nothing, and the drag goes on to a pane as before.
#[test]
fn a_drag_that_was_over_the_button_goes_on() {
    let mut state = window();
    let id = drag(&mut state, &["가.png"]);
    assert_eq!(state.drop_hover(id, DropSpot::Convert), Hover::Converts);
    assert_eq!(state.drag_rests(DropSpot::Convert), []);
    assert!(matches!(state.drop_hover(id, RIGHT_LIST), Hover::Takes(_)));
    let (spec, _) = the_submit(&state.drop_items(id, RIGHT_LIST));
    assert!(matches!(spec, JobSpec::Transfer(_)), "{spec:?}");
}
