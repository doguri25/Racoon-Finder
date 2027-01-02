//! The list of all that wears a label or a tag ([`crate::gathered`]): what is done in it, and to it from the
//! outside and from its row in the sidebar.
//!
//! It is no folder. Delete takes the label off what is chosen, and leaves the files where they are; what is
//! pasted there or dropped on it gets the label, and is not moved either; nothing is made in it, and the
//! originals go to the trash only by 원본을 휴지통으로 보내기, which asks as it does in a collection.
//!
//! In the sidebar such a list is opened, a tag gets another name, which another tag may have already (the two
//! are one from then on, after a question), and a label or a tag comes off all items at once, after a question
//! too. None of it is done here: the window asks for it ([`Effect::Stickers`]), as the labels and tags are
//! common to all windows, and hears how it went ([`AppState::stickers_given`]).

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::sync::Arc;

use rf_core::{EntryKind, Missing, VPath};
use rf_jobs::HistoryOrder;
use rf_vfs::Change as RowChange;

use super::photo::Photos;
use super::tag_form::most_used;
use super::{AppState, Effect, Giving, Hover, RIGHT, StickerWork, ToastAction, load};
use crate::collections::Kept;
use crate::dialogs::{Confirm, Modal, NameDialog};
use crate::gathered::{Gathered, gathered_at, is_away_name, is_gathered, wearing_path};
use crate::keys::Command;
use crate::pane::{LoadStatus, OpenAction, Tab};
use crate::pick::Validity;
use crate::stickers::past::Said;
use crate::stickers::{Change, Changed, Label, LabelChange, Stickers, Tag, Targets, Wears};
use crate::words::{self, Blocked};

/// The most items dragged over a label that are looked up: with more the label takes them, though all may have
/// it already.
const MOST_LOOKED_UP: usize = 1_000;

/// The most tags that the sidebar lists.
pub const SIDEBAR_TAGS: usize = 15;

/// Items that are to get a label or a tag, of which only the addresses are known ([`Effect::LookToGive`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToGive {
    pub what: Wears,
    pub paths: Vec<VPath>,
    /// How many others can have none, as they are on no disk.
    pub left_out: usize,
}

/// What is to be done to originals, which takes them to be the items that the list shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToOriginals {
    /// They go to the trash.
    Trash {
        /// How many of those that are chosen have no address, as the list knows that their disks are not there.
        left_out: usize,
    },
    /// As Enter does in the tab with this [`Tab::id`].
    Open {
        tab: u64,
        how: OpenAction,
    },
    /// The photo viewer opens with these, of which the disk of the first one that shows is asked.
    View(Photos),
    OpenInApp,
}

/// Items of the list of a label or a tag that something is to be done to ([`Effect::AskOriginals`]).
///
/// No watch tells the list that a stick was pulled out. Until it is made again, a row of it may name a file of
/// another stick, which has the place by now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Originals {
    pub what: Wears,
    pub paths: Vec<VPath>,
    pub todo: ToOriginals,
}

/// Asks the disks of the items at `paths` of the list of `what` before `todo` is done to them.
pub(super) fn ask_originals(what: Wears, paths: Vec<VPath>, todo: ToOriginals) -> Vec<Effect> {
    vec![Effect::AskOriginals(Originals { what, paths, todo })]
}

/// What the user is told once a label or a tag was given or taken off where the rows do not show it: in its
/// list, on its row of the sidebar, or everywhere.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Told {
    pub what: Wears,
    /// It came off, and was not given.
    pub off: bool,
    /// Some of the files are not there, so that nothing is said of them.
    pub gone: bool,
    /// How many items could not get it.
    pub left_out: usize,
}

/// More of a [`Giving`] that was asked for in the list of a label or a tag, or by a drop or a paste into it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InList {
    pub told: Told,
    /// What it comes off too: the items of these rows, whose disks are not there.
    pub away: HashSet<OsString>,
}

/// What is done to all items that wear something.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToAll {
    /// The tag is called otherwise.
    Rename {
        from: Tag,
        to: Tag,
    },
    TakeOff(Wears),
}

/// [`ToAll`], with the engine's history as it was asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Everywhere {
    pub todo: ToAll,
    pub order: HistoryOrder,
}

