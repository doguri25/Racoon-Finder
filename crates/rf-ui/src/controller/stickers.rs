//! The labels and tags ([`crate::stickers`]) as the windows of the app have them in common. Their file is
//! read on a worker once the window shows, which does not wait for it: what is done before it has come
//! waits, and is done to what was read, in its order. They are written a moment after a change, on worker
//! threads, one at a time, and as the app ends.
//!
//! They go with what the jobs of the app do to files, and back as the user asks: module [`turns`].

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};
use std::{fmt, io};

use rf_core::VPath;
use slint::TimerMode;

use turns::{Followings, Turn};

use super::{Controller, Posted, spawn_worker};
use crate::config_file::Saver;
use crate::loader::{LoadEvent, Proved, Snapshot};
use crate::state::menu::MenuItem;
use crate::state::{AppState, StickerMenu, WornMenu, is_on};
use crate::stickers::Stickers;
use crate::stickers::file::{self, FILE, Loaded, News};
use crate::stickers::meet::Met;
use crate::windows::WindowId;
use crate::{windows, words};

mod turns;

/// How long after the last change they are written.
const SAVE_DELAY: Duration = Duration::from_secs(1);
/// How long after the first change that is not written they are at the latest, however many follow.
const SAVE_AT_MOST: Duration = Duration::from_secs(5);

/// What was known of the labels and tags when a worker was asked about the disks.
#[derive(Clone, Copy, Debug)]
pub(super) struct Since {
    /// Their file was read.
    read: bool,
    /// How many volumes had been ejected.
    ejected: usize,
    /// How many jobs had been followed.
    followed: usize,
}

/// Something to be done to the labels and tags, and when the user asked for it.
struct Edit(SystemTime, Box<dyn FnOnce(&mut Stickers) + Send>);

impl Edit {
    fn do_to(self, all: &mut Stickers) {
        let Edit(asked, edit) = self;
        all.asked_at(Some(asked));
        edit(all);
        all.asked_at(None);
    }
}

impl fmt::Debug for Edit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Edit")
    }
}

#[derive(Debug)]
enum Held {
    /// The file was not read yet: this is to be done then.
    Waiting(Vec<Edit>),
    Read(Arc<Stickers>),
    /// The app ends, and the file was not read before: the end does this, which waited for it.
    Ended(Late),
}

/// What waited for a file that did not come in time. Clones share it: it is done once. Only what writes it
/// locks it, for as long as it reads the file: the thread of the windows never does.
type Late = Arc<Mutex<Waited>>;

#[derive(Debug)]
enum Waited {
    /// To be done to what is in the file, and the jobs to be followed then.
    Undone(Vec<Edit>, Vec<Turn>),
    /// What there is since it was done: it stays, for a write that failed is tried again.
    Done(Arc<Stickers>),
}

/// The labels and tags, and what writes them.
pub struct KeptStickers {
    held: RefCell<Held>,
    /// The app's data folder.
    dir: PathBuf,
    /// Writes nothing once the file was found to be one that may not be written over.
    saver: RefCell<Saver>,
    /// How many changes this run made.
    changes: Cell<u64>,
    /// The change that the file has.
    saved: Arc<AtomicU64>,
    /// When the first change was made since the last save was asked for.
    unsaved_since: Cell<Option<Instant>>,
    timer: slint::Timer,
    /// Whether the user was told that they could not be written.
    failure_told: Cell<bool>,
    /// The volumes that were ejected in this run, one after another.
    ejected: RefCell<Vec<VPath>>,
    /// What is to be done in its turn.
    turns: RefCell<VecDeque<Turn>>,
    /// A worker does the first of them.
    working: Cell<bool>,
    /// How often one did it for nothing, since something else was done meanwhile.
    in_vain: Cell<u8>,
    /// How many there have been, and how many of these the end has counted as a change.
    asked: Cell<u64>,
    counted: Cell<u64>,
    followed: RefCell<Followings>,
    /// What is to be looked for once no job runs any more, as it was not where a job was to delete it whose end
    /// was heard of then.
    unsure: RefCell<Vec<(Vec<VPath>, SystemTime)>>,
    /// Hands what a worker found out to the thread of the windows; the tests, which have no event loop, put a
    /// stand-in here.
    back: Cell<fn(WindowId, Posted)>,
}

impl fmt::Debug for KeptStickers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeptStickers")
            .field("held", &self.held)
            .field("changes", &self.changes)
            .finish_non_exhaustive()
    }
}

impl KeptStickers {
    /// Those of the app's data folder `dir`, which are still to be read ([`KeptStickers::came`]).
    pub fn new(dir: PathBuf) -> KeptStickers {
        KeptStickers {
            held: RefCell::new(Held::Waiting(Vec::new())),
            saver: RefCell::new(Saver::of(FILE, dir.clone(), true)),
            dir,
            changes: Cell::new(0),
            saved: Arc::default(),
            unsaved_since: Cell::new(None),
            timer: slint::Timer::default(),
            failure_told: Cell::new(false),
            ejected: RefCell::default(),
            turns: RefCell::default(),
            working: Cell::new(false),
            in_vain: Cell::new(0),
            asked: Cell::new(0),
            counted: Cell::new(0),
            followed: RefCell::default(),
            unsure: RefCell::default(),
            back: Cell::new(turns::to_the_windows),
        }
    }

