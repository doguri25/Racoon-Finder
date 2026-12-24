//! What is done to the collections (모음, FIND-07), and what the commands do in a pane that shows one.
//!
//! - Nothing here changes an item. Items are put in ([`AppState::add_to_collection`], a drop, a paste)
//!   and taken out ([`AppState::take_out`]: Delete); the originals stay where they are. Ctrl+Z and Ctrl+Y
//!   undo either and do it again, each in its turn among the jobs ([`AppState::turn_step`]), and so does
//!   the button of its notice ([`ToastAction::Step`]).
//! - The other commands act on the originals, each at its own address ([`Tab::path_of`]). Those that
//!   would make something in the pane's folder are refused with a notice: a collection is none
//!   ([`AppState::collection_refusal`]).
//! - The items follow what the app's jobs do to the originals ([`AppState::collections_follow`]); what
//!   other apps do shows once the collection is listed again: F5, or when the window comes to the front.
//! - The windows of the app show the same collections. A change goes to the others, and to the file,
//!   by [`Effect::CollectionsChanged`].

use std::collections::HashSet;
use std::ffi::OsString;
use std::sync::Arc;

use rf_core::{Entry, EntryKind, Missing, VPath};
use rf_jobs::{JobReport, JobSpec, UndoRecord};
use rf_vfs::Change;

use super::follow::Moved;
use super::{AppState, Effect, ToastAction, load};
use crate::collections::{
    BadName, Collection, Collections, Items, Kept, Turned, collection_at, collection_path,
    row_name, row_path,
};
use crate::dialogs::{Confirm, Modal, NameDialog, NamePurpose};
use crate::keys::Command;
use crate::loader::{LoadEvent, LoadRequest};
use crate::pane::{LoadStatus, Pane, Tab};
use crate::words::{self, Blocked};

/// Items to put in a collection, of which only the addresses are known ([`Effect::Collect`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Collecting {
    /// The name of the collection.
    pub name: String,
    pub paths: Vec<VPath>,
    /// So many others are none that can be put in.
    pub left_out: usize,
    /// The pane that shows the collection, and the mark of its tab's selection
    /// ([`AppState::selection_mark`]): the new items are selected there.
    pub into: Option<(usize, (u64, u64))>,
}

/// A collection that has another name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Renamed {
    pub from: String,
    pub to: String,
}

/// What a menu asks about collections ([`AppState::collection_menu`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CollectionAsk {
    /// 모음에 담기 ▸: the items chosen go into this one.
    Add(String),
    /// The same with 새 모음….
    AddToNew,
    /// 보기 ▸ 모음 ▸ 새 모음….
    New,
    /// 보기 ▸ 모음 ▸: the pane shows this one.
    Show(String),
    /// 없는 항목 모두 빼기.
    TakeOutMissing,
    /// 원본을 휴지통으로 보내기.
    TrashOriginals,
}

impl CollectionAsk {
    /// What the window's command `name` asks; `None` for one that is not about collections.
    pub fn of(name: &str) -> Option<CollectionAsk> {
        Some(match name {
            "collect-new" => CollectionAsk::AddToNew,
            "new-collection" => CollectionAsk::New,
            "take-out-missing" => CollectionAsk::TakeOutMissing,
            "trash-originals" => CollectionAsk::TrashOriginals,
            _ => match name.split_once(':')? {
                ("collect", name) => CollectionAsk::Add(name.to_owned()),
                ("collection", name) => CollectionAsk::Show(name.to_owned()),
                _ => return None,
            },
        })
    }
}

/// What a collection with other items than before asks of the tabs that show it.
enum Differs {
    /// The rows of these items go.
    Fewer(Vec<Change>),
    /// It has items that it did not have.
    More,
}

impl Differs {
    fn between(old: &Items, new: &Items) -> Differs {
        // Letter by letter: a row shows its item's name as it is written.
        let paths = |items: &Items| -> HashSet<VPath> {
            items.list().iter().map(|item| item.path.clone()).collect()
        };
        let (was, is) = (paths(old), paths(new));
        if !is.is_subset(&was) {
            return Differs::More;
        }
        let gone = old.list().iter().filter(|item| !is.contains(&item.path));
        Differs::Fewer(
            gone.map(|item| Change::Removed(row_name(&item.path)))
                .collect(),
        )
    }
}

