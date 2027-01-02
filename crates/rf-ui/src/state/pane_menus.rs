//! The menus of a pane's parts and of the toolbar's 선택 button, drawn by the app (THEME-07,
//! [`super::menu`]) as the menus of a list are ([`super::list_menus`]):
//!
//! - [`head_menu`], the menu of 자세히's column heads (a right press on a head or between them,
//!   NAV-07, NAV-08): each column after the name the place offers, shown or hidden (the
//!   trash's 원래 위치 and 삭제한 날짜, NAV-16; 내 PC's size, kind and extension alone), then
//!   열 순서 ▸ with each column's moves, and 모든 열 너비 맞추기 with its key. The 보기 menu's
//!   열 ▸ has the same items ([`column_items`]);
//! - [`tab_menu`], the menu of a tab (a right press on it): close it, the others, those to its
//!   right; a copy of it, pin or unpin it, send it to the other pane; reopen the last closed tab;
//! - [`select_menu`], the 선택 menu under its button (NAV-15): select every row of the active
//!   pane, none, the others, the rows whose names match a pattern, or those with the extension
//!   of the cursor's row, then the checkboxes. Each tool chooses among the rows on screen,
//!   whatever the view mode, and each item says its key (KEY-03): the keys do the same from the
//!   panes, so the menu needs no key of its own (KEY-02). 선택 해제 says Esc, which also cancels
//!   a cut when nothing is selected, as File Explorer's does (the item itself only clears the
//!   selection). 체크박스로 선택 is a switch, saved with the settings: the rows of 자세히, 목록
//!   and the icons then start with a checkbox. It has no key: it is turned on and off rarely,
//!   and a key would have to be free in the tables of every system, so the menu is its way;
//! - [`filter_menu`], the menu of the filter box (FIND-01): how its text is taken.
//!
//! Each makes its items from what the window shows as the menu opens, in the window's words
//! (`word`, a key of `ui/tr.slint`) and with the keys the window shows (`key`, a property of the
//! `Shortcuts` global). Each item's [`MenuId`](super::menu::MenuId) says what it does, which the
//! glue (`controller::menus`) carries out with the window's own callbacks, as the menus Slint
//! drew did:
//!
//! - the heads': `column:N` (`column-toggled`), `move-column:FROM:SLOT` (`column-moved`),
//!   `command:fit-columns` (`fit-columns`) and `sums:NAME` (how large the folders are, META-06:
//!   `local`, `everywhere` and `off` for what is counted by itself, `chosen`, `again`, `stop` and
//!   `bars`), each for the pane the menu is of; the keys go to the panes then;
//! - the tab's: the name of the tab's command for the tab the menu is of (`tab-command`):
//!   `close`, `close-others`, `close-right`, `duplicate`, `pin`, `move-other`, `reopen`; the
//!   keys go to the panes then;
//! - the 선택 menu's: the name of the window's command (`command`): `select-all`,
//!   `clear-selection`, `invert-selection`, `select-pattern`, `select-same-extension`,
//!   `toggle-checkboxes`;
//! - the filter box's: `filter-wildcards`, `filter-text`, `filter-regex` (`command`); the keys go
//!   back to the box.

use super::Column;
use super::list_menus::is_gathered_place;
use super::menu::MenuItem;
use super::worn::WornMenu;
use crate::settings::AutoSizes;

/// What the menu of a pane's column heads shows, as the pane has it as the menu opens.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HeadMenuFacts {
    /// What the list shows (`PaneView.place`): 0 a folder, 1 the trash, 2 내 PC, 3 a collection, 4 what
    /// has a label, 5 what has a tag.
    pub place: i32,
    /// Which columns show, by their numbers (`PaneView.shows`).
    pub shows: Vec<bool>,
    /// The heads of the columns after the name, in their order (`PaneView.columns`).
    pub columns: Vec<String>,
    /// 폴더 크기 ▸, where the list may have folders with a size: `None` in the others.
    pub sums: Option<SumFacts>,
}