    /// None at all, without a look at a file: what there is once the file of a first run was read. They are
    /// written to `dir` when `writable` says so.
    pub fn empty(dir: PathBuf, writable: bool) -> KeptStickers {
        let kept = KeptStickers::new(dir);
        *kept.held.borrow_mut() = Held::Read(Arc::default());
        *kept.saver.borrow_mut() = Saver::of(FILE, kept.dir.clone(), writable);
        kept
    }

    /// All of them; none before the file was read.
    pub fn all(&self) -> Arc<Stickers> {
        match &*self.held.borrow() {
            Held::Read(all) => Arc::clone(all),
            Held::Waiting(_) | Held::Ended(_) => Arc::default(),
        }
    }

    /// Whether their file was read.
    pub fn is_read(&self) -> bool {
        matches!(*self.held.borrow(), Held::Read(_))
    }

    /// Does `edit` to them, and plans to write them when it changed them. What it gives; `None` when it
    /// waits for their file, and is done once that was read.
    pub fn change<R>(
        self: &Rc<Self>,
        edit: impl FnOnce(&mut Stickers) -> R + Send + 'static,
    ) -> Option<R> {
        let (done, changed) = match &mut *self.held.borrow_mut() {
            Held::Waiting(waiting) => {
                let edit = Box::new(|all: &mut Stickers| {
                    edit(all);
                });
                waiting.push(Edit(SystemTime::now(), edit));
                return None;
            }
            Held::Read(all) => {
                let before = all.text_serial();
                let done = edit(Arc::make_mut(all));
                (done, all.text_serial() != before)
            }
            Held::Ended(_) => return None,
        };
        if changed {
            self.changed();
        }
        Some(done)
    }

    /// Their file was read as `loaded`: what waited for it is done. What the user is to be told of it.
    pub fn came(self: &Rc<Self>, loaded: Loaded) -> Option<News> {
        let to_repair = loaded.to_repair();
        let mut all = loaded.stickers;
        let before = all.text_serial();
        {
            let mut held = self.held.borrow_mut();
            let Held::Waiting(waiting) = &mut *held else {
                return None;
            };
            for edit in std::mem::take(waiting) {
                edit.do_to(&mut all);
            }
            if !loaded.writable {
                *self.saver.borrow_mut() = Saver::of(FILE, self.dir.clone(), false);
            }
            let changed = to_repair || all.text_serial() != before;
            *held = Held::Read(Arc::new(all));
            if !changed {
                return loaded.news;
            }
        }
        self.changed();
        loaded.news
    }

    /// What a worker that is asked now knows.
    pub(super) fn now(&self) -> Since {
        Since {
            read: self.is_read(),
            ejected: self.ejected.borrow().len(),
            followed: self.followed.borrow().count(),
        }
    }

    /// The volumes at `roots` were ejected: what is on them does not show until they are seen again.
    pub(super) fn disks_gone(self: &Rc<Self>, roots: &[VPath]) {
        self.ejected.borrow_mut().extend_from_slice(roots);
        let roots = roots.to_vec();
        self.change(move |all| {
            for root in &roots {
                all.disk_gone(root);
            }
        });
    }

    /// Takes what a worker found out about the disks, which knew `since` as it was asked. It may have seen one
    /// that was ejected meanwhile, which is not there for all that: another one may be in its place. So may
    /// another file be where a job has moved one away. While a worker takes the items along with the files of
    /// a job, it waits.
    pub(super) fn learned(self: &Rc<Self>, since: Since, proved: Proved) {
        if self.working.get() {
            self.turns
                .borrow_mut()
                .push_back(Turn::Told { since, proved });
            return;
        }
        let Proved { mut seen, mut met } = proved;
        seen.retain(|disk| !self.is_ejected(since, &disk.root));
        let followed = self.followed.borrow();
        met.retain(|met| {
            let from = match met {
                Met::Moved { from, .. } | Met::Respelled { from, .. } => Some(from),
                Met::Renewed { .. } => None,
            };
            let places = std::iter::once(met.path()).chain(from);
            !self.is_ejected(since, met.path()) && !followed.touched(since.followed, places)
        });
        drop(followed);
        self.change(move |all| {
            for disk in &seen {
                all.disk_seen(disk);
            }
            all.meet_them(met);
        });
    }

    /// Whether `path` was on a volume that was ejected after `since`.
    fn is_ejected(&self, since: Since, path: &VPath) -> bool {
        let ejected = self.ejected.borrow();
        is_on(path, ejected.get(since.ejected..).unwrap_or_default())
    }