/// Whether the original of `row` is not there any more.
fn is_gone(row: &Entry) -> bool {
    row.missing == Some(Missing::Gone)
}

impl AppState {
    pub fn collections(&self) -> &Arc<Collections> {
        &self.collections
    }

    /// The app starts with these collections. A tab of the last run may show one that is no more: it
    /// says so.
    pub fn start_collections(&mut self, collections: Arc<Collections>) {
        self.collections = collections;
        // None of it asks for anything: no pane shows a folder yet.
        let _ = self.place_collections();
    }

    /// Another window changed the collections, and gave one another name when `renamed` says so: the
    /// tabs that show one show it as it is now.
    pub fn set_collections(
        &mut self,
        collections: Arc<Collections>,
        renamed: Option<&Renamed>,
    ) -> Vec<Effect> {
        self.take_collections(collections, renamed, true)
    }

    fn take_collections(
        &mut self,
        collections: Arc<Collections>,
        renamed: Option<&Renamed>,
        other: bool,
    ) -> Vec<Effect> {
        let old = std::mem::replace(&mut self.collections, collections);
        let now = Arc::clone(&self.collections);
        let mut effects = Vec::new();
        if let Some(Renamed { from, to }) = renamed {
            let (from, to) = (collection_path(from), collection_path(to));
            effects = self.follow_place(&from, &to, other);
        }
        effects.extend(self.leave_collections(&old));
        effects.extend(self.place_collections());
        if self.quitting {
            return Vec::new();
        }
        // They are listed again when the window shows.
        if self.folders_rest {
            return effects;
        }
        for collection in now.iter() {
            // Under its new name it is the one it was.
            let was = renamed.filter(|renamed| renamed.to == collection.name());
            let before = old.get(was.map_or(collection.name(), |renamed| &renamed.from));
            let items = collection.items();
            if before.is_some_and(|before| Arc::ptr_eq(before.items(), items)) {
                continue;
            }
            let path = collection.path();
            if !self.tabs_at(&path) {
                continue;
            }
            let none = Arc::default();
            let before = before.map_or(&none, |before| before.items());
            match Differs::between(before, items) {
                Differs::More => effects.extend(self.relist(|tab| *tab.location() == path)),
                Differs::Fewer(gone) => effects.extend(self.rows_go(&path, &gone)),
            }
        }
        effects
    }

    fn tabs_at(&self, path: &VPath) -> bool {
        let mut tabs = self.panes.iter().flat_map(Pane::tabs);
        tabs.any(|tab| tab.location() == path)
    }

    /// The rows `gone` leave the tabs at `path`; a tab whose list is still to come asks for it again.
    fn rows_go(&mut self, path: &VPath, gone: &[Change]) -> Vec<Effect> {
        for tab in self.panes.iter_mut().flat_map(Pane::tabs_mut) {
            if tab.location() == path && tab.status() == LoadStatus::Ready {
                let generation = tab.generation();
                tab.apply_changes(generation, gone.to_vec());
            }
        }
        self.relist(|tab| tab.location() == path && tab.status() != LoadStatus::Ready)
    }

    /// The tabs that show a collection that is no more go back to where they were before it, and no
    /// history leads there any more.
    fn leave_collections(&mut self, old: &Collections) -> Vec<Effect> {
        let gone: HashSet<VPath> = self
            .panes
            .iter()
            .flat_map(Pane::places)
            .filter(|place| old.at(place).is_some() && self.collections.at(place).is_none())
            .cloned()
            .collect();
        if gone.is_empty() {
            return Vec::new();
        }
        let home = self.home.clone();
        let requests: Vec<LoadRequest> = self
            .panes
            .iter_mut()
            .flat_map(|pane| pane.forget(&gone, home.as_ref()))
            .collect();
        requests.into_iter().map(Effect::Load).collect()
    }

