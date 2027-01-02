//! The glue of the menu the app draws (`ui/menu.slint`, THEME-07): it makes a menu's items as it
//! is about to show (`app-menu-wanted`, whose name says what the menu is of: [`About`]), hands
//! its keys, the pointer's moves and clicks and the wheel to its [`MenuModel`], shows the levels
//! that model has, and carries out what a chosen item asks with the window's own callbacks, once
//! the menu has closed ([`carry_out`]); a menu closed with nothing chosen tells it where that
//! matters ([`closed_unchosen`]: a drop that asked is never made). [`wire`] gives a main window
//! all of it as it is made (`ui_bridge::new_main_window`), so the screens' tests have it too.
//!
//! The menus: the 보기 menu ([`view_menu`]); the menus of a pane's list and of what it does
//! ([`crate::state::list_menus`]): the item menu, the folder's, the drop's, that of 파일 바꾸기, the apps' and the
//! visit history's; the menus of a pane's column heads and of a tab, and the 선택 menu
//! ([`crate::state::pane_menus`]); the menus of the window that gives many items new names
//! ([`crate::state::batch_menus`]); and the menus of the sidebar's tree: a favorite's, a collection's,
//! its empty part's and a folder row's ([`crate::state::sidebar_menus`]). Every menu of the window is
//! one of these: Slint opens none of its own.
//!
//! A menu's words are the window's (`Tr`, `Shortcuts`) as it opens, and again after a switch of
//! language while it shows (`app-menu-reword`, from `Controller::reword`); so are the lines Rust
//! gave the window for it (the apps, the visits, the item menu's facts, the tabs, the columns'
//! heads), read as they are then. What a row of the sidebar offers stays as it was as its menu
//! opened: another row may be in its place.
//!
//! The menu is the window's own: each main window has one (`wire`), which shows one menu at a
//! time, and what it shows lives here, not in the state.
//! Its levels take the window's height again as it changes while the menu shows
//! (`app-menu-room-changed`), and the window learns what its keys are on (`app-menu-keys`),
//! which the menu's keys say to the screen readers.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use super::batch::BatchMenu;
use crate::keys::{self, Mods};
use crate::state::WornMenu;
use crate::state::list_menus::{
    DropMenuFacts, ListMenuFacts, VisitLine, blank_menu, convert_menu, drop_menu, open_with_menu,
    row_menu, visits_menu,
};
use crate::state::menu::{
    MAX_DEPTH, MenuId, MenuItem, MenuMetrics, MenuModel, MenuOutcome, ShownLevel,
};
use crate::state::pane_menus::{
    HeadMenuFacts, SumFacts, TabMenuFacts, filter_menu, head_menu, select_menu, tab_menu,
};
use crate::state::sidebar_menus::{
    FavoriteMenuFacts, collection_menu, favorite_menu, favorites_blank_menu, row_add_menu,
    trash_menu, worn_menu,
};
use crate::state::view_menu::{ViewMenuFacts, view_menu};
use crate::ui_bridge;
use crate::{
    ItemMenu, MainWindow, MenuKeysView, MenuLevelView, MenuRowView, PaneView, Shortcuts, Theme,
    TreeRow,
};
use rf_platform::shell::SYSTEM_FILES;

/// How long the pointer rests on an item before its sub-menu opens (and another one closes).
pub const SETTLE: Duration = Duration::from_millis(400);

/// What a menu is of, as its name (`app-menu-wanted`) says: what makes its items, again after a
/// switch of language, and what its choice acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum About {
    /// `view`: the 보기 menu, of the active pane and the window.
    View,
    /// `row:SIDE`: the menu of the items chosen in pane `side`'s list (0 the left one, 1 the
    /// right one).
    Items { side: i32 },
    /// `blank:SIDE`: the menu of the part of pane `side`'s list without items, its folder's.
    Folder { side: i32 },
    /// `drop:MCL`: the menu of the drop that asks and waits for it, with what the drag allows
    /// (`1` or `0` each: a move, a copy, a link).
    Drop(DropMenuFacts),
    /// `convert`: the menu under the toolbar's 파일 바꾸기, for the files that wait for it.
    Convert,
    /// `open-with`: the apps that can open the file the item menu was of.
    Apps,
    /// `visits:WAY`: the visit history's menu of way `way` (0 behind, 1 ahead, −1 both, from its
    /// key).
    Visits { way: i32 },
    /// `head:SIDE`: the menu of pane `side`'s column heads.
    Heads { side: i32 },
    /// `tab:SIDE:INDEX`: the menu of tab `index` of pane `side`.
    Tab { side: i32, index: i32 },
    /// `select`: the 선택 menu of the toolbar, of the active pane.
    Select,
    /// `filter`: the menu of the filter box.
    Filter,
    /// `favorite:TREE:INDEX`: the menu of favorite `index` in tree `tree`'s sidebar (0 the shared
    /// tree or the left pane's, 1 the right pane's), and what it offers. The rows may move while it
    /// shows, so that the number is that of the row as the menu opened; the controller keeps the row
    /// itself ([`crate::state::SideRow`]).
    Favorite {
        tree: i32,
        index: i32,
        facts: FavoriteMenuFacts,
    },
    /// `favorites:TREE`: the menu of the empty part of tree `tree`'s sidebar.
    FavoritesBlank { tree: i32 },
    /// `add-folder:TREE:ROW`: the menu of row `row` of tree `tree`'s list (its place in the list),
    /// a folder that is no favorite, or a collection, a label, a tag or the trash. Its number is as that
    /// of a favorite.
    AddFolder { tree: i32, row: i32, of: RowIs },
    /// `batch-kinds`, `batch-variables:AT` and `batch-presets`: a menu of the window that gives many
    /// items new names.
    Batch(BatchMenu),
    /// `search-labels`: the labels that the search window can ask for.
    SearchLabels,
}

/// What a row of the sidebar that is no favorite was as its menu opened, which makes the menu's items.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowIs {
    Trash,
    Collection,
    /// A label or a tag.
    Worn,
    /// A folder, or a `drive`, which can be ejected or not.
    Folder {
        drive: bool,
        ejects: bool,
    },
}

