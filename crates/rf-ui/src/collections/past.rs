//! What was done to the items of the collections while the app runs, as far as it can be taken back. None
//! of it goes to the file, and the windows of the app share it with the collections.
//!
//! - The items that the user put in and took out, each time a [`Step`]. Ctrl+Z undoes the last thing that
//!   was done, be it a step, one of the labels and tags ([`crate::stickers::past`]) or a job of the engine;
//!   the numbers that the engine gives its records tell which of a step and a job came later
//!   ([`HistoryOrder`]), and the steps of both have numbers of one count ([`Next::stamp`]).
//! - The kept folders that a job moved into one that was there already ([`Merge`]): the way back cannot be
//!   told from the job that undoes the move, since the other folder stays where it is.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rf_core::VPath;
use rf_jobs::HistoryOrder;

use super::{Collections, Items, Kept, MOST_IN_ALL, MOST_ITEMS};
use crate::pane::next_generation;
use crate::path_key::path_key;
use crate::state::Moved;

/// The most steps that can be undone.
const MOST_STEPS: usize = 30;

/// Items that were put in a collection or taken out of it together.
#[derive(Clone, Debug, PartialEq)]
struct Step {
    next: Next,
    /// The collection, by the name it has now.
    name: String,
    /// The items, each with its place.
    items: Arc<Vec<(usize, Kept)>>,
    /// They were taken out, not put in.
    took: bool,
    /// What the engine's history was when the step was done, or undone.
    order: HistoryOrder,
}

/// The step that goes next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Next {
    /// The number of the step.
    pub id: u64,
    /// Another number when it is undone or done again: of two steps the one with the larger one came later.
    pub stamp: u64,
}

/// A folder of a collection that went into another folder.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Merge {
    pub from: VPath,
    pub to: VPath,
    /// The collection, by the name it has now.
    pub name: String,
    /// The place of the folder in it.
    pub place: usize,
    /// The other folder was in the collection too, so that only one of the two was left.
    pub both: bool,
}

/// See the module's documentation.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Past {
    done: Vec<Step>,
    /// The steps that were undone, the last one at the end.
    undone: Vec<Step>,
    /// The stamp of the last step that was new.
    newest: u64,
    /// In the order they came about.
    merges: Arc<Vec<Merge>>,
}

/// What undoing a step, or doing it again, did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Turned {
    pub name: String,
    /// The items left the collection; they came back to it otherwise.
    pub out: bool,
    /// So many of them did; the others had already.
    pub count: usize,
    pub paths: Vec<VPath>,
}

impl Past {
    /// Where the items are that can come back.
    pub(super) fn places(&self) -> impl Iterator<Item = &VPath> + Clone {
        let steps = self.done.iter().chain(&self.undone);
        steps.flat_map(|step| step.items.iter().map(|(_, item)| &item.path))
    }

    /// The items that can come back are where `moved` says.
    pub(super) fn follow(&mut self, moved: &Moved) {
        for step in self.done.iter_mut().chain(&mut self.undone) {
            let there = |item: &Kept| moved.now(&item.path).filter(|now| now.as_local().is_some());
            if step.items.iter().any(|(_, item)| there(item).is_some()) {
                for (_, item) in Arc::make_mut(&mut step.items) {
                    if let Some(now) = there(item) {
                        item.path = now.clone();
                    }
                }
            }
        }
    }

    pub(super) fn note_merges(&mut self, merges: Vec<Merge>) {
        if merges.is_empty() {
            return;
        }
        let all = Arc::make_mut(&mut self.merges);
        all.extend(merges);
        let over = all.len().saturating_sub(MOST_ITEMS);
        all.drain(..over);
    }

    /// The collection `from` is called `to` now.
    pub(super) fn renamed(&mut self, from: &str, to: &str) {
        for step in self.done.iter_mut().chain(&mut self.undone) {
            if step.name == from {
                to.clone_into(&mut step.name);
            }
        }
        if self.merges.iter().any(|merge| merge.name == from) {
            for merge in Arc::make_mut(&mut self.merges) {
                if merge.name == from {
                    to.clone_into(&mut merge.name);
                }
            }
        }
    }

    /// There is no collection `name` any more, to which something could come back.
    pub(super) fn removed(&mut self, name: &str) {
        self.done.retain(|step| step.name != name);
        self.undone.retain(|step| step.name != name);
        if self.merges.iter().any(|merge| merge.name == name) {
            Arc::make_mut(&mut self.merges).retain(|merge| merge.name != name);
        }
    }

    /// The oldest steps go when there are too many, or when they hold too many items.
    fn trim(&mut self) {
        let mut held = 0;
        let within = self.done.iter().rev().take(MOST_STEPS).take_while(|step| {
            held += step.items.len();
            held <= MOST_IN_ALL
        });
        let kept = within.count().max(1);
        let over = self.done.len().saturating_sub(kept);
        self.done.drain(..over);
    }
}

impl Collections {
    /// The user put `items` in the collection `name`, or `took` them out of it, when the engine's
    /// history was as `order` says: the number of the step.
    pub(crate) fn note_step(
        &mut self,
        name: &str,
        items: Vec<(usize, Kept)>,
        took: bool,
        order: HistoryOrder,
    ) -> u64 {
        let name = self.get(name).map_or(name, |one| one.name()).to_owned();
        let past = &mut self.past;
        past.undone.clear();
        past.newest = next_generation();
        past.done.push(Step {
            next: Next {
                id: past.newest,
                stamp: past.newest,
            },
            name,
            items: Arc::new(items),
            took,
            order,
        });
        past.trim();
        past.newest
    }

