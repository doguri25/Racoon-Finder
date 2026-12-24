//! 두 폴더 비교… (SYNC-01): which folders the window opens with, the job it asks for, and an item of it
//! in the panes.

use super::*;
use rf_vfs::ShellPlace;

/// What Ctrl+F9 (⌘F9) does in `state`.
fn asked(state: &mut AppState) -> Vec<Effect> {
    let mods = if cfg!(target_os = "macos") {
        Mods { meta: true, ..NONE }
    } else {
        CTRL
    };
    press(state, &special(Key::F9), mods).expect("the key is used")
}

fn notice(text: &str) -> Vec<Effect> {
    vec![Effect::Notice(text.to_owned())]
}

#[test]
fn the_folders_of_the_two_panes_are_compared() {
    let mut state = ready(vec![file("a.txt")], vec![dir("b")]);
    let left = state.tab(LEFT).location().clone();
    let right = state.tab(RIGHT).location().clone();
    let wanted = Effect::Compare(left, right);
    let wanted = vec![wanted];
    assert_eq!(asked(&mut state), wanted);
    // From the right pane too, the left one is left.
    press(&mut state, &special(Key::Tab), NONE);
    assert_eq!(asked(&mut state), wanted);
}

#[test]
fn two_folders_that_are_chosen_are_compared_with_one_another() {
    let mut state = ready(vec![dir("one"), dir("two"), file("z.txt")], vec![]);
    let here = state.tab(LEFT).location().clone();
    let at = |name: &str| here.join(name).unwrap();
    state.click_row(LEFT, 0, false, false);
    state.click_row(LEFT, 1, true, false);
    assert_eq!(asked(&mut state), [Effect::Compare(at("one"), at("two"))]);
    // With a file besides them it is the panes that are meant.
    state.click_row(LEFT, 2, true, false);
    let there = state.tab(RIGHT).location().clone();
    assert_eq!(asked(&mut state), [Effect::Compare(here, there)]);
}

#[test]
fn what_cannot_be_compared_is_said() {
    let mut state = ready(vec![file("a.txt")], vec![]);
    let here = state.tab(LEFT).location().clone();
    press(&mut state, &special(Key::Tab), NONE);
    state.go_to(here);
    assert_eq!(asked(&mut state), notice(words::compare_same_folder()));
    state.go_to(ShellPlace::Trash.path());
    assert_eq!(asked(&mut state), notice(words::compare_only_disks()));
}

#[test]
fn an_item_shows_in_the_pane_of_its_side() {
    let mut state = ready(vec![], vec![]);
    let (one, two) = (folder("one"), folder("two"));
    let places = [&one, &two].map(|folder| Some(folder.join("a.txt").unwrap()));
    let effects = state.show_compared(places);
    let folders: Vec<&VPath> = loads(&effects).iter().map(|load| &load.path).collect();
    assert_eq!(folders, [&one, &two]);
    // What one side alone has leaves the other pane where it is.
    let only = [None, Some(one.join("b.txt").unwrap())];
    assert_eq!(the_load(&state.show_compared(only)).path, one);
    assert_eq!(state.tab(LEFT).location(), &one);
    assert_eq!(state.tab(RIGHT).location(), &one);
}
