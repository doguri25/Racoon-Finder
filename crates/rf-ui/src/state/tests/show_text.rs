//! What opens the text viewer and the PDF viewer, and which of the viewers a file gets.

use super::*;
use crate::keys::QuickLookKey;

/// A window whose left pane shows a folder, a picture, a text file, a source file, a program and a
/// PDF file.
fn window() -> AppState {
    let entries = ["1.png", "2.txt", "3.rs", "4.exe", "5.PDF"].map(file);
    let mut left = vec![dir("docs")];
    left.extend(entries);
    ready(left, vec![])
}

/// The name of the file that `effects` show as text, or in the PDF viewer.
fn shown(effects: &[Effect]) -> Option<String> {
    effects.iter().find_map(|effect| match effect {
        Effect::ShowText(path) | Effect::ShowPdf(path) => {
            let name = path.file_name().expect("a name");
            Some(name.to_str().expect("text").to_owned())
        }
        _ => None,
    })
}

fn is_pdf(effects: &[Effect]) -> bool {
    matches!(effects, [Effect::ShowPdf(_)])
}

fn command(state: &mut AppState) -> Vec<Effect> {
    state
        .key(Command::View, NONE, Paging::rows(10), Instant::now())
        .expect("the panes' key")
}

#[test]
fn the_key_opens_the_viewer_that_suits_the_file() {
    let mut state = window();
    // The key asks for the text of any file: it may be one, whatever its name says.
    for (row, name) in [(2, "2.txt"), (3, "3.rs"), (4, "4.exe"), (5, "5.PDF")] {
        state.click_row(LEFT, row, false, false);
        let effects = command(&mut state);
        assert_eq!(shown(&effects).as_deref(), Some(name));
        assert_eq!(is_pdf(&effects), row == 5);
    }
    for row in [0, 1] {
        state.click_row(LEFT, row, false, false);
        let effects = command(&mut state);
        assert!(
            matches!(effects[..], [Effect::ShowPhotos(_)]),
            "row {row}: {effects:?}"
        );
    }
    // Of several files, the one under the cursor.
    state.click_row(LEFT, 2, false, false);
    state.click_row(LEFT, 3, true, false);
    assert_eq!(shown(&command(&mut state)).as_deref(), Some("3.rs"));
}

#[test]
fn quick_look_gives_way_to_the_viewer_of_the_file() {
    for (row, name) in [(2, Some("2.txt")), (4, None), (5, Some("5.PDF"))] {
        let mut state = window();
        state.click_row(LEFT, row, false, false);
        state.key(Command::QuickLook, NONE, Paging::rows(10), Instant::now());
        assert!(state.quick_look_open());
        let effects = state.quick_look_key(QuickLookKey::View);
        assert_eq!(shown(&effects).as_deref(), name);
        assert_eq!(is_pdf(&effects), row == 5);
        // A program has nothing to read: it stays in quick look.
        assert_eq!(state.quick_look_open(), name.is_none());
    }
}

#[test]
fn the_menu_names_the_viewer() {
    let mut state = window();
    // For a picture the photo viewer, for a text and for a PDF file theirs; none for the others.
    for (row, expected) in [
        (0, (false, false, false)),
        (1, (true, false, false)),
        (2, (false, true, false)),
        (3, (false, true, false)),
        (4, (false, false, false)),
        (5, (false, false, true)),
    ] {
        state.row_menu(LEFT, row);
        let facts = state.item_menu();
        assert_eq!((facts.photos, facts.text, facts.pdf), expected, "row {row}");
    }
    // Several items have no one text, and no one PDF file.
    state.click_row(LEFT, 2, false, false);
    state.click_row(LEFT, 3, true, false);
    state.row_menu(LEFT, 3);
    assert!(!state.item_menu().text);
    state.click_row(LEFT, 5, true, false);
    state.row_menu(LEFT, 5);
    assert!(!state.item_menu().pdf);
}
