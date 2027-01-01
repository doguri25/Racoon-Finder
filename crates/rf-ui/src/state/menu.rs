//! A menu the app draws itself (THEME-07: its theme, its density and its size of text): its items
//! ([`MenuItem`]), what the keys, the pointer and the wheel do in it ([`MenuModel`]), and how tall
//! each of its panels is ([`menu_height`]). `ui/menu.slint` draws what [`MenuModel::shown`] gives;
//! the glue (`controller::menus`) hands it the keys and the pointer and carries out what an item
//! chosen asks ([`MenuOutcome::Activated`]).
//!
//! The rules, the same in every menu and on every system (`docs/ux/keyboard.md`, 메뉴의 키):
//!
//! - A menu, and a sub-menu, opens with no item keyed. ↓ goes to the first item that can be
//!   chosen and ↑ to the last, and from there on to the next and the previous, around the ends;
//!   Home and End to the first and the last. The keys pass separators and items that cannot be
//!   chosen now by.
//! - → and Enter open the keyed item's sub-menu; ← and Esc close one level, Esc at the top the
//!   menu itself ([`MenuOutcome::Dismissed`]). Enter on an item chooses it.
//! - A letter goes to the next item whose title starts with it, around the end: a letter of
//!   either case, and a Hangul consonant (ㅈ) to a title whose first syllable starts with it
//!   (정렬), as far as its first character goes.
//! - The pointer keys the item under it; resting there ([`MenuModel::settle`]) opens its
//!   sub-menu and closes another one that was open; a click chooses an item, opens a sub-menu
//!   at once, and does nothing on a separator or on an item that cannot be chosen.
//! - A panel taller than the window shows as much as fits and scrolls: the keys scroll the
//!   keyed item into view, and the wheel scrolls it ([`MenuModel::wheel`]).
//!
//! The heights come from the theme's tokens alone, never from a measured text: a row is the
//! lists' row (`Theme.row-height`, which the size of text raises where its text needs it), a
//! separator `2 × gap-xs + 1`, the panel's padding `gap-xs` ([`MenuMetrics::from_tokens`]).

use crate::stickers::Label;

/// How many levels a menu may have: the menu and three sub-menus (보기 ▸ 열 ▸ 열 순서 ▸ a
/// column). The drawn menu has a panel for each.
pub const MAX_DEPTH: usize = 4;

/// What an item asks for when it is chosen: a name the glue knows, with what it needs
/// (`"command:toggle-hidden"`, `"sort:2"`). The menu itself never reads it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct MenuId(pub String);

