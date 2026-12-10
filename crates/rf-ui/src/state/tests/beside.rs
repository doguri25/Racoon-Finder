//! What a window's state gives and takes beside other windows (LAY-07): what another window
//! changed of the settings they share, which leaves this window's sidebar as it is.

use super::nav::{drive, temp, the_tree_load};
use super::*;
use crate::keys::TreeKey;
use crate::settings::Settings;

/// The labels of the rows of the sidebar's tree.
fn tree_labels(state: &AppState) -> Vec<String> {
    state
        .tree()
        .rows()
        .into_iter()
        .map(|row| row.label)
        .collect()
}

/// A window whose panes show a and b of the place 임시, whose recent folders are a, b and
/// `gone` (found missing), and whose tree is open at a and at b.
fn window_with_a_sidebar() -> AppState {
    let mut state = ready(vec![], vec![]);
    let mut effects = state.set_recent_folders(vec![folder("gone")]);
    state.note_visits();
    effects.extend(state.set_places(&[drive("임시", &temp())]));
    effects.extend(state.follow_active());
    let request = the_tree_load(&effects);
    let _ = state.loaded(LoadEvent::Listed {
        generation: request.generation,
        entries: vec![dir("a"), dir("b"), dir("c")],
    });
    let _ = state.folders_checked(&[(folder("gone"), false)]);
    // b opens in the tree too, and the keyboard's cursor is on it.
    let effects = state.toggle_tree_row(LEFT, 2);
    let request = the_tree_load(&effects);
    let _ = state.loaded(LoadEvent::Listed {
        generation: request.generation,
        entries: vec![dir("b1")],
    });
    let _ = state.tree_has_keys(LEFT);
    let _ = state.tree_key(TreeKey::Down);
    assert_eq!(tree_labels(&state), ["임시", "a", "b", "b1", "c"]);
    assert_eq!(state.tree_cursor_row(), Some(2));
    assert!(state.is_missing(&folder("gone")));
    state
}

#[test]
fn another_window_s_new_recent_folder_leaves_this_one_s_tree_and_marks_as_they_are() {
    let mut b = window_with_a_sidebar();
    // Window A, with the same sidebar, goes to c: c is a recent folder now.
    let mut a = ready(vec![], vec![]);
    let _ = a.set_recent_folders(vec![folder("gone")]);
    a.note_visits();
    let _ = a.go_to(folder("c"));
    a.note_visits();
    let mut settings = Settings::default();
    a.save_sidebar(&mut settings);

    let effects = b.take_shared(&settings);
    assert_eq!(
        b.recent_folders(),
        [folder("c"), folder("a"), folder("b"), folder("gone")]
    );
    // B's tree stays open where it was, its cursor where it was, and the folder found missing
    // stays marked; only the new folder is looked at.
    assert_eq!(tree_labels(&b), ["임시", "a", "b", "b1", "c"]);
    assert_eq!(b.tree_cursor_row(), Some(2));
    assert!(b.is_missing(&folder("gone")));
    assert_eq!(effects, [Effect::CheckFolders(vec![folder("c")])]);
}