/// What 폴더 크기 ▸ shows of the folders of a pane's list, and offers for them (META-06).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SumFacts {
    /// Where folders are counted by themselves.
    pub auto: AutoSizes,
    /// The items show how large they are as bars.
    pub bars: bool,
    /// A folder is selected that can be counted.
    pub chosen: bool,
    pub list: SumList,
}

/// Whether the folders of a list are counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SumList {
    /// They cannot be: it is a list of what is below a folder, or in an archive.
    #[default]
    Never,
    /// They can be.
    Idle,
    /// Some are being counted, or wait for it.
    Counting,
}

/// What the menu of a tab offers, as the pane has it as the menu opens.
#[allow(
    clippy::struct_excessive_bools,
    reason = "what the tab and its pane can do, each yes or no"
)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TabMenuFacts {
    /// The pane has other tabs: this one can close and go to the other pane.
    pub closable: bool,
    /// Other tabs than this one can close (pinned ones do not).
    pub can_close_others: bool,
    /// Tabs to this one's right can close.
    pub can_close_right: bool,
    pub pinned: bool,
    /// The pane has a closed tab to open again.
    pub can_reopen: bool,
}

/// The columns of what is in the files of a folder (`(title, number)`): the menus have them in a
/// sub-menu of their own, 파일 정보 ▸, and stay short.
pub const FILE_COLUMNS: [(&str, u8); 6] = [
    ("column-dimensions", 11),
    ("column-taken", 12),
    ("column-length", 13),
    ("column-artist", 14),
    ("column-album", 15),
    ("column-pages", 16),
];

/// Whether the list of the number `place` has files of folders, be it of one or of many.
fn lists_files(place: i32) -> bool {
    place == 0 || is_gathered_place(place)
}