    /// The collections are `collections` from now on, by a change made in this window.
    fn change_collections(
        &mut self,
        collections: Arc<Collections>,
        renamed: Option<Renamed>,
    ) -> Vec<Effect> {
        let mut effects = self.take_collections(collections, renamed.as_ref(), false);
        effects.push(Effect::CollectionsChanged(renamed));
        effects
    }

    /// Makes the collection `name`: its name as it is kept.
    pub fn new_collection(&mut self, name: &str) -> Result<(String, Vec<Effect>), BadName> {
        let mut all = Arc::clone(&self.collections);
        let name = Arc::make_mut(&mut all).create(name)?;
        Ok((name, self.change_collections(all, None)))
    }

    /// Calls the collection `from` `to`. Its tabs and its view stay.
    pub fn rename_collection(&mut self, from: &str, to: &str) -> Result<Vec<Effect>, BadName> {
        let mut all = Arc::clone(&self.collections);
        let to = Arc::make_mut(&mut all).rename(from, to)?;
        if to == from {
            return Ok(Vec::new());
        }
        let from = from.to_owned();
        Ok(self.change_collections(all, Some(Renamed { from, to })))
    }

    /// Removes the collection `name`; what it lists stays where it is.
    pub fn remove_collection(&mut self, name: &str) -> Vec<Effect> {
        let mut all = Arc::clone(&self.collections);
        if Arc::make_mut(&mut all).remove(name).is_none() {
            return Vec::new();
        }
        self.change_collections(all, None)
    }

    /// Whether the pane shows a collection: its name.
    pub(super) fn collection_of(&self, side: usize) -> Option<String> {
        collection_at(self.tab(side).location()).map(str::to_owned)
    }

    /// The notice of `what` in pane `side` when it shows a collection, for a command that needs a
    /// folder; `None` elsewhere. Nothing is said under a window over the main one, or while the app
    /// ends.
    pub(super) fn blocked_in_collection(&self, side: usize, what: Blocked) -> Option<Vec<Effect>> {
        collection_at(self.tab(side).location())?;
        if self.modal.is_some() || self.quitting {
            return Some(Vec::new());
        }
        Some(vec![Effect::Notice(words::collection_blocked(what))])
    }

    /// What `command` does in pane `side` when it shows a collection, in the place of what it does in a
    /// folder; `None` elsewhere, and for a command that does the same to the items of either.
    pub(super) fn collection_refusal(
        &mut self,
        side: usize,
        command: &Command,
    ) -> Option<Vec<Effect>> {
        self.collection_of(side)?;
        let what = match command {
            Command::Trash => return Some(self.take_out(side)),
            Command::DeletePermanently => {
                let text = words::collection_deletes_nothing().to_owned();
                return Some(vec![Effect::Notice(text)]);
            }
            Command::PasteMove => {
                let text = words::collection_moves_nothing().to_owned();
                return Some(vec![Effect::Notice(text)]);
            }
            Command::NewFolder => Blocked::NewFolder,
            Command::OpenTerminal if self.single_target(side).is_none() => Blocked::Terminal,
            Command::Properties | Command::SystemProperties if self.targets(side).is_empty() => {
                Blocked::Properties
            }
            _ => return None,
        };
        self.blocked_in_collection(side, what)
    }

    /// Delete, and 모음에서 빼기: the items chosen in pane `side` leave the collection it shows.
    pub fn take_out(&mut self, side: usize) -> Vec<Effect> {
        // Not only those that a job would act on: an item in a folder that is chosen too goes as well.
        let paths = self.chosen_entries(side).into_iter();
        let paths = paths.map(|(path, _)| path).collect();
        self.take_out_items(side, &paths)
    }

    /// 없는 항목 모두 빼기: the items that are not where they were leave the collection that pane `side`
    /// shows, not those on a drive that is not connected.
    pub fn take_out_missing(&mut self, side: usize) -> Vec<Effect> {
        let tab = self.tab(side);
        // Which are missing is not known before the list is there.
        if tab.status() != LoadStatus::Ready {
            return Vec::new();
        }
        let gone = tab.all().iter().filter(|row| is_gone(row));
        let paths: HashSet<VPath> = gone.filter_map(|row| tab.path_of(row)).collect();
        if paths.is_empty() && self.collection_of(side).is_some() {
            return vec![Effect::Notice(words::collection_nothing_gone().to_owned())];
        }
        self.take_out_items(side, &paths)
    }