impl MenuId {
    pub fn new(id: impl Into<String>) -> MenuId {
        MenuId(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What an item of a menu is.
#[derive(Clone, Debug, PartialEq)]
pub enum MenuKind {
    /// It does what its [`MenuId`] says.
    Item,
    /// A line between groups of items, which nothing chooses.
    Separator,
    /// It opens a menu of these items.
    Submenu(Vec<MenuItem>),
}

/// An item of a menu.
#[derive(Clone, Debug, PartialEq)]
pub struct MenuItem {
    /// The words it shows; a `&` shows as itself.
    pub title: String,
    /// The key that does the same outside the menu, shown at the right ("Ctrl+B", "⌘J"); empty
    /// for none.
    pub shortcut: String,
    /// `Some` for an item with a mark, which shows while it is `Some(true)`.
    pub checked: Option<bool>,
    /// The label whose color shows as a square before the title.
    pub swatch: Option<Label>,
    /// Whether it can be chosen now.
    pub enabled: bool,
    pub kind: MenuKind,
    pub id: MenuId,
}

impl MenuItem {
    /// An item that asks for `id`.
    pub fn item(id: impl Into<String>, title: impl Into<String>) -> MenuItem {
        MenuItem {
            title: title.into(),
            shortcut: String::new(),
            checked: None,
            swatch: None,
            enabled: true,
            kind: MenuKind::Item,
            id: MenuId::new(id),
        }
    }

    /// An item that opens a menu of `items`.
    pub fn submenu(title: impl Into<String>, items: Vec<MenuItem>) -> MenuItem {
        MenuItem {
            kind: MenuKind::Submenu(items),
            ..MenuItem::item("", title)
        }
    }

    pub fn separator() -> MenuItem {
        MenuItem {
            kind: MenuKind::Separator,
            ..MenuItem::item("", "")
        }
    }

    /// The item with `shortcut` at its right.
    #[must_use]
    pub fn with_shortcut(mut self, shortcut: impl Into<String>) -> MenuItem {
        self.shortcut = shortcut.into();
        self
    }

    /// The item with a mark, which shows when `on`.
    #[must_use]
    pub fn checked_if(mut self, on: bool) -> MenuItem {
        self.checked = Some(on);
        self
    }

    /// The item with a square of the color of `label` before its title.
    #[must_use]
    pub fn with_swatch(mut self, label: Label) -> MenuItem {
        self.swatch = Some(label);
        self
    }

    /// The item, which can be chosen only when `on`.
    #[must_use]
    pub fn enabled_if(mut self, on: bool) -> MenuItem {
        self.enabled = on;
        self
    }

    /// Whether the keys, the pointer and a click stop at it.
    pub fn is_selectable(&self) -> bool {
        self.enabled && !matches!(self.kind, MenuKind::Separator)
    }

    pub fn is_separator(&self) -> bool {
        matches!(self.kind, MenuKind::Separator)
    }

    /// The items of its sub-menu, for an item that has one.
    pub fn children(&self) -> Option<&[MenuItem]> {
        match &self.kind {
            MenuKind::Submenu(items) => Some(items),
            _ => None,
        }
    }

    /// How many levels the menu of this item's sub-menus goes down below it: 0 for an item
    /// without one.
    pub fn depth(&self) -> usize {
        self.children().map_or(0, |items| 1 + depth_of(items))
    }
}

/// How many levels `items` open below themselves (0 for a menu without sub-menus).
pub fn depth_of(items: &[MenuItem]) -> usize {
    items.iter().map(MenuItem::depth).max().unwrap_or(0)
}

/// A key the menu takes ([`crate::keys::menu_key`] gives it from a key press).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuKey {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    Enter,
    Esc,
    /// A typed letter, digit or mark.
    Char(char),
}

/// What a key, the pointer or the wheel did to the menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuOutcome {
    /// The keyed item or a panel's scroll changed.
    Moved,
    /// A sub-menu opened: there are now this many open below the menu.
    Opened(usize),
    /// The sub-menu this many levels below the menu closed.
    Closed(usize),
    /// An item was chosen: the menu is to close and do what it asks.
    Activated(MenuId),
    /// The menu is to close without a choice (Esc at its top).
    Dismissed,
    /// Nothing changed (← in the menu itself, a key with no item to go to).
    Ignored,
}

/// The heights a menu's panels are laid out with, in logical pixels, and the room they have.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuMetrics {
    /// An item's row.
    pub row: f32,
    /// A separator's row.
    pub separator: f32,
    /// The room above the first row and below the last in a panel, and between a panel and the
    /// window's edges where the window has room for it.
    pub pad: f32,
    /// The window's height.
    pub room: f32,
}

impl MenuMetrics {
    /// The heights of the theme's tokens: the lists' row (`row-height`), a separator of
    /// `2 × gap-xs + 1`, a padding of `gap-xs`, in a window `room` tall.
    pub fn from_tokens(row_height: f32, gap_xs: f32, room: f32) -> MenuMetrics {
        MenuMetrics {
            row: row_height,
            separator: 2.0 * gap_xs + 1.0,
            pad: gap_xs,
            room,
        }
    }

    /// The most of its rows a panel shows: the window's height but the panel's padding, and at
    /// least one row. A panel that tall reaches the window's edges, its own padding the only gap
    /// (`menu.slint` puts it there).
    pub fn max_rows(&self) -> f32 {
        (self.room - 2.0 * self.pad).max(self.row)
    }

    /// The height of `item`'s row.
    pub fn height_of(&self, item: &MenuItem) -> f32 {
        if item.is_separator() {
            self.separator
        } else {
            self.row
        }
    }
}

