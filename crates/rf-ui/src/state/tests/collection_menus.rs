//! The collections (모음, FIND-07) in the sidebar, in the menus and in the address bar: a new one, a new
//! name, one that is removed, and what the menus put in and take out.

use super::collections::{answer, asks_a_job, at, collecting, kept, notices, saves, showing};
use super::drag::two_panes;
use super::favorites::with_places;
use super::nav::{drive, temp, the_tree_load};
use super::*;
use crate::collections::{Collections, collection_path};
use crate::dialogs::{Modal, NameCheck};
use crate::format::location_text;
use crate::keys::TreeKey;
use crate::state::{CollectionAsk, Typed, read_typed};

/// The collections called `names`, each empty.
fn all(names: &[&str]) -> Arc<Collections> {
    let mut all = Collections::default();
    for name in names {
        all.create(name).expect("a name");
    }
    Arc::new(all)
}

fn place_labels(state: &AppState) -> Vec<&str> {
    let places = state.places().iter();
    places.map(|place| place.label.as_str()).collect()
}

fn tree_labels(state: &AppState) -> Vec<String> {
    let rows = state.tree().rows().into_iter();
    rows.map(|row| row.label).collect()
}

/// The text of the name window that shows, and what it makes of it.
fn name_window(state: &AppState) -> (String, NameCheck) {
    match state.modal() {
        Some(Modal::Name(dialog)) => (dialog.text.clone(), dialog.check()),
        other => panic!("no name window: {other:?}"),
    }
}

/// The keys of the tree go to its row `label`.
fn to_row(state: &mut AppState, label: &str) {
    press(state, &special(Key::F6), NONE).expect("a shortcut");
    let row = tree_labels(state).iter().position(|each| each == label);
    let row = row.unwrap_or_else(|| panic!("no row {label}"));
    while state.tree_cursor_row() > Some(0) {
        state.tree_key(TreeKey::Up);
    }
    for _ in 0..row {
        state.tree_key(TreeKey::Down);
    }
    assert_eq!(state.tree_cursor_row(), Some(row));
}

#[test]
fn the_sidebar_shows_the_collections() {
    let mut state = with_places();
    let before: Vec<String> = place_labels(&state)
        .into_iter()
        .map(str::to_owned)
        .collect();
    assert_eq!(before, ["문서", "사진", "디스크"]);

    // Between the favorites and the drives, in the order they were made; lists, with nothing below.
    let effects = state.set_collections(all(&["여행", "계약서"]), None);
    assert_eq!(loads(&effects).len(), 0);
    let with = ["문서", "사진", "여행", "계약서", "디스크"];
    assert_eq!(place_labels(&state), with);
    assert_eq!(tree_labels(&state), with);
    let rows = state.tree().rows();
    assert!(!rows[2].has_children && !rows[2].has_children_unknown);
    // The places found again (a drive that came) keep them there.
    state.set_places(&[drive("디스크", &temp()), drive("USB", &folder("usb"))]);
    assert_eq!(place_labels(&state), ["여행", "계약서", "디스크", "USB"]);

    // Without a collection nothing is left of them.
    state.set_collections(all(&[]), None);
    assert_eq!(place_labels(&state), ["디스크", "USB"]);
    assert_eq!(tree_labels(&state), ["디스크", "USB"]);

    // The app starts with those of the last run, before the places are found.
    let mut state = two_panes();
    state.start_collections(all(&["여행"]));
    assert_eq!(state.places(), []);
    state.set_places(&[drive("디스크", &temp())]);
    assert_eq!(place_labels(&state), ["여행", "디스크"]);
}

