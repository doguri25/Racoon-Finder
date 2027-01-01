//! The collections (모음, FIND-07) as the windows of the app have them in common: a change made in one
//! goes to the others and to the file at once ([`Controller::collections_changed`]), written on
//! worker threads, one at a time. What is dropped or pasted on a collection is looked at on a worker
//! ([`Controller::collect`]), and so is what is to get a label that way ([`Controller::look_to_give`]).

use std::cell::{Cell, RefCell};
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use super::{Controller, spawn_worker, with};
use crate::collections::{Collections, FILE, Loaded, MOST_ITEMS};
use crate::config_file::Saver;
use crate::loader::Snapshot;
use crate::state::{Collecting, Originals, Renamed, ToGive};
use crate::ui_bridge::post;
use crate::{stickers, windows, words};

/// The collections, and what writes them.
#[derive(Debug)]
pub(super) struct KeptCollections {
    all: RefCell<Arc<Collections>>,
    saver: Saver,
    /// How many changes this run made.
    changes: Cell<u64>,
    /// The change that the file has.
    saved: Arc<AtomicU64>,
    /// Whether the user was told that they could not be written.
    failure_told: Cell<bool>,
}

impl KeptCollections {
    /// `collections`, written to the folder of `settings`; not, when `writable` says so.
    pub(super) fn new(
        collections: Collections,
        writable: bool,
        settings: &Saver,
    ) -> KeptCollections {
        KeptCollections {
            all: RefCell::new(Arc::new(collections)),
            saver: Saver::of(FILE, settings.config_dir().to_owned(), writable),
            changes: Cell::new(0),
            saved: Arc::default(),
            failure_told: Cell::new(false),
        }
    }

    /// Those of the last run, as they were read, and where a file that was no use went.
    pub(super) fn of(loaded: Loaded, settings: &Saver) -> (KeptCollections, Option<PathBuf>) {
        let kept = KeptCollections::new(loaded.collections, loaded.writable, settings);
        (kept, loaded.backup)
    }

    pub(super) fn all(&self) -> Arc<Collections> {
        Arc::clone(&self.all.borrow())
    }

    /// Whether changes are written at all.
    pub(super) fn writable(&self) -> bool {
        self.saver.writable()
    }

    /// The collections are `all` from now on.
    pub(super) fn change(&self, all: Arc<Collections>) {
        self.changes.set(self.changes.get() + 1);
        *self.all.borrow_mut() = all;
    }

    /// Writes them on a worker thread; `done` hears there how that went.
    fn save(&self, done: impl FnOnce(io::Result<()>) + Send + 'static) -> io::Result<()> {
        let (all, change, saved) = (self.all(), self.changes.get(), Arc::clone(&self.saved));
        self.saver.save_made_in_background(
            move || all.to_text(),
            move |result| {
                if result.is_ok() {
                    saved.fetch_max(change, Ordering::SeqCst);
                }
                done(result);
            },
        )
    }

    /// What is to be written as the app ends: `None` when the file has the last change.
    pub(super) fn last(&self) -> Option<LastCollections> {
        let change = self.changes.get();
        (self.saved.load(Ordering::SeqCst) < change).then(|| LastCollections {
            all: self.all(),
            saver: self.saver.clone(),
            change,
            saved: Arc::clone(&self.saved),
        })
    }

    pub(super) fn saver(&self) -> Saver {
        self.saver.clone()
    }
}

/// The collections as the app ends: the write of the last change may not have ended, or have failed.
#[derive(Clone, Debug)]
pub struct LastCollections {
    all: Arc<Collections>,
    saver: Saver,
    change: u64,
    saved: Arc<AtomicU64>,
}

impl LastCollections {
    /// Writes them after any write under way, and waits up to `wait` for it. Blocks.
    pub fn save_within(self, wait: Duration) {
        if let Ok(text) = self.all.to_text()
            && let Some(Ok(())) = self.saver.save_within(text, wait)
        {
            self.saved.fetch_max(self.change, Ordering::SeqCst);
        }
    }
}

impl Controller {
    /// The names of the collections, for 보기 ▸ 모음 ▸.
    pub(super) fn collection_names(&self) -> Vec<String> {
        let all = self.collections.all();
        all.iter().map(|one| one.name().to_owned()).collect()
    }

