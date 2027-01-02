//! What the user did to labels and tags while the app runs, to be undone and done again.
//!
//! Each time is one [`Step`], however many items it was. Ctrl+Z undoes the last thing that was done, be it
//! such a step, one of the collections or a job of the engine: the steps of both have numbers of one count
//! ([`Step::stamp`]), and the numbers that the engine gives its records tell which of a step and a job came
//! later ([`HistoryOrder`]). None of it goes to the file.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use rf_core::VPath;
use rf_jobs::HistoryOrder;

use super::given::carried;
use super::{
    Change, Changed, Disk, Folder, Proof, Sticker, Stickers, Tag, Targets, below_root, next_serial,
};
use crate::pane::next_generation;
use crate::path_key::way_key;
use crate::state::Moved;

/// What a step was about, for its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Said {
    Label,
    Tags,
}

/// What an item wore before something was done, and after it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Was {
    pub(super) path: VPath,
    pub(super) dir: bool,
    pub(super) before: Sticker,
    pub(super) after: Sticker,
    /// Where it is when its disk was not there, or another had its place, and what told it from others then:
    /// its path is that of something else now.
    pub(super) apart: Option<(Arc<Apart>, Proof)>,
}

/// A folder of a disk that is not there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Apart {
    pub(super) id: Option<String>,
    pub(super) root: VPath,
    pub(super) root_key: String,
    pub(super) keeps_ids: bool,
    pub(super) lost: bool,
    /// The way to it from there.
    pub(super) way: PathBuf,
}

/// What was done to items at one time.
#[derive(Clone, Debug)]
pub struct Step {
    /// Another number for each step of the labels, the tags and the collections, and again when it is undone
    /// or done again: the larger one came later.
    pub stamp: u64,
    /// What the engine's history was then.
    pub order: HistoryOrder,
    pub what: Said,
    /// When it was done, be it again. A job that had ended by then did not move what it was done to.
    at: SystemTime,
    items: Arc<Vec<Was>>,
    /// The tag that got another name, and that name.
    renamed: Option<(Tag, Tag)>,
}

/// What undoing a step, or doing it again, did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turned {
    pub what: Said,
    /// The items that wear something else now. The others were changed since, and stay as they are.
    pub paths: Vec<VPath>,
    /// How many more there are on disks that are not there.
    pub apart: usize,
    /// The tag that has another name again, and that name.
    pub renamed: Option<(Tag, Tag)>,
}

impl Turned {
    /// How many items wear something else now.
    pub fn items(&self) -> usize {
        self.paths.len() + self.apart
    }
}

/// What a job has brought to a place that the user did something to while it was on its way.
#[derive(Debug)]
pub(super) struct Brought {
    /// What was done to the place since then is done to what came.
    pub(super) since: SystemTime,
    /// What the place wore before that, when that is known: the first thing that was done tells it too.
    pub(super) was: Option<Sticker>,
    /// What the item wore that came.
    pub(super) on: Sticker,
}

/// See the module's documentation.
#[derive(Clone, Debug, Default)]
pub(super) struct Past {
    done: Vec<Step>,
    /// The steps that were undone, the last one at the end.
    undone: Vec<Step>,
    /// The stamp of the last step that was new.
    newest: u64,
    /// The disks that went since the first of them, in their order.
    away: Vec<Away>,
}

/// A disk that was at a root and is not there any more.
#[derive(Clone, Debug)]
struct Away {
    /// What the root is found by.
    root: String,
    id: Option<String>,
    /// As that of a step.
    stamp: u64,
}

/// The most steps that can be undone.
const MOST_STEPS: usize = 30;
/// The most items that all steps together have, but for the last one.
const MOST_IN_ALL: usize = 100_000;

impl Past {
    /// How many items its steps have.
    pub(super) fn items(&self) -> usize {
        self.steps().map(|step| step.items.len()).sum()
    }

    fn steps(&self) -> impl Iterator<Item = &Step> + Clone {
        self.done.iter().chain(&self.undone)
    }

    /// Where the items of its steps are.
    pub(super) fn places(&self) -> impl Iterator<Item = &VPath> + Clone {
        let items = self.steps().flat_map(|step| step.items.iter());
        items
            .filter(|item| item.apart.is_none())
            .map(|item| &item.path)
    }

    /// The items are where `moved` says, by a job whose end was `heard` of then. What is in an archive comes
    /// back from there with the undo of that, before its own turn comes. What an earlier run of the job did was
    /// done before any of the steps.
    pub(super) fn follow(&mut self, moved: &Moved, heard: Option<SystemTime>) {
        if moved.is_empty() {
            return;
        }
        let steps = self.done.iter_mut().chain(&mut self.undone);
        for step in steps.filter(|step| heard.is_none_or(|heard| step.at < heard)) {
            // No job does anything to what is on a disk that is not there.
            let now = |item: &Was| {
                let now = moved.now_by_this_run(&item.path);
                now.filter(|_| item.apart.is_none()).cloned()
            };
            if step.items.iter().any(|item| now(item).is_some()) {
                for item in Arc::make_mut(&mut step.items) {
                    if let Some(now) = now(item) {
                        item.path = now;
                    }
                }
            }
        }
    }