impl About {
    /// What the menu named `name` of `window` is of; `None` for no menu of the window's.
    fn of(window: &MainWindow, name: &str) -> Option<About> {
        let (kind, arg) = name.split_once(':').unwrap_or((name, ""));
        let side_of = |arg: &str| match arg {
            "0" => Some(0),
            "1" => Some(1),
            _ => None,
        };
        let side = || side_of(arg);
        // `SIDE:N`, a side and a number of at least 0.
        let side_and = || {
            let (side, n) = arg.split_once(':')?;
            Some((side_of(side)?, n.parse::<i32>().ok().filter(|n| *n >= 0)?))
        };
        match kind {
            "view" => Some(About::View),
            "row" => side().map(|side| About::Items { side }),
            "blank" => side().map(|side| About::Folder { side }),
            "drop" => match arg.as_bytes() {
                &[moves, copies, links, packs] => Some(About::Drop(DropMenuFacts {
                    moves: moves == b'1',
                    copies: copies == b'1',
                    links: links == b'1',
                    packs: packs == b'1',
                })),
                _ => None,
            },
            "convert" => Some(About::Convert),
            "open-with" => Some(About::Apps),
            "visits" => arg.parse().ok().map(|way| About::Visits { way }),
            "head" => side().map(|side| About::Heads { side }),
            "tab" => side_and().map(|(side, index)| About::Tab { side, index }),
            "select" => Some(About::Select),
            "filter" => Some(About::Filter),
            "favorite" => side_and().map(|(tree, index)| About::Favorite {
                tree,
                index,
                facts: favorite_facts(window, tree, index),
            }),
            "favorites" => side().map(|tree| About::FavoritesBlank { tree }),
            "add-folder" => side_and().map(|(tree, row)| About::AddFolder {
                tree,
                row,
                of: row_is(window, tree, row),
            }),
            "batch-kinds" => Some(About::Batch(BatchMenu::Kinds)),
            "batch-variables" => arg
                .parse()
                .ok()
                .map(|at| About::Batch(BatchMenu::Variables { at })),
            "batch-presets" => Some(About::Batch(BatchMenu::Presets)),
            "search-labels" => Some(About::SearchLabels),
            _ => None,
        }
    }
}

/// The menu that shows.
struct Open {
    /// What it is of, which makes its items again.
    about: About,
    /// Its name for the screen readers.
    title: String,
    model: MenuModel,
}

/// A main window's menu: the one that shows, and the models its levels show through.
struct Menus {
    open: RefCell<Option<Open>>,
    levels: Rc<VecModel<MenuLevelView>>,
    rows: Vec<Rc<VecModel<MenuRowView>>>,
    settle: slint::Timer,
}

/// Gives `window` its menus.
pub fn wire(window: &MainWindow) {
    let menus = Rc::new(Menus {
        open: RefCell::new(None),
        levels: Rc::new(VecModel::default()),
        rows: (0..MAX_DEPTH)
            .map(|_| Rc::new(VecModel::default()))
            .collect(),
        settle: slint::Timer::default(),
    });
    window.set_app_menu_levels(ModelRc::from(menus.levels.clone()));
    let weak = window.as_weak();

    let (each, to) = (Rc::clone(&menus), weak.clone());
    window.on_app_menu_wanted(move |name| {
        to.upgrade().is_some_and(|window| each.want(&window, &name))
    });
    let (each, to) = (Rc::clone(&menus), weak.clone());
    window.on_app_menu_key(move |text, ctrl, alt, shift, meta| {
        let Some(window) = to.upgrade() else {
            return;
        };
        // A key the menu does not take (a lone Alt, Tab, Ctrl+…) does nothing while it shows.
        if let Some(key) = keys::menu_key(
            &text,
            Mods {
                ctrl,
                shift,
                alt,
                meta,
            },
        ) {
            each.settle.stop();
            let outcome = each.act(|model| model.key(key));
            each.after(&window, outcome);
        }
    });
    let (each, to) = (Rc::clone(&menus), weak.clone());
    window.on_app_menu_hovered(move |level, row| {
        let (Some(window), Ok(level), Ok(row)) =
            (to.upgrade(), usize::try_from(level), usize::try_from(row))
        else {
            return;
        };
        let outcome = each.act(|model| model.hover(level, row));
        if outcome == MenuOutcome::Moved {
            let (again, to) = (Rc::downgrade(&each), to.clone());
            each.settle
                .start(slint::TimerMode::SingleShot, SETTLE, move || {
                    if let (Some(window), Some(again)) = (to.upgrade(), again.upgrade()) {
                        let outcome = again.act(MenuModel::settle);
                        again.after(&window, outcome);
                    }
                });
        }
        each.after(&window, outcome);
    });
    let (each, to) = (Rc::clone(&menus), weak.clone());
    window.on_app_menu_clicked(move |level, row| {
        let (Some(window), Ok(level), Ok(row)) =
            (to.upgrade(), usize::try_from(level), usize::try_from(row))
        else {
            return;
        };
        each.settle.stop();
        let outcome = each.act(|model| model.click(level, row));
        each.after(&window, outcome);
    });
    let (each, to) = (Rc::clone(&menus), weak.clone());
    window.on_app_menu_wheel(move |level, delta| {
        let (Some(window), Ok(level)) = (to.upgrade(), usize::try_from(level)) else {
            return;
        };
        let outcome = each.act(|model| model.wheel(level, delta));
        each.after(&window, outcome);
    });
    let (each, to) = (Rc::clone(&menus), weak.clone());
    window.on_app_menu_dismissed(move || {
        if let Some(window) = to.upgrade() {
            each.after(&window, MenuOutcome::Dismissed);
        }
    });
    // Closed for whatever reason: a menu that still showed then closed with nothing chosen (the
    // choices and the dismissals above have forgotten theirs already).
    let (each, to) = (Rc::clone(&menus), weak.clone());
    window.on_app_menu_closed(move || {
        let about = each.forget();
        if let (Some(window), Some(about)) = (to.upgrade(), about) {
            closed_unchosen(&window, about);
        }
    });
    let (each, to) = (Rc::clone(&menus), weak.clone());
    window.on_app_menu_reword(move || {
        if let Some(window) = to.upgrade() {
            each.reword(&window);
        }
    });
    // The window's height changed while the menu shows: its levels take the new room, and the
    // keyed items stay in view.
    let (each, to) = (menus, weak);
    window.on_app_menu_room_changed(move || {
        if let Some(window) = to.upgrade() {
            each.show(&window);
        }
    });
}

impl Menus {
    /// The menu `name` is about to show: its items, as the window has them now; `false` for a
    /// menu with no items (a list of no place the window knows) or of nothing the window has,
    /// which does not show, and leaves a menu that shows as it is. One that showed still (a menu
    /// Rust opens in the place of another) closes with nothing chosen.
    fn want(&self, window: &MainWindow, name: &str) -> bool {
        let Some(about) = About::of(window, name) else {
            return false;
        };
        let (title, items) = items_of(window, about);
        if items.is_empty() {
            return false;
        }
        match about {
            About::Favorite { index, .. } => {
                crate::windows::with_window(window, |c| c.favorite_menu_opens(index));
            }
            About::AddFolder { tree, row, .. } => {
                crate::windows::with_window(window, |c| {
                    c.row_menu_opens(super::tree_index(tree), row);
                });
            }
            About::Items { side } | About::Folder { side } => {
                crate::windows::with_window(window, |c| c.pane_menu_opens(side));
            }
            _ => {}
        }
        self.settle.stop();
        let replaced = self.open.borrow_mut().replace(Open {
            about,
            title,
            model: MenuModel::new(items, metrics(window)),
        });
        if replaced.is_some() {
            // The panels show another menu: they take their rows anew (see `reword`).
            for rows in &self.rows {
                rows.clear();
            }
        }
        self.show(window);
        // The files that wait for 파일 바꾸기 are those of the menu that shows now.
        let again = |replaced: &Open| about == About::Convert && replaced.about == About::Convert;
        if let Some(replaced) = replaced.filter(|replaced| !again(replaced)) {
            closed_unchosen(window, replaced.about);
        }
        true
    }

