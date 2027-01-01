//! The menus of the sidebar's tree, drawn by the app (THEME-07,
//! [`crate::state::sidebar_menus`]): their items, their order, what each does, when each can be
//! chosen, and their keys, as the menus Slint drew had them.

use crate::i18n::{Lang, Localizer};
use crate::state::menu::{MenuItem, depth_of};
use crate::state::sidebar_menus::{
    FavoriteMenuFacts, SIDEBAR_MENU_NAMES, collection_menu, favorite_menu, favorites_blank_menu,
    row_add_menu, sidebar_menus_words, trash_menu,
};

/// Each command's own name in angle brackets, for its key.
fn key(name: &str) -> String {
    format!("<{name}>")
}

fn ko(key: &str) -> String {
    Localizer::new(Lang::Ko).text(key, &[])
}

fn titles(items: &[MenuItem]) -> Vec<&str> {
    items
        .iter()
        .map(|item| {
            if item.is_separator() {
                "-"
            } else {
                item.title.as_str()
            }
        })
        .collect()
}

fn ids(items: &[MenuItem]) -> Vec<&str> {
    items
        .iter()
        .filter(|item| !item.is_separator())
        .map(|item| item.id.as_str())
        .collect()
}

fn enabled(items: &[MenuItem]) -> Vec<bool> {
    items
        .iter()
        .filter(|item| !item.is_separator())
        .map(|item| item.enabled)
        .collect()
}

#[test]
fn a_favorite_s_menu_has_its_items_in_their_order_with_their_keys() {
    let items = favorite_menu(
        FavoriteMenuFacts {
            can_up: true,
            can_down: true,
        },
        &ko,
        &key,
    );
    assert_eq!(
        titles(&items),
        [
            "열기",
            "반대 패널에 열기",
            "-",
            "이름 바꾸기",
            "즐겨찾기에서 제거",
            "-",
            "위로",
            "아래로",
        ]
    );
    assert_eq!(
        ids(&items),
        ["open", "open-other", "rename", "remove", "up", "down"]
    );
    let shortcuts: Vec<&str> = items
        .iter()
        .filter(|item| !item.is_separator())
        .map(|item| item.shortcut.as_str())
        .collect();
    assert_eq!(shortcuts, ["<open>", "", "<rename>", "<trash>", "", ""]);
    assert!(enabled(&items).iter().all(|on| *on));
    assert!(items.iter().all(|item| item.checked.is_none()));
    assert_eq!(depth_of(&items), 0);
}

#[test]
fn a_collection_s_menu_opens_renames_and_removes_it() {
    let items = collection_menu(&ko, &key);
    assert_eq!(
        titles(&items),
        [
            "열기",
            "반대 패널에 열기",
            "-",
            "이름 바꾸기",
            "모음 지우기…"
        ]
    );
    assert_eq!(ids(&items), ["open", "open-other", "rename", "remove"]);
    let shortcuts: Vec<&str> = items.iter().map(|item| item.shortcut.as_str()).collect();
    assert_eq!(shortcuts, ["<open>", "", "", "<rename>", "<trash>"]);
    assert!(enabled(&items).iter().all(|on| *on));
}

/// The trash's row opens it and empties it: it is no folder that joins the favorites.
#[test]
fn the_trash_s_menu_opens_and_empties_it() {
    let items = trash_menu(&ko, &key);
    assert_eq!(
        titles(&items),
        ["열기", "반대 패널에 열기", "-", "휴지통 비우기…"]
    );
    assert_eq!(ids(&items), ["open", "open-other", "empty-trash"]);
    let shortcuts: Vec<&str> = items.iter().map(|item| item.shortcut.as_str()).collect();
    assert_eq!(shortcuts, ["<open>", "", "", "<empty-trash>"]);
    assert!(enabled(&items).iter().all(|on| *on));
}

