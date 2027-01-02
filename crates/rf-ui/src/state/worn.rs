//! The filter of the active pane by labels and tags: its part of the filter box's menu, and the chips beside
//! the box that say what is chosen. What it does to the rows is in [`crate::pane::WornFilter`].

use super::{AppState, Effect};
use crate::pane::{WornBy, WornFilter};
use crate::stickers::{Label, Tag, Wears};
use crate::words::{self, FilteredBy};

/// The id of the menu's item for whatever has a label or a tag, and how those for a label and a tag start.
const ANY: &str = "filter-worn-any";
const LABEL: &str = "filter-worn:label:";
const TAG: &str = "filter-worn:tag:";

/// The part of the filter box's menu about labels and tags.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WornMenu {
    /// Whatever has one is chosen.
    pub any: bool,
    /// The labels, then the tags, that items of the pane's list have or that are chosen.
    pub lines: Vec<WornLine>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WornLine {
    /// The id of its item ([`AppState::filter_by_worn`]).
    pub id: String,
    /// What it is called, and how many items have it.
    pub title: String,
    pub chosen: bool,
}

/// A chip beside the filter box: a label or a tag that the active pane's rows are filtered by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WornChip {
    pub text: String,
    /// What a screen reader says for it.
    pub says: String,
    /// What its button does.
    pub drops: String,
}

fn id_of(what: &WornBy) -> String {
    match what {
        WornBy::Any => ANY.to_owned(),
        WornBy::One(Wears::Label(label)) => format!("{LABEL}{}", label.key()),
        WornBy::One(Wears::Tag(tag)) => format!("{TAG}{}", tag.text()),
    }
}

impl AppState {
    /// What the filter box's menu has about labels and tags: those of the active pane's list, each with the
    /// number of its items, and those chosen that no item has any more, so that they can be taken off.
    pub fn worn_menu(&self) -> WornMenu {
        let tab = self.tab(self.active);
        let lines = self.worn_lines().into_iter().map(|(what, items)| WornLine {
            id: id_of(&what),
            title: tab.worn().say(&what, |by| match by {
                FilteredBy::Any => String::new(),
                FilteredBy::Label(name) | FilteredBy::Tag(name) => {
                    words::filter_menu_item(name, items)
                }
            }),
            chosen: tab.worn_filter().has(&what),
        });
        WornMenu {
            any: tab.worn_filter().any,
            lines: lines.collect(),
        }
    }

    /// The labels, then the tags, of the active pane's list or of its filter.
    fn worn_lines(&self) -> Vec<(WornBy, usize)> {
        let tab = self.tab(self.active);
        let here = tab.worn_here();
        let is_here = |what: &WornBy| {
            here.iter()
                .any(|(one, _)| *what == WornBy::One(one.clone()))
        };
        let gone: Vec<WornBy> = tab
            .worn_filter()
            .chosen()
            .filter(|what| *what != WornBy::Any && !is_here(what))
            .collect();
        let here = here
            .into_iter()
            .map(|(what, items)| (WornBy::One(what), items));
        let mut lines: Vec<(WornBy, usize)> =
            here.chain(gone.into_iter().map(|what| (what, 0))).collect();
        // The labels stay in their order, and the tags by their names.
        lines.sort_by(|(one, _), (other, _)| match (one, other) {
            (WornBy::One(one), WornBy::One(other)) => one.cmp(other),
            _ => std::cmp::Ordering::Equal,
        });
        lines
    }

    /// The menu of the filter box chose the item `id`: the active pane's rows are filtered by what it is for
    /// too, or no longer when they were, and the box takes the keys again. `None` for an item of something
    /// else.
    pub fn filter_by_worn(&mut self, id: &str) -> Option<Vec<Effect>> {
        let what = if id == ANY {
            Some(WornBy::Any)
        } else if let Some(key) = id.strip_prefix(LABEL) {
            Label::of_key(key).map(|label| WornBy::One(Wears::Label(label)))
        } else {
            Tag::read(id.strip_prefix(TAG)?).map(|tag| WornBy::One(Wears::Tag(tag)))
        };
        let tab = self.tab(self.active);
        let is_shown = |what: &WornBy| match what {
            WornBy::Any => true,
            WornBy::One(one) => tab.worn_filter().has(what) || tab.is_worn_here(one),
        };
        let Some(what) = what.filter(is_shown) else {
            // It went while the menu showed.
            return Some(Vec::new());
        };
        let mut effects = self.turn_worn(what);
        effects.push(Effect::FocusFilter);
        Some(effects)
    }

    /// The chips beside the filter box.
    pub fn worn_chips(&self) -> Vec<WornChip> {
        let tab = self.tab(self.active);
        let chip = |what: WornBy| {
            tab.worn().say(&what, |by| WornChip {
                text: by.chip(),
                says: by.says(),
                drops: by.drops(),
            })
        };
        tab.worn_filter().chosen().map(chip).collect()
    }

    /// The button of chip `index` was pressed: the rows are no longer filtered by what it is for.
    pub fn drop_worn_chip(&mut self, index: usize) -> Vec<Effect> {
        let chosen = self.tab(self.active).worn_filter().chosen().nth(index);
        chosen.map_or_else(Vec::new, |what| self.turn_worn(what))
    }

    fn turn_worn(&mut self, what: WornBy) -> Vec<Effect> {
        // As the text of the filter does.
        self.rename_walk = None;
        let tab = self.tab_mut(self.active);
        let mut filter = tab.worn_filter().clone();
        filter.toggle(what);
        tab.set_worn_filter(filter);
        self.to_cursor()
    }

    /// Esc in the filter box: the active pane shows all its rows, whatever their names, labels and tags are.
    pub fn filter_cleared(&mut self) -> Vec<Effect> {
        let tab = self.tab_mut(self.active);
        tab.set_worn_filter(WornFilter::default());
        self.filter_edited("")
    }

    /// The list of the active pane scrolls to its cursor.
    pub(super) fn to_cursor(&self) -> Vec<Effect> {
        let side = self.active;
        let row = self.tab(side).selection().cursor().unwrap_or(0);
        vec![Effect::ScrollTo { side, row }]
    }
}