    /// The disk `at` of `disks` has its root at `root` now: what was done to the items on it is undone there. Not
    /// what was done to those of another disk that had its old place before or after it, or one in it.
    pub(super) fn come_along(&mut self, disks: &[Disk], at: usize, root: &VPath) {
        let (old, away) = (&disks[at], &self.away);
        let Some(root) = root.as_local() else {
            return;
        };
        let was_there = |stamp: u64, folder: &str| {
            if below_root(folder, &old.root_key).is_none() {
                return false;
            }
            let since = away.iter().filter(|away| away.stamp > stamp);
            let mut since = since.filter(|away| below_root(folder, &away.root).is_some());
            let first = since.clone().next();
            let here = disks.iter().filter(|disk| disk.here);
            let mut here = here.filter(|disk| below_root(folder, &disk.root_key).is_some());
            let is_deeper = |root: &str| root.len() > old.root_key.len();
            first.map_or(old.here, |away| {
                away.root == old.root_key && away.id == old.id
            }) && !since.any(|away| is_deeper(&away.root))
                && !here.any(|disk| is_deeper(&disk.root_key))
        };
        for step in self.done.iter_mut().chain(&mut self.undone) {
            // Most are of one folder.
            let mut last: Option<(&Path, bool)> = None;
            let now = step.items.iter().map(|item| {
                let folder = folder_of(item).filter(|_| item.apart.is_none())?;
                if last.is_none_or(|(known, _)| known != folder) {
                    last = Some((folder, was_there(step.stamp, &way_key(folder))));
                }
                let path = item
                    .path
                    .as_local()
                    .filter(|_| last.is_some_and(|(_, was)| was))?;
                VPath::local(root.join(old.way_to(path))).ok()
            });
            let now: Vec<Option<VPath>> = now.collect();
            if now.iter().all(Option::is_none) {
                continue;
            }
            for (item, now) in Arc::make_mut(&mut step.items).iter_mut().zip(now) {
                if let Some(now) = now {
                    item.path = now;
                }
            }
        }
    }

    /// Whether something was done since `then`.
    pub(super) fn has_since(&self, then: SystemTime) -> bool {
        self.steps().any(|step| step.at >= then)
    }

    /// What was done to the places `brought`, by their keys, while something was on its way there, was done to
    /// that: an undo leaves it with what it had. Not what was done to an item that `goes` from there with the
    /// same job, as of when it was done.
    pub(super) fn carry(
        &mut self,
        mut brought: HashMap<String, Brought>,
        goes: impl Fn(&VPath, SystemTime) -> bool,
    ) {
        let Some(first) = brought.values().map(|one| one.since).min() else {
            return;
        };
        // The one that was undone last was done first of those.
        let steps = self.done.iter_mut().chain(self.undone.iter_mut().rev());
        for step in steps.filter(|step| step.at >= first) {
            let mut carry = |item: &Was| {
                if item.apart.is_some() {
                    return None;
                }
                let one = brought.get_mut(&way_key(item.path.as_local()?))?;
                if step.at < one.since || goes(&item.path, step.at) {
                    return None;
                }
                let was = one.was.get_or_insert_with(|| item.before.clone());
                let on = |sticker| carried(was, sticker, &one.on);
                Some((on(&item.before), on(&item.after)))
            };
            let items = step.items.iter().enumerate();
            let items = items.filter_map(|(at, item)| Some((at, carry(item)?)));
            let others: Vec<_> = items.collect();
            if others.is_empty() {
                continue;
            }
            let items = Arc::make_mut(&mut step.items);
            for (at, (before, after)) in others {
                (items[at].before, items[at].after) = (before, after);
            }
        }
    }

    /// The disk `id`, or one of which nobody knows what it was, is not at the root with the key `root` any
    /// more.
    pub(super) fn went(&mut self, root: &str, id: Option<&str>) {
        if self.done.is_empty() && self.undone.is_empty() {
            self.away.clear();
            return;
        }
        self.away.push(Away {
            root: root.to_owned(),
            id: id.map(str::to_owned),
            stamp: next_generation(),
        });
    }

    fn note(&mut self, step: Step) {
        self.undone.clear();
        self.newest = step.stamp;
        self.done.push(step);
        self.trim();
    }

