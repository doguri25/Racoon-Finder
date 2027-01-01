//! The labels and tags ([`crate::stickers`]) as the windows of the app have them in common. Their file is
//! read on a worker once the window shows, which does not wait for it: what is done before it has come
//! waits, and is done to what was read, in its order. They are written a moment after a change, on worker
//! threads, one at a time, and as the app ends.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use std::{fmt, io};

use slint::TimerMode;

use super::{Controller, spawn_worker};
use crate::config_file::Saver;
use crate::stickers::Stickers;
use crate::stickers::file::{self, FILE, Loaded, News};
use crate::{windows, words};

/// How long after the last change they are written.
const SAVE_DELAY: Duration = Duration::from_secs(1);
/// How long after the first change that is not written they are at the latest, however many follow.
const SAVE_AT_MOST: Duration = Duration::from_secs(5);

/// Something done to the labels and tags.
struct Edit(Box<dyn FnOnce(&mut Stickers) + Send>);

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
    /// To be done to what is in the file.
    Undone(Vec<Edit>),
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
                waiting.push(Edit(Box::new(|all| {
                    edit(all);
                })));
                return None;
            }
            Held::Read(all) => {
                let before = all.serial();
                let done = edit(Arc::make_mut(all));
                (done, all.serial() != before)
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
        let before = all.serial();
        {
            let mut held = self.held.borrow_mut();
            let Held::Waiting(waiting) = &mut *held else {
                return None;
            };
            for Edit(edit) in std::mem::take(waiting) {
                edit(&mut all);
            }
            if !loaded.writable {
                *self.saver.borrow_mut() = Saver::of(FILE, self.dir.clone(), false);
            }
            let changed = to_repair || all.serial() != before;
            *held = Held::Read(Arc::new(all));
            if !changed {
                return loaded.news;
            }
        }
        self.changed();
        loaded.news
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
        if let Held::Waiting(waiting) = &mut *held {
            let waited = std::mem::take(waiting);
            if !waited.is_empty() {
                // All of it is one change, which the file does not have.
                self.changes.set(self.changes.get() + 1);
            }
            *held = Held::Ended(Arc::new(Mutex::new(Waited::Undone(waited))));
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
    let edits = match &mut *late {
        Waited::Done(all) => return Ok(Arc::clone(all)),
        Waited::Undone(edits) => edits,
    };
    let mut loaded = file::load(dir);
    if !loaded.writable {
        return Err(io::Error::other("the file may not be written over"));
    }
    for Edit(edit) in std::mem::take(edits) {
        edit(&mut loaded.stickers);
    }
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
    use rf_core::VPath;

    use super::*;
    use crate::stickers::{Change, Changed, Label, LabelChange, Targets};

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