    /// Notes a change, and plans the save of it.
    fn changed(self: &Rc<Self>) {
        self.changes.set(self.changes.get() + 1);
        if !self.saver.borrow().writable() {
            return;
        }
        let now = Instant::now();
        let since = self.unsaved_since.get().unwrap_or(now);
        self.unsaved_since.set(Some(since));
        let kept = Rc::downgrade(self);
        self.timer
            .start(TimerMode::SingleShot, save_in(since, now), move || {
                if let Some(kept) = kept.upgrade() {
                    kept.save();
                }
            });
    }

    /// Writes them on a worker thread.
    fn save(&self) {
        self.unsaved_since.set(None);
        let Some(last) = self.last() else {
            return;
        };
        let (saver, change, saved) = (last.saver.clone(), last.change, Arc::clone(&last.saved));
        let started = saver.save_made_in_background(
            move || last.text(),
            move |result| match result {
                Ok(()) => {
                    saved.fetch_max(change, Ordering::SeqCst);
                }
                Err(_) => windows::post_active(Controller::labels_not_saved),
            },
        );
        if started.is_err() {
            windows::post_active(Controller::labels_not_saved);
        }
    }

    /// What is to be written now: `None` when the file has the last change, when it was not read yet, or
    /// when it may not be written over.
    pub(super) fn last(&self) -> Option<LastStickers> {
        let Held::Read(all) = &*self.held.borrow() else {
            return None;
        };
        self.unsaved(Made::All(Arc::clone(all)))
    }

    /// What is to be written as the app ends: [`KeptStickers::last`], or what waited for a file that did
    /// not come in time. The end reads it then, and what comes of it later is not taken. Asked again, it
    /// gives the same until that is written.
    pub(super) fn end(&self) -> Option<LastStickers> {
        self.timer.stop();
        let mut held = self.held.borrow_mut();
        let turns: Vec<Turn> = self.turns.borrow().iter().cloned().collect();
        if let Held::Waiting(waiting) = &mut *held {
            let waited = std::mem::take(waiting);
            if !(waited.is_empty() && turns.is_empty()) {
                // All of it is one change, which the file does not have.
                self.changes.set(self.changes.get() + 1);
            }
            let waited = Waited::Undone(waited, turns);
            *held = Held::Ended(Arc::new(Mutex::new(waited)));
        } else if let Held::Read(all) = &*held
            && !turns.is_empty()
        {
            // A worker is at it, for which nobody waits any more. All of it is one change.
            if self.counted.replace(self.asked.get()) != self.asked.get() {
                self.changes.set(self.changes.get() + 1);
            }
            return self.unsaved(Made::Behind(Arc::clone(all), turns));
        }
        let Held::Ended(late) = &*held else {
            drop(held);
            return self.last();
        };
        self.unsaved(Made::Unread(Arc::clone(late)))
    }

    /// `made`, to be written, when the file does not have the last change and may be written over.
    fn unsaved(&self, made: Made) -> Option<LastStickers> {
        let change = self.changes.get();
        let saver = self.saver.borrow();
        let unsaved = self.saved.load(Ordering::SeqCst) < change && saver.writable();
        unsaved.then(|| LastStickers {
            made,
            dir: self.dir.clone(),
            saver: saver.clone(),
            change,
            saved: Arc::clone(&self.saved),
        })
    }

    pub(super) fn saver(&self) -> Saver {
        self.saver.borrow().clone()
    }
}

/// How long to wait with a save at `now`, when the first change since the last one was made at `since`.
fn save_in(since: Instant, now: Instant) -> Duration {
    SAVE_DELAY.min((since + SAVE_AT_MOST).saturating_duration_since(now))
}

/// What the text of the file is made of.
#[derive(Clone, Debug)]
enum Made {
    All(Arc<Stickers>),
    /// These, and what is still to be done to them.
    Behind(Arc<Stickers>, Vec<Turn>),
    /// The file, which was not read, and what is to be done to it.
    Unread(Late),
}

/// The labels and tags as the app ends: the write of the last change may not have ended, or have failed.
#[derive(Clone, Debug)]
pub struct LastStickers {
    made: Made,
    dir: PathBuf,
    saver: Saver,
    change: u64,
    saved: Arc<AtomicU64>,
}

impl LastStickers {
    /// The text to write. Blocks.
    fn text(&self) -> io::Result<String> {
        match &self.made {
            Made::All(all) => Ok(file::text_to_save(&self.dir, all)),
            Made::Behind(all, turns) => {
                let mut all = Stickers::clone(all);
                turns::do_all(turns, &mut all);
                Ok(file::text_to_save(&self.dir, &all))
            }
            Made::Unread(late) => {
                let all = done_late(&self.dir, late)?;
                Ok(file::text_to_save(&self.dir, &all))
            }
        }
    }