/// The height the rows of `items` show at, at most `max`, and whether they scroll: rows of
/// `row_height`, separators of `separator_height`.
pub fn menu_height(
    items: &[MenuItem],
    row_height: f32,
    separator_height: f32,
    max: f32,
) -> (f32, bool) {
    let content = content_height(items, row_height, separator_height);
    if content > max {
        (max, true)
    } else {
        (content, false)
    }
}

fn content_height(items: &[MenuItem], row_height: f32, separator_height: f32) -> f32 {
    items
        .iter()
        .map(|item| {
            if item.is_separator() {
                separator_height
            } else {
                row_height
            }
        })
        .sum()
}

/// One open level of a menu: the menu itself, or a sub-menu.
#[derive(Clone, Debug, PartialEq)]
struct Level {
    /// The item of the level above whose sub-menu this is (0 for the menu itself).
    from: usize,
    /// The keyed item.
    current: Option<usize>,
    /// How far its rows have scrolled up.
    scroll: f32,
}

impl Level {
    fn new(from: usize) -> Level {
        Level {
            from,
            current: None,
            scroll: 0.0,
        }
    }
}

/// A level of an open menu as it shows ([`MenuModel::shown`]).
#[derive(Clone, Debug, PartialEq)]
pub struct ShownLevel<'a> {
    pub items: &'a [MenuItem],
    /// Where each item's row starts, from the top of the first.
    pub tops: Vec<f32>,
    pub current: Option<usize>,
    /// The item whose sub-menu shows below this level.
    pub open: Option<usize>,
    /// The item of the level above this one opened from (`None` for the menu itself).
    pub from: Option<usize>,
    pub scroll: f32,
    /// The height its rows show at, and whether they scroll.
    pub height: f32,
    pub scrolls: bool,
}

/// An open menu: its items, its open levels, and the keyed item and the scroll of each.
#[derive(Clone, Debug, PartialEq)]
pub struct MenuModel {
    items: Vec<MenuItem>,
    levels: Vec<Level>,
    metrics: MenuMetrics,
    /// The level the pointer rested on last, which [`MenuModel::settle`] acts on.
    hovered: Option<usize>,
}

impl MenuModel {
    /// The menu of `items`, open, with no item keyed.
    pub fn new(items: Vec<MenuItem>, metrics: MenuMetrics) -> MenuModel {
        MenuModel {
            items,
            levels: vec![Level::new(0)],
            metrics,
            hovered: None,
        }
    }

    pub fn items(&self) -> &[MenuItem] {
        &self.items
    }

    pub fn metrics(&self) -> MenuMetrics {
        self.metrics
    }

    /// How many sub-menus are open below the menu.
    pub fn depth(&self) -> usize {
        self.levels.len() - 1
    }

    /// The keyed item of level `level` (0 the menu itself).
    pub fn current(&self, level: usize) -> Option<usize> {
        self.levels.get(level).and_then(|level| level.current)
    }

    /// The keyed item of the deepest open level.
    pub fn keyed(&self) -> Option<&MenuItem> {
        let level = self.depth();
        let at = self.current(level)?;
        self.items_at(level).get(at)
    }

    /// The scroll of level `level`.
    pub fn scroll(&self, level: usize) -> f32 {
        self.levels.get(level).map_or(0.0, |level| level.scroll)
    }

    /// The items of open level `level`.
    pub fn items_at(&self, level: usize) -> &[MenuItem] {
        if level >= self.levels.len() {
            return &[];
        }
        let mut items = self.items.as_slice();
        for open in self.levels.iter().take(level + 1).skip(1) {
            items = items
                .get(open.from)
                .and_then(MenuItem::children)
                .unwrap_or_default();
        }
        items
    }

    /// The height level `level`'s rows show at, and whether they scroll.
    pub fn height(&self, level: usize) -> (f32, bool) {
        let metrics = self.metrics;
        menu_height(
            self.items_at(level),
            metrics.row,
            metrics.separator,
            metrics.max_rows(),
        )
    }