    /// What `change` does to the model of the menu that shows (nothing without one).
    fn act(&self, change: impl FnOnce(&mut MenuModel) -> MenuOutcome) -> MenuOutcome {
        self.open
            .borrow_mut()
            .as_mut()
            .map_or(MenuOutcome::Ignored, |open| change(&mut open.model))
    }

    /// Shows what `outcome` changed, or closes the menu and carries out its choice, with no
    /// borrow held: the window's callbacks may come back here.
    fn after(&self, window: &MainWindow, outcome: MenuOutcome) {
        match outcome {
            MenuOutcome::Moved | MenuOutcome::Opened(_) | MenuOutcome::Closed(_) => {
                self.show(window);
            }
            MenuOutcome::Activated(id) => {
                let about = self.forget();
                window.invoke_close_app_menu();
                if let Some(about) = about {
                    carry_out(window, about, &id);
                }
            }
            MenuOutcome::Dismissed => {
                let about = self.forget();
                window.invoke_close_app_menu();
                if let Some(about) = about {
                    closed_unchosen(window, about);
                }
            }
            MenuOutcome::Ignored => {}
        }
    }

    /// The menu has closed: nothing shows. What the menu that showed was of.
    fn forget(&self) -> Option<About> {
        self.settle.stop();
        let open = self.open.borrow_mut().take();
        self.levels.clear();
        for rows in &self.rows {
            rows.clear();
        }
        open.map(|open| open.about)
    }

    /// The menu that shows takes the window's words again.
    fn reword(&self, window: &MainWindow) {
        let Some(about) = self.open.borrow().as_ref().map(|open| open.about) else {
            return;
        };
        let (title, items) = items_of(window, about);
        if let Some(open) = self.open.borrow_mut().as_mut() {
            open.title = title;
            open.model.set_items(items);
        }
        // Every row has new words: the panels take their rows anew. Why this is needed is not
        // known. What was seen (Slint 1.18.1, the testing backend): with each changed row set in
        // place (`set_row_data`), as `show` does, an open sub-menu went on showing the old words
        // while its row model held the new ones, and the menu itself did not. Emptying the
        // models first makes `show` fill them whole (`set_vec`), so every panel builds its rows
        // again; nothing else is lost, since the open levels, the keyed items and the scrolls
        // are the model's (`MenuModel::set_items` keeps them).
        for rows in &self.rows {
            rows.clear();
        }
        self.show(window);
    }

    /// Gives the window the levels of the menu that shows, and what its keys are on.
    fn show(&self, window: &MainWindow) {
        let mut open = self.open.borrow_mut();
        let Some(open) = open.as_mut() else {
            return;
        };
        open.model.set_metrics(metrics(window));
        let metrics = open.model.metrics();
        let shown = open.model.shown();
        let deepest = shown.len().min(MAX_DEPTH).saturating_sub(1);
        let mut keys = MenuKeysView::default();
        for (at, level) in shown.iter().enumerate().take(MAX_DEPTH) {
            let rows: Vec<MenuRowView> = level
                .items
                .iter()
                .enumerate()
                .map(|(i, item)| MenuRowView {
                    title: item.title.as_str().into(),
                    shortcut: item.shortcut.as_str().into(),
                    checkable: item.checked.is_some(),
                    checked: item.checked == Some(true),
                    swatch: item.swatch.map_or(0, |label| i32::from(label.number())),
                    enabled: item.enabled,
                    separator: item.is_separator(),
                    submenu: item.children().is_some(),
                    open: level.open == Some(i),
                    keyed: level.current == Some(i),
                    height: metrics.height_of(item),
                })
                .collect();
            if at == deepest {
                keys = keys_on(level, &rows);
            }
            sync(&self.rows[at], rows);
            let (title, anchor) = match (at.checked_sub(1), level.from) {
                (Some(above), Some(from)) => (
                    shown[above]
                        .items
                        .get(from)
                        .map_or_else(SharedString::new, |item| item.title.as_str().into()),
                    shown[above].tops.get(from).copied().unwrap_or(0.0),
                ),
                _ => (open.title.as_str().into(), 0.0),
            };
            if at == deepest {
                keys.level.clone_from(&title);
            }
            let view = MenuLevelView {
                title,
                rows: ModelRc::from(Rc::clone(&self.rows[at])),
                scroll: level.scroll,
                height: level.height,
                scrolls: level.scrolls,
                anchor,
            };
            if at < self.levels.row_count() {
                if self.levels.row_data(at).as_ref() != Some(&view) {
                    self.levels.set_row_data(at, view);
                }
            } else {
                self.levels.push(view);
            }
        }
        let count = shown.len().min(MAX_DEPTH);
        while self.levels.row_count() > count {
            self.levels.remove(self.levels.row_count() - 1);
        }
        for rows in self.rows.iter().skip(count) {
            rows.clear();
        }
        if window.get_app_menu_keys() != keys {
            window.set_app_menu_keys(keys);
        }
    }
}

/// What the keys are on in `level`, whose rows are `rows`: its keyed row and that row's place
/// among its items, and how many items it has, separators left out (the screen readers count
/// none); -1 for no keyed row. Its name is the caller's.
fn keys_on(level: &ShownLevel<'_>, rows: &[MenuRowView]) -> MenuKeysView {
    let items = |end: usize| {
        let count = level.items[..end.min(level.items.len())]
            .iter()
            .filter(|item| !item.is_separator())
            .count();
        i32::try_from(count).unwrap_or(i32::MAX)
    };
    let current = level.current.filter(|&at| at < rows.len());
    MenuKeysView {
        level: SharedString::new(),
        row: current.map(|at| rows[at].clone()).unwrap_or_default(),
        index: current.map_or(-1, items),
        count: items(level.items.len()),
    }
}

/// `model` shows `rows` now, changing only the rows that changed.
fn sync(model: &VecModel<MenuRowView>, rows: Vec<MenuRowView>) {
    if model.row_count() != rows.len() {
        model.set_vec(rows);
        return;
    }
    for (at, row) in rows.into_iter().enumerate() {
        if model.row_data(at).as_ref() != Some(&row) {
            model.set_row_data(at, row);
        }
    }
}

/// The heights of `window`'s theme and its height.
fn metrics(window: &MainWindow) -> MenuMetrics {
    let theme = window.global::<Theme<'_>>();
    let shown = window.window();
    let height = shown.size().to_logical(shown.scale_factor()).height;
    // A window not laid out yet has no height: nothing scrolls then.
    let room = if height > 0.0 { height } else { f32::MAX };
    MenuMetrics::from_tokens(theme.get_row_height(), theme.get_gap_xs(), room)
}

