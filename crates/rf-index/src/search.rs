//! Looking in the stores for what is asked ([`crate::Index::search`]).
//!
//! A store is looked at in short runs, and let go of between them: who wants to change it waits for a run at
//! most, and a search that is to stop does so as soon. What is changed meanwhile may be in the answer or
//! not. An item that went after it was found is not.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::num::NonZero;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{iter, thread};

use rf_vfs::CancelToken;

use crate::above::Above;
use crate::ask::Ask;
use crate::question::{Marked, Question, RUN, Sink};
use crate::shared::Shared;
use crate::store::{BLOCK, Item, ItemId};

/// From how many items on several threads look, and how many of them at most.
const MANY: usize = 1_000_000;
const MOST_THREADS: usize = 4;

/// In what order the items come that are found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    /// The ones whose names match best: the name itself, with or without its extension, then one that
    /// begins with the word, then one with a word that begins so. Of several words each counts. Of those
    /// that are alike, the one that was changed last comes first.
    Best,
    /// By the folders they are in, and by their names in each.
    Path,
}

/// An item that was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub path: PathBuf,
    pub item: Item,
}

/// What a search has found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// How many items match.
    pub total: usize,
    /// The first of them in the order that was asked for.
    pub hits: Vec<Hit>,
}

/// The best `most` of what `ask` finds in `stores`; `None` once cancelled.
pub(crate) fn search(
    stores: &[Arc<Shared>],
    ask: &Ask,
    order: Order,
    most: usize,
    cancel: &CancelToken,
) -> Option<Found> {
    // Another question has come already: this one need not wait for a store. Later on that is seen at the
    // end of each look at one.
    if cancel.is_cancelled() {
        return None;
    }
    let (question, words) = Question::new(ask);
    let items: usize = stores.iter().map(|store| store.read().written()).sum();
    let threads = if items > MANY {
        thread::available_parallelism()
            .map_or(1, NonZero::get)
            .min(MOST_THREADS)
    } else {
        1
    };
    let look = |store: &Shared| {
        let above = Above::new(&store.read(), &words);
        (above, threads)
    };
    let mut total = 0;
    // The place of the store of each, and the item.
    let mut first: Vec<(usize, u32)> = Vec::new();
    match order {
        Order::Best => {
            let mut best = Best::new(most);
            for (at, store) in stores.iter().enumerate() {
                let new = || Of(at, Best::new(most));
                for Of(_, part) in scan(store, &question, look(store), cancel, new)? {
                    best.add(part);
                }
            }
            total = best.total;
            first.extend(best.sorted(cancel)?.iter().map(|one| (one.store, one.id)));
        }
        Order::Path => {
            let mut by_root: Vec<(PathBuf, usize)> = stores
                .iter()
                .enumerate()
                .map(|(at, store)| (store.read().root().to_owned(), at))
                .collect();
            by_root.sort();
            for (_, at) in by_root {
                let store = &stores[at];
                let all = scan(store, &question, look(store), cancel, Vec::new)?.concat();
                total += all.len();
                let left = most - first.len();
                first.extend(
                    by_path(store, &all, left, cancel)?
                        .iter()
                        .map(|id| (at, *id)),
                );
            }
        }
    }
    let mut hits = Vec::with_capacity(first.len());
    for (store, id) in first {
        if cancel.is_cancelled() {
            return None;
        }
        let store = stores[store].read();
        match store.item(ItemId(id)) {
            Some(item) => hits.push(Hit {
                path: store.path_of(ItemId(id)),
                item,
            }),
            None => total -= 1,
        }
    }
    Some(Found { total, hits })
}