/// A collection that comes or goes closes no folder of the tree, asks for none again, and leaves the
/// cursor of the keys on its row.
#[test]
fn the_tree_stays_open_when_the_collections_change() {
    let mut state = ready(vec![], vec![]);
    let mut effects = state.set_places(&[drive("임시", &temp())]);
    effects.extend(state.follow_active());
    let request = the_tree_load(&effects);
    let _ = state.loaded(LoadEvent::Listed {
        generation: request.generation,
        entries: vec![dir("a"), dir("b"), dir("c")],
    });
    to_row(&mut state, "b");

    let effects = state.set_collections(all(&["여행", "계약서"]), None);
    assert!(loads(&effects).is_empty(), "{effects:?}");
    assert_eq!(
        tree_labels(&state),
        ["여행", "계약서", "임시", "a", "b", "c"]
    );
    assert_eq!(state.tree_cursor_row(), Some(4));
    assert_eq!(state.tree().selected_row(), Some(3));

    // The row of the cursor goes: the keys are on the one that came in its place.
    to_row(&mut state, "계약서");
    state.set_collections(all(&["여행"]), None);
    assert_eq!(tree_labels(&state), ["여행", "임시", "a", "b", "c"]);
    assert_eq!(state.tree_cursor_row(), Some(1));
}

#[test]
fn a_new_collection_takes_the_chosen_items() {
    let mut state = two_panes();
    state.click_row(LEFT, 0, false, false);
    let chosen = state.targets(LEFT);
    assert_eq!(chosen.len(), 1);

    let effects = state.collection_menu(&CollectionAsk::AddToNew);
    assert_eq!(effects, []);
    assert_eq!(
        name_window(&state),
        ("새 모음".to_owned(), NameCheck::Ready)
    );
    let effects = state.name_confirmed("  여행 사진 ");

    assert_eq!(state.modal(), None);
    assert!(saves(&effects) && !asks_a_job(&effects));
    assert_eq!(kept(&state, "여행 사진"), chosen);
    // The pane stays where it is, and a notice says what happened.
    assert_eq!(state.panes()[LEFT].active_tab().location(), &folder("a"));
    assert_eq!(notices(&effects), ["‘여행 사진’ 모음에 1개를 담았습니다"]);

    // The next one starts with a name that is free, in the window too.
    let _ = state.collection_menu(&CollectionAsk::AddToNew);
    let _ = state.name_confirmed("새 모음");
    let _ = state.collection_menu(&CollectionAsk::AddToNew);
    assert_eq!(name_window(&state).0, "새 모음 (2)");
    state.dialog_cancelled();

    // Without an item chosen there is nothing to put in, and no window.
    let mut state = two_panes();
    assert_eq!(state.collection_menu(&CollectionAsk::AddToNew), []);
    assert_eq!(state.modal(), None);
}

/// A drop on the row of a collection puts the items in it, from a pane and from another app, and moves
/// nothing.
#[test]
fn a_drop_on_the_sidebar_s_collection_keeps_the_items() {
    let mut state = two_panes();
    state.set_places(&[drive("디스크", &temp())]);
    state.set_collections(all(&["여행"]), None);
    let row = DropSpot::Tree { tree: 0, row: 0 };
    let dragged = state.panes()[LEFT].active_tab().visible()[1].name.clone();
    state.press_row(LEFT, 1, false, false);
    let id = state.drag_id();
    let takes = Hover::Collects {
        name: "여행".to_owned(),
    };
    assert_eq!(state.drop_hover(id, row), takes);

    let effects = state.drop_items(id, row);

    assert!(!asks_a_job(&effects), "{effects:?}");
    let asked = collecting(&effects);
    assert_eq!(asked.name, "여행");
    let source = folder("a").join(dragged.to_str().expect("text"));
    assert_eq!(asked.paths, [source.expect("a name")]);

    let files = outside::items(&[at("e/9.txt")]);
    let (done, effects) =
        state.outside_drop(Some(row), files, outside::plain(), outside::both(), false);
    assert_eq!(done, None);
    assert_eq!(collecting(&effects).paths, [at("e/9.txt")]);
}

