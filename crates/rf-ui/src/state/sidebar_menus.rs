//! The menus of the sidebar's folder tree, drawn by the app (THEME-07, [`super::menu`]) as the
//! menus of a list are ([`super::list_menus`]):
//!
//! - [`favorite_menu`], the menu of a favorite (NAV-05; a right press on its row, the menu key on
//!   it, Linux's Shift+F10, macOS's ⌃↩): its folder opens here or in the other pane, it gets
//!   another name, leaves the list, or moves in it, each with the key the tree has for it
//!   (KEY-03);
//! - [`favorites_blank_menu`], the menu of the sidebar's empty part (a right press there, or the
//!   same keys in the tree while its cursor is on no favorite): the folder of the active pane
//!   joins the favorites;
//! - [`collection_menu`], the menu of a collection (FIND-07; a right press on its row, the same keys on
//!   it): it opens here or in the other pane, it gets another name, or it is removed, after a question;
//! - [`worn_menu`], the menu of a label or a tag (a right press on its row, the same keys on it): what has
//!   it opens here or in the other pane, it gets another name, or it is taken off everything, after a
//!   question;
//! - [`trash_menu`], the menu of 휴지통 (NAV-16; a right press on its row, the same keys on it): it
//!   opens here or in the other pane, or it is emptied, after a question, while no pane shows it;
//! - [`row_add_menu`], the menu of a row that is no favorite but a folder (a drive, a folder of
//!   the tree, a recent folder; a right press on it): its folder joins the favorites, a drive shows
//!   what takes its room, and one that the user takes away is ejected (MACX-04).
//!
//! Each makes its items in the window's words (`word`, a key of `ui/tr.slint`) and with the
//! keys the window shows (`key`, a property of the `Shortcuts` global). Each item's
//! [`MenuId`](super::menu::MenuId) is the name of the sidebar's command the glue
//! (`controller::menus`) carries out with the window's own callbacks, as the menus Slint drew
//! did: the favorite's `open`, `open-other`, `rename`, `remove`, `up`, `down`
//! (`favorite-command`); the empty part's `add-current` and `new-collection`
//! (`favorites-blank-command`); the row's
//! `add-this`, `usage` and `eject`, a collection's and a label's `open`, `open-other`, `rename` and `remove`, and the
//! trash's `open`, `open-other` and `empty-trash` (`row-command`).

use super::menu::MenuItem;

/// What the menu of a favorite offers, as the tree shows it as the menu opens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FavoriteMenuFacts {
    /// It is not the first favorite: it moves up.
    pub can_up: bool,
    /// It is not the last favorite: it moves down.
    pub can_down: bool,
}

/// The menu of a favorite, in the words of `word` and with the keys of `key`.
pub fn favorite_menu(
    facts: FavoriteMenuFacts,
    word: &dyn Fn(&str) -> String,
    key: &dyn Fn(&str) -> String,
) -> Vec<MenuItem> {
    vec![
        MenuItem::item("open", word("command-open")).with_shortcut(key("open")),
        MenuItem::item("open-other", word("sidebar-open-other")),
        MenuItem::separator(),
        MenuItem::item("rename", word("command-rename")).with_shortcut(key("rename")),
        MenuItem::item("remove", word("sidebar-remove-favorite")).with_shortcut(key("trash")),
        MenuItem::separator(),
        MenuItem::item("up", word("sidebar-move-up")).enabled_if(facts.can_up),
        MenuItem::item("down", word("sidebar-move-down")).enabled_if(facts.can_down),
    ]
}

/// The menu of a collection, in the words of `word` and with the keys of `key`.
pub fn collection_menu(
    word: &dyn Fn(&str) -> String,
    key: &dyn Fn(&str) -> String,
) -> Vec<MenuItem> {
    vec![
        MenuItem::item("open", word("command-open")).with_shortcut(key("open")),
        MenuItem::item("open-other", word("sidebar-open-other")),
        MenuItem::separator(),
        MenuItem::item("rename", word("command-rename")).with_shortcut(key("rename")),
        MenuItem::item("remove", word("sidebar-remove-collection")).with_shortcut(key("trash")),
    ]
}