    /// The oldest steps go when there are too many, or when they have too many items.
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

impl Stickers {
    /// [`Stickers::change`] as the user does it, which is a step that can be undone: about `what`, when the
    /// engine's history was as `order` says. Its [`Step::stamp`] comes with the answer, unless nothing was
    /// changed. What is done in parts is one step when each part but the first names that of the one before in
    /// `more_of`.
    pub fn change_in_step(
        &mut self,
        targets: &[Targets],
        change: &Change,
        what: Said,
        order: HistoryOrder,
        more_of: Option<u64>,
    ) -> (Changed, Option<u64>) {
        let mut items = Vec::new();
        let changed = self.change_and_note(targets, change, &mut items);
        let stamp = self.note(items, what, order, more_of, None);
        (changed, stamp)
    }

    /// What was done to `items` is a step, or more of the one with the stamp `more_of`: the stamp of it.
    /// `renamed` is a tag that got another name with it.
    pub(super) fn note(
        &mut self,
        mut items: Vec<Was>,
        what: Said,
        order: HistoryOrder,
        more_of: Option<u64>,
        renamed: Option<(Tag, Tag)>,
    ) -> Option<u64> {
        let last = self.past.done.last_mut();
        if let Some(step) = last.filter(|step| Some(step.stamp) == more_of) {
            Arc::make_mut(&mut step.items).append(&mut items);
            self.past.trim();
            return more_of;
        }
        if items.is_empty() {
            return more_of;
        }
        let stamp = next_generation();
        self.past.note(Step {
            stamp,
            order,
            what,
            at: self.now(),
            items: Arc::new(items),
            renamed,
        });
        Some(stamp)
    }

    /// The step that an undo undoes when the engine's history is as `order` says; `None` when a job came
    /// later, or when there is no step.
    pub(crate) fn step_to_undo(&self, order: HistoryOrder) -> Option<&Step> {
        let step = self.past.done.last()?;
        let last = order.undo.is_none_or(|job| job < step.order.next);
        last.then_some(step)
    }

    /// The step that a redo does again; `None` when a job was undone after it, or a new one was done.
    pub(crate) fn step_to_redo(&self, order: HistoryOrder) -> Option<&Step> {
        let step = self.past.undone.last()?;
        let last = order.redo.is_none_or(|job| job < step.order.next);
        (last && order.jobs == step.order.jobs).then_some(step)
    }

    /// Undoes the last step, or does the one `again` that was undone last, when the engine's history is as
    /// `order` says. Places that wear something else by now than the step left stay as they are. `None` when
    /// it is not the turn of a step.
    pub(crate) fn turn(&mut self, again: bool, order: HistoryOrder) -> Option<Turned> {
        let step = if again {
            self.step_to_redo(order)?;
            self.past.undone.pop()
        } else {
            self.step_to_undo(order)?;
            self.past.done.pop()
        };
        let mut step = step?;
        let items = self.turn_items(&step, again);
        if let Some((from, to)) = &step.renamed {
            self.used.spell(if again { to } else { from });
        }
        let there = items.iter().filter(|item| item.apart.is_none());
        let paths: Vec<VPath> = there.map(|item| item.path.clone()).collect();
        let turned = Turned {
            what: step.what,
            apart: items.len() - paths.len(),
            paths,
            renamed: step.renamed.clone().map(|(from, to)| {
                // From the name it had to the one it has.
                if again { (from, to) } else { (to, from) }
            }),
        };
        if items.is_empty() {
            // What can be undone next is something else all the same.
            self.serial = next_serial();
            return Some(turned);
        }
        step.items = Arc::new(items);
        (step.order, step.stamp) = (order, next_generation());
        step.at = self.now();
        let list = if again {
            &mut self.past.done
        } else {
            &mut self.past.undone
        };
        list.push(step);
        self.changed();
        Some(turned)
    }

    /// The stamp of the last step that was new. What was undone before it is not done again.
    pub(crate) fn newest_step(&self) -> u64 {
        self.past.newest
    }

    /// How many items the step has that [`Stickers::turn`] would turn.
    pub(crate) fn items_to_turn(&self, again: bool) -> usize {
        let list = if again {
            &self.past.undone
        } else {
            &self.past.done
        };
        list.last().map_or(0, |step| step.items.len())
    }