/// What came of a [`Giving`], or of what was done [`Everywhere`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gave {
    pub said: Said,
    pub changed: Changed,
    /// The step that undoes it, by its [`Step::stamp`](crate::stickers::past::Step::stamp), when anything
    /// was changed.
    pub stamp: Option<u64>,
    pub told: Option<Told>,
    /// The tag that is called otherwise now, and how.
    pub renamed: Option<(Tag, Tag)>,
}

impl Gave {
    /// Whether the window that asked has something to say of it. Mostly the rows show it.
    pub fn is_to_tell(&self) -> bool {
        self.changed.over > 0 || self.told.is_some()
    }
}

impl Giving {
    pub(crate) fn do_to(&self, all: &mut Stickers) -> Gave {
        let (mut changed, step) =
            all.change_in_step(&self.targets, &self.change, self.what, self.order, None);
        if let Some(InList { told, away }) = &self.at
            && !away.is_empty()
        {
            let away = all.take_off_away(away, &told.what, self.order, step);
            changed.items += away.items;
        }
        Gave {
            said: self.what,
            changed,
            stamp: (changed.items > 0).then(|| all.newest_step()),
            told: self.at.as_ref().map(|at| at.told.clone()),
            renamed: None,
        }
    }
}

impl Everywhere {
    /// What of all items it is about.
    pub(crate) fn what(&self) -> Wears {
        match &self.todo {
            ToAll::Rename { from, .. } => Wears::Tag(from.clone()),
            ToAll::TakeOff(what) => what.clone(),
        }
    }

    pub(crate) fn do_to(&self, all: &mut Stickers) -> Gave {
        let what = self.what();
        let (changed, told, renamed) = match &self.todo {
            ToAll::Rename { from, to } => {
                let changed = all.rename_tag(from, to.clone(), self.order);
                let to = all.spelled(to);
                let renamed = (changed.items > 0).then(|| (from.clone(), to));
                (changed, None, renamed)
            }
            ToAll::TakeOff(what) => {
                let changed = all.take_off_everywhere(what, self.order);
                let told = Told {
                    what: what.clone(),
                    off: true,
                    gone: false,
                    left_out: 0,
                };
                (changed, Some(told), None)
            }
        };
        Gave {
            said: Said::of(&what),
            changed,
            stamp: (changed.items > 0).then(|| all.newest_step()),
            told,
            renamed,
        }
    }
}

impl Change {
    /// The change that gives `what`, whatever else the items wear.
    fn giving(what: &Wears) -> Change {
        match what {
            Wears::Label(label) => Change {
                label: LabelChange::Give(*label),
                ..Change::default()
            },
            Wears::Tag(tag) => Change {
                add: vec![tag.clone()],
                ..Change::default()
            },
        }
    }

    /// The change that takes `what` off items that have it.
    fn taking_off(what: &Wears) -> Change {
        match what {
            Wears::Label(label) => Change {
                label: LabelChange::TakeOffThis(*label),
                ..Change::default()
            },
            Wears::Tag(tag) => Change {
                drop: vec![tag.clone()],
                ..Change::default()
            },
        }
    }
}

/// `items` by the folders that they are in, as they come.
pub(super) fn by_folder(items: impl Iterator<Item = (VPath, bool)>) -> Vec<Targets> {
    let mut targets: Vec<Targets> = Vec::new();
    let mut places: HashMap<VPath, usize> = HashMap::new();
    for (path, dir) in items {
        let name = path.as_local().and_then(|path| path.file_name());
        let Some((folder, name)) = path.parent().zip(name) else {
            continue;
        };
        let at = *places.entry(folder).or_insert_with_key(|folder| {
            targets.push(Targets {
                folder: folder.clone(),
                names: Vec::new(),
            });
            targets.len() - 1
        });
        targets[at].names.push((name.to_owned(), dir));
    }
    targets
}

impl AppState {
    /// What all wears that pane `side` lists, when it shows such a list.
    pub(super) fn wears_of(&self, side: usize) -> Option<Wears> {
        self.tab(side).lists_wearers()
    }

    /// What `what` is called.
    fn called(&self, what: &Wears) -> String {
        words::worn_name(what, &self.stickers)
    }

