//! The two windows about labels and tags: 태그 달기 ([`TagForm`], META-02) and 라벨 이름 바꾸기 ([`LabelNames`],
//! META-01). What they ask for is done once, by their button, and is one step for an undo; the names of the
//! labels are not, for no item changes with them.
//!
//! The first shows what the items chosen have by then. What is not touched in it stays as it is, on each item
//! for itself: a tag that only some have, and what was given to them elsewhere while it showed.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::sync::Arc;

use rf_core::VPath;
use rf_jobs::JobReport;
use rf_vfs::{NameFolding, fold_name};

use super::stickers::Giving;
use super::wearing::by_folder;
use super::{AppState, Effect, Moved, StickerWork};
use crate::dialogs::Modal;
use crate::stickers::past::Said;
use crate::stickers::{
    BadTag, Change, LONGEST_LABEL_NAME, Label, LabelChange, MOST_TAGS, Sticker, Stickers, Tag,
    Targets, is_comma,
};

/// The most tags that are offered below the field.
pub(super) const MOST_OFFERS: usize = 5;

/// How many of the items a tag is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spread {
    All,
    /// Only some have it, and it stays so unless it is touched.
    Some,
    /// It is to be taken off.
    Taken,
}

/// Why what is typed gives no tag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TagProblem {
    /// It has more than [`LONGEST_TAG`](crate::stickers::LONGEST_TAG) characters.
    TooLong,
    /// An item can have no more than [`MOST_TAGS`].
    TooMany,
}

/// What a key or a click does in the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TagKey {
    /// Enter: the tag that is keyed or typed is given; with nothing typed the window is done.
    Add,
    /// Backspace in an empty field: the last tag goes.
    Back,
    /// The tag offered before or after the keyed one is keyed.
    Up,
    Down,
    /// A click on the chip with this number: its tag goes, comes back, or goes to all.
    Toggle(usize),
    /// A click on the tag offered with this number.
    Offer(usize),
}

/// What 태그 달기 shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagForm {
    /// How many items it is about.
    pub items: usize,
    /// The tags of the items, those that only some have too, and those that were added here.
    pub chips: Vec<(Tag, Spread)>,
    /// What is in the field.
    pub text: String,
    /// The tags below the field: those that are used, the most used first, as far as they have what is typed.
    pub offers: Vec<Tag>,
    /// The one of them that is keyed.
    pub at: Option<usize>,
    pub problem: Option<TagProblem>,
    /// Another number each time that `text` was changed here and not by the keys: the field takes it then.
    pub takes: i32,
    targets: Arc<Vec<Targets>>,
    /// The chips as the window opened.
    had: Vec<(Tag, Spread)>,
    /// The tags that are used anywhere, the most used first.
    used: Arc<[Tag]>,
}