/// The name for the screen readers and the items of the menu of `about`, in `window`'s words and
/// from what the window shows now.
fn items_of(window: &MainWindow, about: About) -> (String, Vec<MenuItem>) {
    let word = |key: &str| ui_bridge::word(window, key);
    let shortcuts = window.global::<Shortcuts<'_>>();
    let key = |name: &str| shortcut(&shortcuts, name);
    match about {
        About::View => (
            word("toolbar-view"),
            view_menu(&view_facts(window), &word, &key),
        ),
        About::Items { side } => (
            word("item-menu-name"),
            row_menu(&list_facts(window, side), &word, &key),
        ),
        About::Folder { side } => (
            word("folder-menu-name"),
            blank_menu(&list_facts(window, side), &word, &key),
        ),
        About::Drop(facts) => (word("drop-menu-name"), drop_menu(facts, &word)),
        About::Convert => {
            let offer = crate::windows::with_window(window, super::Controller::convert_menu_offer);
            let items = offer.flatten().map(|offer| convert_menu(&offer, &word));
            (word("toolbar-convert"), items.unwrap_or_default())
        }
        About::Apps => {
            let apps: Vec<String> = window
                .get_open_with_apps()
                .iter()
                .map(|app| app.to_string())
                .collect();
            (word("command-open-with"), open_with_menu(&apps))
        }
        About::Visits { .. } => (word("toolbar-visits"), visit_items(window)),
        About::Heads { side } => {
            let view = pane_view(window, side);
            let facts = HeadMenuFacts {
                place: view.place,
                shows: view.shows.iter().collect(),
                columns: view
                    .columns
                    .iter()
                    .map(|column| column.title.to_string())
                    .collect(),
                sums: sum_facts(window, side),
            };
            (word("head-menu-name"), head_menu(&facts, &word, &key))
        }
        About::Tab { side, index } => {
            let view = pane_view(window, side);
            let tab = usize::try_from(index)
                .ok()
                .and_then(|at| view.tabs.row_data(at));
            let items = tab.map_or_else(Vec::new, |tab| {
                let facts = TabMenuFacts {
                    closable: view.tabs.row_count() > 1,
                    can_close_others: tab.can_close_others,
                    can_close_right: tab.can_close_right,
                    pinned: tab.pinned,
                    can_reopen: view.can_reopen,
                };
                tab_menu(facts, &word, &key)
            });
            (word("tab-menu-name"), items)
        }
        About::Select => (
            word("select-menu-name"),
            select_menu(window.get_checkbox_select(), &word, &key),
        ),
        About::Filter => (
            word("filter-menu-name"),
            filter_menu(window.get_filter_by(), &worn_facts(window), &word, &key),
        ),
        About::Favorite { facts, .. } => (
            word("favorite-menu-name"),
            favorite_menu(facts, &word, &key),
        ),
        About::FavoritesBlank { .. } => (word("sidebar-menu-name"), favorites_blank_menu(&word)),
        About::Batch(menu) => batch_items(window, menu),
        About::SearchLabels => {
            let items = crate::windows::with_window(window, super::Controller::search_labels);
            (word("column-label"), items.unwrap_or_default())
        }
        About::AddFolder { of, .. } => match of {
            RowIs::Trash => (word("trash-menu-name"), trash_menu(&word, &key)),
            RowIs::Collection => (word("collection-menu-name"), collection_menu(&word, &key)),
            RowIs::Worn => (word("worn-menu-name"), worn_menu(&word, &key)),
            RowIs::Folder { drive, ejects } => (
                word("sidebar-folder-menu-name"),
                row_add_menu(drive, ejects, &word),
            ),
        },
    }
}

/// The items of the menu of the places that were visited.
fn visit_items(window: &MainWindow) -> Vec<MenuItem> {
    let lines: Vec<VisitLine> = window
        .get_visit_entries()
        .iter()
        .map(|entry| VisitLine {
            title: entry.title.to_string(),
            way: entry.way,
            index: entry.index,
        })
        .collect();
    visits_menu(&lines)
}

/// What the filter box's menu has about labels and tags.
fn worn_facts(window: &MainWindow) -> WornMenu {
    crate::windows::with_window(window, super::Controller::worn_menu).unwrap_or_default()
}

/// The name and the items of a menu of the window that renames several items.
fn batch_items(window: &MainWindow, menu: BatchMenu) -> (String, Vec<MenuItem>) {
    let name = match menu {
        BatchMenu::Kinds => "batch-add",
        BatchMenu::Variables { .. } => "batch-variable",
        BatchMenu::Presets => "batch-presets",
    };
    let items = crate::windows::with_window(window, |c| c.batch_menu(menu));
    (ui_bridge::word(window, name), items.unwrap_or_default())
}

/// What pane `side` shows: 0 the left one, 1 the right one.
fn pane_view(window: &MainWindow, side: i32) -> PaneView {
    if side == 1 {
        window.get_right_pane()
    } else {
        window.get_left_pane()
    }
}

/// The rows that tree `tree` shows: 0 the shared one or the left pane's, 1 the right pane's.
fn tree_view(window: &MainWindow, tree: i32) -> ModelRc<TreeRow> {
    if tree == 1 {
        window.get_right_tree()
    } else {
        window.get_tree()
    }
}

/// What the menu of favorite `index` offers, from the rows tree `tree` shows now: whether it moves
/// up and down. Neither where the tree shows no such favorite.
fn favorite_facts(window: &MainWindow, tree: i32, index: i32) -> FavoriteMenuFacts {
    tree_view(window, tree)
        .iter()
        .find(|row| row.is_favorite && row.favorite == index)
        .map_or_else(FavoriteMenuFacts::default, |row| FavoriteMenuFacts {
            can_up: row.can_up,
            can_down: row.can_down,
        })
}

/// What row `row` of the list that tree `tree` shows now is, for its menu.
fn row_is(window: &MainWindow, tree: i32, row: i32) -> RowIs {
    let row = usize::try_from(row).ok();
    let row = row.and_then(|row| tree_view(window, tree).row_data(row));
    let row = row.unwrap_or_default();
    if row.is_trash {
        RowIs::Trash
    } else if row.is_collection {
        RowIs::Collection
    } else if row.worn != 0 {
        RowIs::Worn
    } else {
        RowIs::Folder {
            drive: row.is_drive,
            ejects: row.ejects,
        }
    }
}

/// The key that gives the label with the number in `name` (`label-1`); empty for another name.
fn label_shortcut(shortcuts: &Shortcuts<'_>, name: &str) -> SharedString {
    let number = name.strip_prefix("label-").and_then(|n| n.parse().ok());
    let at = number.and_then(|number: usize| number.checked_sub(1));
    at.and_then(|at| shortcuts.get_labels().row_data(at))
        .unwrap_or_default()
}