    /// The notice of `what` in pane `side` when it lists items of many places, for a command that needs a
    /// folder; `None` elsewhere. Nothing is said under a window over the main one, or while the app ends.
    pub(super) fn blocked_in_gathered(&self, side: usize, what: Blocked) -> Option<Vec<Effect>> {
        let list = self.tab(side).location();
        if !is_gathered(list) {
            return None;
        }
        if self.modal.is_some() || self.quitting {
            return Some(Vec::new());
        }
        let text = match gathered_at(list) {
            Some(Gathered::Wears(worn)) => words::worn_blocked(Said::of(&worn), what),
            Some(Gathered::Collection(_)) | None => words::collection_blocked(what),
        };
        Some(vec![Effect::Notice(text)])
    }

    /// What `command` does in pane `side` when it lists items of many places, in the place of what it does in a
    /// folder; `None` elsewhere, and for a command that does the same to the items of either.
    pub(super) fn gathered_refusal(
        &mut self,
        side: usize,
        command: &Command,
    ) -> Option<Vec<Effect>> {
        let list = self.tab(side).location();
        if !is_gathered(list) {
            return None;
        }
        let worn = self.wears_of(side).map(|what| Said::of(&what));
        let what = match command {
            Command::Trash => return Some(self.take_out(side)),
            Command::DeletePermanently => {
                let text = worn.map_or_else(
                    || words::collection_deletes_nothing().to_owned(),
                    words::worn_deletes_nothing,
                );
                return Some(vec![Effect::Notice(text)]);
            }
            Command::PasteMove => return Some(vec![self.moves_nothing(side)]),
            Command::NewFolder => Blocked::NewFolder,
            Command::OpenTerminal if self.single_target(side).is_none() => Blocked::Terminal,
            Command::Properties | Command::SystemProperties if self.targets(side).is_empty() => {
                Blocked::Properties
            }
            _ => return None,
        };
        self.blocked_in_gathered(side, what)
    }

    /// The notice of a paste that would move items into the list of pane `side`, which is no folder.
    pub(super) fn moves_nothing(&self, side: usize) -> Effect {
        let worn = self.wears_of(side).map(|what| Said::of(&what));
        Effect::Notice(worn.map_or_else(
            || words::collection_moves_nothing().to_owned(),
            words::worn_moves_nothing,
        ))
    }

    /// Delete in the list of `what`: what is chosen in pane `side` does not have it any more. An item that is
    /// not there loses it too, and one whose disk is not.
    pub(super) fn take_worn_off(&mut self, side: usize, what: Wears) -> Vec<Effect> {
        let tab = self.tab(side);
        let rows = self.chosen_rows(side);
        let gone = rows.iter().any(|row| row.missing.is_some());
        let mut away = HashSet::new();
        let mut there = Vec::new();
        for row in rows {
            match tab.path_of(row) {
                Some(path) => there.push((path, row.kind == EntryKind::Dir)),
                None => {
                    away.insert(row.name.clone());
                }
            }
        }
        self.take_off(what, there, away, gone)
    }

    /// The items of the list of `what` in pane `side` that are not where they were do not have it any more, not
    /// those whose disk is not there.
    pub(super) fn take_off_missing(&mut self, side: usize, what: Wears) -> Vec<Effect> {
        let tab = self.tab(side);
        // Which are missing is not known before the list is there.
        if tab.status() != LoadStatus::Ready {
            return Vec::new();
        }
        let gone = tab
            .all()
            .iter()
            .filter(|row| row.missing == Some(Missing::Gone));
        let paths = gone.filter_map(|row| Some((tab.path_of(row)?, row.kind == EntryKind::Dir)));
        let paths: Vec<_> = paths.collect();
        if paths.is_empty() {
            return vec![Effect::Notice(words::worn_nothing_gone().to_owned())];
        }
        self.take_off(what, paths, HashSet::new(), true)
    }