/// The columns after the name that a list of `place` offers (`(title, number)`), shown or hidden
/// by `column:N`, in the order of the heads' menu: the trash's own first, then the size, the
/// dates of a folder, the kind, the extension, and a folder's attributes, path, label and tags; a list of
/// items of many places has a folder's. What is in its files is in a sub-menu ([`FILE_COLUMNS`]).
fn offered_columns(place: i32) -> Vec<(&'static str, usize)> {
    let (folder, trash) = (lists_files(place), place == 1);
    [
        // The trash's (NAV-16): where an item was, and when it was trashed.
        trash.then_some(("column-original", 9)),
        trash.then_some(("column-deleted", 10)),
        Some(("column-size", 1)),
        folder.then_some(("column-modified", 2)),
        folder.then_some(("column-created", 4)),
        folder.then_some(("column-accessed", 7)),
        Some(("column-kind", 3)),
        Some(("column-extension", 5)),
        folder.then_some(("column-attributes", 6)),
        // The folder of each item: one folder's on every row here, many once a view lists the
        // items of many (search, a flat view).
        folder.then_some(("column-path", 8)),
        folder.then_some(("column-label", 17)),
        folder.then_some(("column-tags", 18)),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// The items of the columns of `facts` (the heads' menu, and the 보기 menu's 열 ▸): each column
/// the place offers, checked while it shows, in a folder with 파일 정보 ▸; 열 순서 ▸ with a sub-menu per column to move it
/// left or right (as a head or a border dragged); 모든 열 너비 맞추기. `id` makes each item's id
/// of its action (`column:N`, `move-column:FROM:SLOT`, `command:fit-columns`).
pub fn column_items(
    facts: &HeadMenuFacts,
    word: &dyn Fn(&str) -> String,
    key: &dyn Fn(&str) -> String,
    id: &dyn Fn(&str) -> String,
) -> Vec<MenuItem> {
    let shows = |n: usize| facts.shows.get(n).copied().unwrap_or(false);
    let count = facts.columns.len();
    let order: Vec<MenuItem> = facts
        .columns
        .iter()
        .enumerate()
        .map(|(i, title)| {
            MenuItem::submenu(
                title.clone(),
                vec![
                    MenuItem::item(
                        id(&format!("move-column:{i}:{}", i.saturating_sub(1))),
                        word("view-column-left"),
                    )
                    .enabled_if(i > 0),
                    MenuItem::item(
                        id(&format!("move-column:{i}:{}", i + 2)),
                        word("view-column-right"),
                    )
                    .enabled_if(i + 1 < count),
                ],
            )
        })
        .collect();
    let mut items: Vec<MenuItem> = offered_columns(facts.place)
        .into_iter()
        .map(|(title, n)| {
            MenuItem::item(id(&format!("column:{n}")), word(title)).checked_if(shows(n))
        })
        .collect();
    if lists_files(facts.place) {
        let of_files = FILE_COLUMNS.map(|(title, n)| {
            MenuItem::item(id(&format!("column:{n}")), word(title)).checked_if(shows(n.into()))
        });
        items.push(MenuItem::submenu(word("view-file-facts"), of_files.into()));
    }
    items.extend([
        MenuItem::separator(),
        MenuItem::submenu(word("view-column-order"), order).enabled_if(count > 1),
        MenuItem::item(id("command:fit-columns"), word("view-fit-columns"))
            .with_shortcut(key("fit-columns"))
            .enabled_if(count > 0),
    ]);
    if let Some(sums) = facts.sums.filter(|_| lists_files(facts.place)) {
        items.extend([
            MenuItem::separator(),
            MenuItem::submenu(word("sizes-menu"), sum_items(sums, word, id)),
        ]);
    }
    items
}

/// 폴더 크기 ▸: where they are counted by themselves, what is counted now, and the bars.
fn sum_items(
    facts: SumFacts,
    word: &dyn Fn(&str) -> String,
    id: &dyn Fn(&str) -> String,
) -> Vec<MenuItem> {
    let item = |name: &str, title: &str| MenuItem::item(id(&format!("sums:{name}")), word(title));
    let by_itself =
        |name: &str, title: &str, auto: AutoSizes| item(name, title).checked_if(facts.auto == auto);
    vec![
        by_itself("local", "sizes-local", AutoSizes::Local),
        by_itself("everywhere", "sizes-everywhere", AutoSizes::Everywhere),
        by_itself("off", "sizes-off", AutoSizes::Off),
        MenuItem::separator(),
        item("chosen", "sizes-chosen").enabled_if(facts.chosen),
        item("again", "sizes-again").enabled_if(facts.list != SumList::Never),
        item("stop", "sizes-stop").enabled_if(facts.list == SumList::Counting),
        MenuItem::separator(),
        item("bars", "sizes-bars").checked_if(facts.bars),
    ]
}

/// The menu of a pane's column heads, in the words of `word` and with the keys of `key`.
pub fn head_menu(
    facts: &HeadMenuFacts,
    word: &dyn Fn(&str) -> String,
    key: &dyn Fn(&str) -> String,
) -> Vec<MenuItem> {
    column_items(facts, word, key, &str::to_owned)
}

/// The menu of a tab, in the words of `word` and with the keys of `key`.
pub fn tab_menu(
    facts: TabMenuFacts,
    word: &dyn Fn(&str) -> String,
    key: &dyn Fn(&str) -> String,
) -> Vec<MenuItem> {
    vec![
        MenuItem::item("close", word("common-close"))
            .with_shortcut(key("close-tab"))
            .enabled_if(facts.closable),
        MenuItem::item("close-others", word("tab-close-others")).enabled_if(facts.can_close_others),
        MenuItem::item("close-right", word("tab-close-right")).enabled_if(facts.can_close_right),
        MenuItem::separator(),
        MenuItem::item("duplicate", word("tab-duplicate")),
        MenuItem::item(
            "pin",
            word(if facts.pinned { "tab-unpin" } else { "tab-pin" }),
        ),
        MenuItem::item("move-other", word("tab-move-other")).enabled_if(facts.closable),
        MenuItem::separator(),
        MenuItem::item("reopen", word("tab-reopen"))
            .with_shortcut(key("reopen-tab"))
            .enabled_if(facts.can_reopen),
    ]
}

/// The 선택 menu, `checkboxes` checked while the rows show their checkboxes, in the words of
/// `word` and with the keys of `key`.
pub fn select_menu(
    checkboxes: bool,
    word: &dyn Fn(&str) -> String,
    key: &dyn Fn(&str) -> String,
) -> Vec<MenuItem> {
    // Each command's key is the `Shortcuts` property of its name.
    let command = |id: &str, title: &str| MenuItem::item(id, word(title)).with_shortcut(key(id));
    vec![
        command("select-all", "select-all"),
        command("clear-selection", "select-none"),
        command("invert-selection", "select-invert"),
        MenuItem::separator(),
        command("select-pattern", "select-pattern"),
        command("select-same-extension", "select-same-extension"),
        MenuItem::separator(),
        // From the menu only: a mode of the window, as the thumbnails' switch, with no key of
        // its own.
        MenuItem::item("toggle-checkboxes", word("select-checkboxes")).checked_if(checkboxes),
    ]
}

/// The menu of the filter box, under the button at its end (FIND-01): how its text is taken,
/// `chosen` (0 wildcards, 1 the text as it is, 2 a regular expression) with its mark; then the
/// labels and the tags that the list has (`worn`), with a mark at those the rows are filtered by;
/// then the search window, which starts with the text (FIND-02).
pub fn filter_menu(
    chosen: i32,
    worn: &WornMenu,
    word: &dyn Fn(&str) -> String,
    key: &dyn Fn(&str) -> String,
) -> Vec<MenuItem> {
    let mut items: Vec<MenuItem> = ["filter-wildcards", "filter-text", "filter-regex"]
        .into_iter()
        .zip(0..)
        .map(|(name, number)| MenuItem::item(name, word(name)).checked_if(number == chosen))
        .collect();
    let any = MenuItem::item("filter-worn-any", word("filter-worn-any")).checked_if(worn.any);
    let lines = worn
        .lines
        .iter()
        .map(|line| MenuItem::item(line.id.as_str(), line.title.as_str()).checked_if(line.chosen));
    let mut wears = vec![any];
    if !worn.lines.is_empty() {
        wears.push(MenuItem::separator());
    }
    wears.extend(lines);
    items.extend([
        MenuItem::separator(),
        // Nothing of the list has a label or a tag, and it is not filtered by one.
        MenuItem::submenu(word("filter-worn"), wears)
            .enabled_if(worn.any || !worn.lines.is_empty()),
        MenuItem::separator(),
        MenuItem::item("search", word("command-search")).with_shortcut(key("search")),
    ]);
    items
}

/// The keys of `ui/tr.slint` the menus here name themselves with, for the screen readers: the
/// heads', a tab's, the 선택 menu's and the filter box's.
pub const PANE_MENU_NAMES: [&str; 4] = [
    "head-menu-name",
    "tab-menu-name",
    "select-menu-name",
    "filter-menu-name",
];

/// The keys of `ui/tr.slint` that the menus here show ([`head_menu`], [`tab_menu`],
/// [`select_menu`], [`filter_menu`] and their names, [`PANE_MENU_NAMES`]), each once, in the order they are first
/// asked for, with every fact on and off (for the tests of the words: each is a word some screen
/// shows, and the menus' words are in title case in English).
pub fn pane_menus_words() -> Vec<String> {
    let asked = std::cell::RefCell::new(Vec::<String>::new());
    let word = |key: &str| {
        let mut asked = asked.borrow_mut();
        if !asked.iter().any(|seen| seen == key) {
            asked.push(key.to_owned());
        }
        key.to_owned()
    };
    let key = |name: &str| name.to_owned();
    for place in 0..=5 {
        let facts = HeadMenuFacts {
            place,
            shows: vec![true; Column::COUNT],
            columns: vec!["a".to_owned(), "b".to_owned()],
            sums: Some(SumFacts::default()),
        };
        let _ = head_menu(&facts, &word, &key);
    }
    for pinned in [false, true] {
        let facts = TabMenuFacts {
            pinned,
            ..TabMenuFacts::default()
        };
        let _ = tab_menu(facts, &word, &key);
    }
    let _ = select_menu(true, &word, &key);
    let _ = filter_menu(0, &WornMenu::default(), &word, &key);
    for name in PANE_MENU_NAMES {
        let _ = word(name);
    }
    asked.into_inner()
}