    /// The stamp of the last step that was new. What was undone before it is not done again.
    pub(crate) fn newest_step(&self) -> u64 {
        self.past.newest
    }

    /// The step that an undo undoes when the engine's history is as `order` says; `None`
    /// when a job came later, or when there is no step.
    pub(crate) fn step_to_undo(&self, order: HistoryOrder) -> Option<Next> {
        let step = self.past.done.last()?;
        let last = order.undo.is_none_or(|job| job < step.order.next);
        last.then_some(step.next)
    }

    /// The step that a redo does again; `None` when a job was undone after it, or a new one
    /// was done.
    pub(crate) fn step_to_redo(&self, order: HistoryOrder) -> Option<Next> {
        let step = self.past.undone.last()?;
        let last = order.redo.is_none_or(|job| job < step.order.next);
        (last && order.jobs == step.order.jobs).then_some(step.next)
    }

    /// Undoes the step that [`Collections::step_to_undo`] names.
    pub(crate) fn undo_step(&mut self, order: HistoryOrder) -> Option<Turned> {
        self.step_to_undo(order)?;
        let step = self.past.done.pop()?;
        let out = !step.took;
        let (step, turned) = self.turn(step, out, order);
        if turned.count > 0 {
            self.past.undone.push(step);
        }
        Some(turned)
    }

    /// Does the step again that [`Collections::step_to_redo`] names.
    pub(crate) fn redo_step(&mut self, order: HistoryOrder) -> Option<Turned> {
        self.step_to_redo(order)?;
        let step = self.past.undone.pop()?;
        let out = step.took;
        let (step, turned) = self.turn(step, out, order);
        if turned.count > 0 {
            self.past.done.push(step);
        }
        Some(turned)
    }

    /// The items of `step` leave their collection, or come back to it.
    fn turn(&mut self, mut step: Step, out: bool, order: HistoryOrder) -> (Step, Turned) {
        let paths: Vec<VPath> = step
            .items
            .iter()
            .map(|(_, item)| item.path.clone())
            .collect();
        let count = if out {
            let gone = self.take_out(&step.name, &paths.iter().cloned().collect());
            let count = gone.len();
            step.items = Arc::new(gone);
            count
        } else {
            self.put_back(&step.name, step.items.to_vec())
        };
        step.order = order;
        step.next.stamp = next_generation();
        let turned = Turned {
            name: step.name.clone(),
            out,
            count,
            paths,
        };
        (step, turned)
    }

    /// The undo of a move made the folders `made` again: those that were kept, and had gone into another
    /// folder, are in their collections once more. Gives the names of these.
    pub(crate) fn unmerge(&mut self, made: &[VPath]) -> Vec<String> {
        if made.is_empty() || self.past.merges.is_empty() {
            return Vec::new();
        }
        let made: HashSet<_> = made.iter().map(path_key).collect();
        // The last time that each of them went.
        let mut seen = HashSet::new();
        let (mut back, mut rest) = (HashMap::<String, Vec<Merge>>::new(), Vec::new());
        for merge in self.past.merges.iter().rev() {
            let key = path_key(&merge.from);
            if made.contains(&key) && seen.insert((merge.name.clone(), key.into_owned())) {
                let of_it = back.entry(merge.name.clone()).or_default();
                of_it.push(merge.clone());
            } else {
                rest.push(merge.clone());
            }
        }
        if back.is_empty() {
            return Vec::new();
        }
        rest.reverse();
        self.past.merges = Arc::new(rest);
        let changed = back
            .into_iter()
            .filter(|(name, back)| self.part(name, back));
        changed.map(|(name, _)| name).collect()
    }

    /// The folders `merges` are in the collection `name` again, where they were; whether that changed it.
    /// Not when the user has taken the other folder out of it since.
    fn part(&mut self, name: &str, merges: &[Merge]) -> bool {
        let Some(at) = self.position(name) else {
            return false;
        };
        let items = &self.list[at].items;
        let (both, one): (Vec<&Merge>, Vec<&Merge>) = merges
            .iter()
            .filter(|merge| items.has(&merge.to))
            .partition(|merge| merge.both);
        let changes = !(both.is_empty() && one.is_empty());
        let mut both: Vec<(usize, Kept)> = both
            .into_iter()
            .map(|merge| {
                let path = merge.from.clone();
                (merge.place, Kept { path, dir: true })
            })
            .collect();
        both.sort_by_key(|(place, _)| *place);
        self.put_back(name, both);
        if !one.is_empty() {
            let was: HashMap<_, _> = one
                .iter()
                .map(|merge| (path_key(&merge.to), &merge.from))
                .collect();
            let items = &mut self.list[at].items;
            let now = items.list().iter().map(|item| Kept {
                path: (*was.get(&path_key(&item.path)).unwrap_or(&&item.path)).clone(),
                dir: item.dir,
            });
            *items = Arc::new(now.collect::<Items>());
        }
        changes
    }
}