    fn take_out_items(&mut self, side: usize, paths: &HashSet<VPath>) -> Vec<Effect> {
        if self.modal.is_some() || self.quitting || paths.is_empty() {
            return Vec::new();
        }
        let Some(name) = self.collection_of(side) else {
            return Vec::new();
        };
        let tab = self.tab(side);
        let mut gone = tab
            .all()
            .iter()
            .filter(|row| row.missing == Some(Missing::Gone));
        let gone = gone.any(|row| tab.path_of(row).is_some_and(|path| paths.contains(&path)));
        let mut all = Arc::clone(&self.collections);
        let changed = Arc::make_mut(&mut all);
        let items = changed.take_out(&name, paths);
        if items.is_empty() {
            return Vec::new();
        }
        let text = words::collection_taken_out(&name, items.len(), gone);
        let step = changed.note_step(&name, items, true, self.history.order);
        let mut effects = self.change_collections(all, None);
        effects.push(self.toast(text, Some(ToastAction::Step(step))));
        effects
    }

    /// Whether pane `side` shows a collection with items that [`AppState::take_out_missing`] takes out.
    pub fn lists_missing(&self, side: usize) -> bool {
        let tab = self.tab(side);
        tab.is_collection()
            && tab.status() == LoadStatus::Ready
            && tab.all().iter().any(|row| is_gone(row))
    }

    /// The change of a collection that Ctrl+Z undoes now, by its number: the last thing done, when no job
    /// that can be undone came after it.
    pub(super) fn step_to_undo(&self) -> Option<u64> {
        self.collections.step_to_undo(self.history.order)
    }

    /// The change of a collection that Ctrl+Y does again now.
    pub(super) fn step_to_redo(&self) -> Option<u64> {
        self.collections.step_to_redo(self.history.order)
    }

    /// Undoes the last change of a collection, or does it `again`: the items that were taken out are in
    /// it again, each at its place, and selected in the pane that shows it; those that were put in leave
    /// it.
    pub(super) fn turn_step(&mut self, again: bool) -> Vec<Effect> {
        let order = self.history.order;
        let mut all = Arc::clone(&self.collections);
        let steps = Arc::make_mut(&mut all);
        let turned = if again {
            steps.redo_step(order)
        } else {
            steps.undo_step(order)
        };
        let Some(Turned {
            name,
            out,
            count,
            paths,
        }) = turned
        else {
            return Vec::new();
        };
        self.toast = None;
        let mut effects = self.change_collections(all, None);
        effects.push(Effect::Notice(match (count, out) {
            (0, _) => words::collection_changed_since(&name),
            (_, true) => words::collection_taken_out(&name, count, false),
            (_, false) => words::collection_put_back(&name, count),
        }));
        let path = collection_path(&name);
        let mut sides = [self.active, super::RIGHT - self.active].into_iter();
        if !out && let Some(side) = sides.find(|side| *self.tab(*side).location() == path) {
            effects.extend(self.select_outputs(side, &paths, None));
        }
        effects
    }

    /// 모음에 담기 ▸ `name`: the items chosen in pane `side` go into that collection.
    pub fn add_to_collection(&mut self, side: usize, name: &str) -> Vec<Effect> {
        if self.modal.is_some() || self.quitting {
            return Vec::new();
        }
        if let Some(refused) = self.blocked_here(side, Blocked::Collect) {
            return refused;
        }
        let items = self.chosen_items(side);
        if items.is_empty() {
            return Vec::new();
        }
        self.put_in(name, items, 0, None)
    }

