//! The search window (찾기…, FIND-02) from the state's side: it opens for the folder of a pane,
//! starting with what the filter box holds, or with the conditions of the search the pane shows
//! (조건 바꾸기), or with those of the last search of this run; and 찾기 lists what it finds in the
//! tab (`pane::deep`, [`Asked::Search`]). What the fields mean is [`crate::search`]'s, and the tags that are
//! offered for theirs are [`super::tag_words`]'.

use std::sync::Arc;

use jiff::tz::TimeZone;

use super::menu::MenuItem;
use super::tag_form::most_used;
use super::{AppState, Effect, OfferKey, TagWords};
use crate::dialogs::{Modal, SearchDialog};
use crate::format::shell_place_at;
use crate::pane::{Asked, Deep};
use crate::search::{SearchField, SearchForm, SearchLabel};
use crate::words::{self, Blocked};

/// What the search window works with.
#[derive(Debug, Default)]
pub(super) struct SearchWork {
    /// The fields of the last search, which the next window starts with. They are kept as long as
    /// the app runs.
    last: Option<SearchForm>,
    /// How many times the window's fields were given to it ([`SearchDialog::serial`]).
    serial: i32,
    /// The user's time zone, once known.
    zone: Option<TimeZone>,
}

impl AppState {
    /// The days the search window is told are those of `zone`, the user's, which a worker has
    /// looked up; until then they are those of UTC.
    pub fn set_time_zone(&mut self, zone: TimeZone) {
        self.search.zone = Some(zone);
    }

    /// The user's time zone, or UTC until it is known.
    pub fn time_zone(&self) -> TimeZone {
        self.search.zone.clone().unwrap_or(TimeZone::UTC)
    }

    /// 찾기… (Ctrl+Shift+F, ⌥⌘F): the search window for the folder of pane `side`. The trash,
    /// 내 PC and a collection are no folders: a notice says so.
    pub(super) fn open_search(&mut self, side: usize) -> Vec<Effect> {
        if let Some(refused) = self
            .blocked_here(side, Blocked::Search)
            .or_else(|| self.blocked_in_gathered(side, Blocked::Search))
        {
            return refused;
        }
        let tab = self.tab(side);
        let form = if let Some(Asked::Search(search)) = tab.deep().map(Deep::asked) {
            search.form.clone()
        } else {
            let mut form = self.search.last.clone().unwrap_or(self.empty_search());
            if !tab.name_filter().is_empty() {
                tab.name_filter().clone_into(&mut form.name);
                form.name_by = self.filter_by;
            }
            form
        };
        let (id, folder) = (tab.id(), tab.location().clone());
        self.search.serial += 1;
        let (serial, zone) = (self.search.serial, self.time_zone());
        let tags = TagWords::new(most_used(&self.stickers).into());
        let dialog = SearchDialog::new((side, id), folder, form, serial, zone, tags);
        self.open(Modal::Search(Box::new(dialog)));
        Vec::new()
    }

    /// The fields with nothing in them; a name is written as in the filter box.
    fn empty_search(&self) -> SearchForm {
        SearchForm {
            name_by: self.filter_by,
            ..SearchForm::default()
        }
    }

    /// The text of the window's field `field` changed to `text`.
    pub fn search_edited(&mut self, field: SearchField, text: &str) {
        if let Some(Modal::Search(dialog)) = &mut self.modal {
            dialog.edit(field, text);
        }
    }

    /// An input method composes `letters` in the field of the tags, at the byte `at` of its text.
    pub fn search_composed(&mut self, letters: &str, at: usize) {
        if let Some(Modal::Search(dialog)) = &mut self.modal {
            dialog.words.composed(&dialog.form.tags, letters, at);
        }
    }

    /// A key or a click of the window is about the tags that it offers.
    pub fn search_offer(&mut self, key: OfferKey) {
        if let Some(Modal::Search(dialog)) = &mut self.modal {
            dialog.offer_key(key);
        }
    }

    /// What `label` of the window is called now.
    pub fn search_label_name(&self, label: SearchLabel) -> String {
        words::search_label(label, |label| self.stickers.label_name(label))
    }

    /// The labels that the window can ask for, as its menu: the name of each is its place in
    /// [`SearchLabel::all`].
    pub(crate) fn search_labels(&self) -> Vec<MenuItem> {
        let Some(Modal::Search(dialog)) = &self.modal else {
            return Vec::new();
        };
        let items = SearchLabel::all().enumerate().map(|(at, label)| {
            let item = MenuItem::item(at.to_string(), self.search_label_name(label));
            let item = item.checked_if(dialog.form.label == label);
            match label {
                SearchLabel::Is(label) => item.with_swatch(label),
                SearchLabel::Any | SearchLabel::Some => item,
            }
        });
        let mut items: Vec<MenuItem> = items.collect();
        items.insert(2, MenuItem::separator());
        items
    }

    /// A choice of the window changed, as `change` does it.
    pub fn search_changed(&mut self, change: impl FnOnce(&mut SearchForm)) {
        if let Some(Modal::Search(dialog)) = &mut self.modal {
            dialog.change(change);
        }
    }

    /// 조건 지우기: every field of the window is as when nothing was searched for yet.
    pub fn search_cleared(&mut self) {
        let empty = self.empty_search();
        if let Some(Modal::Search(dialog)) = &mut self.modal {
            self.search.serial += 1;
            dialog.fill(empty, self.search.serial);
        }
    }

    /// 찾기 (or Enter) in the window: it closes, and the tab it was opened for lists what the
    /// search finds below its folder, with its filter box empty. Fields that ask for nothing keep
    /// it open.
    pub fn search_confirmed(&mut self) -> Vec<Effect> {
        let Some(Modal::Search(dialog)) = &mut self.modal else {
            return Vec::new();
        };
        let Some(search) = dialog.search() else {
            return Vec::new();
        };
        let (side, tab) = (dialog.side, dialog.tab);
        self.search.last = Some(search.form.clone());
        self.close();
        let Some(index) = self.panes[side].position(tab) else {
            return Vec::new();
        };
        let tab = &mut self.panes[side].tabs_mut()[index];
        if shell_place_at(tab.location()).is_some() {
            return Vec::new();
        }
        vec![Effect::Load(tab.show_deep(Asked::Search(Arc::new(search))))]
    }

    /// 조건 바꾸기 in the strip above what a search found: the window with that search's conditions.
    pub fn deep_change(&mut self, side: usize) -> Vec<Effect> {
        if !self.deep_can(side) || !matches!(self.asked(side), Some(Asked::Search(_))) {
            return Vec::new();
        }
        self.open_search(side)
    }

    /// What pane `side` lists of what is below its folder.
    fn asked(&self, side: usize) -> Option<&Asked> {
        self.tab(side).deep().map(Deep::asked)
    }
}