    /// Writes them after any write under way, and waits up to `wait` for it. Blocks.
    pub fn save_within(self, wait: Duration) {
        let (saver, change, saved) = (self.saver.clone(), self.change, Arc::clone(&self.saved));
        if let Some(Ok(())) = saver.save_made_within(move || self.text(), wait) {
            saved.fetch_max(change, Ordering::SeqCst);
        }
    }
}

/// What there is once `late` is done to what is in the file of `dir`. An error when that could not be read
/// or may not be written over: what waited stays undone then, for another try.
fn done_late(dir: &Path, late: &Late) -> io::Result<Arc<Stickers>> {
    let mut late = late.lock().unwrap_or_else(PoisonError::into_inner);
    let (edits, turns) = match &mut *late {
        Waited::Done(all) => return Ok(Arc::clone(all)),
        Waited::Undone(edits, turns) => (edits, turns),
    };
    let mut loaded = file::load(dir);
    if !loaded.writable {
        return Err(io::Error::other("the file may not be written over"));
    }
    for edit in std::mem::take(edits) {
        edit.do_to(&mut loaded.stickers);
    }
    turns::do_all(turns, &mut loaded.stickers);
    let all = Arc::new(loaded.stickers);
    *late = Waited::Done(Arc::clone(&all));
    Ok(all)
}

impl Controller {
    /// Reads the file of the labels and tags on a worker thread: posted as the app starts, so that the
    /// window shows first.
    pub(super) fn read_stickers(&self) {
        let dir = self.stickers.dir.clone();
        spawn_worker(self.id, "rf-ui-labels", move || {
            let loaded = file::load(&dir);
            windows::post_active(move |c| c.stickers_came(loaded));
        });
    }

    fn stickers_came(&self, loaded: Loaded) {
        if let Some(news) = self.stickers.came(loaded) {
            self.notice(&words::labels_news(&news));
        }
        self.share_stickers();
        self.go_on_with_stickers();
        // The lists that came before them could not ask for what they have.
        windows::for_each(|c| c.look_up_stickers(None));
    }

    /// Has the disks asked for the labels and tags of the lists that show already: that of the request
    /// `generation`, or all of them.
    fn look_up_stickers(&self, generation: Option<u64>) {
        let stickers = Snapshot(self.stickers.all());
        if stickers.0.is_empty() {
            return;
        }
        let lists = self
            .state
            .borrow()
            .as_ref()
            .map(|state| state.shown_lists(generation));
        let (id, since) = (self.id, self.stickers.now());
        let back = self.panel.calls.get().post;
        for list in lists.unwrap_or_default() {
            self.loader
                .meet_again(list, stickers.clone(), move |event| {
                    back(id, Box::new(move |c| c.list_told(event, since)));
                });
        }
    }

    /// Takes what the worker of a list tells, which knew `since` as it was asked. What it says of the disks is
    /// of no use once the tab has left the list: another one may be there by now.
    pub(super) fn list_told(&self, event: LoadEvent, since: Since) {
        let generation = event.generation();
        let proved = match event {
            LoadEvent::Disk { seen, .. } => Proved {
                seen: vec![*seen],
                met: Vec::new(),
            },
            LoadEvent::Met { met, .. } => Proved {
                seen: Vec::new(),
                met,
            },
            event => {
                let came = matches!(event, LoadEvent::Listed { .. });
                let changed = matches!(event, LoadEvent::Changes { .. });
                self.loaded(event);
                if changed {
                    self.sums_follow_list(generation);
                }
                if came && !since.read && self.stickers.is_read() {
                    self.look_up_stickers(Some(generation));
                }
                return;
            }
        };
        let state = self.state.borrow();
        let waits = state
            .as_ref()
            .is_some_and(|state| state.has_list(generation));
        drop(state);
        if waits {
            self.stickers.learned(since, proved);
            self.share_stickers();
        }
    }

    /// The menu of the labels that the search window can ask for ([`AppState::search_labels`]).
    pub(super) fn search_labels(&self) -> Vec<MenuItem> {
        let state = self.state.borrow();
        state
            .as_ref()
            .map(AppState::search_labels)
            .unwrap_or_default()
    }

    /// What the filter box's menu has about labels and tags ([`AppState::worn_menu`]).
    pub(super) fn worn_menu(&self) -> WornMenu {
        let state = self.state.borrow();
        state.as_ref().map(AppState::worn_menu).unwrap_or_default()
    }

    /// What 라벨과 태그 ▸ of the item menu of pane `side` shows ([`AppState::sticker_menu`]).
    pub(super) fn sticker_menu(&self, side: usize) -> Option<StickerMenu> {
        self.state.borrow().as_ref()?.sticker_menu(side)
    }

    /// Has a worker find out which disks the items at `paths` are on, which were just given a label or a tag,
    /// and what tells them from others: they have it in every list already.
    pub fn prove_stickers(&self, paths: Vec<VPath>) {
        let (id, since, back) = (self.id, self.stickers.now(), self.stickers.back.get());
        let stickers = Snapshot(self.stickers.all());
        self.loader.prove(paths, stickers, move |proved| {
            let taken: Posted = Box::new(move |c| {
                c.stickers.learned(since, proved);
                c.share_stickers();
            });
            back(id, taken);
        });
    }

