//! The labels and tags ([`crate::stickers`]) as a window knows them, how the user gives them and takes them
//! off ([`StickerAsk`]; the windows that ask for more are in [`super::tag_form`]), and what Ctrl+Z and Ctrl+Y
//! do next: the last thing that was done, be it a change of a collection, one of labels and tags, or a job.
//!
//! The windows of the app have the labels and tags in common, and each hears of every change
//! ([`AppState::set_stickers`]). None is made here, since their file may still be read, or a worker take them
//! along with the files of a job: the window asks for it ([`Effect::Stickers`], [`Effect::TurnStickers`]), and
//! hears how it went ([`AppState::stickers_given`], [`AppState::stickers_turned`]).

use std::collections::HashMap;
use std::collections::hash_map::Entry as Slot;
use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;

use rf_core::{Entry, EntryKind, VPath};
use rf_jobs::HistoryOrder;

use super::tag_form::{TagForm, most_used};
use super::{AppState, Effect};
use crate::dialogs::Modal;
use crate::keys::Command;
use crate::stickers::past::{Said, Turned};
use crate::stickers::{Change, Changed, Label, LabelChange, Stickers, Tag, Targets, Wears};
use crate::words::{self, Blocked};

/// How many of the tags that are used most 라벨과 태그 ▸ has.
const MENU_TAGS: usize = 5;

/// What an item of 라벨과 태그 ▸ asks for, or a key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StickerAsk {
    /// The label goes to what is chosen, or off it when all of it has it; `None` takes any off.
    Label(Option<Label>),
    /// So does the tag.
    Tag(Tag),
    /// 태그 달기….
    EditTags,
    /// 라벨 이름 바꾸기….
    NameLabels,
}

impl StickerAsk {
    /// What the menu's item `id` asks for; `None` for an item of something else.
    pub fn of(id: &str) -> Option<StickerAsk> {
        Some(match id {
            "label-off" => StickerAsk::Label(None),
            "tags" => StickerAsk::EditTags,
            "label-names" => StickerAsk::NameLabels,
            _ => match id.split_once(':')? {
                ("label", key) => StickerAsk::Label(Some(Label::of_key(key)?)),
                ("tag", text) => StickerAsk::Tag(Tag::new(text).ok()?),
                _ => return None,
            },
        })
    }

    /// The id of the menu's item that asks for it.
    pub fn id(&self) -> String {
        match self {
            StickerAsk::Label(Some(label)) => format!("label:{}", label.key()),
            StickerAsk::Label(None) => "label-off".to_owned(),
            StickerAsk::Tag(tag) => format!("tag:{}", tag.text()),
            StickerAsk::EditTags => "tags".to_owned(),
            StickerAsk::NameLabels => "label-names".to_owned(),
        }
    }
}

/// What a window asks to be done to the labels and tags that all have in common.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StickerWork {
    /// Then call [`AppState::stickers_given`].
    Give(Giving),
    /// These labels get these names; `None` for that of the color.
    Name(Vec<(Label, Option<String>)>),
}

/// A change of what items wear that the user wants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Giving {
    pub targets: Arc<Vec<Targets>>,
    pub change: Change,
    /// What an undo of it is called.
    pub what: Said,
    /// The engine's history as it was asked for.
    pub order: HistoryOrder,
}

/// What 라벨과 태그 ▸ of a pane offers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StickerMenu {
    /// What the labels are called, in the order of [`Label::ALL`], and whether all that is chosen has it.
    pub labels: Vec<(String, bool)>,
    /// Something chosen has a label.
    pub labelled: bool,
    /// The tags that are used most, and whether all that is chosen has them.
    pub tags: Vec<(Tag, bool)>,
}

/// What an undo undoes next, or a redo does again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ToTurn {
    /// The change of a collection with this number.
    Collection(u64),
    /// A change of labels or tags: what it is called, and its stamp.
    Stickers(Said, u64),
    Job,
}

impl AppState {
    /// The labels and tags of all items, as this window knows them.
    pub fn stickers(&self) -> &Arc<Stickers> {
        &self.stickers
    }

    /// They are `stickers` from now on, in all windows.
    pub fn set_stickers(&mut self, stickers: Arc<Stickers>) {
        self.stickers = stickers;
    }

    /// Whether something that the user wants done to them is not done yet, in any window: it waits for its
    /// turn, or a worker is at it. Nobody knows until then what an undo undoes next.
    pub fn set_stickers_wait(&mut self, wait: bool) {
        self.stickers_wait = wait;
    }