    fn take_off(
        &mut self,
        what: Wears,
        there: Vec<(VPath, bool)>,
        away: HashSet<OsString>,
        gone: bool,
    ) -> Vec<Effect> {
        if self.modal.is_some() || self.quitting || there.is_empty() && away.is_empty() {
            return Vec::new();
        }
        let change = Change::taking_off(&what);
        let targets = by_folder(there.into_iter());
        let told = Told {
            what,
            off: true,
            gone,
            left_out: 0,
        };
        self.give_in_list(targets, change, InList { told, away })
    }

    fn give_in_list(&mut self, targets: Vec<Targets>, change: Change, at: InList) -> Vec<Effect> {
        let said = Said::of(&at.told.what);
        let mut effects = self.give(Arc::new(targets), change, said);
        if let [Effect::Stickers(StickerWork::Give(giving))] = &mut effects[..] {
            giving.at = Some(at);
        }
        effects
    }

    /// What was pasted into the list of a label or a tag, or dropped on it, is to get that: a worker looks which
    /// of it is there, and comes back to [`AppState::looked_to_give`].
    pub(super) fn look_to_give(&self, asked: ToGive) -> Vec<Effect> {
        if self.modal.is_some() || self.quitting {
            return Vec::new();
        }
        vec![Effect::LookToGive(asked)]
    }

    /// A worker looked at what `asked` names: `items` can get it, and `gone` others are not there.
    pub fn looked_to_give(&mut self, asked: ToGive, items: Vec<Kept>, gone: usize) -> Vec<Effect> {
        if self.quitting {
            return Vec::new();
        }
        let told = Told {
            what: asked.what,
            off: false,
            gone: false,
            left_out: asked.left_out + gone,
        };
        if items.is_empty() {
            return vec![Effect::Notice(self.says(&told, 0))];
        }
        let change = Change::giving(&told.what);
        let targets = by_folder(items.into_iter().map(|item| (item.path, item.dir)));
        let away = HashSet::new();
        self.give_in_list(targets, change, InList { told, away })
    }

    /// A worker asked the disks of what `asked` names ([`Effect::AskOriginals`]): it is done to those that are
    /// `there`. With others the list is an old one, which is made again.
    pub fn originals_asked(&mut self, asked: &Originals, there: Vec<VPath>) -> Vec<Effect> {
        if self.quitting {
            return Vec::new();
        }
        let gone = asked.paths.len() - there.len();
        let missing = || Effect::Notice(words::original_missing(Missing::Offline).to_owned());
        let mut effects = match &asked.todo {
            _ if there.is_empty() => vec![missing()],
            ToOriginals::Trash { left_out } => {
                let left = left_out + gone;
                let told = (left > 0).then(|| Effect::Notice(words::originals_left(left)));
                if told.is_some() {
                    // The notice of what went takes the place of this one.
                    self.trash_leaves = Some((there.clone(), left));
                }
                let trashes = Effect::CheckTrash { paths: there };
                [trashes].into_iter().chain(told).collect()
            }
            ToOriginals::Open { tab, how } => self.open_on_disk(&asked.what, *tab, how.clone()),
            ToOriginals::View(photos) => {
                self.open_photos(wearing_path(&asked.what), photos.clone())
            }
            ToOriginals::OpenInApp => {
                let files = there.into_iter();
                files.flat_map(|file| self.open_outside(file)).collect()
            }
        };
        if gone > 0 {
            effects.extend(self.relist_gathered());
        }
        effects
    }

    /// What tab `id` was to open from the list of `what` is on its disk: it opens as `how` says.
    fn open_on_disk(&mut self, what: &Wears, id: u64, how: OpenAction) -> Vec<Effect> {
        let mut tabs = self.panes.iter().enumerate().flat_map(|(side, pane)| {
            let tabs = pane.tabs().iter().enumerate();
            tabs.map(move |(index, tab)| (side, index, tab))
        });
        // Who closed the tab meanwhile does not wait for the item any more.
        let Some((side, index, tab)) = tabs.find(|(_, _, tab)| tab.id() == id) else {
            return Vec::new();
        };
        let generation = tab.generation();
        let still_lists = *tab.location() == wearing_path(what);
        match how {
            OpenAction::OpenFile(file) => self.open_file(side, index, file),
            // The user has gone on with the tab, which does not leave where it is now.
            OpenAction::Navigate(_) | OpenAction::Follow(_) if !still_lists => Vec::new(),
            OpenAction::Navigate(folder) => {
                let shows = self.panes[side].active() == index;
                let mut effects = load(self.navigate_tab(side, index, folder));
                // No one move of the other pane follows it there.
                if shows {
                    effects.extend(self.sync_lost());
                }
                effects
            }
            OpenAction::Follow(link) => vec![Effect::Follow { generation, link }],
        }
    }