/// A drive that the user takes away has 꺼내기 below what every folder row has (MACX-04).
#[test]
fn a_drive_that_is_taken_away_can_be_ejected() {
    assert_eq!(ids(&row_add_menu(false, false, &ko)), ["add-this"]);
    let items = row_add_menu(true, true, &ko);
    assert_eq!(ids(&items), ["add-this", "usage", "eject"]);
    assert_eq!(titles(&items)[3..], ["-", "꺼내기"]);
}

/// What takes the room of a drive is asked of the drive.
#[test]
fn a_drive_shows_what_takes_its_room() {
    let items = row_add_menu(true, false, &ko);
    assert_eq!(ids(&items), ["add-this", "usage"]);
    assert_eq!(titles(&items)[1..], ["-", "디스크 사용량 보기"]);
}

/// The sidebar's menus take the words of the window's language (I18N-01): in English, as the
/// English window says them.
#[test]
fn the_sidebar_s_menus_speak_the_english_window_s_words() {
    let en = |key: &str| Localizer::new(Lang::En).text(key, &[]);
    let favorite = favorite_menu(
        FavoriteMenuFacts {
            can_up: true,
            can_down: true,
        },
        &en,
        &key,
    );
    assert_eq!(
        titles(&favorite),
        [
            "Open",
            "Open in Other Pane",
            "-",
            "Rename",
            "Remove from Favorites",
            "-",
            "Move Up",
            "Move Down",
        ]
    );
    assert_eq!(
        titles(&favorites_blank_menu(&en)),
        ["Add Current Folder to Favorites", "New Collection…"]
    );
    assert_eq!(
        titles(&row_add_menu(false, false, &en)),
        ["Add This Folder to Favorites"]
    );
    let bin = if cfg!(windows) {
        "Empty Recycle Bin…"
    } else {
        "Empty Trash…"
    };
    assert_eq!(
        titles(&trash_menu(&en, &key)),
        ["Open", "Open in Other Pane", "-", bin]
    );
}

#[test]
fn the_first_and_the_last_favorite_do_not_move_past_the_ends() {
    let each = |can_up, can_down| {
        enabled(&favorite_menu(
            FavoriteMenuFacts { can_up, can_down },
            &ko,
            &key,
        ))
    };
    assert_eq!(each(false, true), [true, true, true, true, false, true]);
    assert_eq!(each(true, false), [true, true, true, true, true, false]);
    assert_eq!(each(false, false), [true, true, true, true, false, false]);
}

#[test]
fn the_empty_part_and_a_folder_row_add_a_favorite() {
    let blank = favorites_blank_menu(&ko);
    assert_eq!(titles(&blank), ["현재 폴더를 즐겨찾기에 추가", "새 모음…"]);
    assert_eq!(ids(&blank), ["add-current", "new-collection"]);
    let row = row_add_menu(false, false, &ko);
    assert_eq!(titles(&row), ["이 폴더를 즐겨찾기에 추가"]);
    assert_eq!(ids(&row), ["add-this"]);
    for items in [&blank, &row] {
        assert!(items[0].enabled);
        assert_eq!(items[0].shortcut, "");
        assert!(items[0].checked.is_none());
    }
}

/// Every word the menus here ask for is one the window has.
#[test]
fn the_sidebar_menus_take_the_window_s_words() {
    let words = sidebar_menus_words();
    let window: Vec<&str> = crate::ui_bridge::tr_keys().collect();
    for word in &words {
        assert!(window.contains(&word.as_str()), "{word}");
    }
    for key in [
        "command-open",
        "sidebar-open-other",
        "command-rename",
        "sidebar-remove-favorite",
        "sidebar-move-up",
        "sidebar-move-down",
        "sidebar-add-current",
        "sidebar-add-this",
        "command-empty-trash",
    ]
    .into_iter()
    .chain(SIDEBAR_MENU_NAMES)
    {
        assert!(words.iter().any(|word| word == key), "{key}");
    }
}