impl TagForm {
    /// About the items `targets`, each of which wears what `worn` gives for it, where `all` are known.
    pub(super) fn new<'s>(
        targets: Vec<Targets>,
        worn: impl Iterator<Item = Option<&'s Sticker>>,
        all: &Stickers,
    ) -> TagForm {
        let mut chips = Vec::new();
        let mut places: HashMap<&Tag, usize> = HashMap::new();
        for tag in worn.flatten().flat_map(|sticker| &sticker.tags) {
            let at = *places.entry(tag).or_insert_with(|| {
                chips.push((tag.clone(), 0));
                chips.len() - 1
            });
            chips[at].1 += 1;
        }
        let items = targets.iter().map(|one| one.names.len()).sum();
        let spread = |count| {
            if count == items {
                Spread::All
            } else {
                Spread::Some
            }
        };
        let chips: Vec<(Tag, Spread)> = chips
            .into_iter()
            .map(|(tag, count)| (tag, spread(count)))
            .collect();
        let mut form = TagForm {
            items,
            had: chips.clone(),
            chips,
            text: String::new(),
            offers: Vec::new(),
            at: None,
            problem: None,
            takes: 0,
            targets: Arc::new(targets),
            used: most_used(all).into(),
        };
        form.offer();
        form
    }

    /// The name of the one item; `None` for several.
    pub fn only(&self) -> Option<&OsStr> {
        let first = self.targets.first()?.names.first()?;
        (self.items == 1).then_some(first.0.as_os_str())
    }

    /// The items are where the job of `report` has put them.
    pub(super) fn follow(&mut self, report: &JobReport) {
        let paths = self.targets.iter().flat_map(|one| {
            let path = |(name, dir): &(OsString, bool)| Some((one.folder.join(name).ok()?, *dir));
            one.names.iter().filter_map(path)
        });
        let mut items: Vec<(VPath, bool)> = paths.collect();
        let moved = Moved::items(report, items.iter().map(|(path, _)| path));
        if moved.is_empty() {
            return;
        }
        for (path, _) in &mut items {
            let now = moved.now(path).filter(|now| now.as_local().is_some());
            if let Some(now) = now.cloned() {
                *path = now;
            }
        }
        self.targets = Arc::new(by_folder(items.into_iter()));
    }

    /// Offers what is used and has what is typed, but what all items have already.
    fn offer(&mut self) {
        let typed = typed(&self.text);
        let given = |tag: &Tag| {
            let mut chips = self.chips.iter();
            chips.any(|(chip, spread)| chip == tag && *spread == Spread::All)
        };
        let offers = self
            .used
            .iter()
            .filter(|tag| tag.has(&typed) && !given(tag));
        self.offers = offers.take(MOST_OFFERS).cloned().collect();
        self.at = None;
    }

    fn edit(&mut self, text: &str) {
        text.clone_into(&mut self.text);
        self.problem = None;
        // What is before a comma is done.
        if let Some((before, last)) = text.rsplit_once(is_comma)
            && self.add_typed(before)
        {
            last.trim_start().clone_into(&mut self.text);
            self.takes = self.takes.wrapping_add(1);
        }
        self.offer();
    }

    /// Gives the tags of `text` to all items. `false`, and none is, when one of them cannot be.
    fn add_typed(&mut self, text: &str) -> bool {
        let mut tags = Vec::new();
        for part in text.split(is_comma) {
            match Tag::new(part) {
                Ok(tag) => tags.push(tag),
                Err(BadTag::Empty) => {}
                Err(BadTag::TooLong) => {
                    self.problem = Some(TagProblem::TooLong);
                    return false;
                }
            }
        }
        self.add(tags)
    }

    fn add(&mut self, tags: Vec<Tag>) -> bool {
        let mut chips = self.chips.clone();
        for tag in tags {
            if let Some((_, spread)) = chips.iter_mut().find(|(chip, _)| *chip == tag) {
                *spread = Spread::All;
            } else {
                // As it is written elsewhere.
                let known = self.used.iter().find(|used| **used == tag);
                chips.push((known.cloned().unwrap_or(tag), Spread::All));
            }
        }
        let of_all = chips.iter().filter(|(_, spread)| *spread == Spread::All);
        if of_all.count() > MOST_TAGS {
            self.problem = Some(TagProblem::TooMany);
            return false;
        }
        self.chips = chips;
        self.problem = None;
        true
    }

    /// Gives what is in the field, which is empty then. `false` when that cannot be.
    fn add_text(&mut self) -> bool {
        let text = std::mem::take(&mut self.text);
        if !self.add_typed(&text) {
            self.text = text;
            return false;
        }
        self.cleared();
        true
    }

    /// The field is empty now.
    fn cleared(&mut self) {
        self.text.clear();
        self.takes = self.takes.wrapping_add(1);
        self.offer();
    }

    /// Gives the offer `at` in the place of what is in the field. `false` when that cannot be.
    fn take_offer(&mut self, at: usize) -> bool {
        let tag = self.offers.get(at).cloned();
        let added = tag.is_some_and(|tag| self.add(vec![tag]));
        if added {
            self.cleared();
        }
        added
    }

    /// Gives the offer that the arrows chose, or what is in the field. `false` when that cannot be.
    fn take_keyed(&mut self) -> bool {
        match self.at {
            Some(at) => self.take_offer(at),
            None => self.add_text(),
        }
    }

    /// The tag of chip `at` goes, and with the next click is what it was; one that only some have goes to all
    /// first.
    fn toggle(&mut self, at: usize) {
        let Some((tag, spread)) = self.chips.get_mut(at) else {
            return;
        };
        let had = self.had.iter().find(|(had, _)| had == tag);
        match (had.map(|(_, had)| *had), *spread) {
            (None, _) => {
                self.chips.remove(at);
            }
            (Some(had), Spread::Taken) => *spread = had,
            (Some(Spread::Some), Spread::Some) => *spread = Spread::All,
            (Some(_), _) => *spread = Spread::Taken,
        }
        self.problem = None;
        self.offer();
    }

    /// The offer `by` from the keyed one is keyed, and none beyond the ends.
    fn step(&mut self, down: bool) {
        let count = self.offers.len();
        self.at = match (self.at, down) {
            (None, true) => (count > 0).then_some(0),
            (None, false) => count.checked_sub(1),
            (Some(at), true) => (at + 1 < count).then_some(at + 1),
            (Some(at), false) => at.checked_sub(1),
        };
    }

    /// What it asks for; `None` when nothing was touched.
    fn change(&self) -> Option<Change> {
        let had = |tag: &Tag| {
            self.had
                .iter()
                .any(|one| *one == (tag.clone(), Spread::All))
        };
        let with = |wanted: Spread| {
            let chips = self.chips.iter();
            chips.filter_map(move |(tag, spread)| (*spread == wanted).then_some(tag))
        };
        let change = Change {
            label: LabelChange::Keep,
            add: with(Spread::All).filter(|tag| !had(tag)).cloned().collect(),
            drop: with(Spread::Taken).cloned().collect(),
        };
        (change != Change::default()).then_some(change)
    }
}

/// The tags that are used anywhere, the most used first, and of those used as often in the order of their names.
pub(super) fn most_used(all: &Stickers) -> Vec<Tag> {
    let used = all.used();
    let mut tags: Vec<(&Tag, usize)> = used.tags().collect();
    tags.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    tags.into_iter().map(|(tag, _)| tag.clone()).collect()
}