/// The key the window shows for the `Shortcuts` property `name` (of those the menus the app
/// draws show).
fn shortcut(shortcuts: &Shortcuts<'_>, name: &str) -> String {
    let key = match name {
        "view-large-icons" => shortcuts.get_view_large_icons(),
        "view-medium-icons" => shortcuts.get_view_medium_icons(),
        "view-small-icons" => shortcuts.get_view_small_icons(),
        "view-list" => shortcuts.get_view_list(),
        "view-details" => shortcuts.get_view_details(),
        "fit-columns" => shortcuts.get_fit_columns(),
        "select-all" => shortcuts.get_select_all(),
        "clear-selection" => shortcuts.get_clear_selection(),
        "invert-selection" => shortcuts.get_invert_selection(),
        "select-pattern" => shortcuts.get_select_pattern(),
        "select-same-extension" => shortcuts.get_select_same_extension(),
        "close-tab" => shortcuts.get_close_tab(),
        "toggle-hidden" => shortcuts.get_toggle_hidden(),
        "toggle-tree" => shortcuts.get_toggle_tree(),
        "focus-tree" => shortcuts.get_focus_tree(),
        "toggle-preview" => shortcuts.get_toggle_preview(),
        "toggle-dual-pane" => shortcuts.get_toggle_dual_pane(),
        "toggle-split" => shortcuts.get_toggle_split(),
        "swap-panes" => shortcuts.get_swap_panes(),
        "same-folder" => shortcuts.get_same_folder(),
        "sync-navigation" => shortcuts.get_sync_navigation(),
        "compare-folders" => shortcuts.get_compare_folders(),
        "find-dups" => shortcuts.get_find_dups(),
        "move-tab-left" => shortcuts.get_move_tab_left(),
        "move-tab-right" => shortcuts.get_move_tab_right(),
        "reopen-tab" => shortcuts.get_reopen_tab(),
        "new-window" => shortcuts.get_new_window(),
        "close-window" => shortcuts.get_close_window(),
        "quit" => shortcuts.get_quit(),
        "copy-path" => shortcuts.get_copy_path(),
        "move-to" => shortcuts.get_move_to(),
        "copy-to" => shortcuts.get_copy_to(),
        "cut" => shortcuts.get_cut(),
        "copy" => shortcuts.get_copy(),
        "paste" => shortcuts.get_paste(),
        "paste-move" => shortcuts.get_paste_move(),
        "open" => shortcuts.get_open(),
        "quick-look" => shortcuts.get_quick_look(),
        "view" => shortcuts.get_view(),
        "open-terminal" => shortcuts.get_open_terminal(),
        "rename" => shortcuts.get_rename(),
        "trash" => shortcuts.get_trash(),
        "delete-permanently" => shortcuts.get_delete_permanently(),
        "empty-trash" => shortcuts.get_empty_trash(),
        "properties" => shortcuts.get_properties(),
        "system-menu" => shortcuts.get_system_menu(),
        "new-folder" => shortcuts.get_new_folder(),
        "undo" => shortcuts.get_undo(),
        "redo" => shortcuts.get_redo(),
        "refresh" => shortcuts.get_refresh(),
        "search" => shortcuts.get_search(),
        "flat-view" => shortcuts.get_flat_view(),
        "open-location" => shortcuts.get_open_location(),
        "unpack" => shortcuts.get_unpack(),
        "pack" => shortcuts.get_pack(),
        "label-off" => shortcuts.get_label_off(),
        "edit-tags" => shortcuts.get_edit_tags(),
        _ => label_shortcut(shortcuts, name),
    };
    key.into()
}

/// What the menus of pane `side`'s list offer, from the window as it is now: the place the pane
/// shows, what the item menu offers (`ItemMenu`, which Rust sets as it draws the window), and
/// whether the clipboard holds files, asked as each menu shows (another app may have changed it
/// since; Rust answers with a look that reads nothing).
fn list_facts(window: &MainWindow, side: i32) -> ListMenuFacts {
    let view = pane_view(window, side);
    let menu = window.global::<ItemMenu<'_>>();
    ListMenuFacts {
        place: view.place,
        one_file: menu.get_one_file(),
        runnable: menu.get_runnable(),
        one_folder: menu.get_one_folder(),
        system_files: SYSTEM_FILES,
        one_dir: menu.get_one_dir(),
        one_item: menu.get_one_item(),
        deep: view.deep,
        scattered: menu.get_scattered(),
        can_restore: menu.get_can_restore(),
        trash_empty: view.trash.empty,
        trash_restores: view.trash.restores,
        can_eject: menu.get_can_eject(),
        encoding: name_encoding(window, side),
        unpack: unpack_title(window, side),
        pack: pack_title(window, side),
        convert: crate::windows::with_window(window, |c| c.convert_offer(usize::from(side == 1)))
            .flatten(),
        as_archive: menu.get_as_archive(),
        in_app: menu.get_in_app(),
        photos: menu.get_photos(),
        text: menu.get_text(),
        pdf: menu.get_pdf(),
        joins: menu.get_joins(),
        compares: menu.get_compares(),
        dups: menu.get_dups(),
        shares: menu.get_shares(),
        links: menu
            .get_links()
            .iter()
            .map(|link| (link.title.to_string(), link.enabled))
            .collect(),
        collections: crate::windows::with_window(window, |c| {
            c.collections_to_fill(usize::from(side == 1))
        })
        .unwrap_or_default(),
        stickers: crate::windows::with_window(window, |c| c.sticker_menu(usize::from(side == 1)))
            .flatten(),
        can_undo: menu.get_can_undo(),
        undoes: crate::windows::with_window(window, super::Controller::undoes).flatten(),
        can_redo: menu.get_can_redo(),
        toolbar_shown: menu.get_toolbar_shown(),
        can_paste: !menu.invoke_no_files_to_paste(),
        missing: crate::windows::with_window(window, |c| c.lists_missing(usize::from(side == 1)))
            .unwrap_or_default(),
        copy_path_form: window.global::<Shortcuts<'_>>().get_copy_path_form(),
    }
}

/// The encoding of the names in the archive that pane `side` shows; `None` in a folder.
fn name_encoding(window: &MainWindow, side: i32) -> Option<rf_archive::NameEncoding> {
    let side = usize::from(side == 1);
    crate::windows::with_window(window, |c| c.name_encoding(side)).flatten()
}

/// The title of ‘이름’ 폴더에 풀기 in pane `side`; `None` when nothing is to unpack there.
fn unpack_title(window: &MainWindow, side: i32) -> Option<String> {
    let side = usize::from(side == 1);
    crate::windows::with_window(window, |c| c.unpack_title(side)).flatten()
}

/// The title of ‘이름’.zip으로 압축 in pane `side`; `None` when nothing is to pack there.
fn pack_title(window: &MainWindow, side: i32) -> Option<String> {
    let side = usize::from(side == 1);
    crate::windows::with_window(window, |c| c.pack_title(side)).flatten()
}

/// The pane that has the keys: 0 the left one, 1 the right one.
fn active_side(window: &MainWindow) -> i32 {
    i32::from(window.get_right_pane().active)
}

/// What the active pane shows.
fn active_view(window: &MainWindow) -> PaneView {
    if window.get_right_pane().active {
        window.get_right_pane()
    } else {
        window.get_left_pane()
    }
}

/// What 폴더 크기 ▸ shows for pane `side`.
fn sum_facts(window: &MainWindow, side: i32) -> Option<SumFacts> {
    crate::windows::with_window(window, |c| c.sum_facts(super::side(side)))
}