    /// Gives the items of `step` what they wore before it, or `again` what they wore after it; those that it
    /// did that to.
    fn turn_items(&mut self, step: &Step, again: bool) -> Vec<Was> {
        let mut turned: Vec<Was> = Vec::new();
        let now = self.now();
        let apart = |item: &Was| item.apart.as_ref().map(|(apart, _)| Arc::as_ptr(apart));
        let of_one_folder = |a: &Was, b: &Was| folder_of(a) == folder_of(b) && apart(a) == apart(b);
        for items in step.items.chunk_by(of_one_folder) {
            if let Some((apart, _)) = &items[0].apart {
                turned.extend(self.turn_apart(items, apart, again));
                continue;
            }
            let (Some(path), Some(folder)) = (folder_of(&items[0]), items[0].path.parent()) else {
                continue;
            };
            let Some(new) = Disk::below(&folder) else {
                continue;
            };
            let key = way_key(path);
            let place = self.place_by(&key);
            let disk = place.as_ref().map(|place| &self.disks[place.disk]);
            let id = disk.and_then(|disk| disk.id.as_deref());
            if !self.past.is_still_there(step.stamp, &key, id) {
                continue;
            }
            let known = disk.zip(place.as_ref());
            let known = known.and_then(|(disk, place)| disk.folders.get(&place.way));
            let nothing = Sticker::default();
            let mut fresh = Vec::new();
            // Two of them may be of one place by now: a file took that of another, and has left it again.
            let mut done = HashSet::new();
            for item in items {
                let (expected, next) = if again {
                    (&item.before, &item.after)
                } else {
                    (&item.after, &item.before)
                };
                let Some(name) = item.path.file_name() else {
                    continue;
                };
                let wears = known.and_then(|folder| folder.items.get(name));
                let wears = wears.map_or(&nothing, |item| &item.sticker);
                if wears != expected || wears.is_as(next) || !done.insert(name) {
                    continue;
                }
                self.used.take(wears);
                self.used.add(next);
                fresh.push((name, item.dir, next.clone()));
                turned.push(item.clone());
            }
            if fresh.is_empty() {
                continue;
            }
            let at = place.map_or(self.disks.len(), |place| place.disk);
            if at == self.disks.len() {
                self.disks.push(new);
            }
            let disk = &mut self.disks[at];
            disk.put(path, fresh, now);
            if disk.unasked_in(&key).is_some() {
                self.unasked.insert(key.into());
            }
        }
        turned
    }

    /// [`Stickers::turn_items`] for `items` of the folder `apart`, whose disk was not there: it may be by now,
    /// under another root too.
    fn turn_apart(&mut self, items: &[Was], apart: &Apart, again: bool) -> Vec<Was> {
        let way = way_key(&apart.way);
        let is_it = |disk: &Disk| disk.id == apart.id && disk.lost == apart.lost;
        let own = |disk: &Disk| is_it(disk) && disk.root_key == apart.root_key;
        let has_it =
            |disk: &Disk| is_it(disk) && disk.id.is_some() && disk.folders.get(&way).is_some();
        let at = self.disks.iter().position(own);
        let at = at.or_else(|| self.disks.iter().position(has_it));
        let Some(at) = at.or_else(|| {
            // With nothing left that wears anything on it, it was forgotten.
            let mut disk = Disk::new(apart.id.clone(), apart.root.as_local()?)?;
            (disk.keeps_ids, disk.lost) = (apart.keeps_ids, apart.lost);
            self.disks.push(disk);
            Some(self.disks.len() - 1)
        }) else {
            return Vec::new();
        };
        let now = self.now();
        let folder = self.disks[at].folders.or_insert_with(&way, || Folder {
            way: apart.way.clone(),
            ..Folder::default()
        });
        let mut turned = Vec::new();
        for item in items {
            let (expected, next) = if again {
                (&item.before, &item.after)
            } else {
                (&item.after, &item.before)
            };
            let Some(name) = item.path.file_name() else {
                continue;
            };
            let nothing = Sticker::default();
            let known = folder.items.get(name);
            let wears = known.map_or(&nothing, |item| &item.sticker);
            if wears != expected || wears.is_as(next) {
                continue;
            }
            self.used.take(wears);
            self.used.add(next);
            folder.put(name, item.dir, next.clone(), now);
            // Nobody can look at it: it is known by what was known of it.
            if let Some(known) = folder.items.get_mut(name)
                && known.proof.is_none()
            {
                let proof = item.apart.as_ref().map(|(_, proof)| *proof);
                Arc::make_mut(known).proof = Some(proof.unwrap_or_default());
            }
            turned.push(item.clone());
        }
        if folder.is_empty() {
            self.disks[at].folders.remove(&way);
        }
        turned
    }
}

/// The folder that `item` is in.
fn folder_of(item: &Was) -> Option<&Path> {
    item.path.as_local()?.parent()
}

impl Past {
    /// Whether the folder with the key `folder`, which is on the disk `id` now, is the one that it was at the
    /// step `stamp`: no other disk was there in between, or the one of then is there again.
    fn is_still_there(&self, stamp: u64, folder: &str, id: Option<&str>) -> bool {
        let mut since = self.away.iter().filter(|away| away.stamp > stamp);
        let first = since.find(|away| below_root(folder, &away.root).is_some());
        first.is_none_or(|away| away.id.is_some() && away.id.as_deref() == id)
    }
}

#[cfg(test)]
mod tests;