/// What tags are looked for by, when `text` is in the field.
pub(super) fn typed(text: &str) -> String {
    let text = text.trim_start_matches(|c: char| c == '#' || c.is_whitespace());
    fold_name(OsStr::new(text.trim_end()), NameFolding::CaseAndForm)
}

/// What 라벨 이름 바꾸기 shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LabelNames {
    /// What is in the seven fields, in the order of [`Label::ALL`].
    pub texts: [String; 7],
    /// What the labels were called as the window opened; empty for one without a name.
    pub had: [String; 7],
}

impl LabelNames {
    fn new(all: &Stickers) -> LabelNames {
        let had = Label::ALL.map(|label| all.label_name(label).unwrap_or_default().to_owned());
        LabelNames {
            texts: had.clone(),
            had,
        }
    }

    /// Whether the name in the field of `label` is too long. One that it had before may stay.
    pub fn is_wrong(&self, label: Label) -> bool {
        let at = label as usize;
        let name = self.texts[at].trim();
        name.chars().count() > LONGEST_LABEL_NAME && self.texts[at] != self.had[at]
    }

    pub fn can_confirm(&self) -> bool {
        !Label::ALL.iter().any(|label| self.is_wrong(*label))
    }

    /// The names that were changed here; `None` for that of the color.
    fn changed(&self) -> Vec<(Label, Option<String>)> {
        let name = |label: Label| {
            let text = self.texts[label as usize].trim();
            (!text.is_empty()).then(|| text.to_owned())
        };
        let changed = |label: &Label| self.texts[*label as usize] != self.had[*label as usize];
        let labels = Label::ALL.into_iter().filter(changed);
        labels.map(|label| (label, name(label))).collect()
    }
}

impl AppState {
    fn tag_form(&mut self) -> Option<&mut TagForm> {
        match &mut self.modal {
            Some(Modal::Tags(form)) => Some(form),
            _ => None,
        }
    }

    /// The text in the field of 태그 달기 is `text`. A comma ends a tag.
    pub fn tags_edited(&mut self, text: &str) {
        if let Some(form) = self.tag_form() {
            form.edit(text);
        }
    }

    /// A key or a click in 태그 달기.
    pub fn tag_key(&mut self, key: TagKey) -> Vec<Effect> {
        let Some(form) = self.tag_form() else {
            return Vec::new();
        };
        match key {
            TagKey::Add => {
                if form.at.is_none() && form.text.trim().is_empty() {
                    return self.tags_confirmed();
                }
                form.take_keyed();
            }
            TagKey::Back => {
                let there = |(_, spread): &(Tag, Spread)| *spread == Spread::All;
                if form.text.is_empty()
                    && let Some(at) = form.chips.iter().rposition(there)
                {
                    form.toggle(at);
                }
            }
            TagKey::Up | TagKey::Down => form.step(key == TagKey::Down),
            TagKey::Toggle(at) => form.toggle(at),
            TagKey::Offer(at) => {
                form.take_offer(at);
            }
        }
        Vec::new()
    }

    /// The button of 태그 달기: what was touched is done to all its items at once, with the offer that is
    /// chosen or what is still in the field. While that cannot be given, the window stays.
    pub fn tags_confirmed(&mut self) -> Vec<Effect> {
        let Some(form) = self.tag_form() else {
            return Vec::new();
        };
        if !form.take_keyed() {
            return Vec::new();
        }
        let (targets, change) = (Arc::clone(&form.targets), form.change());
        self.close();
        let Some(change) = change else {
            return Vec::new();
        };
        self.give(targets, change, Said::Tags)
    }

    pub(super) fn open_label_names(&mut self) -> Vec<Effect> {
        let names = LabelNames::new(&self.stickers);
        self.open(Modal::LabelNames(Box::new(names)));
        Vec::new()
    }

    /// The field of `label` in 라벨 이름 바꾸기 changed to `text`.
    pub fn label_name_edited(&mut self, label: Label, text: &str) {
        if let Some(Modal::LabelNames(names)) = &mut self.modal {
            text.clone_into(&mut names.texts[label as usize]);
        }
    }

    /// The button of 라벨 이름 바꾸기. While a name is too long, the window stays.
    pub fn label_names_confirmed(&mut self) -> Vec<Effect> {
        let Some(Modal::LabelNames(names)) = &self.modal else {
            return Vec::new();
        };
        if !names.can_confirm() {
            return Vec::new();
        }
        let changed = names.changed();
        self.close();
        if changed.is_empty() {
            return Vec::new();
        }
        vec![Effect::Stickers(StickerWork::Name(changed))]
    }

    pub(super) fn give(
        &mut self,
        targets: Arc<Vec<Targets>>,
        change: Change,
        what: Said,
    ) -> Vec<Effect> {
        // What an undo undoes is another thing from now on.
        self.toast = None;
        vec![Effect::Stickers(StickerWork::Give(Giving {
            targets,
            change,
            what,
            order: self.history.order,
            at: None,
        }))]
    }
}