    /// A save of the labels and tags failed: a notice says so, the first time.
    fn labels_not_saved(&self) {
        if !self.stickers.failure_told.replace(true) {
            self.notice(words::labels_not_saved());
        }
    }
}

#[cfg(test)]
mod tests {
    use rf_core::{Entry, EntryKind, FileId};
    use slint::Model as _;

    use super::super::testkit::Bench;
    use super::super::{Posted, WindowCalls};
    use super::*;
    use crate::pane::LoadStatus;
    use crate::state::LEFT;
    use crate::stickers::disks::DiskSeen;
    use crate::stickers::file::to_text;
    use crate::stickers::meet::Met;
    use crate::stickers::tests::{at, give, items, label_at, whole};
    use crate::stickers::{Change, Changed, Label, LabelChange, Proof, Targets};

    const WAIT: Duration = Duration::from_secs(20);

    /// Gives the file `name` the label `label`.
    fn label(name: &'static str, label: Label) -> impl FnOnce(&mut Stickers) -> Changed + Send {
        move |all| {
            let targets = [Targets {
                folder: VPath::local(std::env::temp_dir()).expect("a folder"),
                names: vec![(name.into(), false)],
            }];
            let change = Change {
                label: LabelChange::Give(label),
                ..Change::default()
            };
            all.change(&targets, &change)
        }
    }

    /// How many items have each of the labels red, green and blue.
    fn counts(all: &Stickers) -> [usize; 3] {
        let used = all.used();
        [Label::Red, Label::Green, Label::Blue].map(|label| used.label(label))
    }

    fn in_file(dir: &Path) -> [usize; 3] {
        let loaded = file::load(dir);
        assert!(loaded.news.is_none(), "{:?}", loaded.news);
        counts(&loaded.stickers)
    }