    /// 새 모음…: the window that asks for its name opens. With `chosen` the items chosen in the active
    /// pane go into it (모음에 담기 ▸ 새 모음…); without, the pane shows it as it is made
    /// (보기 ▸ 모음 ▸ 새 모음…).
    fn collection_asked(&mut self, chosen: bool) -> Vec<Effect> {
        if self.modal.is_some() || self.quitting {
            return Vec::new();
        }
        let items = if chosen {
            if let Some(refused) = self.blocked_here(self.active, Blocked::Collect) {
                return refused;
            }
            let items = self.chosen_items(self.active);
            if items.is_empty() {
                return Vec::new();
            }
            items
        } else {
            Vec::new()
        };
        let name = self.collections.free_name(words::collection_new_name());
        // There may be too many already.
        if let Err(why) = self.collections.check_new(&name) {
            return vec![Effect::Notice(words::collection_name_refused(why))];
        }
        self.open(Modal::Name(NameDialog::new_collection(&name, items)));
        Vec::new()
    }

    /// The name window of a new collection was confirmed with `name`, which it can have
    /// ([`Collections::check_new`]).
    pub(super) fn collection_made(&mut self, name: &str, items: Vec<Kept>) -> Vec<Effect> {
        let Ok((name, mut effects)) = self.new_collection(name) else {
            return Vec::new();
        };
        effects.extend(if items.is_empty() {
            self.go_to(collection_path(&name))
        } else {
            self.put_in(&name, items, 0, None)
        });
        effects
    }

    /// The name window of the collection `from` was confirmed with `to`, which it can have
    /// ([`Collections::check_rename`]).
    pub(super) fn collection_renamed(&mut self, from: &str, to: &str) -> Vec<Effect> {
        // Another window may have removed it, or renamed it first.
        if self.collections.get(from).is_none() {
            return vec![Effect::Notice(words::collection_gone().to_owned())];
        }
        self.rename_collection(from, to).unwrap_or_default()
    }

    /// The collection that row `row` of tree `tree` is: its name.
    pub(super) fn collection_of_row(&self, tree: usize, row: usize) -> Option<String> {
        let shown = self.trees.get(tree)?;
        let node = shown.node(shown.node_at(row)?)?;
        collection_at(&node.path).map(str::to_owned)
    }

    /// An item of the menu of row `row` of tree `tree`, when it is a collection: `open`, `open-other`,
    /// `rename`, `remove`.
    pub fn collection_row_command(
        &mut self,
        tree: usize,
        row: usize,
        command: &str,
    ) -> Vec<Effect> {
        let Some(name) = self.collection_of_row(tree, row) else {
            return Vec::new();
        };
        self.activate_tree_pane(tree);
        self.collection_command(&name, command)
    }