/// Looks at all items of `store`, on as many threads as `above` comes with, each of which gathers what it
/// finds in one of `new`. `None` once cancelled.
fn scan<S: Sink + Send>(
    store: &Shared,
    question: &Question<'_>,
    (above, threads): (Above<'_>, usize),
    cancel: &CancelToken,
    new: impl Fn() -> S + Sync,
) -> Option<Vec<S>> {
    const RUNS: usize = BLOCK / RUN;
    let next = AtomicUsize::new(0);
    let runs = above.blocks() * RUNS;
    let work = || {
        let (mut sink, mut marked) = (new(), Marked::new());
        while !cancel.is_cancelled() {
            let run = next.fetch_add(1, Ordering::Relaxed);
            if run >= runs {
                break;
            }
            let store = store.read();
            let Some(block) = store.blocks().get(run / RUNS) else {
                break;
            };
            let base = u32::try_from(run / RUNS * BLOCK).unwrap_or(u32::MAX);
            let start = run % RUNS * RUN;
            question.look(
                (&store, &above),
                (block, base),
                start,
                &mut marked,
                &mut sink,
            );
        }
        sink
    };
    let sinks = thread::scope(|scope| {
        let others: Vec<_> = (1..threads)
            .filter_map(|_| {
                let thread = thread::Builder::new().name("index-search".into());
                // With fewer of them it takes longer.
                thread.spawn_scoped(scope, work).ok()
            })
            .collect();
        let mut sinks = vec![work()];
        for other in others {
            match other.join() {
                Ok(sink) => sinks.push(sink),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        sinks
    });
    (!cancel.is_cancelled()).then_some(sinks)
}

/// An item that was found, as it is compared to others: the lesser comes first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct One {
    rank: u8,
    /// The seconds from when it was changed to the last time there is.
    age: u32,
    store: usize,
    id: u32,
}

/// The first `most` of all that come, and how many came.
struct Best {
    most: usize,
    total: usize,
    /// Up to twice as many as are wanted: they are not sorted until then.
    kept: Vec<One>,
    /// What is not before this one is none of them.
    limit: Option<One>,
}

impl Best {
    fn new(most: usize) -> Best {
        Best {
            most,
            total: 0,
            kept: Vec::new(),
            limit: None,
        }
    }

    fn push(&mut self, one: One) {
        if self.most == 0 || self.limit.is_some_and(|limit| one >= limit) {
            return;
        }
        self.kept.push(one);
        if self.kept.len() >= self.most.saturating_mul(2).max(64) {
            self.cut();
        }
    }

    fn cut(&mut self) {
        if self.kept.len() > self.most {
            let (_, last, _) = self.kept.select_nth_unstable(self.most - 1);
            self.limit = Some(*last);
            self.kept.truncate(self.most);
        }
    }

    fn add(&mut self, other: Best) {
        self.total += other.total;
        for one in other.kept {
            self.push(one);
        }
    }

    /// Them, the first one first. `None` once cancelled.
    fn sorted(mut self, cancel: &CancelToken) -> Option<Vec<One>> {
        self.cut();
        Some(in_order(&mut self.kept, cancel)?.copied().collect())
    }
}

/// The best of the store at a place among the others.
struct Of(usize, Best);

impl Sink for Of {
    fn take(&mut self, id: u32, _parent: u32, rank: u8, modified: u32) {
        self.1.total += 1;
        self.1.push(One {
            rank,
            age: u32::MAX - modified,
            store: self.0,
            id,
        });
    }
}

/// The folder of each item that was found, and the item.
impl Sink for Vec<(u32, u32)> {
    fn take(&mut self, id: u32, parent: u32, _rank: u8, _modified: u32) {
        self.push((parent, id));
    }
}

/// How many are sorted in one go.
const SORTED: usize = 1 << 13;

/// All of `all`, the least first. They are sorted a part at a time, and the parts put together as they are
/// asked for: to sort them all at once takes long for a million, and nothing could stop it. `None` once
/// cancelled.
fn in_order<'a, T: Ord>(
    all: &'a mut [T],
    cancel: &CancelToken,
) -> Option<impl Iterator<Item = &'a T>> {
    for part in all.chunks_mut(SORTED) {
        if cancel.is_cancelled() {
            return None;
        }
        part.sort_unstable();
    }
    let all: &[T] = all;
    // The least of each part that was not given yet, and where it is.
    let starts = (0..all.len()).step_by(SORTED);
    let mut least: BinaryHeap<_> = starts.map(|at| Reverse((&all[at], at))).collect();
    Some(iter::from_fn(move || {
        let Reverse((one, at)) = least.pop()?;
        let next = at + 1;
        if next % SORTED != 0 && next < all.len() {
            least.push(Reverse((&all[next], next)));
        }
        Some(one)
    }))
}

/// The items that were found, by their folders: of each folder the last one, and of each item the one before
/// it in the same folder.
struct ByFolder {
    last: HashMap<u32, usize>,
    before: Vec<usize>,
}

impl ByFolder {
    const NO_MORE: usize = usize::MAX;

    /// Of `all`, the folder of each item and the item. `None` once cancelled.
    fn new(all: &[(u32, u32)], cancel: &CancelToken) -> Option<ByFolder> {
        let mut last: HashMap<u32, usize> = HashMap::new();
        let mut before = Vec::with_capacity(all.len());
        for run in all.chunks(RUN) {
            if cancel.is_cancelled() {
                return None;
            }
            for (folder, _) in run {
                let at = before.len();
                before.push(last.insert(*folder, at).unwrap_or(Self::NO_MORE));
            }
        }
        Some(ByFolder { last, before })
    }

    /// The places of the items of a folder, from its last one on.
    fn of(&self, last: usize) -> impl Iterator<Item = usize> {
        iter::successors(Some(last), |at| {
            Some(self.before[*at]).filter(|before| *before != Self::NO_MORE)
        })
    }
}