    /// The data folder of a run that left one red label.
    fn with_one() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("a temp dir");
        let mut all = Stickers::default();
        label("one", Label::Red)(&mut all);
        let text = file::text_to_save(dir.path(), &all);
        FILE.write(dir.path(), &text).expect("written");
        dir
    }

    #[test]
    fn a_change_before_the_file_is_read_is_kept() {
        let dir = with_one();
        let kept = Rc::new(KeptStickers::new(dir.path().to_owned()));
        assert!(kept.change(label("two", Label::Green)).is_none());
        kept.change(label("two", Label::Blue));
        assert!(!kept.is_read());
        assert_eq!(counts(&kept.all()), [0, 0, 0], "nothing is known yet");
        assert!(kept.last().is_none(), "nothing is written over the file");

        assert_eq!(kept.came(file::load(dir.path())), None);

        assert_eq!(counts(&kept.all()), [1, 0, 1], "done in their order");
        assert!(kept.timer.running(), "they are to be written");
        kept.last().expect("not written").save_within(WAIT);
        assert_eq!(in_file(dir.path()), [1, 0, 1]);
        assert!(kept.last().is_none(), "the file has them");
        // Read once: another answer changes nothing.
        kept.came(Loaded::default());
        assert_eq!(counts(&kept.all()), [1, 0, 1]);
    }

    #[test]
    fn what_waits_for_the_file_is_written_as_the_app_ends() {
        let dir = with_one();
        let kept = Rc::new(KeptStickers::new(dir.path().to_owned()));
        assert!(kept.end().is_none(), "nothing waits");

        let kept = Rc::new(KeptStickers::new(dir.path().to_owned()));
        kept.change(label("two", Label::Green));
        let loaded = file::load(dir.path());
        // Asked again, when the first end could not start its work.
        assert!(kept.end().is_some());
        kept.end().expect("one waits").save_within(WAIT);
        assert_eq!(in_file(dir.path()), [1, 1, 0]);
        // The file as it was before comes late, and is not written again.
        assert_eq!(kept.came(loaded), None);
        assert!(kept.end().is_none() && !kept.timer.running());
        assert_eq!(in_file(dir.path()), [1, 1, 0]);
    }

    #[test]
    fn what_the_end_could_not_write_is_tried_again() {
        let dir = with_one();
        let (file, temp) = (FILE.path(dir.path()), FILE.temp_path(dir.path()));
        // A folder where a save makes its new file: the file is read, and not written.
        let kept = Rc::new(KeptStickers::new(dir.path().to_owned()));
        kept.change(label("two", Label::Green));
        std::fs::create_dir(&temp).expect("a folder");
        kept.end().expect("one waits").save_within(WAIT);
        std::fs::remove_dir(&temp).expect("it goes");
        assert_eq!(in_file(dir.path()), [1, 0, 0]);
        kept.end().expect("not written").save_within(WAIT);
        assert_eq!(in_file(dir.path()), [1, 1, 0]);
        assert!(kept.end().is_none(), "the file has it");

        // The same for a file that cannot be read for a moment.
        let kept = Rc::new(KeptStickers::new(dir.path().to_owned()));
        kept.change(label("three", Label::Blue));
        let away = dir.path().join("away");
        std::fs::rename(&file, &away).expect("moved");
        std::fs::create_dir(&file).expect("a folder");
        kept.end().expect("one waits").save_within(WAIT);
        std::fs::remove_dir(&file).expect("it goes");
        std::fs::rename(&away, &file).expect("moved back");
        kept.end().expect("not written").save_within(WAIT);
        assert_eq!(in_file(dir.path()), [1, 1, 1]);
        assert!(kept.end().is_none(), "the file has it");
    }

    #[test]
    fn what_the_end_still_writes_is_waited_for_again() {
        let dir = with_one();
        let kept = Rc::new(KeptStickers::new(dir.path().to_owned()));
        let (begin, begun) = std::sync::mpsc::channel();
        let (go, gone) = std::sync::mpsc::channel::<()>();
        kept.change(move |all| {
            let _ = begin.send(());
            let _ = gone.recv();
            label("two", Label::Green)(all);
        });
        // The first wait ends before the write does.
        kept.end().expect("one waits").save_within(Duration::ZERO);
        begun.recv_timeout(WAIT).expect("it is under way");

        // Asked on the thread of the windows, which does not wait for the write either.
        let again = kept.end().expect("not written yet");

        drop(go);
        again.save_within(WAIT);
        assert_eq!(in_file(dir.path()), [1, 1, 0]);
        assert!(kept.end().is_none(), "the file has it");
    }

    #[test]
    fn the_end_writes_what_the_file_does_not_have() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let kept = Rc::new(KeptStickers::empty(dir.path().to_owned(), true));
        kept.change(|_| ());
        assert!(kept.last().is_none(), "nothing changed");
        assert!(!kept.timer.running());

        let changed = kept.change(label("one", Label::Red));
        assert_eq!(changed.map(|changed| changed.items), Some(1));
        assert!(kept.timer.running());
        // A save waits for its moment as the app ends.
        kept.end().expect("not written").save_within(WAIT);
        assert!(!kept.timer.running());
        assert!(kept.end().is_none());
        assert_eq!(in_file(dir.path()), [1, 0, 0]);

        // The save of the timer.
        kept.change(label("two", Label::Blue));
        kept.save();
        let asked = Instant::now();
        while kept.last().is_some() {
            assert!(asked.elapsed() < WAIT, "it is written");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(in_file(dir.path()), [1, 0, 1]);
    }

    #[test]
    fn a_file_that_is_not_ours_is_not_written() {
        let newer = "{\"format\":2}\n";
        let dir = tempfile::tempdir().expect("a temp dir");
        FILE.write(dir.path(), newer).expect("written");
        // As it is read, and when the app ends before that.
        let kept = Rc::new(KeptStickers::new(dir.path().to_owned()));
        kept.change(label("one", Label::Red));
        kept.end().expect("one waits").save_within(WAIT);
        assert_eq!(FILE.read(dir.path()).expect("the file"), newer);

        let kept = Rc::new(KeptStickers::new(dir.path().to_owned()));
        kept.change(label("one", Label::Red));
        assert_eq!(kept.came(file::load(dir.path())), Some(News::Newer));
        kept.change(label("two", Label::Red));
        assert_eq!(counts(&kept.all()), [2, 0, 0], "they show all the same");
        assert!(!kept.timer.running());
        kept.save();
        assert!(kept.end().is_none());
        assert!(!kept.saver().writable());
        assert_eq!(FILE.read(dir.path()).expect("the file"), newer);
    }

    #[test]
    fn a_damaged_file_is_written_again_soon() {
        let dir = with_one();
        let text = FILE.read(dir.path()).expect("the file");
        let cut = text.find("{\"end\"").expect("an end");
        std::fs::write(FILE.path(dir.path()), &text[..cut]).expect("cut");
        let kept = Rc::new(KeptStickers::new(dir.path().to_owned()));

        let news = kept.came(file::load(dir.path()));

        assert!(matches!(news, Some(News::Damaged(_))), "{news:?}");
        assert!(kept.timer.running());
        kept.end().expect("it is to be written").save_within(WAIT);
        assert_eq!(in_file(dir.path()), [1, 0, 0]);
    }

    /// The disk `id` is at `root`, and no more is known of it.
    fn disk(id: &str, root: &str) -> Proved {
        Proved {
            seen: vec![DiskSeen::new(Some(id.to_owned()), at(root), true)],
            met: Vec::new(),
        }
    }

    /// The labels of an earlier run: a red file on the disk `one` at `e`, and one on `two` at `f`.
    fn of_two_disks() -> Stickers {
        let mut all = Stickers::default();
        for (id, root) in [("one", "e"), ("two", "f")] {
            all.disk_seen(&disk(id, root).seen[0]);
            all.change(&items(root, &["a.txt"]), &give(Label::Red));
        }
        whole(&to_text(&all))
    }

    fn shows(kept: &KeptStickers) -> [bool; 2] {
        let all = kept.all();
        ["e/a.txt", "f/a.txt"].map(|path| label_at(&all, path).is_some())
    }

    #[test]
    fn a_disk_that_is_seen_is_nothing_to_write() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let kept = Rc::new(KeptStickers::new(dir.path().to_owned()));
        // It answers before the file is read.
        kept.learned(kept.now(), disk("one", "e"));
        let loaded = Loaded {
            stickers: of_two_disks(),
            writable: true,
            ..Loaded::default()
        };
        assert_eq!(kept.came(loaded), None);
        assert_eq!(shows(&kept), [true, false]);
        kept.learned(kept.now(), disk("two", "f"));
        assert_eq!(shows(&kept), [true, true]);
        kept.disks_gone(&[at("e")]);
        assert_eq!(shows(&kept), [false, true]);
        assert!(!kept.timer.running() && kept.last().is_none());
    }

    /// The worker may have asked the disk just before it went.
    #[test]
    fn what_was_asked_before_an_eject_does_not_bring_the_disk_back() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let kept = Rc::new(KeptStickers::empty(dir.path().to_owned(), false));
        kept.change(|all| *all = of_two_disks());
        let before = kept.now();
        kept.disks_gone(&[at("e")]);
        for (id, root) in [("one", "e"), ("two", "f")] {
            kept.learned(before, disk(id, root));
        }
        assert_eq!(shows(&kept), [false, true]);
        // It is put in again.
        kept.learned(kept.now(), disk("one", "e"));
        assert_eq!(shows(&kept), [true, true]);
        // What was seen of its items may be of the one before it; of the other disk it is as good as ever.
        let met = |root: &str| Proved {
            met: vec![Met::Renewed {
                path: at(&format!("{root}/a.txt")),
                proof: Proof {
                    file: Some(FileId(7)),
                    made: None,
                },
                as_of: None,
            }],
            ..Proved::default()
        };
        let text = to_text(&kept.all());
        kept.learned(before, met("e"));
        assert!(to_text(&kept.all()) == text, "an item of the ejected disk");
        kept.learned(before, met("f"));
        assert!(to_text(&kept.all()) != text, "an item of the other");
    }

    #[test]
    fn what_comes_for_a_list_that_is_no_more_is_dropped() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a temp dir");
        let bench = Bench::new(dir.path(), dir.path(), dir.path(), &[], (1280.0, 800.0));
        let c = bench.controller();
        c.stickers.change(|all| *all = of_two_disks());
        let generation = || {
            let state = c.state.borrow();
            state.as_ref().expect("a state").tab(LEFT).generation()
        };
        let told = |generation, id, root| {
            let seen = disk(id, root).seen.remove(0);
            let seen = Box::new(seen);
            c.list_told(LoadEvent::Disk { generation, seen }, c.stickers.now());
        };
        let old = generation();
        told(old, "one", "e");
        assert_eq!(shows(&c.stickers), [true, false]);
        // The tab lists its folder again.
        c.update(|state| {
            state.loaded(LoadEvent::Rescan { generation: old });
            Vec::new()
        });
        assert_ne!(generation(), old);
        told(old, "two", "f");
        assert_eq!(shows(&c.stickers), [true, false]);
        told(generation(), "two", "f");
        assert_eq!(shows(&c.stickers), [true, true]);
        bench.finish();
    }

    /// What the workers of the next test hand to the thread of the windows.
    static HANDED: Mutex<Vec<Posted>> = Mutex::new(Vec::new());

    /// The file of the labels may be read after the first lists came, and while another is on its way.
    #[test]
    fn labels_read_after_a_list_show_in_it() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a temp dir");
        let rows = vec![Entry::new("a.txt", EntryKind::File)];
        let bench = Bench::new(dir.path(), dir.path(), dir.path(), &rows, (1280.0, 800.0));
        let c = bench.controller();
        c.panel.calls.set(WindowCalls {
            post: |_, work| HANDED.lock().expect("no test panicked").push(work),
            ..c.panel.calls.get()
        });
        let folder = VPath::local(dir.path()).expect("local");
        let path = folder.join("a.txt").expect("a name");
        // Given just before the last run ended: it is on whatever disk the folder turns out to be on.
        let in_file = || {
            let mut all = Stickers::default();
            let targets = [Targets {
                folder: folder.clone(),
                names: vec![("a.txt".into(), false)],
            }];
            all.change(&targets, &give(Label::Red));
            whole(&to_text(&all))
        };
        let shows = || c.stickers.all().at(&path).is_some();
        let comes_to_show = |what: &str| {
            let asked = Instant::now();
            while !shows() {
                assert!(asked.elapsed() < WAIT, "{what}");
                let handed = std::mem::take(&mut *HANDED.lock().expect("no test panicked"));
                for work in handed {
                    work(c);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        };

        *c.stickers.held.borrow_mut() = Held::Waiting(Vec::new());
        c.stickers_came(Loaded {
            stickers: in_file(),
            ..Loaded::default()
        });
        assert!(!shows(), "its disk was not asked yet");
        comes_to_show("the lists that show are looked at");

        // All that is still to come of those lists is of a disk that has gone.
        let top = dir.path().ancestors().last().expect("a root");
        c.stickers.disks_gone(&[VPath::local(top).expect("local")]);
        let again = in_file();
        c.stickers.change(move |all| *all = again);
        let generation = || {
            let state = c.state.borrow();
            state.as_ref().expect("a state").tab(LEFT).generation()
        };
        let old = generation();
        c.update(|state| {
            state.loaded(LoadEvent::Rescan { generation: old });
            Vec::new()
        });
        let since = Since {
            read: false,
            ..c.stickers.now()
        };
        let listed = LoadEvent::Listed {
            generation: generation(),
            entries: rows,
        };
        c.list_told(listed, since);
        assert!(!shows());
        comes_to_show("a list that was asked for before the file is looked at as it comes");
        bench.finish();
    }

    /// A row shows its label from the moment its disk is seen until it has gone, and goes from under a filter
    /// then.
    #[test]
    fn rows_show_the_labels_of_the_disks_that_are_there() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a temp dir");
        let rows = vec![
            Entry::new("a.txt", EntryKind::File),
            Entry::new("b.txt", EntryKind::File),
        ];
        let bench = Bench::new(dir.path(), dir.path(), dir.path(), &rows, (1280.0, 800.0));
        let c = bench.controller();
        let root = VPath::local(dir.path()).expect("local");
        let targets = [Targets {
            folder: root.clone(),
            names: vec![("a.txt".into(), false)],
        }];
        let here = Proved {
            seen: vec![DiskSeen::new(Some("one".to_owned()), root.clone(), true)],
            met: Vec::new(),
        };
        let mut all = Stickers::default();
        all.disk_seen(&here.seen[0]);
        all.change(&targets, &give(Label::Red));
        let all = whole(&to_text(&all));
        c.stickers.change(|held| *held = all);
        c.share_stickers();
        let shown = || -> Vec<(String, String)> {
            let rows = bench.window.get_left_pane().rows;
            rows.iter()
                .map(|row| (row.name.into(), row.label_name.into()))
                .collect()
        };
        let row = |name: &str, label: &str| (name.to_owned(), label.to_owned());
        assert_eq!(shown(), [row("a.txt", ""), row("b.txt", "")]);

        c.stickers.learned(c.stickers.now(), here);
        c.share_stickers();
        assert_eq!(shown(), [row("a.txt", "빨강"), row("b.txt", "")]);
        assert!(c.place_command("filter-worn:label:red"));
        assert_eq!(shown(), [row("a.txt", "빨강")]);
        assert_eq!(bench.window.get_filter_chips().row_count(), 1);

        c.stickers.disks_gone(&[root]);
        c.share_stickers();
        assert_eq!(shown(), []);
        bench.window.invoke_filter_cleared();
        assert_eq!(shown(), [row("a.txt", ""), row("b.txt", "")]);
        assert_eq!(bench.window.get_filter_chips().row_count(), 0);
        bench.finish();
    }

    /// Only a list that is there is looked at once the file is read: one that is asked for again is when it
    /// comes.
    #[test]
    fn a_list_that_is_on_its_way_does_not_show() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a temp dir");
        let bench = Bench::new(dir.path(), dir.path(), dir.path(), &[], (1280.0, 800.0));
        let c = bench.controller();
        let lists = || {
            let state = c.state.borrow();
            let lists = state.as_ref().expect("a state").shown_lists(None);
            let lists = lists.into_iter().map(|list| (list.generation, list.path));
            lists.collect::<Vec<_>>()
        };
        let both = lists();
        let here = VPath::local(dir.path()).expect("local");
        assert_eq!(both.len(), 2);
        assert!(both.iter().all(|(_, path)| *path == here));
        // One is asked for again, and has not come.
        c.update(|state| {
            state.loaded(LoadEvent::Rescan {
                generation: both[0].0,
            });
            assert_eq!(state.tab(LEFT).status(), LoadStatus::Loading);
            Vec::new()
        });
        assert_eq!(lists(), both[1..]);
        bench.finish();
    }

    #[test]
    fn a_save_waits_for_a_pause_but_not_for_long() {
        let first = Instant::now();
        let after = |millis| save_in(first, first + Duration::from_millis(millis));
        assert_eq!(after(0), SAVE_DELAY);
        assert_eq!(after(3_900), SAVE_DELAY);
        assert_eq!(after(4_600), Duration::from_millis(400));
        assert_eq!(after(9_000), Duration::ZERO);
    }
}