/// The item `what` of 폴더 크기 ▸ was chosen for pane `side`.
fn sums_chosen(window: &MainWindow, side: i32, what: &str) {
    crate::windows::with_window(window, |c| c.sums_chosen(super::side(side), what));
}

/// What the 보기 menu shows, from the window as it is now.
fn view_facts(window: &MainWindow) -> ViewMenuFacts {
    let view = active_view(window);
    let tabs = view.tabs.row_count();
    let tab = usize::try_from(view.active_tab)
        .ok()
        .and_then(|at| view.tabs.row_data(at))
        .unwrap_or_default();
    ViewMenuFacts {
        place: view.place,
        mode: view.mode,
        own_view: view.own_view,
        deep: view.deep,
        deep_flat: view.deep_flat,
        deep_folders: view.deep_folders,
        deep_by_folder: view.deep_by_folder,
        encoding: name_encoding(window, active_side(window)),
        collections: crate::windows::with_window(window, super::Controller::collection_names)
            .unwrap_or_default(),
        sort_key: view.sort_key,
        sort_ascending: view.sort_ascending,
        then_key: view.then_key,
        then_ascending: view.then_ascending,
        folders_first: view.folders_first,
        shows: view.shows.iter().collect(),
        columns: view
            .columns
            .iter()
            .map(|column| column.title.to_string())
            .collect(),
        sums: sum_facts(window, active_side(window)),
        tabs,
        active_tab: usize::try_from(view.active_tab).unwrap_or(0),
        tab_pinned: tab.pinned,
        can_reopen: view.can_reopen,
        can_close_others: tab.can_close_others,
        can_close_right: tab.can_close_right,
        theme_choice: window.get_theme_choice(),
        own_theme: crate::windows::with_window(window, super::Controller::own_theme_facts)
            .unwrap_or_default(),
        light_motion: window.get_light_motion(),
        density: window.get_density(),
        font_scale: window.get_font_scale(),
        language_choice: window.get_language_choice(),
        show_hidden: window.get_show_hidden(),
        show_extensions: window.get_show_extensions(),
        show_toolbar: window.get_show_toolbar(),
        show_tree: window.get_show_tree(),
        tree_per_pane: window.get_tree_per_pane(),
        show_preview: window.get_show_preview(),
        jobs_window: window.get_jobs_window(),
        dual_pane: window.get_dual_pane(),
        stacked: window.get_stacked(),
        sync_navigation: window.get_sync_navigation(),
        drag_default: window.get_drag_default(),
        show_thumbnails: window.get_show_thumbnails(),
        system_icons: window.get_system_icons(),
        checkbox_select: window.get_checkbox_select(),
        mark_split_names: window.get_mark_split_names(),
        long_press: window.get_long_press(),
        long_press_ms: window.get_long_press_ms(),
        move_undo_toast: window.get_move_undo_toast(),
        ask_on_error: window.get_ask_on_error(),
        pick_from_last: window.get_pick_from_last(),
        open_in: window.get_open_in(),
        archives: crate::windows::with_active(super::Controller::archive_settings)
            .flatten()
            .unwrap_or_default(),
        photos: crate::windows::with_active(super::Controller::photo_settings)
            .flatten()
            .unwrap_or_default(),
        transfers: crate::windows::with_active(super::Controller::transfer_settings)
            .flatten()
            .unwrap_or_default(),
        format: crate::windows::with_active(super::Controller::format_settings).unwrap_or_default(),
        winx: crate::windows::with_active(super::Controller::winx_facts).flatten(),
        system_files: SYSTEM_FILES,
        resident: crate::windows::with_active(super::Controller::resident_facts).flatten(),
        viewer: crate::windows::with_active(super::Controller::viewer_facts).flatten(),
        update: crate::windows::with_active(super::Controller::update_facts).flatten(),
        system_menu_offered: window.get_system_menu_offered(),
        system_menu_first: window.get_system_menu_first(),
        removal_offer: window.get_removal_offer(),
        remove_app_title: window.get_remove_app_title().to_string(),
        copy_path_form: window.global::<Shortcuts<'_>>().get_copy_path_form(),
    }
}

/// Does what the item `id` of the menu of `about` asks, with the window's own callbacks, as the
/// menus' items did before the app drew them.
fn carry_out(window: &MainWindow, about: About, id: &MenuId) {
    match about {
        About::View => carry_out_view(window, id),
        // The pane the menu is of has the keys first, then the command acts on it; the keys are
        // the panes' once the menu has closed.
        About::Items { side } | About::Folder { side } => {
            // The disk it was for may have gone, and the pane shows another folder since.
            let holds = crate::windows::with_window(window, |c| c.pane_menu_holds(side));
            if holds == Some(false) {
                window.invoke_focus_panes();
            } else {
                window.invoke_pane_menu_command(side, id.as_str().into());
            }
        }
        About::Drop(_) => window.invoke_drop_menu_chosen(id.as_str().into()),
        About::Convert => {
            crate::windows::with_window(window, |c| c.convert_menu_chosen(id.as_str()));
        }
        About::Apps => {
            if let Some(index) = id
                .as_str()
                .strip_prefix("app:")
                .and_then(|n| n.parse().ok())
            {
                window.invoke_open_with_chosen(index);
            }
        }
        About::Visits { .. } => {
            let line = id.as_str().strip_prefix("visit:").and_then(|line| {
                let (way, index) = line.split_once(':')?;
                Some((way.parse().ok()?, index.parse().ok()?))
            });
            if let Some((way, index)) = line {
                window.invoke_visit_chosen(way, index);
            }
        }
        About::Heads { side } => carry_out_heads(window, side, id),
        // The tab's command, then the keys are the panes' (the menu has given them back to what
        // had them as it opened).
        About::Tab { side, index } => {
            window.invoke_tab_command(side, index, id.as_str().into());
            window.invoke_focus_panes();
        }
        About::Select | About::Filter => window.invoke_command(id.as_str().into()),
        About::Favorite { tree, index, .. } => {
            window.invoke_favorite_command(tree, index, id.as_str().into());
        }
        About::FavoritesBlank { tree } => {
            window.invoke_favorites_blank_command(tree, id.as_str().into());
        }
        About::AddFolder { tree, row, .. } => {
            window.invoke_row_command(tree, row, id.as_str().into());
        }
        About::Batch(menu) => {
            crate::windows::with_window(window, |c| c.batch_menu_chosen(menu, id.as_str()));
        }
        About::SearchLabels => {
            window.invoke_search_chosen("label".into(), id.as_str().parse().unwrap_or_default());
        }
    }
}

/// Does what the item `id` of the menu of pane `side`'s column heads asks (the names of
/// [`crate::state::pane_menus`]): a column shown or hidden, or moved, and the keys are the
/// panes' then; or every column fitted to its texts on screen.
fn carry_out_heads(window: &MainWindow, side: i32, id: &MenuId) {
    let (verb, arg) = id.as_str().split_once(':').unwrap_or((id.as_str(), ""));
    match verb {
        "column" => {
            window.invoke_column_toggled(side, arg.parse().unwrap_or_default());
            window.invoke_focus_panes();
        }
        "move-column" => {
            let (from, slot) = arg.split_once(':').unwrap_or((arg, ""));
            window.invoke_column_moved(
                side,
                from.parse().unwrap_or_default(),
                slot.parse().unwrap_or_default(),
            );
            window.invoke_focus_panes();
        }
        "command" if arg == "fit-columns" => window.invoke_fit_columns(side),
        "sums" => {
            sums_chosen(window, side, arg);
            window.invoke_focus_panes();
        }
        _ => {}
    }
}