    /// What Ctrl+Z undoes now: the last thing that was done, when it can be.
    pub(super) fn to_undo(&self) -> Option<ToTurn> {
        let order = self.history.order;
        let collection = self.collections.step_to_undo(order);
        let collection = collection.map(|step| (step.stamp, ToTurn::Collection(step.id)));
        let stickers = self.stickers.step_to_undo(order);
        let stickers = stickers.map(|step| (step.stamp, ToTurn::Stickers(step.what, step.stamp)));
        let job = self.can_undo_job().then_some(ToTurn::Job);
        later(collection, stickers).or(job)
    }

    /// What Ctrl+Y does again now: what was undone last, when nothing new was done since.
    pub(super) fn to_redo(&self) -> Option<ToTurn> {
        let order = self.history.order;
        let newest = self.stickers.newest_step();
        let collection = self.collections.step_to_redo(order);
        let collection = collection.filter(|step| step.stamp > newest);
        let collection = collection.map(|step| (step.stamp, ToTurn::Collection(step.id)));
        let newest = self.collections.newest_step();
        let stickers = self.stickers.step_to_redo(order);
        let stickers = stickers.filter(|step| step.stamp > newest);
        let stickers = stickers.map(|step| (step.stamp, ToTurn::Stickers(step.what, step.stamp)));
        let job = self.can_redo_job().then_some(ToTurn::Job);
        later(collection, stickers).or(job)
    }

    /// What an undo is called now, when it is of labels or tags.
    pub fn undoes(&self) -> Option<Said> {
        match self.to_undo()? {
            ToTurn::Stickers(what, _) => Some(what),
            ToTurn::Collection(_) | ToTurn::Job => None,
        }
    }

    /// Asks that the last change of labels and tags, which has the number `stamp`, is undone, or the one that
    /// was undone last done `again`.
    pub(super) fn turn_stickers(&mut self, again: bool, stamp: u64) -> Vec<Effect> {
        self.toast = None;
        let order = self.history.order;
        vec![Effect::TurnStickers {
            again,
            order,
            stamp,
        }]
    }

    /// What is known of the labels and tags of what is chosen in pane `side`, for its menu; `None` where
    /// nothing can have one, or nothing is chosen that is there.
    pub fn sticker_menu(&self, side: usize) -> Option<StickerMenu> {
        if self.shell_place_of(side).is_some() || self.in_archive(side) {
            return None;
        }
        let worn = self.tab(side).worn();
        let chosen: Vec<_> = self
            .labelled_rows(side)
            .ok()?
            .map(|row| worn.of(row))
            .collect();
        if chosen.is_empty() {
            return None;
        }
        let all_wear = |what: &Wears| {
            let mut each = chosen.iter();
            each.all(|sticker| sticker.is_some_and(|sticker| sticker.wears(what)))
        };
        let label = |label: Label| {
            let name = words::label_name(label, self.stickers.label_name(label));
            (name, all_wear(&Wears::Label(label)))
        };
        let tags = most_used(&self.stickers).into_iter().take(MENU_TAGS);
        let tag = |tag: Tag| {
            let all = all_wear(&Wears::Tag(tag.clone()));
            (tag, all)
        };
        Some(StickerMenu {
            labels: Label::ALL.map(label).into(),
            labelled: chosen
                .iter()
                .flatten()
                .any(|sticker| sticker.label.is_some()),
            tags: tags.map(tag).collect(),
        })
    }

    /// The keys of the labels and tags, in pane `side`.
    pub(super) fn sticker_key(&mut self, side: usize, command: &Command) -> Vec<Effect> {
        let ask = match command {
            Command::GiveLabel(label) => StickerAsk::Label(Some(*label)),
            Command::TakeLabelOff => StickerAsk::Label(None),
            _ => StickerAsk::EditTags,
        };
        self.sticker_ask(side, ask)
    }