    /// The levels as they show, the menu itself first.
    pub fn shown(&self) -> Vec<ShownLevel<'_>> {
        (0..self.levels.len())
            .map(|level| {
                let items = self.items_at(level);
                let (height, scrolls) = self.height(level);
                let mut top = 0.0;
                let tops = items
                    .iter()
                    .map(|item| {
                        let at = top;
                        top += self.metrics.height_of(item);
                        at
                    })
                    .collect();
                ShownLevel {
                    items,
                    tops,
                    current: self.levels[level].current,
                    open: self.levels.get(level + 1).map(|below| below.from),
                    from: (level > 0).then(|| self.levels[level].from),
                    scroll: self.levels[level].scroll,
                    height,
                    scrolls,
                }
            })
            .collect()
    }

    /// The menu lays its panels out with `metrics` now: the scrolls stay within their panels.
    /// Where they changed (the window's height, or the theme's), the keyed items come into view
    /// again too; the same metrics again (each key and move lays the menu out) leave the wheel's
    /// scroll as it is.
    pub fn set_metrics(&mut self, metrics: MenuMetrics) {
        let changed = metrics != self.metrics;
        self.metrics = metrics;
        for level in 0..self.levels.len() {
            match self.levels[level].current {
                Some(at) if changed => self.reveal(level, at),
                _ => self.clamp_scroll(level),
            }
        }
    }

    /// The menu shows `items` now (the same menu in other words, or with other marks): the open
    /// levels, the keyed items and the scrolls stay where they still fit.
    pub fn set_items(&mut self, items: Vec<MenuItem>) {
        self.items = items;
        let mut kept = 1;
        while kept < self.levels.len() {
            let from = self.levels[kept].from;
            let opens = self
                .items_at(kept - 1)
                .get(from)
                .is_some_and(|item| item.enabled && item.children().is_some());
            if !opens {
                break;
            }
            kept += 1;
        }
        self.levels.truncate(kept);
        for level in 0..self.levels.len() {
            let count = self.items_at(level).len();
            let keyed = &mut self.levels[level].current;
            if keyed.is_some_and(|at| at >= count) {
                *keyed = None;
            }
            self.clamp_scroll(level);
        }
        if self.hovered.is_some_and(|level| level >= self.levels.len()) {
            self.hovered = None;
        }
    }

    /// What `key` does: it acts on the deepest open level.
    pub fn key(&mut self, key: MenuKey) -> MenuOutcome {
        let level = self.depth();
        match key {
            MenuKey::Down => self.step(level, true),
            MenuKey::Up => self.step(level, false),
            MenuKey::Home => {
                let first = self
                    .items_at(level)
                    .iter()
                    .position(MenuItem::is_selectable);
                self.go_to(level, first)
            }
            MenuKey::End => {
                let last = self
                    .items_at(level)
                    .iter()
                    .rposition(MenuItem::is_selectable);
                self.go_to(level, last)
            }
            MenuKey::Right => match self.keyed() {
                Some(item) if item.enabled && item.children().is_some() => self.open_keyed(),
                _ => MenuOutcome::Ignored,
            },
            MenuKey::Enter => match self.keyed() {
                Some(item) if !item.is_selectable() => MenuOutcome::Ignored,
                Some(item) if item.children().is_some() => self.open_keyed(),
                Some(item) => MenuOutcome::Activated(item.id.clone()),
                None => MenuOutcome::Ignored,
            },
            MenuKey::Left | MenuKey::Esc if level > 0 => self.close_deepest(),
            MenuKey::Left => MenuOutcome::Ignored,
            MenuKey::Esc => MenuOutcome::Dismissed,
            MenuKey::Char(typed) => {
                let items = self.items_at(level);
                let count = items.len();
                let start = self.levels[level].current.map_or(0, |at| at + 1);
                let found = (0..count)
                    .map(|step| (start + step) % count)
                    .find(|&at| items[at].is_selectable() && starts_with(&items[at].title, typed));
                match found {
                    Some(at) => self.go_to(level, Some(at)),
                    None => MenuOutcome::Ignored,
                }
            }
        }
    }

    /// The pointer is over row `row` of level `level`: it is keyed if it can be chosen, and
    /// nothing is otherwise. A sub-menu opens, and another closes, once it rests there
    /// ([`MenuModel::settle`]).
    pub fn hover(&mut self, level: usize, row: usize) -> MenuOutcome {
        let Some(item) = self.items_at(level).get(row) else {
            return MenuOutcome::Ignored;
        };
        let keyed = item.is_selectable().then_some(row);
        self.hovered = Some(level);
        if self.levels[level].current == keyed {
            return MenuOutcome::Ignored;
        }
        self.levels[level].current = keyed;
        MenuOutcome::Moved
    }

    /// The pointer has rested on the item it keyed last: a sub-menu open from another item of
    /// that level closes, and the item's own opens.
    pub fn settle(&mut self) -> MenuOutcome {
        let Some(level) = self.hovered.filter(|&level| level < self.levels.len()) else {
            return MenuOutcome::Ignored;
        };
        let current = self.levels[level].current;
        let mut outcome = MenuOutcome::Ignored;
        if self.levels.len() > level + 1 && Some(self.levels[level + 1].from) != current {
            self.levels.truncate(level + 1);
            outcome = MenuOutcome::Closed(level + 1);
        }
        if self.levels.len() == level + 1
            && let Some(at) = current
            && self.items_at(level)[at].children().is_some()
        {
            self.levels.push(Level::new(at));
            outcome = MenuOutcome::Opened(level + 1);
        }
        outcome
    }

    /// A click on row `row` of level `level`.
    pub fn click(&mut self, level: usize, row: usize) -> MenuOutcome {
        let Some(item) = self.items_at(level).get(row) else {
            return MenuOutcome::Ignored;
        };
        if !item.is_selectable() {
            return MenuOutcome::Ignored;
        }
        if item.children().is_none() {
            return MenuOutcome::Activated(item.id.clone());
        }
        self.levels[level].current = Some(row);
        if self
            .levels
            .get(level + 1)
            .is_some_and(|open| open.from == row)
        {
            self.levels.truncate(level + 2);
            return MenuOutcome::Ignored;
        }
        self.levels.truncate(level + 1);
        self.levels.push(Level::new(row));
        MenuOutcome::Opened(level + 1)
    }

    /// The wheel scrolled level `level`'s rows by `delta` (down for more than 0).
    pub fn wheel(&mut self, level: usize, delta: f32) -> MenuOutcome {
        let Some(was) = self.levels.get(level).map(|level| level.scroll) else {
            return MenuOutcome::Ignored;
        };
        self.levels[level].scroll = was + delta;
        self.clamp_scroll(level);
        if (self.levels[level].scroll - was).abs() < f32::EPSILON {
            MenuOutcome::Ignored
        } else {
            MenuOutcome::Moved
        }
    }

    /// Whether the keyed item of level `level` shows whole within its panel.
    pub fn keyed_in_view(&self, level: usize) -> bool {
        let Some(at) = self.current(level) else {
            return true;
        };
        let (top, bottom) = self.row_span(level, at);
        let scroll = self.scroll(level);
        let (height, _) = self.height(level);
        top >= scroll - 0.01 && bottom <= scroll + height + 0.01
    }

    fn step(&mut self, level: usize, down: bool) -> MenuOutcome {
        let items = self.items_at(level);
        let count = items.len();
        if count == 0 {
            return MenuOutcome::Ignored;
        }
        let found = (1..=count)
            .map(|step| match (self.levels[level].current, down) {
                (None, true) => step - 1,
                (None, false) => count - step,
                (Some(at), true) => (at + step) % count,
                (Some(at), false) => (at + count - step % count) % count,
            })
            .find(|&at| items[at].is_selectable());
        match found {
            Some(at) => self.go_to(level, Some(at)),
            None => MenuOutcome::Ignored,
        }
    }

    fn go_to(&mut self, level: usize, at: Option<usize>) -> MenuOutcome {
        let Some(at) = at else {
            return MenuOutcome::Ignored;
        };
        self.levels[level].current = Some(at);
        self.reveal(level, at);
        MenuOutcome::Moved
    }

    fn open_keyed(&mut self) -> MenuOutcome {
        let level = self.depth();
        let Some(at) = self.levels[level].current else {
            return MenuOutcome::Ignored;
        };
        self.levels.push(Level::new(at));
        MenuOutcome::Opened(level + 1)
    }

    fn close_deepest(&mut self) -> MenuOutcome {
        let level = self.depth();
        let closed = self.levels.pop().expect("a sub-menu is open");
        self.levels[level - 1].current = Some(closed.from);
        if self.hovered.is_some_and(|hovered| hovered >= level) {
            self.hovered = None;
        }
        MenuOutcome::Closed(level)
    }

    /// Where row `at` of level `level` starts and ends, from the top of the first.
    fn row_span(&self, level: usize, at: usize) -> (f32, f32) {
        let items = self.items_at(level);
        let top: f32 = items[..at]
            .iter()
            .map(|item| self.metrics.height_of(item))
            .sum();
        (top, top + self.metrics.height_of(&items[at]))
    }

    /// Scrolls level `level` the least that shows row `at` whole.
    fn reveal(&mut self, level: usize, at: usize) {
        let (top, bottom) = self.row_span(level, at);
        let (height, _) = self.height(level);
        let scroll = &mut self.levels[level].scroll;
        if top < *scroll {
            *scroll = top;
        } else if bottom > *scroll + height {
            *scroll = bottom - height;
        }
        self.clamp_scroll(level);
    }

    fn clamp_scroll(&mut self, level: usize) {
        let metrics = self.metrics;
        let items = self.items_at(level);
        let content = content_height(items, metrics.row, metrics.separator);
        let (height, _) = self.height(level);
        let most = (content - height).max(0.0);
        let scroll = &mut self.levels[level].scroll;
        *scroll = scroll.clamp(0.0, most);
    }
}