    /// What is told of what `items` items got or lost.
    fn says(&self, told: &Told, items: usize) -> String {
        words::worn_told(told, &self.called(&told.what), items)
    }

    /// What this window asked for was done to the labels and tags. The rows show it: a notice tells only of
    /// what there was no room for, and how it went with what was done where no row shows it, which a button
    /// undoes.
    pub fn stickers_given(&mut self, gave: &Gave) -> Vec<Effect> {
        if self.quitting {
            return Vec::new();
        }
        if gave.changed.over > 0 {
            let text = words::stickers_over(gave.said, gave.changed.over);
            return vec![Effect::Notice(text)];
        }
        let Some(told) = &gave.told else {
            return Vec::new();
        };
        let text = self.says(told, gave.changed.items);
        vec![match gave.stamp {
            Some(stamp) => self.toast(text, Some(ToastAction::Stickers(stamp))),
            None => Effect::Notice(text),
        }]
    }

    /// What the list of `what` makes of the items `sources` that are dragged over it.
    pub(super) fn gives_hover(&self, what: Wears, sources: &[VPath]) -> Hover {
        // An item of an archive has no place of its own on a disk.
        if sources.iter().all(|source| source.as_local().is_none()) {
            return Hover::Refused(Validity::FromArchive);
        }
        if sources.len() <= MOST_LOOKED_UP && sources.iter().all(|one| self.wears(one, &what)) {
            return Hover::Refused(Validity::Worn(Said::of(&what)));
        }
        Hover::Gives {
            name: self.called(&what),
            what,
        }
    }

    /// Whether nothing is to be done to `what` any more, as no item wears it: with the notice that says so.
    pub(super) fn is_worn_by_none(&self, what: &Wears) -> Option<Vec<Effect>> {
        let none = self.stickers.count(what) == 0;
        none.then(|| {
            let text = words::worn_by_none(Said::of(what), &self.called(what));
            vec![Effect::Notice(text)]
        })
    }