/// The menu of `about` closed with nothing chosen: Esc, a press beside it, the window's loss of
/// the system's focus, another menu shown in its place. The drop that asked is never made (the
/// window says 취소, as the menu's own 취소 does), and the files that waited for 파일 바꾸기 stay what
/// they are; the other menus have nothing to say.
fn closed_unchosen(window: &MainWindow, about: About) {
    match about {
        About::Drop(_) => window.invoke_drop_menu_chosen("cancel".into()),
        About::Convert => {
            crate::windows::with_window(window, super::Controller::convert_menu_closed);
        }
        _ => {}
    }
}

/// Does what the item `id` of the 보기 menu asks (the names of [`crate::state::view_menu`]), as
/// its items did before the app drew it.
fn carry_out_view(window: &MainWindow, id: &MenuId) {
    let (action, done) = match id.as_str().strip_suffix(";done") {
        Some(action) => (action, true),
        None => (id.as_str(), false),
    };
    let (verb, arg) = action.split_once(':').unwrap_or((action, ""));
    let number = || arg.parse::<i32>().unwrap_or_default();
    let side = active_side(window);
    match verb {
        "command" => {
            window.invoke_command(arg.into());
            if arg == "focus-tree" {
                window.invoke_app_menu_keys_later("tree".into());
            }
        }
        // The whole of it is the command: a name may have a colon.
        "collection" => window.invoke_command(action.into()),
        "view" => {
            window.invoke_view_command(side, arg.into());
            if arg == "focus-size" {
                window.invoke_app_menu_keys_later("size".into());
            }
        }
        "tab" => {
            let tab = active_view(window).active_tab;
            window.invoke_tab_command(side, tab, arg.into());
        }
        "sums" => sums_chosen(window, side, arg),
        "theme" => window.invoke_theme_chosen(number()),
        "theme-file" => {
            crate::windows::with_window(window, |c| c.theme_file_chosen(arg));
        }
        "accent" => {
            crate::windows::with_window(window, super::Controller::accent_chosen);
        }
        "motion" => window.invoke_motion_chosen(number()),
        "density" => window.invoke_density_chosen(number()),
        "scale" => window.invoke_font_scale_chosen(number()),
        "language" => window.invoke_language_chosen(number()),
        "drop" => window.invoke_drag_default_chosen(number()),
        "press" => window.invoke_long_press_ms_chosen(number()),
        "open-in" => window.invoke_open_in_chosen(number()),
        "slideshow" => {
            crate::windows::with_active(|c| c.slideshow_chosen(number()));
        }
        "verify" | "verify-with" | "order" => {
            crate::windows::with_active(|c| c.transfers_chosen(verb, arg));
        }
        "dates" | "sizes" => {
            crate::windows::with_active(|c| c.format_chosen(verb, arg));
        }
        // The File Explorer replacement is the app's, not the window's.
        "winx" => {
            crate::windows::with_active(|c| c.winx_chosen(arg, 0));
        }
        "system-explorer" => {
            crate::windows::with_active(super::Controller::system_explorer_chosen);
        }
        "escape" | "win-e-opens" => {
            crate::windows::with_active(|c| c.winx_chosen(verb, number()));
        }
        // So are the resident mode, the file viewer and the check for a newer version.
        "resident" => {
            crate::windows::with_active(super::Controller::resident_chosen);
        }
        "viewer" => {
            crate::windows::with_active(super::Controller::viewer_chosen);
        }
        "update" => {
            crate::windows::with_active(|c| c.update_chosen(arg));
        }
        "sort" => window.invoke_sort(side, number(), false),
        "then" => window.invoke_sort_then(side, number()),
        // A direction that is the order's already changes nothing.
        "ascending" | "descending" => {
            let view = active_view(window);
            if view.sort_ascending != (verb == "ascending") {
                window.invoke_sort(side, view.sort_key, false);
            }
        }
        "then-ascending" | "then-descending" => {
            let view = active_view(window);
            if view.then_ascending != (verb == "then-ascending") {
                window.invoke_sort(side, view.then_key, true);
            }
        }
        "column" => window.invoke_column_toggled(side, number()),
        "move-column" => {
            let (from, slot) = arg.split_once(':').unwrap_or((arg, ""));
            window.invoke_column_moved(
                side,
                from.parse().unwrap_or_default(),
                slot.parse().unwrap_or_default(),
            );
        }
        "even-split" => window.invoke_split_changed(0.5),
        "divider" => window.invoke_app_menu_move_divider(arg.parse().unwrap_or_default()),
        _ => {}
    }
    if done {
        window.invoke_app_menu_keys_later("back".into());
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use rf_core::VPath;
    use rf_jobs::{JobEvent, JobId, JobReport, JobSpec, Outcome};
    use rf_platform::DiskId;
    use rf_vfs::{ShellPlace, TrashItem, trash_entry};
    use slint::{ComponentHandle as _, Model as _};

    use super::super::testkit::{Bench, Beside};
    use super::list_facts;
    use crate::jobs::{JobEffect, Started};
    use crate::loader::LoadEvent;
    use crate::places::{Place, PlaceKind, shell_places};
    use crate::settings::Favorite;
    use crate::state::{AppState, Effect, LEFT};
    use crate::windows::{self, with_window};
    use crate::words::JobWork;

    /// What `go_to` the trash asks to load comes at once, as holding `item`.
    fn list_trash(state: &mut AppState, item: &TrashItem) {
        let effects = state.go_to(ShellPlace::Trash.path());
        let [Effect::Load(request)] = effects.as_slice() else {
            panic!("one listing: {effects:?}");
        };
        let generation = request.generation;
        state.loaded(LoadEvent::TrashItems {
            generation,
            items: vec![item.clone()],
        });
        state.loaded(LoadEvent::Listed {
            generation,
            entries: vec![trash_entry(item)],
        });
    }

    /// 모두 복원 is off in the strip above the trash's list, and in the menu of the list's empty
    /// part, while a job clears the trash. (Nothing here reaches a worker or the engine, which would
    /// work on the trash of the computer.)
    #[test]
    fn restore_all_is_off_until_the_job_that_clears_the_trash_ends() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a temporary folder");
        let bench = Bench::new(dir.path(), dir.path(), dir.path(), &[], (1280.0, 800.0));
        let restores = || {
            let strip = bench.window.get_left_pane().trash.restores;
            assert_eq!(list_facts(&bench.window, 0).trash_restores, strip);
            strip
        };
        let mut item = TrashItem::at(dir.path().join("Trash").join("files").join("a"), false);
        item.original = Some(PathBuf::from(dir.path()).join("a"));
        bench.controller().update(|state| {
            list_trash(state, &item);
            Vec::new()
        });
        assert!(restores());

        let id = JobId(1);
        let mut spec: Option<JobSpec> = None;
        bench.controller().update(|state| {
            let effects = state.trash_command("restore-all").expect("a command");
            let [Effect::Job(JobEffect::Submit { spec: asked, .. })] = effects.as_slice() else {
                panic!("one job: {effects:?}");
            };
            state.track(Started {
                id,
                spec: Some(Arc::new(asked.clone())),
                work: JobWork::Restore,
                origin: Some(LEFT),
                via_history: false,
            });
            spec = Some(asked.clone());
            Vec::new()
        });
        assert!(!restores());

        // It was cancelled before it put anything back.
        let mut report = JobReport::new(id, &spec.expect("the job"));
        report.outcome = Outcome::Cancelled;
        bench.controller().update(|state| {
            let _ = state.job_event(JobEvent::Finished {
                id,
                report: Arc::new(report),
            });
            Vec::new()
        });
        assert!(restores());
        bench.finish();
    }

    /// A bench, its folder, and a window beside it, whose menus are its controller's.
    fn with_menus() -> (tempfile::TempDir, Bench, Beside) {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a temporary folder");
        let bench = Bench::new(dir.path(), dir.path(), dir.path(), &[], (1280.0, 800.0));
        let beside = bench.beside();
        (dir, bench, beside)
    }

    /// The menu `kind` opens for the row of the sidebar that shows `label`: the row's number in the
    /// list, or that of the favorite.
    fn open_menu(beside: &Beside, kind: &str, label: &str) {
        let rows: Vec<_> = beside.window.get_tree().iter().collect();
        let at = rows.iter().position(|row| row.label == label);
        let at = at.expect("the row");
        let number = match kind {
            "favorite" => rows[at].favorite,
            _ => i32::try_from(at).expect("a number"),
        };
        let name = format!("{kind}:0:{number}");
        assert!(beside.window.invoke_app_menu_wanted(name.into()));
    }

    /// The item `title` of the menu that shows is chosen.
    fn choose(beside: &Beside, title: &str) {
        let levels = beside.window.get_app_menu_levels();
        let rows = levels.row_data(0).expect("the menu").rows;
        let row = rows.iter().position(|row| row.title.starts_with(title));
        let row = row.expect("the item");
        let row = i32::try_from(row).expect("a number");
        beside.window.invoke_app_menu_clicked(0, row);
        slint::platform::update_timers_and_animations();
    }

    /// Calls `change` with the state of the window beside.
    fn change(beside: &Beside, change: impl FnOnce(&mut AppState) -> Vec<Effect>) {
        with_window(&beside.window, |c| c.update(change)).expect("the window");
    }

    /// The list of the drives changes while the menu of one shows, as another disk goes: what is
    /// chosen is for the drive that the menu opened for. When that one is gone, no other goes.
    #[test]
    fn a_choice_is_for_the_drive_that_the_menu_opened_for() {
        let (dir, bench, beside) = with_menus();
        let folder = |name: &str| VPath::local(dir.path().join(name)).expect("a local path");
        let finds = |names: &[&str]| {
            let [computer, trash] = shell_places();
            let drives = names.iter().map(|name| Place {
                label: (*name).to_owned(),
                path: folder(name),
                kind: PlaceKind::Drive,
                space: None,
                ejects: Some(DiskId::new(*name)),
            });
            let found: Vec<Place> = std::iter::once(computer)
                .chain(drives)
                .chain([trash])
                .collect();
            with_window(&beside.window, |c| c.set_places(&found)).expect("the window");
        };
        let ejecting = || {
            // No disk is there: the worker finds nothing to take out.
            windows::run_posted();
            let read = |c: &super::super::Controller| {
                let state = c.state.borrow();
                state.as_ref().expect("a state").ejecting()
            };
            with_window(&beside.window, read).expect("the window")
        };
        finds(&["D", "E", "F"]);
        open_menu(&beside, "add-folder", "E");
        finds(&["E", "F"]);
        choose(&beside, "꺼내기");
        assert_eq!(ejecting(), [folder("E")]);

        // In another language it still offers what it did, though the trash has its place.
        finds(&["D", "G"]);
        open_menu(&beside, "add-folder", "G");
        finds(&["G"]);
        beside.window.invoke_app_menu_reword();
        choose(&beside, "이 폴더를 즐겨찾기에 추가");
        change(&beside, |state| {
            let kept: Vec<_> = state.favorites().iter().map(|it| it.name.clone()).collect();
            assert_eq!(kept, ["G"]);
            state.set_favorites(Vec::new(), true)
        });

        finds(&["D", "G", "F"]);
        open_menu(&beside, "add-folder", "G");
        finds(&["D", "F"]);
        choose(&beside, "꺼내기");
        assert_eq!(ejecting(), [folder("E")], "nothing else goes");
        open_menu(&beside, "add-folder", "F");
        finds(&["D"]);
        choose(&beside, "이 폴더를 즐겨찾기에 추가");
        change(&beside, |state| {
            let kept: Vec<_> = state
                .favorites()
                .iter()
                .filter_map(Favorite::folder)
                .collect();
            assert_eq!(kept, [folder("F")]);
            Vec::new()
        });
        let _ = beside.window.hide();
        bench.finish();
    }

    /// Another window takes a favorite out of the list, or the list gets a new order, while the menu
    /// of one shows, and while its new name is asked for.
    #[test]
    fn a_choice_is_for_the_favorite_that_the_menu_opened_for() {
        let (dir, bench, beside) = with_menus();
        let folder = |name: &str| VPath::local(dir.path().join(name)).expect("a local path");
        let keeps = |names: &[&str]| {
            let list = names.iter().map(|name| Favorite::new(*name, &folder(name)));
            let list: Vec<Favorite> = list.collect();
            change(&beside, |state| state.set_favorites(list, true));
        };
        let kept = || {
            let mut names = Vec::new();
            change(&beside, |state| {
                names = state.favorites().iter().map(|it| it.name.clone()).collect();
                Vec::new()
            });
            names
        };
        let found = shell_places();
        with_window(&beside.window, |c| c.set_places(&found)).expect("the window");
        keeps(&["a", "b", "c"]);
        open_menu(&beside, "favorite", "b");
        keeps(&["b", "c", "d"]);
        choose(&beside, "즐겨찾기에서 제거");
        assert_eq!(kept(), ["c", "d"]);

        open_menu(&beside, "favorite", "c");
        keeps(&["d", "e"]);
        choose(&beside, "즐겨찾기에서 제거");
        assert_eq!(kept(), ["d", "e"], "it is gone, and no other goes");

        open_menu(&beside, "favorite", "e");
        choose(&beside, "이름 바꾸기");
        keeps(&["e", "d"]);
        change(&beside, |state| state.name_confirmed("새 이름"));
        assert_eq!(kept(), ["새 이름", "d"]);
        let _ = beside.window.hide();
        bench.finish();
    }
}