/// Whether `title` starts with `typed`: the same letter in either case, or a Hangul consonant
/// that its first syllable starts with.
pub fn starts_with(title: &str, typed: char) -> bool {
    let Some(first) = title.chars().next() else {
        return false;
    };
    if first.to_lowercase().eq(typed.to_lowercase()) {
        return true;
    }
    match (leading_consonant(first), consonant_index(typed)) {
        (Some(lead), Some(consonant)) => lead == consonant,
        _ => false,
    }
}

/// The first syllable of the Hangul block starts at U+AC00; 21 vowels × 28 endings follow each
/// of the 19 leading consonants.
const SYLLABLES: std::ops::RangeInclusive<u32> = 0xAC00..=0xD7A3;
const PER_LEAD: u32 = 21 * 28;

/// The leading consonants in the order of the syllables, as the compatibility jamo a keyboard
/// types: ㄱ ㄲ ㄴ ㄷ ㄸ ㄹ ㅁ ㅂ ㅃ ㅅ ㅆ ㅇ ㅈ ㅉ ㅊ ㅋ ㅌ ㅍ ㅎ.
const LEADS: [u32; 19] = [
    0x3131, 0x3132, 0x3134, 0x3137, 0x3138, 0x3139, 0x3141, 0x3142, 0x3143, 0x3145, 0x3146, 0x3147,
    0x3148, 0x3149, 0x314A, 0x314B, 0x314C, 0x314D, 0x314E,
];

/// The number of the leading consonant of Hangul syllable `c` (0 for ㄱ).
fn leading_consonant(c: char) -> Option<u32> {
    let code = u32::from(c);
    SYLLABLES
        .contains(&code)
        .then(|| (code - SYLLABLES.start()) / PER_LEAD)
}

/// The number of leading consonant `c`, typed as a compatibility jamo (ㄱ) or a conjoining one.
fn consonant_index(c: char) -> Option<u32> {
    let code = u32::from(c);
    if let Some(at) = LEADS.iter().position(|&lead| lead == code) {
        return u32::try_from(at).ok();
    }
    (0x1100..=0x1112).contains(&code).then(|| code - 0x1100)
}