    /// An item of the menu of the collection `name`, or its key.
    pub(super) fn collection_command(&mut self, name: &str, command: &str) -> Vec<Effect> {
        if self.modal.is_some() || self.quitting {
            return Vec::new();
        }
        let Some(collection) = self.collections.get(name) else {
            return vec![Effect::Notice(words::collection_gone().to_owned())];
        };
        let (name, path) = (collection.name().to_owned(), collection.path());
        let count = collection.items().list().len();
        match command {
            "open" => self.go_to(path),
            "open-other" => {
                let other = super::RIGHT - self.active;
                load(self.navigate_shown(other, path))
            }
            "rename" => {
                self.open(Modal::Name(NameDialog::collection(&name)));
                Vec::new()
            }
            "remove" => {
                self.open(Modal::Confirm(Confirm::remove_collection(&name, count)));
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// 원본을 휴지통으로 보내기: the originals of the items chosen in the collection that the active pane
    /// shows go to the trash, as Delete sends them there in their folders.
    fn trash_originals(&mut self) -> Vec<Effect> {
        let side = self.active;
        if self.modal.is_some() || self.quitting || self.collection_of(side).is_none() {
            return Vec::new();
        }
        self.trash(side)
    }

    /// The items chosen in pane `side`, as a collection keeps them.
    fn chosen_items(&self, side: usize) -> Vec<Kept> {
        let chosen = self.chosen_entries(side).into_iter();
        let kept = chosen.map(|(path, entry)| Kept {
            path,
            dir: entry.kind == EntryKind::Dir,
        });
        kept.collect()
    }

    /// The collections that the items of pane `side` can go into, by their names: all but the one it
    /// shows.
    pub fn collections_to_fill(&self, side: usize) -> Vec<String> {
        let shown = self.collection_of(side);
        let names = self.collections.iter().map(Collection::name);
        names
            .filter(|name| shown.as_deref() != Some(*name))
            .map(str::to_owned)
            .collect()
    }

    /// What a menu asks about collections, for the active pane.
    pub fn collection_menu(&mut self, asked: &CollectionAsk) -> Vec<Effect> {
        match asked {
            CollectionAsk::Add(name) => self.add_to_collection(self.active, name),
            CollectionAsk::AddToNew => self.collection_asked(true),
            CollectionAsk::New => self.collection_asked(false),
            CollectionAsk::Show(name) => self.collection_command(name, "open"),
            CollectionAsk::TakeOutMissing => self.take_out_missing(self.active),
            CollectionAsk::TrashOriginals => self.trash_originals(),
        }
    }

    /// Has a worker look at what [`Collecting`] names, to put it in.
    pub(super) fn collect(&self, asked: Collecting) -> Vec<Effect> {
        if self.collections.get(&asked.name).is_none() {
            return vec![Effect::Notice(words::collection_gone().to_owned())];
        }
        vec![Effect::Collect(asked)]
    }

    /// A worker looked at what `asked` names ([`Effect::Collect`]): `items` can be put in, and `gone`
    /// others are not there.
    pub fn collected(&mut self, asked: &Collecting, items: Vec<Kept>, gone: usize) -> Vec<Effect> {
        if self.quitting {
            return Vec::new();
        }
        self.put_in(&asked.name, items, asked.left_out + gone, asked.into)
    }

    fn put_in(
        &mut self,
        name: &str,
        items: Vec<Kept>,
        left_out: usize,
        into: Option<(usize, (u64, u64))>,
    ) -> Vec<Effect> {
        let paths: Vec<VPath> = items.iter().map(|item| item.path.clone()).collect();
        let mut all = Arc::clone(&self.collections);
        // It may have been removed, in another window, or have another name.
        let Some(had) = all.get(name).map(|one| one.items().list().len()) else {
            return vec![Effect::Notice(words::collection_gone().to_owned())];
        };
        let changed = Arc::make_mut(&mut all);
        let added = changed.add(name, items);
        let text = words::collected(name, added, left_out);
        let mut step = None;
        let mut effects = Vec::new();
        if added.added > 0 {
            let now = changed.get(name).map(|one| Arc::clone(one.items()));
            let new = now
                .iter()
                .flat_map(|items| items.list().iter().cloned().enumerate());
            let new = new.skip(had).collect();
            step = Some(changed.note_step(name, new, false, self.history.order));
            effects = self.change_collections(all, None);
        }
        if let Some((side, mark)) = into
            && *self.tab(side).location() == collection_path(name)
        {
            effects.extend(self.select_outputs(side, &paths, Some(&[mark])));
        }
        effects.push(match step {
            Some(step) => self.toast(text, Some(ToastAction::Step(step))),
            None => Effect::Notice(text),
        });
        effects
    }

    /// The items that wait in the window for the name of their new collection are where the job of
    /// `report` has put them.
    pub(super) fn waiting_follow(&mut self, report: &JobReport) {
        let windows = self.modal.iter_mut().chain(&mut self.later);
        for window in windows {
            let Modal::Name(NameDialog {
                purpose: NamePurpose::NewCollection { items },
                ..
            }) = window
            else {
                continue;
            };
            let moved = Moved::items(report, items.iter().map(|item| &item.path));
            for item in items {
                if let Some(now) = moved.now(&item.path).filter(|now| now.as_local().is_some()) {
                    item.path = now.clone();
                }
            }
        }
    }

    /// The job of `report`, of this window, ended: the items that it renamed or moved are in their
    /// collections where they are now. Gives the addresses of those collections, which are listed
    /// again by `effects`.
    pub(super) fn collections_follow(
        &mut self,
        report: &JobReport,
        effects: &mut Vec<Effect>,
    ) -> Vec<VPath> {
        self.waiting_follow(report);
        if self.collections.is_empty() {
            return Vec::new();
        }
        let moved = Moved::items(report, self.collections.places());
        // What an undone move took apart is there again.
        let made: &[VPath] = match (&report.spec, &report.undo) {
            (JobSpec::Undo(_), Some(UndoRecord::Moved { created_dirs, .. })) => created_dirs,
            _ => &[],
        };
        if moved.is_empty() && made.is_empty() {
            return Vec::new();
        }
        let mut all = Arc::clone(&self.collections);
        let one = Arc::make_mut(&mut all);
        let mut changed: HashSet<String> = one.follow(&moved).into_iter().collect();
        changed.extend(one.unmerge(made));
        if !(moved.is_empty() && changed.is_empty()) {
            effects.extend(self.change_collections(all, None));
        }
        changed.iter().map(|name| collection_path(name)).collect()
    }

    /// The tabs that show a collection with one of the items `touched`, or with an item in one of them,
    /// list it again, but for the collections `listed`, which have just been asked for.
    pub(super) fn relist_touched(
        &mut self,
        touched: &[(VPath, Option<VPath>)],
        listed: &[VPath],
    ) -> Vec<Effect> {
        if !self
            .panes
            .iter()
            .flat_map(Pane::tabs)
            .any(Tab::is_collection)
        {
            return Vec::new();
        }
        let paths: HashSet<&VPath> = touched
            .iter()
            .flat_map(|(path, was)| std::iter::once(path).chain(was))
            .collect();
        let collections = Arc::clone(&self.collections);
        let met: HashSet<VPath> = self
            .panes
            .iter()
            .flat_map(Pane::tabs)
            .map(Tab::location)
            .filter(|at| !listed.contains(at))
            .filter(|at| {
                let collection = collections.at(at);
                collection.is_some_and(|one| one.items().are_met_by(&paths))
            })
            .cloned()
            .collect();
        if met.is_empty() {
            return Vec::new();
        }
        self.relist(|tab| met.contains(tab.location()))
    }

    /// The tabs that show a collection list it again: nothing watches its items.
    pub(super) fn relist_collections(&mut self) -> Vec<Effect> {
        self.relist(Tab::is_collection)
    }

    /// What came for a tab that shows a collection, but for the rows of items that were taken out in
    /// the meantime.
    pub(super) fn still_collected(&self, mut event: LoadEvent) -> LoadEvent {
        let generation = event.generation();
        let mut tabs = self.panes.iter().flat_map(Pane::tabs);
        if let LoadEvent::Changes { changes, .. } = &mut event
            && let Some(tab) = tabs.find(|tab| tab.generation() == generation)
            && let Some(collection) = self.collections.at(tab.location())
        {
            let items = collection.items();
            changes.retain(|change| match change {
                Change::Upsert(entry) => row_path(&entry.name).is_some_and(|path| items.has(&path)),
                Change::Removed(_) | Change::Renamed { .. } => true,
            });
        }
        event
    }

    /// The name that the row of `path` has in the list of `tab`, when the list can have it: of a
    /// collection when it is an item of it.
    pub(super) fn name_in(&self, tab: &Tab, path: &VPath) -> Option<OsString> {
        if let Some(collection) = self.collections.at(tab.location())
            && !collection.items().has(path)
        {
            return None;
        }
        tab.name_of(path)
    }

    /// The mark of the selection of pane `side`'s tab: another one once the user has chosen other rows,
    /// or shows another tab.
    pub(super) fn selection_mark(&self, side: usize) -> (u64, u64) {
        let tab = self.tab(side);
        (tab.id(), tab.selection_epoch())
    }

    /// Where new items of the collection at `path` are to be selected: pane `side`, when it shows it.
    pub(super) fn shows_new_items(&self, side: usize, path: &VPath) -> Option<(usize, (u64, u64))> {
        (self.tab(side).location() == path).then(|| (side, self.selection_mark(side)))
    }
}