/// A name that no collection can have keeps the window open, which says why until the name changes.
#[test]
fn a_name_that_is_taken_keeps_the_window_open() {
    let mut state = with_places();
    state.set_collections(all(&["여행"]), None);
    // From the menu of the sidebar's empty part, as from the one of 보기.
    assert_eq!(state.favorites_blank_command("new-collection"), []);
    for (name, why) in [
        ("여행".to_owned(), "같은 이름의 모음이 이미 있습니다"),
        ("가".repeat(101), "모음의 이름은 100자까지 쓸 수 있습니다"),
    ] {
        assert_eq!(state.name_confirmed(&name), []);
        assert_eq!(
            name_window(&state),
            (name, NameCheck::Invalid(why.to_owned()))
        );
    }
    assert_eq!(state.name_confirmed("   "), []);
    assert_eq!(name_window(&state).1, NameCheck::Empty);

    // One that is free makes it, and the pane shows it, empty.
    let effects = state.name_confirmed("계약서");
    assert_eq!(state.modal(), None);
    assert_eq!(the_load(&effects).path, collection_path("계약서"));
    assert!(saves(&effects));
}

#[test]
fn the_keys_of_a_collection_s_row_open_rename_and_remove_it() {
    let mut state = with_places();
    state.set_collections(all(&["여행", "계약서"]), None);
    to_row(&mut state, "여행");
    let row = state.tree_cursor_row().expect("a cursor");
    assert_eq!(
        state.tree_key(TreeKey::Menu),
        [Effect::ShowMenu(MenuShown::Collection { row })]
    );

    // F2, and Enter on macOS.
    for key in [TreeKey::Rename, TreeKey::OpenOrRename] {
        assert_eq!(state.tree_key(key), []);
        assert_eq!(
            name_window(&state),
            ("여행".to_owned(), NameCheck::Unchanged)
        );
        state.dialog_cancelled();
        to_row(&mut state, "여행");
    }
    state.tree_key(TreeKey::Rename);
    assert_eq!(state.name_confirmed("계약서"), []);
    assert!(matches!(name_window(&state).1, NameCheck::Invalid(_)));
    let effects = state.name_confirmed("여행 2026");
    assert!(saves(&effects) && !asks_a_job(&effects));
    assert_eq!(
        place_labels(&state),
        ["문서", "사진", "여행 2026", "계약서", "디스크"]
    );

    // Enter shows it in the pane.
    to_row(&mut state, "여행 2026");
    let effects = state.tree_key(TreeKey::Open);
    assert_eq!(the_load(&effects).path, collection_path("여행 2026"));
    answer(&mut state, &effects);
    // The other pane, from the menu.
    let effects = state.collection_row_command(0, row, "open-other");
    assert_eq!(the_load(&effects).path, collection_path("여행 2026"));
    let tab = state.panes()[RIGHT].active_tab();
    assert_eq!(tab.location(), &collection_path("여행 2026"));
    // A row that is none has nothing of it.
    assert_eq!(state.collection_row_command(0, 0, "remove"), []);
    assert_eq!(state.modal(), None);
}

#[test]
fn removing_one_asks_and_leaves_the_originals() {
    let mut state = showing(&["c/1.txt", "d/2/"]);
    state.set_places(&[drive("디스크", &temp())]);
    to_row(&mut state, "모음1");

    assert_eq!(state.tree_key(TreeKey::Remove), []);
    let Some(Modal::Confirm(question)) = state.modal() else {
        panic!("no question");
    };
    assert_eq!(question.title, "모음 지우기");
    assert_eq!(
        question.message,
        "‘모음1’ 모음을 지울까요? 담긴 항목 2개의 원본은 그대로 있습니다"
    );
    assert_eq!(state.collections().iter().len(), 1);
    let effects = state.confirm_accepted();

    assert!(state.collections().is_empty());
    assert!(saves(&effects) && !asks_a_job(&effects));
    assert_eq!(place_labels(&state), ["디스크"]);
    // The pane that showed it goes back to the folder before.
    assert_eq!(the_load(&effects).path, folder("a"));
}

#[test]
fn the_menus_of_a_collection_take_out_what_is_gone_and_trash_the_originals() {
    let mut state = showing(&["c/1.txt", "d/2.txt"]);
    state.click_row(LEFT, 1, false, false);
    let effects = state.collection_menu(&CollectionAsk::TrashOriginals);
    assert_eq!(
        effects,
        [Effect::CheckTrash {
            paths: vec![at("d/2.txt")]
        }]
    );
    assert_eq!(kept(&state, "모음1"), [at("c/1.txt"), at("d/2.txt")]);
    let effects = state.collection_menu(&CollectionAsk::TakeOutMissing);
    assert_eq!(notices(&effects), [words::collection_nothing_gone()]);

    // In a folder neither does anything.
    let mut state = two_panes();
    state.click_row(LEFT, 0, false, false);
    for ask in [CollectionAsk::TrashOriginals, CollectionAsk::TakeOutMissing] {
        assert_eq!(state.collection_menu(&ask), [], "{ask:?}");
    }
}