    /// An item of the menu of the row of `what` in the sidebar, or its key: `open`, `open-other`, `rename`,
    /// `remove`.
    pub(super) fn wearing_command(&mut self, what: Wears, command: &str) -> Vec<Effect> {
        if self.modal.is_some() || self.quitting {
            return Vec::new();
        }
        let path = wearing_path(&what);
        match (command, what) {
            ("open", _) => self.go_to(path),
            ("open-other", _) => {
                let other = RIGHT - self.active;
                load(self.navigate_shown(other, path))
            }
            // The labels have their names in a window of their own, all seven.
            ("rename", Wears::Label(_)) => self.open_label_names(),
            ("rename", Wears::Tag(tag)) => {
                self.open(Modal::Name(NameDialog::tag(self.stickers.spelled(&tag))));
                Vec::new()
            }
            ("remove", what) => {
                if let Some(none) = self.is_worn_by_none(&what) {
                    return none;
                }
                let (name, count) = (self.called(&what), self.stickers.count(&what));
                let confirm = Confirm::take_off_everywhere(what, &name, count);
                self.open(Modal::Confirm(confirm));
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// The name window of the tag `from` was confirmed with `text`, which can be a tag. When another tag is
    /// called so, a question comes first: the two are one from then on, and nothing tells them apart again but
    /// an undo.
    pub(super) fn tag_renamed(&mut self, from: Tag, text: &str) -> Vec<Effect> {
        let Ok(to) = Tag::new(text) else {
            return Vec::new();
        };
        let worn = Wears::Tag(from.clone());
        // Another window may have taken it off everywhere, or renamed it first.
        if let Some(none) = self.is_worn_by_none(&worn) {
            return none;
        }
        let other = Wears::Tag(to.clone());
        if to != from && self.stickers.count(&other) > 0 {
            let (to, count) = (self.stickers.spelled(&to), self.stickers.count(&other));
            self.open(Modal::Confirm(Confirm::merge_tags(from, to, count)));
            return Vec::new();
        }
        self.change_everywhere(ToAll::Rename { from, to })
    }

    /// Asks for `todo` to be done to all items that it is about, in all windows.
    pub(super) fn change_everywhere(&mut self, todo: ToAll) -> Vec<Effect> {
        // What an undo undoes is another thing from now on.
        self.toast = None;
        vec![Effect::Stickers(StickerWork::Everywhere(Everywhere {
            todo,
            order: self.history.order,
        }))]
    }

    /// The labels and tags are `stickers` from now on, in all windows, and the tag `from` is called `to` with
    /// that: the tabs that list it list the one it is now, and what is kept of its list stays. `other` when
    /// another window asked for it.
    pub fn tag_follows(
        &mut self,
        stickers: Arc<Stickers>,
        from: &Tag,
        to: &Tag,
        other: bool,
    ) -> Vec<Effect> {
        let [from, to] = [from, to].map(|tag| wearing_path(&Wears::Tag(tag.clone())));
        // The cursor of the sidebar's keys stays on the tag, whose row may be at another place now.
        let tree = self.tree_with_keys();
        let node = self.tree_cursor.and_then(|at| self.trees[tree].node(at));
        let is_on_it = node.is_some_and(|node| node.path == from);
        let mut effects = self.set_stickers(stickers);
        if from == to {
            return effects;
        }
        if is_on_it && let Some(at) = self.places.iter().position(|place| place.path == to) {
            let rows = self.trees[tree].rows();
            let row = rows.iter().find(|row| row.root == Some(at));
            self.tree_cursor = row.map(|row| row.id);
        }
        effects.extend(self.follow_place(&from, &to, other));
        if self.quitting { Vec::new() } else { effects }
    }

    /// The labels and the tags that the sidebar lists: the labels that are used, in their order, and the tags
    /// that are used most, by their names. Each with what it is called.
    pub fn worn_places(&self) -> Vec<(Wears, String)> {
        let used = Label::ALL.into_iter().map(Wears::Label);
        let labels = used.filter(|label| self.stickers.count(label) > 0);
        let mut tags = most_used(&self.stickers);
        tags.truncate(SIDEBAR_TAGS);
        tags.sort();
        let all = labels.chain(tags.into_iter().map(Wears::Tag));
        all.map(|what| {
            let name = self.called(&what);
            (what, name)
        })
        .collect()
    }

    /// Whether the item at `path` wears `what`.
    pub(super) fn wears(&self, path: &VPath, what: &Wears) -> bool {
        let sticker = self.stickers.at(path);
        sticker.is_some_and(|sticker| sticker.wears(what))
    }

    /// Whether one of the items at `paths` wears `what`, or something in one of them: with very many it may.
    pub(super) fn may_wear(&self, what: &Wears, paths: &HashSet<&VPath>) -> bool {
        let below = |path: &VPath| {
            let mut items = self.stickers.below(path);
            items.any(|(_, item)| item.sticker.wears(what))
        };
        paths.len() > MOST_LOOKED_UP
            || paths
                .iter()
                .any(|path| self.wears(path, what) || below(path))
    }

    /// Of the `changes` that a worker found for `tab`, which lists all that wears `what`, those stay whose
    /// items wear it still.
    pub(super) fn still_worn(&self, tab: &Tab, what: &Wears, changes: &mut Vec<RowChange>) {
        let is_away = |change: &RowChange| matches!(change, RowChange::Upsert(row) if is_away_name(&row.name));
        let any_away = changes.iter().any(is_away);
        // What is away is not found by a path. Its row goes as it does not wear it any more.
        let rows = tab.all().iter().filter(|_| any_away);
        let rows: HashSet<&OsStr> = rows.map(|row| row.name.as_os_str()).collect();
        changes.retain(|change| {
            let RowChange::Upsert(row) = change else {
                return true;
            };
            let Some(path) = tab.path_of(row) else {
                return rows.contains(row.name.as_os_str());
            };
            // The disk that the worker found it on may be one that the window has not heard of yet.
            self.stickers.is_worn_at(&path, what)
        });
    }
}