    /// The names of those that the items of pane `side` can go into, for 모음에 담기 ▸.
    pub(super) fn collections_to_fill(&self, side: usize) -> Vec<String> {
        let state = self.state.borrow();
        let state = state.as_ref();
        state.map_or_else(Vec::new, |state| state.collections_to_fill(side))
    }

    /// Whether the collection that pane `side` shows has items to take out as missing.
    pub(super) fn lists_missing(&self, side: usize) -> bool {
        let state = self.state.borrow();
        state
            .as_ref()
            .is_some_and(|state| state.lists_missing(side))
    }

    /// This window changed the collections, and gave one another name when `renamed` says so: they
    /// are saved, and every other window shows them.
    pub(super) fn collections_changed(&self, renamed: Option<&Renamed>) {
        let all = match self.state.borrow().as_ref() {
            Some(state) => Arc::clone(state.collections()),
            None => return,
        };
        self.collections.change(Arc::clone(&all));
        for other in windows::others(self.id) {
            with(other, |c| {
                // A window whose folders are still looked for takes them as it opens.
                if c.state.borrow().is_some() {
                    c.update(|state| state.set_collections(Arc::clone(&all), renamed));
                }
            });
        }
        let id = self.id;
        let started = self.collections.save(move |result| {
            if result.is_err() {
                post(id, Controller::collections_not_saved);
            }
        });
        if started.is_err() {
            self.collections_not_saved();
        }
    }

    /// A save of the collections failed: a notice says so, the first time.
    fn collections_not_saved(&self) {
        if !self.collections.failure_told.replace(true) {
            self.notice(words::collections_not_saved());
        }
    }

    /// Looks on a worker thread at what is to be put in a collection, and puts in what can be.
    pub(super) fn collect(&self, asked: Collecting) {
        let (id, loader) = (self.id, self.loader.clone());
        spawn_worker(id, "rf-ui-collect", move || {
            let (items, gone) = loader.items_to_keep(&asked.paths, MOST_ITEMS);
            post(id, move |c| {
                c.update(|state| state.collected(&asked, items, gone));
            });
        });
    }

    /// Asks on a worker thread which of the originals in the list of a label or a tag are on the disks they have
    /// it on, before something is done to them.
    pub(super) fn ask_originals(&self, asked: Originals) {
        let (id, loader) = (self.id, self.loader.clone());
        let stickers = Snapshot(self.stickers.all());
        spawn_worker(id, "rf-ui-originals", move || {
            let there = loader.on_their_disks(asked.paths.clone(), &asked.what, &stickers);
            post(id, move |c| {
                c.update(|state| state.originals_asked(&asked, there));
            });
        });
    }

    /// Looks on a worker thread at what is to get a label or a tag, and has it given to what can have it.
    pub(super) fn look_to_give(&self, asked: ToGive) {
        let (id, loader) = (self.id, self.loader.clone());
        spawn_worker(id, "rf-ui-give", move || {
            let (items, gone) = loader.items_to_keep(&asked.paths, stickers::MOST_ITEMS);
            post(id, move |c| {
                c.update(|state| state.looked_to_give(asked, items, gone));
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(name: &str) -> Arc<Collections> {
        let mut all = Collections::default();
        all.create(name).expect("a name");
        Arc::new(all)
    }

    #[test]
    fn the_end_writes_what_the_file_does_not_have() {
        const WAIT: Duration = Duration::from_secs(20);
        let dir = tempfile::tempdir().expect("a temp dir");
        let settings = Saver::new(dir.path().to_owned(), true);
        let kept = KeptCollections::new(Collections::default(), true, &settings);
        assert!(kept.last().is_none(), "nothing changed");

        kept.change(named("one"));
        let (sent, done) = std::sync::mpsc::channel();
        kept.save(move |result| {
            let _ = sent.send(result.is_ok());
        })
        .expect("the thread starts");
        assert_eq!(done.recv_timeout(WAIT), Ok(true));
        assert!(kept.last().is_none(), "the file has it");

        // One whose save never ran, or failed.
        kept.change(named("two"));
        kept.last().expect("not written").save_within(WAIT);
        assert!(kept.last().is_none());
        let loaded = crate::collections::load(dir.path()).collections;
        assert!(loaded.get("two").is_some() && loaded.get("one").is_none());
    }
}