/// The menu of a label or a tag, in the words of `word` and with the keys of `key`.
pub fn worn_menu(word: &dyn Fn(&str) -> String, key: &dyn Fn(&str) -> String) -> Vec<MenuItem> {
    vec![
        MenuItem::item("open", word("command-open")).with_shortcut(key("open")),
        MenuItem::item("open-other", word("sidebar-open-other")),
        MenuItem::separator(),
        MenuItem::item("rename", word("command-rename")).with_shortcut(key("rename")),
        MenuItem::item("remove", word("sidebar-take-off")).with_shortcut(key("trash")),
    ]
}

/// The menu of the sidebar's 휴지통, in the words of `word` and with the keys of `key`. 휴지통 비우기…
/// is always on: what the trash holds is read once it is chosen.
pub fn trash_menu(word: &dyn Fn(&str) -> String, key: &dyn Fn(&str) -> String) -> Vec<MenuItem> {
    vec![
        MenuItem::item("open", word("command-open")).with_shortcut(key("open")),
        MenuItem::item("open-other", word("sidebar-open-other")),
        MenuItem::separator(),
        MenuItem::item("empty-trash", word("command-empty-trash"))
            .with_shortcut(key("empty-trash")),
    ]
}

/// The menu of the sidebar's empty part, in the words of `word`.
pub fn favorites_blank_menu(word: &dyn Fn(&str) -> String) -> Vec<MenuItem> {
    vec![
        MenuItem::item("add-current", word("sidebar-add-current")),
        MenuItem::item("new-collection", word("command-new-collection")),
    ]
}

/// The menu of a folder row of the sidebar that is no favorite, in the words of `word`: with
/// 디스크 사용량 보기 for a `drive`, and 꺼내기 for one that the user takes away (`ejects`).
pub fn row_add_menu(drive: bool, ejects: bool, word: &dyn Fn(&str) -> String) -> Vec<MenuItem> {
    let mut items = vec![MenuItem::item("add-this", word("sidebar-add-this"))];
    if drive {
        items.extend([
            MenuItem::separator(),
            MenuItem::item(super::USAGE_COMMAND, word("command-usage")),
        ]);
    }
    if ejects {
        items.extend([
            MenuItem::separator(),
            MenuItem::item(super::EJECT_COMMAND, word("command-eject")),
        ]);
    }
    items
}

/// The keys of `ui/tr.slint` the menus here name themselves with, for the screen readers: a
/// favorite's, the empty part's, a folder row's, a collection's, a label's and the trash's.
pub const SIDEBAR_MENU_NAMES: [&str; 6] = [
    "favorite-menu-name",
    "sidebar-menu-name",
    "sidebar-folder-menu-name",
    "collection-menu-name",
    "worn-menu-name",
    "trash-menu-name",
];

/// The keys of `ui/tr.slint` that the menus here show ([`favorite_menu`],
/// [`collection_menu`], [`worn_menu`], [`favorites_blank_menu`], [`row_add_menu`], [`trash_menu`] and their
/// names, [`SIDEBAR_MENU_NAMES`]), each once, in the order they are first asked for (for the tests
/// of the words: each is a word some screen shows, and the menus' words are in title case in
/// English).
pub fn sidebar_menus_words() -> Vec<String> {
    let asked = std::cell::RefCell::new(Vec::<String>::new());
    let word = |key: &str| {
        let mut asked = asked.borrow_mut();
        if !asked.iter().any(|seen| seen == key) {
            asked.push(key.to_owned());
        }
        key.to_owned()
    };
    let key = |name: &str| name.to_owned();
    let _ = favorite_menu(FavoriteMenuFacts::default(), &word, &key);
    let _ = collection_menu(&word, &key);
    let _ = worn_menu(&word, &key);
    let _ = favorites_blank_menu(&word);
    let _ = row_add_menu(true, true, &word);
    let _ = trash_menu(&word, &key);
    for name in SIDEBAR_MENU_NAMES {
        let _ = word(name);
    }
    asked.into_inner()
}
