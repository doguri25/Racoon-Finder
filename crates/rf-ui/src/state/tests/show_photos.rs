//! What opens the photo viewer, and with which photos.

use super::*;
use crate::keys::QuickLookKey;
use crate::settings::PhotoSettings;
use crate::words;

/// A window whose left pane shows a folder, three pictures and a text file, in this order.
fn window() -> AppState {
    let entries = ["1.png", "2.jpg", "3.txt", "4.HEIC"].map(file);
    let mut left = vec![dir("그림.png")];
    left.extend(entries);
    ready(left, vec![file("메모.txt")])
}

/// The names of the photos the viewer opens with, and the one it is at.
fn viewed(effects: &[Effect]) -> (Vec<String>, usize) {
    let [Effect::ShowPhotos(photos)] = effects else {
        panic!("the viewer opens: {effects:?}")
    };
    let name = |index: usize| {
        let path = photos.get(index).expect("a photo");
        let name = path.file_name().expect("a name");
        name.to_str().expect("text").to_owned()
    };
    ((0..photos.count()).map(name).collect(), photos.at())
}

fn command(state: &mut AppState) -> Vec<Effect> {
    state
        .key(Command::View, NONE, Paging::rows(10), Instant::now())
        .expect("the panes' key")
}

const ALL: [&str; 3] = ["1.png", "2.jpg", "4.HEIC"];

#[test]
fn the_menu_the_key_and_quick_look_open_the_viewer() {
    let mut state = window();
    state.click_row(LEFT, 2, false, false);
    let effects = press(&mut state, &special(Key::F3), SHIFT).expect("the key");
    assert_eq!(viewed(&effects), (ALL.map(str::to_owned).to_vec(), 1));
    // The item menu offers it for a picture alone.
    state.row_menu(LEFT, 2);
    assert!(state.item_menu().photos);
    state.row_menu(LEFT, 3);
    assert!(!state.item_menu().photos);
    // Quick look gives way to it.
    state.click_row(LEFT, 1, false, false);
    state.key(Command::QuickLook, NONE, Paging::rows(10), Instant::now());
    let effects = state.quick_look_key(QuickLookKey::View);
    let opened: Vec<Effect> = effects
        .into_iter()
        .filter(|effect| matches!(effect, Effect::ShowPhotos(_)))
        .collect();
    assert_eq!(viewed(&opened).1, 0);
    assert!(!state.quick_look_open());
}

#[test]
fn the_viewer_goes_through_the_pictures_of_the_pane_in_their_order() {
    let mut state = window();
    // From a folder, the next one.
    for (row, at) in [(0, 0), (1, 0), (2, 1), (4, 2)] {
        state.click_row(LEFT, row, false, false);
        assert_eq!(viewed(&command(&mut state)).1, at, "row {row}");
    }
    // In the order the pane has them.
    state.sort_by(LEFT, SortKey::Name, false);
    let (names, _) = viewed(&command(&mut state));
    assert_eq!(names, ["4.HEIC", "2.jpg", "1.png"]);
    // A folder without pictures says so, unless the row is a file for the other viewer.
    let mut state = ready(vec![dir("a")], vec![]);
    state.click_row(LEFT, 0, false, false);
    let effects = command(&mut state);
    assert_eq!(effects, [Effect::Notice(words::no_photos().to_owned())]);
}

#[test]
fn the_picked_ones_alone_when_several_are_picked() {
    let mut state = window();
    state.click_row(LEFT, 1, false, false);
    state.click_row(LEFT, 3, true, false);
    // One picture and a text file: all the pictures, from that one.
    assert_eq!(
        viewed(&command(&mut state)),
        (ALL.map(str::to_owned).to_vec(), 0)
    );
    state.click_row(LEFT, 4, true, false);
    let picked = vec!["1.png".to_owned(), "4.HEIC".to_owned()];
    assert_eq!(viewed(&command(&mut state)), (picked, 1));
}

#[test]
fn a_double_click_opens_the_viewer_only_when_asked() {
    let mut state = window();
    let opens = |state: &mut AppState, row| {
        state.click_row(LEFT, row, false, false);
        state.open_row(LEFT, row)
    };
    assert!(matches!(opens(&mut state, 2)[..], [Effect::OpenFile(_)]));
    state.set_photo_settings(PhotoSettings {
        on_open: true,
        ..PhotoSettings::default()
    });
    assert_eq!(viewed(&opens(&mut state, 2)).1, 1);
    // Another file opens in its app, and a folder shows whatever its name says.
    assert!(matches!(opens(&mut state, 3)[..], [Effect::OpenFile(_)]));
    assert_eq!(
        the_load(&opens(&mut state, 0)).path,
        folder("a").join("그림.png").expect("a name")
    );
}

#[test]
fn the_one_picked_shows_first_wherever_the_cursor_is() {
    let mut state = window();
    state.click_row(LEFT, 1, false, false);
    // Picked and let go of: the cursor stays there.
    state.click_row(LEFT, 2, true, false);
    state.click_row(LEFT, 2, true, false);
    let (names, at) = viewed(&command(&mut state));
    assert_eq!((names.len(), at), (3, 0));
}