/// The first `most` of `all`, items with their folders, by the paths of the folders and the names in each.
fn by_path(
    store: &Shared,
    all: &[(u32, u32)],
    most: usize,
    cancel: &CancelToken,
) -> Option<Vec<u32>> {
    let mut first = Vec::new();
    if most == 0 {
        return Some(first);
    }
    let found = ByFolder::new(all, cancel)?;
    let mut folders: Vec<(Vec<u8>, u32, usize)> = Vec::with_capacity(found.last.len());
    for (folder, last) in &found.last {
        if cancel.is_cancelled() {
            return None;
        }
        folders.push((store.read().folded_path(*folder), *folder, *last));
    }
    for (_, _, last) in in_order(&mut folders, cancel)? {
        let mut names: Vec<(Vec<u8>, u32)> = Vec::new();
        for at in found.of(*last) {
            if cancel.is_cancelled() {
                return None;
            }
            let (_, id) = all[at];
            names.push((store.read().folded(id).to_vec(), id));
        }
        let left = most - first.len();
        first.extend(in_order(&mut names, cancel)?.take(left).map(|(_, id)| *id));
        if first.len() == most {
            break;
        }
    }
    Some(first)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;
    use crate::{AnyOf, ItemKind, Part, Store};

    fn item(name: String) -> Item {
        Item {
            name: name.into(),
            kind: ItemKind::File,
            size: 0,
            modified: None,
            created: None,
            hidden: false,
            away: false,
        }
    }

    #[test]
    fn threads_together_find_what_one_does() {
        let mut store = Store::new("top".into());
        let items = (0..3 * BLOCK / 2).map(|at| item(format!("{at}")));
        store.set_folder(store.root_id(), items.collect());
        let store = Shared::new(store);
        let ask = Ask {
            all: vec![AnyOf {
                parts: vec![Part::Has("77".into())],
                not: false,
            }],
            ..Ask::default()
        };
        let (question, words) = Question::new(&ask);
        let found = |threads| {
            let above = Above::new(&store.read(), &words);
            let new = || Of(0, Best::new(100));
            let parts = scan(
                &store,
                &question,
                (above, threads),
                &CancelToken::new(),
                new,
            )
            .unwrap();
            assert_eq!(parts.len(), threads);
            let mut best = Best::new(100);
            for Of(_, part) in parts {
                best.add(part);
            }
            let total = best.total;
            let ids = best.sorted(&CancelToken::new()).unwrap();
            let ids: Vec<u32> = ids.iter().map(|one| one.id).collect();
            (total, ids)
        };
        assert_eq!(found(4), found(1));
    }

    #[test]
    fn a_search_that_is_cancelled_before_it_begins_waits_for_no_store() {
        let stores = [Arc::new(Shared::new(Store::new("top".into())))];
        let cancel = CancelToken::new();
        cancel.cancel();
        thread::scope(|scope| {
            let (tell, told) = mpsc::channel();
            let writing = stores[0].write();
            let (stores, cancel) = (&stores, &cancel);
            scope.spawn(move || {
                let found = search(stores, &Ask::default(), Order::Best, 9, cancel);
                tell.send(found).unwrap();
            });
            // Only one that waits takes so long.
            let found = told.recv_timeout(Duration::from_mins(1));
            drop(writing);
            assert_eq!(found, Ok(None));
        });
    }

    #[test]
    fn what_is_sorted_in_parts_comes_in_order() {
        for count in [0, 1, SORTED - 1, SORTED, SORTED + 1, 3 * SORTED + 7] {
            // Each twice, and far from in order.
            let mut all: Vec<usize> = (0..count).map(|at| at * 7_919 % count / 2).collect();
            let mut sorted = all.clone();
            sorted.sort_unstable();
            let cancel = CancelToken::new();
            assert!(in_order(&mut all, &cancel).unwrap().eq(&sorted), "{count}");
            cancel.cancel();
            assert!(count == 0 || in_order(&mut all, &cancel).is_none());
        }
    }

    #[test]
    fn the_best_are_kept_whatever_order_they_come_in() {
        let one = |at: u32| One {
            rank: u8::try_from(at % 3).unwrap(),
            age: at % 7,
            store: 0,
            id: at,
        };
        // Every number once, far from in order.
        let all: Vec<One> = (0..1_009).map(|at| one(at * 500 % 1_009)).collect();
        let mut sorted = all.clone();
        sorted.sort();
        for most in [0, 1, 63, 64, 500, 1_009, 5_000, usize::MAX] {
            let mut best = Best::new(most);
            for one in &all {
                best.push(*one);
            }
            let best = best.sorted(&CancelToken::new()).unwrap();
            assert!(best == sorted[..most.min(all.len())], "{most}");
        }
    }
}