#[test]
fn a_menu_puts_the_items_in_the_collection_it_names() {
    let mut state = showing(&["c/1.txt"]);
    let mut more = (**state.collections()).clone();
    more.create("여행: 2026").expect("a name");
    state.set_collections(Arc::new(more), None);
    // Not in the one that shows them.
    assert_eq!(state.collections_to_fill(LEFT), ["여행: 2026"]);
    assert_eq!(state.collections_to_fill(RIGHT), ["모음1", "여행: 2026"]);

    state.click_row(LEFT, 0, false, false);
    let ask = CollectionAsk::of("collect:여행: 2026").expect("a command");
    assert_eq!(ask, CollectionAsk::Add("여행: 2026".to_owned()));
    let effects = state.collection_menu(&ask);
    assert!(saves(&effects));
    assert_eq!(kept(&state, "여행: 2026"), [at("c/1.txt")]);

    // One that is gone by then says so.
    let gone = state.collection_menu(&CollectionAsk::Add("없음".to_owned()));
    assert_eq!(notices(&gone), [words::collection_gone()]);

    let ask = CollectionAsk::of("collection:여행: 2026").expect("a command");
    let effects = state.collection_menu(&ask);
    assert_eq!(the_load(&effects).path, collection_path("여행: 2026"));
    let gone = state.collection_menu(&CollectionAsk::Show("없음".to_owned()));
    assert_eq!(notices(&gone), [words::collection_gone()]);
    for name in ["copy", "link-0", "column:3", "tab:close"] {
        assert_eq!(CollectionAsk::of(name), None, "{name}");
    }
}

#[test]
fn the_address_of_a_collection_is_read_back() {
    let typed = |text: &str, os| read_typed(text, os, &|_| None);
    for name in ["여행", "2026/여름", "a: b"] {
        let path = collection_path(name);
        let shown = location_text(&path);
        assert_eq!(typed(&shown, Os::CURRENT), Typed::Folder(path), "{shown}");
    }
    for (text, os) in [
        ("모음\\여행", Os::Windows),
        ("모음/여행", Os::Windows),
        (" 모음 / 여행 ", Os::Other),
        ("모음/여행", Os::MacOs),
    ] {
        let there = Typed::Folder(collection_path("여행"));
        assert_eq!(typed(text, os), there, "{text}");
    }
    // The word alone is no address, and a folder of that name is reached by its path.
    for text in ["모음", "모음/", "/모음/여행"] {
        let there = Typed::Folder(collection_path("여행"));
        assert_ne!(typed(text, Os::Other), there, "{text}");
    }

    // The field opens the one of that name, however it is spelled, and says so when there is none.
    let mut state = showing(&["c/1.txt"]);
    let _ = state.go_to(folder("a"));
    let mut more = (**state.collections()).clone();
    more.create("Trips").expect("a name");
    state.set_collections(Arc::new(more), None);
    let effects = state.enter_path(LEFT, "모음/trips");
    assert_eq!(the_load(&effects).path, collection_path("Trips"));
    let effects = state.enter_path(LEFT, "모음/없음");
    assert_eq!(
        effects,
        [Effect::Notice(words::collection_gone().to_owned())]
    );
    let tab = state.panes()[LEFT].active_tab();
    assert_eq!(tab.location(), &collection_path("Trips"));
}

/// The path field asks no worker for the folders below a collection.
#[test]
fn the_path_field_completes_nothing_below_a_collection() {
    let mut state = showing(&["c/1.txt"]);
    assert_eq!(state.path_edited(LEFT, "모음/모"), []);
    assert!(state.completion(LEFT).is_none());
}