    /// Does what `ask` asks for to what is chosen in pane `side`. A notice says why where nothing can have a
    /// label.
    pub fn sticker_ask(&mut self, side: usize, ask: StickerAsk) -> Vec<Effect> {
        if self.modal.is_some() || self.quitting {
            return Vec::new();
        }
        if ask == StickerAsk::NameLabels {
            return self.open_label_names();
        }
        if let Some(refused) = self.blocked_here(side, Blocked::Sticker) {
            return refused;
        }
        let targets = match self.sticker_targets(side) {
            Ok(targets) if targets.is_empty() => return Vec::new(),
            Ok(targets) => targets,
            Err(why) => return vec![Effect::Notice(why)],
        };
        let (change, what) = match ask {
            StickerAsk::Label(label) => {
                let label = label.map_or(LabelChange::TakeOff, LabelChange::Toggle);
                let change = Change {
                    label,
                    ..Change::default()
                };
                (change, Said::Label)
            }
            StickerAsk::Tag(tag) => (self.turn_tag(side, tag), Said::Tags),
            StickerAsk::EditTags | StickerAsk::NameLabels => {
                let worn = self.tab(side).worn();
                let rows = self.labelled_rows(side).into_iter().flatten();
                let form = TagForm::new(targets, rows.map(|row| worn.of(row)), &self.stickers);
                self.open(Modal::Tags(Box::new(form)));
                return Vec::new();
            }
        };
        self.give(Arc::new(targets), change, what)
    }

    /// `tag` goes to what is chosen in pane `side`, or off it when all of it has it.
    fn turn_tag(&self, side: usize, tag: Tag) -> Change {
        let wears = Wears::Tag(tag.clone());
        let worn = self.tab(side).worn();
        let mut rows = self.labelled_rows(side).into_iter().flatten();
        if rows.all(|row| worn.of(row).is_some_and(|sticker| sticker.wears(&wears))) {
            Change {
                drop: vec![tag],
                ..Change::default()
            }
        } else {
            Change {
                add: vec![tag],
                ..Change::default()
            }
        }
    }

    /// The rows chosen in pane `side` that a label can be given to. An item of a collection that is not where
    /// it was gets none; why, when there is no other.
    fn labelled_rows(&self, side: usize) -> Result<impl Iterator<Item = &Entry>, String> {
        let rows = self.chosen_rows(side);
        let missing = rows.iter().find_map(|row| row.missing);
        match missing {
            Some(why) if rows.iter().all(|row| row.missing.is_some()) => {
                Err(words::original_missing(why).to_owned())
            }
            _ => Ok(rows.into_iter().filter(|row| row.missing.is_none())),
        }
    }

    /// The items chosen in pane `side` that a label can be given to, by their folders.
    fn sticker_targets(&self, side: usize) -> Result<Vec<Targets>, String> {
        let rows = self.labelled_rows(side)?;
        let tab = self.tab(side);
        let is_dir = |row: &Entry| row.kind == EntryKind::Dir;
        if !tab.gathers() {
            // All in the one folder, whose path is made once for very many.
            let names: Vec<(OsString, bool)> =
                rows.map(|row| (row.name.clone(), is_dir(row))).collect();
            let folder = tab.location().clone();
            let any = !names.is_empty();
            return Ok(any
                .then_some(Targets { folder, names })
                .into_iter()
                .collect());
        }
        let mut targets: Vec<Targets> = Vec::new();
        let mut places: HashMap<VPath, usize> = HashMap::new();
        for row in rows {
            let Some(path) = tab.path_of(row) else {
                continue;
            };
            let Some((folder, name)) = path.parent().zip(path.as_local().and_then(Path::file_name))
            else {
                continue;
            };
            let at = match places.entry(folder) {
                Slot::Occupied(slot) => *slot.get(),
                Slot::Vacant(slot) => {
                    let folder = slot.key().clone();
                    targets.push(Targets {
                        folder,
                        names: Vec::new(),
                    });
                    *slot.insert(targets.len() - 1)
                }
            };
            targets[at].names.push((name.to_owned(), is_dir(row)));
        }
        Ok(targets)
    }

    /// What this window asked for was done as `changed` says. The rows show it; a notice tells only of what
    /// there was no room for.
    pub fn stickers_given(&self, what: Said, changed: Changed) -> Vec<Effect> {
        if self.quitting || changed.over == 0 {
            return Vec::new();
        }
        vec![Effect::Notice(words::stickers_over(what, changed.over))]
    }

    /// What this window asked for was undone, or done `again`, as `turned` says: a notice tells.
    pub fn stickers_turned(&self, turned: &Turned, again: bool) -> Vec<Effect> {
        if self.quitting {
            return Vec::new();
        }
        let text = words::stickers_turned(turned.what, turned.paths.len(), again);
        vec![Effect::Notice(text)]
    }
}

/// The one of two steps that came later, by their stamps.
fn later(one: Option<(u64, ToTurn)>, other: Option<(u64, ToTurn)>) -> Option<ToTurn> {
    let later = one.into_iter().chain(other).max_by_key(|(stamp, _)| *stamp);
    later.map(|(_, step)| step)
}
