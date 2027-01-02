//! Finds the drives of the sidebar and of 내 PC as the app starts, and again each time a disk comes or goes
//! while it runs (NAV-16), and hands the places to every window.
//!
//! The app has one listener ([`hear_disks`]) and one worker for all its windows ([`Disks`]), which end with
//! it. The worker waits for a word and takes no time in between: the app waits in the tray for days. One
//! disk is told several times, so that what is heard is gathered for a moment ([`GATHERS`]), and then the
//! drives are looked at once. What is heard during a look has them looked at again after it.
//!
//! No drive holds up the others: what has answered within [`PATIENCE`] is shown, and the rest when it
//! comes. A drive that was there and does not answer keeps its row. One that is listed and cannot be read
//! may be a disk whose file system comes later than its letter, and is looked at again a few times
//! ([`TRIES`]); after that it is left alone until the next change, for a reader without a card has its
//! letter for ever.
//!
//! The worker knows which disks came and which went ([`FoundPlaces`]): not by the rows alone, as a server that
//! cannot be reached for a while has none, and another stick may have the row of the last. One that has
//! another path from now on, as its name or its letter is another, left the old path and is not told as one
//! that came. A disk that is being ejected is asked nothing ([`Look::spare`]): that would keep it from going.

use std::collections::HashMap;
use std::io;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use rf_core::VPath;
use rf_platform::comings::{Listening, listen};
use rf_platform::{Found, FoundRoot, ListedRoot, Look, is_on_server};

use super::{Controller, index};
use crate::places::{self, FoundPlaces, Place};
use crate::ui_bridge::in_sidebar;
use crate::{DropPlace, windows, words};

/// How long changes are gathered, from the first on, before the drives are looked at.
const GATHERS: Duration = Duration::from_millis(250);

/// How long a look waits for all drives before it shows those that answered.
const PATIENCE: Duration = Duration::from_millis(300);

/// How long after a look each further one begins while a drive cannot be read: 27 seconds in all.
const TRIES: [Duration; 5] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(12),
];

/// How long after the drives have moved in the sidebar a press or a drop there is for a row that the user may
/// not have seen come under the pointer.
pub(super) const ROWS_SETTLE: Duration = Duration::from_millis(500);

/// What the worker hears.
enum Word {
    /// A disk may have come or gone.
    Changed,
    /// Somebody wants the places now, whether they changed or not.
    Wanted,
    /// A drive answered the look under way.
    Answered,
    /// The well-known folders, which were asked for with a look.
    Favorites(Vec<Place>),
    /// The app ends.
    End,
}

/// What a look knows by now.
struct Seen {
    /// All drives there are, in the order of their rows.
    listed: Vec<ListedRoot>,
    found: Found,
    /// None is silent that may still answer.
    all: bool,
}

/// What the worker asks the system. None of it waits for a disk.
trait Asks {
    /// Looks at all drives anew. Each answer comes as [`Word::Answered`].
    fn look(&mut self);
    fn seen(&self) -> Seen;
    /// Looks for the well-known folders, which come as [`Word::Favorites`].
    fn favorites(&mut self);
    fn on_server(&self, root: &VPath) -> bool;
}

/// The system itself.
struct System {
    words: Sender<Word>,
    look: Option<Look>,
}

impl Asks for System {
    fn look(&mut self) {
        let words = self.words.clone();
        self.look = Some(Look::begin(move || {
            let _ = words.send(Word::Answered);
        }));
    }

    fn seen(&self) -> Seen {
        let look = self.look.as_ref();
        Seen {
            listed: look.map(|look| look.listed().to_vec()).unwrap_or_default(),
            found: look.map(Look::found).unwrap_or_default(),
            all: look.is_none_or(|look| look.wait(Duration::ZERO)),
        }
    }

    fn favorites(&mut self) {
        let words = self.words.clone();
        // On a thread of its own, as one of them may be a folder of a server.
        let started = thread::Builder::new()
            .name("rf-ui-places".to_owned())
            .spawn(move || {
                let _ = words.send(Word::Favorites(places::favorites()));
            });
        if started.is_err() {
            let _ = self.words.send(Word::Favorites(Vec::new()));
        }
    }

    fn on_server(&self, root: &VPath) -> bool {
        root.as_local().is_some_and(is_on_server)
    }
}

/// The look under way.
struct Under {
    /// What has not answered by then is not waited for.
    until: Instant,
    shown: bool,
}

/// What the worker knows, and when it looks next. It reads no clock: each call says what time it is.
struct Finder<A> {
    asks: A,
    look: Option<Under>,
    /// When the drives are looked at for what was heard.
    due: Option<Instant>,
    /// The next show is for somebody who waits, be it the same places.
    wanted: bool,
    /// How many of [`TRIES`] were made since the last change; `None` before the first one.
    tries: Option<usize>,
    try_at: Option<Instant>,
    /// The well-known folders, once they are known, and whether they are being looked for.
    favorites: Option<Vec<Place>>,
    asked_favorites: bool,
    /// The disks that are there by their top folders, each with its row, if it can be read. `None` before the
    /// first look.
    there: Option<HashMap<VPath, Option<Place>>>,
    /// The places that were shown last.
    shown: Option<Vec<Place>>,
}

impl<A: Asks> Finder<A> {
    fn new(asks: A) -> Finder<A> {
        Finder {
            asks,
            look: None,
            due: None,
            wanted: false,
            tries: None,
            try_at: None,
            favorites: None,
            asked_favorites: false,
            there: None,
            shown: None,
        }
    }

    /// When it is to be called without a word; `None` while nothing is to come.
    fn due(&self) -> Option<Instant> {
        match &self.look {
            // All that was heard waits for it.
            Some(look) if !look.shown => Some(look.until),
            _ => [self.due, self.try_at].into_iter().flatten().min(),
        }
    }

    /// It is `now`, and `word` came, or the time of [`Finder::due`]. New places go to `show`.
    fn heard(&mut self, now: Instant, word: Option<Word>, show: &mut impl FnMut(FoundPlaces)) {
        match word {
            Some(Word::Changed) => {
                self.tries = Some(0);
                self.try_at = None;
                self.due = self.due.or(Some(now + GATHERS));
            }
            Some(Word::Wanted) => {
                self.wanted = true;
                self.due = Some(now);
            }
            Some(Word::Favorites(found)) => {
                self.favorites = Some(found);
                self.asked_favorites = false;
            }
            Some(Word::Answered | Word::End) | None => {}
        }
        self.show_look(now, show);
        let over = self.look.as_ref().is_none_or(|look| look.shown);
        if over && self.due().is_some_and(|due| due <= now) {
            self.begin_look(now);
            self.show_look(now, show);
        }
    }

    fn begin_look(&mut self, now: Instant) {
        let asked_for = self.due.take_if(|due| *due <= now).is_some();
        self.try_at = None;
        self.asks.look();
        self.look = Some(Under {
            until: now + PATIENCE,
            shown: false,
        });
        // One more try is for a drive alone.
        if asked_for && !self.asked_favorites {
            self.asked_favorites = true;
            self.asks.favorites();
        }
    }

    /// Shows what the look under way knows: first when all is there or its time is up, and from then on each
    /// time more is.
    fn show_look(&mut self, now: Instant, show: &mut impl FnMut(FoundPlaces)) {
        let Some(look) = &mut self.look else {
            return;
        };
        let seen = self.asks.seen();
        if !look.shown && now < look.until && !(seen.all && self.favorites.is_some()) {
            return;
        }
        look.shown = true;
        if self.try_at.is_none()
            && self.due.is_none()
            && !seen.found.unreadable.is_empty()
            && let Some(wait) = self.tries.and_then(|made| TRIES.get(made))
        {
            self.tries = self.tries.map(|made| made + 1);
            self.try_at = Some(now + *wait);
        }
        let found = self.take(seen);
        let same = self.shown.as_ref() == Some(&found.all);
        let news = !found.came.is_empty() || !found.pulled.is_empty();
        if std::mem::take(&mut self.wanted) || !same || news {
            self.shown = Some(found.all.clone());
            show(found);
        }
    }

    /// The places that `seen` makes, and what is new of the disks since the last time.
    fn take(&mut self, seen: Seen) -> FoundPlaces {
        let Seen { listed, found, .. } = seen;
        let has = |list: &[ListedRoot], root: &VPath| list.iter().any(|one| one.path == *root);
        let first = self.there.is_none();
        let mut before = self.there.take().unwrap_or_default();
        let mut there = HashMap::new();
        let (mut came, mut pulled, mut drives) = (Vec::new(), Vec::new(), Vec::new());
        let mut readable: HashMap<VPath, FoundRoot> = found
            .roots
            .into_iter()
            .map(|one| (one.root.path.clone(), one))
            .collect();
        for ListedRoot { path, .. } in listed {
            let known = before.remove(&path);
            let place = if let Some(root) = readable.remove(&path) {
                let place = places::drive(root);
                let other = known
                    .as_ref()
                    .is_some_and(|known| is_other(known.as_ref(), &place));
                if other {
                    pulled.push(path.clone());
                }
                if other || (known.is_none() && !first) {
                    came.push(path.clone());
                }
                Some(place)
            } else if has(&found.silent, &path) {
                match known {
                    Some(known) => known,
                    // It may have been there for long. What comes later is new.
                    None if first => None,
                    None => continue,
                }
            } else if known.is_some() && has(&found.twice, &path) {
                None
            } else if has(&found.unreadable, &path) && self.asks.on_server(&path) {
                // It is not pulled out while it cannot be reached, nor new when it can again.
                if known.is_none() && !first {
                    continue;
                }
                None
            } else {
                pulled.extend(known.map(|_| path));
                continue;
            };
            drives.extend(place.clone());
            there.insert(path, place);
        }
        // Those that are not even listed.
        let mut gone: Vec<(VPath, Option<Place>)> = before.into_iter().collect();
        gone.sort_by_cached_key(|(path, _)| path.to_string());
        for was in gone.iter().filter_map(|(_, place)| place.as_ref()) {
            // It may be there under another path. No disk is told for two that went.
            let is_it = |root: &VPath| {
                let now = there.get(root).and_then(Option::as_ref);
                !pulled.contains(root) && now.is_some_and(|now| has_moved(was, now))
            };
            if let Some(at) = came.iter().position(is_it) {
                came.remove(at);
            }
        }
        pulled.extend(gone.into_iter().map(|(path, _)| path));
        self.there = Some(there);

        let [computer, trash] = places::shell_places();
        let mut all = self.favorites.clone().unwrap_or_default();
        all.push(computer);
        all.extend(drives);
        all.push(trash);
        FoundPlaces { all, came, pulled }
    }
}

/// Whether the disk of `place` is another than the one that was there, `known`. Only disks that the user
/// takes away are ever others, and the size tells more than the system's name for it, which the next stick
/// gets too. The size of a volume that stays may change, and that of the share of a server does with all
/// that others write there.
fn is_other(known: Option<&Place>, place: &Place) -> bool {
    let Some(known) = known else {
        return false;
    };
    let (Some(before), Some(now)) = (&known.ejects, &place.ejects) else {
        return false;
    };
    let sizes = total(known).zip(total(place));
    !now.is_still(before) || (place.is_plugged_in() && sizes.is_some_and(|(a, b)| a != b))
}

/// Whether the disk of `was`, whose path is gone, is that of `now`, whose path is new: macOS gives a volume
/// that is named anew another folder, and Windows a drive another letter when the user says so.
fn has_moved(was: &Place, now: &Place) -> bool {
    was.ejects.is_some()
        && was.ejects == now.ejects
        && total(was).is_some_and(|size| total(now) == Some(size))
}

/// How large the volume of `place` is, as far as it is known.
fn total(place: &Place) -> Option<u64> {
    place.space.map(|space| space.total)
}

/// The worker: hears `words` until [`Word::End`], and sleeps while none comes and nothing is due.
fn work(words: &Receiver<Word>, mut finder: Finder<impl Asks>, mut show: impl FnMut(FoundPlaces)) {
    loop {
        let word = match finder.due() {
            None => words.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(due) => words.recv_timeout(due.saturating_duration_since(Instant::now())),
        };
        let word = match word {
            Ok(Word::End) | Err(RecvTimeoutError::Disconnected) => return,
            Ok(word) => Some(word),
            Err(RecvTimeoutError::Timeout) => None,
        };
        finder.heard(Instant::now(), word, &mut show);
    }
}

/// What has the drives looked for. All windows have the same; the worker ends with the last of them. The
/// default one has no worker, and nobody looks.
#[derive(Clone, Default)]
pub(super) struct Disks(Option<Rc<Worker>>);

struct Worker(Sender<Word>);

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.0.send(Word::End);
    }
}

impl Disks {
    /// Starts the worker, which looks at nothing until it is asked. Without one, for want of a thread, a
    /// window says so.
    pub(super) fn begin() -> Disks {
        let (tell, words) = channel();
        let asks = System {
            words: tell.clone(),
            look: None,
        };
        let worker = thread::Builder::new().name("rf-ui-drives".to_owned());
        let started = worker.spawn(move || {
            work(&words, Finder::new(asks), |found| {
                windows::post_app(move || take(&found));
            });
        });
        if started.is_err() {
            windows::post_active(|c| c.notice(words::background_failed()));
            return Disks::default();
        }
        Disks(Some(Rc::new(Worker(tell))))
    }

    /// Finds the places of the sidebar now. They come to all windows, also when they are the same.
    pub(super) fn find(&self) {
        self.tell(Word::Wanted);
    }

    fn tell(&self, word: Word) {
        if let Some(Worker(words)) = self.0.as_deref() {
            let _ = words.send(word);
        }
    }

    /// Who calls it says that a disk may have come or gone, from any thread.
    fn teller(&self) -> impl Fn() + Send + 'static {
        let words = self.0.as_deref().map(|worker| worker.0.clone());
        move || {
            if let Some(words) = &words {
                let _ = words.send(Word::Changed);
            }
        }
    }
}

/// Finds the places of the sidebar, and hears from now on, until the [`Listening`] goes, of each disk that
/// comes or goes. After [`begin`](super::begin), on the main thread.
///
/// # Errors
/// When the system does not let it listen. The places are found all the same.
pub fn hear_disks() -> io::Result<Listening> {
    let disks = windows::with_active(|c| c.disks.clone()).unwrap_or_default();
    hear_by(&disks, listen)
}

/// [`hear_disks`] for `disks`, with what listens given to it.
fn hear_by<L>(
    disks: &Disks,
    listens: impl FnOnce(Box<dyn Fn() + Send>) -> io::Result<L>,
) -> io::Result<L> {
    let listening = listens(Box::new(disks.teller()));
    // After it, so that no disk comes unseen between the two.
    disks.find();
    listening
}

/// The places that the worker found go to every window.
fn take(found: &FoundPlaces) {
    if !found.pulled.is_empty() {
        // The windows have the labels and tags in common, and what was counted: once is enough.
        windows::with_active(|c| {
            c.stickers.disks_gone(&found.pulled);
            c.share_stickers();
            for root in &found.pulled {
                // Another disk may be there by now, of whose folders nothing is known.
                c.counter.desk.leave(root);
            }
        });
    }
    windows::for_each(|c| c.places_found(found));
    if !found.came.is_empty() {
        windows::with_active(|c| c.update(|state| state.disks_came(&found.came)));
    }
}

impl Controller {
    /// Takes what the worker found: the places of the sidebar from now on, or once the panes' folders are
    /// known.
    fn places_found(&self, found: &FoundPlaces) {
        if !found.pulled.is_empty() {
            self.close_what_shows(&found.pulled);
        }
        let rows = |places: &[Place]| -> Vec<VPath> {
            places.iter().map(|place| place.path.clone()).collect()
        };
        let moved = rows(&self.places.borrow()) != rows(&found.all) || !found.came.is_empty();
        self.keep_places(&found.all);
        self.update(|state| state.places_found(found));
        if moved {
            let (id, mode) = (self.id, slint::TimerMode::SingleShot);
            // What a drag that is held still is over is said anew then.
            self.rows_settle.start(mode, ROWS_SETTLE, move || {
                windows::with(id, Controller::hover_again);
            });
        }
    }

    /// Whether what is dropped on `place` now may be for a row that was there a moment ago.
    pub(super) fn rows_moved(&self, place: DropPlace) -> bool {
        self.rows_settle.running() && in_sidebar(place)
    }

    /// The menu of the items of pane `side`, or of its folder, is about to show.
    pub(super) fn pane_menu_opens(&self, side: i32) {
        if let (Some(side), Some(state)) = (index(side), self.state.borrow_mut().as_mut()) {
            state.pane_menu_opens(side);
        }
    }

    /// Whether what is chosen in the menu of pane `side` is for what it opened for.
    pub(super) fn pane_menu_holds(&self, side: i32) -> bool {
        match (index(side), self.state.borrow_mut().as_mut()) {
            (Some(side), Some(state)) => state.pane_menu_holds(side),
            _ => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use rf_platform::{DiskId, DiskSpace, KnownFolder, MountedRoot, RootKind};

    use super::super::testkit::Bench;
    use super::*;
    use crate::places::PlaceKind;
    use crate::state::SideRow;
    use crate::ui_bridge::RowSlot;

    /// What a drive answers.
    #[derive(Clone, Debug, PartialEq)]
    enum Says {
        Nothing,
        Unreadable,
        Twice,
        /// It is the disk of this name and size, which the user takes away.
        Disk(&'static str, u64),
        /// It is a folder of a server, of this size, which the user can let go (macOS).
        Share(u64),
        /// It stays, as the system's own does.
        Stays(u64),
    }

    use Says::{Disk, Nothing, Share, Stays, Twice, Unreadable};

    fn root(name: &str) -> VPath {
        VPath::local(std::env::temp_dir().join(name)).expect("a local path")
    }

    /// Drives that answer as the test says.
    #[derive(Default)]
    struct Played {
        /// What the system has now.
        drives: RefCell<Vec<(&'static str, Says)>>,
        /// What the look under way knows.
        under: RefCell<Vec<(&'static str, Says)>>,
        looks: Cell<usize>,
        favorites: Cell<usize>,
        servers: RefCell<Vec<&'static str>>,
    }

    impl Asks for &Played {
        fn look(&mut self) {
            self.looks.set(self.looks.get() + 1);
            *self.under.borrow_mut() = self.drives.borrow().clone();
        }

        fn seen(&self) -> Seen {
            let under = self.under.borrow();
            let listed = |name: &str| ListedRoot {
                path: root(name),
                kind: RootKind::Volume(name.into()),
            };
            let those = |which: &Says| {
                let those = under.iter().filter(|(_, says)| says == which);
                those.map(|(name, _)| listed(name)).collect::<Vec<_>>()
            };
            let roots = under.iter().filter_map(|(name, says)| {
                let ListedRoot { path, kind } = listed(name);
                let (ejects, total) = match says {
                    Disk(id, total) => (Some(DiskId::new(*id)), *total),
                    Share(total) => (path.as_local().map(DiskId::alone), *total),
                    Stays(total) => (None, *total),
                    _ => return None,
                };
                Some(FoundRoot {
                    root: MountedRoot { path, kind, ejects },
                    space: Some(DiskSpace {
                        total,
                        free: 1,
                        available: 1,
                    }),
                })
            });
            Seen {
                listed: under.iter().map(|(name, _)| listed(name)).collect(),
                found: Found {
                    roots: roots.collect(),
                    unreadable: those(&Unreadable),
                    twice: those(&Twice),
                    silent: those(&Nothing),
                },
                all: !under.iter().any(|(_, says)| *says == Nothing),
            }
        }

        fn favorites(&mut self) {
            self.favorites.set(self.favorites.get() + 1);
        }

        fn on_server(&self, path: &VPath) -> bool {
            self.servers.borrow().iter().any(|name| root(name) == *path)
        }
    }

    /// What was shown: the drives, those that came and those that went.
    type Shown = (Vec<String>, Vec<String>, Vec<String>);

    /// The worker, over drives that are played, at times that the test says, from the start on.
    struct Stage<'a> {
        played: &'a Played,
        finder: Finder<&'a Played>,
        start: Instant,
        now: Duration,
        shown: Vec<FoundPlaces>,
    }

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    impl<'a> Stage<'a> {
        /// The app has started with `drives`, and the well-known folders are known.
        fn with(played: &'a Played, drives: &[(&'static str, Says)]) -> Stage<'a> {
            let mut stage = Stage::new(played, drives);
            stage.word(Word::Favorites(Vec::new()));
            stage.word(Word::Wanted);
            stage.word(Word::Favorites(Vec::new()));
            assert_eq!(stage.looks(), 1);
            stage.shown.clear();
            stage
        }

        fn new(played: &'a Played, drives: &[(&'static str, Says)]) -> Stage<'a> {
            *played.drives.borrow_mut() = drives.to_vec();
            Stage {
                played,
                finder: Finder::new(played),
                start: Instant::now(),
                now: Duration::ZERO,
                shown: Vec::new(),
            }
        }

        fn hear(&mut self, word: Option<Word>) {
            let shown = &mut self.shown;
            self.finder
                .heard(self.start + self.now, word, &mut |found| shown.push(found));
        }

        fn word(&mut self, word: Word) {
            self.hear(Some(word));
        }

        /// The time goes on until `at`, and the worker wakes when it has to.
        fn until(&mut self, at: Duration) {
            while let Some(due) = self.due().filter(|due| *due <= at) {
                self.now = due.max(self.now);
                self.hear(None);
            }
            self.now = at;
        }

        fn due(&self) -> Option<Duration> {
            self.finder.due().map(|due| due - self.start)
        }

        /// The system has `drives` from now on, and says so; the time goes on until they have been looked at.
        fn change(&mut self, drives: &[(&'static str, Says)]) {
            *self.played.drives.borrow_mut() = drives.to_vec();
            self.word(Word::Changed);
            self.until(self.now + GATHERS + PATIENCE);
            self.word(Word::Favorites(Vec::new()));
        }

        /// The drive `name` answers the look under way.
        fn answers(&mut self, name: &str, says: &Says) {
            for (one, answer) in self.played.under.borrow_mut().iter_mut() {
                if *one == name {
                    *answer = says.clone();
                }
            }
            self.word(Word::Answered);
        }

        fn looks(&self) -> usize {
            self.played.looks.get()
        }

        /// What was shown since this was asked last.
        fn shows(&mut self) -> Vec<Shown> {
            let names = |paths: &[VPath]| -> Vec<String> {
                let name =
                    |path: &VPath| path.file_name().map(|n| n.to_string_lossy().into_owned());
                paths.iter().filter_map(name).collect()
            };
            let shown = self.shown.drain(..).map(|found| {
                let drives = found.all.iter();
                let drives = drives.filter(|place| place.kind == PlaceKind::Drive);
                let drives = drives.map(|place| place.label.clone()).collect();
                (drives, names(&found.came), names(&found.pulled))
            });
            shown.collect()
        }
    }

    fn shown(drives: &[&str], came: &[&str], pulled: &[&str]) -> Shown {
        let all = |names: &[&str]| names.iter().map(|&name| name.to_owned()).collect();
        (all(drives), all(came), all(pulled))
    }

    const SYSTEM: (&str, Says) = ("system", Stays(900));

    #[test]
    fn a_disk_that_comes_and_goes_is_told_once() {
        let played = Played::default();
        let mut stage = Stage::with(&played, &[SYSTEM]);
        stage.change(&[SYSTEM, ("usb", Disk("sdb", 16))]);
        assert_eq!(stage.shows(), [shown(&["system", "usb"], &["usb"], &[])]);
        // The same disk found again is no news, whoever says that something changed.
        stage.change(&[SYSTEM, ("usb", Disk("sdb", 16))]);
        assert_eq!(stage.shows(), []);
        // Who asks for the places gets them all the same.
        stage.word(Word::Wanted);
        assert_eq!(stage.shows(), [shown(&["system", "usb"], &[], &[])]);
        stage.change(&[SYSTEM]);
        assert_eq!(stage.shows(), [shown(&["system"], &[], &["usb"])]);
    }

    #[test]
    fn what_is_heard_at_once_is_looked_at_once() {
        let played = Played::default();
        let mut stage = Stage::with(&played, &[SYSTEM]);
        assert_eq!(stage.due(), None, "nothing to do until something comes");
        stage.word(Word::Changed);
        assert_eq!(stage.due(), Some(GATHERS));
        stage.until(ms(200));
        stage.word(Word::Changed);
        assert_eq!(stage.due(), Some(GATHERS), "the first is not put off");
        stage.until(ms(10_000));
        assert_eq!((stage.looks(), stage.due()), (2, None));
        // A lasting storm of news has them looked at now and then, not each time.
        for _ in 0..100 {
            stage.word(Word::Changed);
            stage.until(stage.now + ms(10));
        }
        assert!(stage.looks() <= 6, "{}", stage.looks());
    }

    #[test]
    fn a_change_during_a_look_has_them_looked_at_again_after_it() {
        let played = Played::default();
        let mut stage = Stage::with(&played, &[SYSTEM]);
        stage.change(&[SYSTEM, ("server", Nothing)]);
        stage.word(Word::Changed);
        stage.until(stage.now + GATHERS);
        assert_eq!(stage.looks(), 3);
        // It waits for the look that has shown nothing yet.
        *played.drives.borrow_mut() = vec![SYSTEM, ("usb", Disk("sdb", 16))];
        stage.word(Word::Wanted);
        assert_eq!(stage.looks(), 3);
        stage.until(stage.now + PATIENCE);
        assert_eq!(stage.looks(), 4);
        let last = stage.shows().pop();
        assert_eq!(last, Some(shown(&["system", "usb"], &["usb"], &[])));
    }

    #[test]
    fn a_drive_that_does_not_answer_keeps_no_other_waiting_and_its_row() {
        let played = Played::default();
        let mut stage = Stage::with(&played, &[SYSTEM, ("server", Stays(5))]);
        let usb = ("usb", Disk("sdb", 16));
        stage.change(&[SYSTEM, ("server", Nothing), usb.clone()]);
        let all = ["system", "server", "usb"];
        assert_eq!(stage.shows(), [shown(&all, &["usb"], &[])]);
        assert!(stage.now <= ms(600));
        // Its answer comes after a minute, and says nothing new.
        stage.until(ms(60_000));
        stage.answers("server", &Stays(5));
        assert_eq!(stage.shows(), []);
        // One that is new shows when it answers.
        stage.change(&[SYSTEM, ("late", Nothing), usb]);
        assert_eq!(stage.shows(), [shown(&["system", "usb"], &[], &["server"])]);
        stage.answers("late", &Disk("sdc", 8));
        assert_eq!(
            stage.shows(),
            [shown(&["system", "late", "usb"], &["late"], &[])]
        );
    }

    #[test]
    fn what_was_there_at_the_start_is_not_new() {
        let played = Played::default();
        let mut stage = Stage::new(
            &played,
            &[SYSTEM, ("sleeps", Nothing), ("card", Unreadable)],
        );
        stage.word(Word::Wanted);
        stage.until(PATIENCE);
        stage.answers("sleeps", &Disk("sdb", 16));
        let both = [
            shown(&["system"], &[], &[]),
            shown(&["system", "sleeps"], &[], &[]),
        ];
        assert_eq!(stage.shows(), both);
        // A card that is put in later is.
        stage.change(&[
            SYSTEM,
            ("sleeps", Disk("sdb", 16)),
            ("card", Disk("sdc", 8)),
        ]);
        let all = ["system", "sleeps", "card"];
        assert_eq!(stage.shows(), [shown(&all, &["card"], &[])]);
    }

    #[test]
    fn a_disk_that_cannot_be_read_yet_is_tried_again_for_a_while() {
        let played = Played::default();
        let mut stage = Stage::with(&played, &[SYSTEM]);
        // Its letter is there, and its file system is not.
        stage.change(&[SYSTEM, ("usb", Unreadable)]);
        assert_eq!((stage.looks(), stage.shows()), (2, vec![]));
        let since = GATHERS;
        let mut waited = Duration::ZERO;
        for (at, wait) in TRIES.into_iter().enumerate() {
            waited += wait;
            assert_eq!(stage.due(), Some(since + waited));
            stage.until(since + waited);
            assert_eq!(stage.looks(), 3 + at);
        }
        assert_eq!(waited, Duration::from_secs(27));
        // A reader without a card stays as it is, and the app sleeps.
        assert_eq!(stage.due(), None);
        // F5 looks once, and a change for a while again.
        stage.word(Word::Wanted);
        assert_eq!((stage.looks(), stage.due()), (8, None));
        stage.word(Word::Favorites(Vec::new()));
        let _ = stage.shows();
        stage.change(&[SYSTEM, ("usb", Unreadable)]);
        *played.drives.borrow_mut() = vec![SYSTEM, ("usb", Disk("sdb", 16))];
        stage.until(stage.now + TRIES[0]);
        assert_eq!(stage.shows(), [shown(&["system", "usb"], &["usb"], &[])]);
        assert_eq!(stage.due(), None, "no more tries for what can be read");
        // The folders of the user were looked for at the start, with each change and with F5, not with the
        // tries.
        assert_eq!(played.favorites.get(), 4);
    }

    #[test]
    fn another_disk_in_its_place_is_another_disk() {
        let played = Played::default();
        let mut stage = Stage::with(&played, &[SYSTEM, ("usb", Disk("sdb", 16))]);
        let both = [shown(&["system", "usb"], &["usb"], &["usb"])];
        stage.change(&[SYSTEM, ("usb", Disk("sdc", 16))]);
        assert_eq!(stage.shows(), both);
        // The next stick may get the name that the system had for the last.
        stage.change(&[SYSTEM, ("usb", Disk("sdc", 32))]);
        assert_eq!(stage.shows(), both);
        // A volume that stays may be made larger.
        stage.change(&[("system", Stays(1000)), ("usb", Disk("sdc", 32))]);
        assert_eq!(stage.shows(), [shown(&["system", "usb"], &[], &[])]);
    }

    /// What others write on a server changes the size of its shares.
    #[test]
    fn a_share_of_another_size_is_the_same_share() {
        let played = Played::default();
        let mut stage = Stage::with(&played, &[SYSTEM, ("films", Share(50))]);
        for size in [49, 51] {
            stage.change(&[SYSTEM, ("films", Share(size))]);
            assert_eq!(stage.shows(), [shown(&["system", "films"], &[], &[])]);
        }
        // A stick in its place is another thing.
        stage.change(&[SYSTEM, ("films", Disk("sdb", 51))]);
        let both = [shown(&["system", "films"], &["films"], &["films"])];
        assert_eq!(stage.shows(), both);
    }

    /// Windows names the disks in one box together, as they go together.
    #[test]
    fn a_disk_stays_as_another_comes_into_its_box_or_goes() {
        let played = Played::default();
        let (alone, both) = ("7:2", "7:2+7:3");
        let mut stage = Stage::with(&played, &[SYSTEM, ("one", Disk(alone, 16))]);
        stage.change(&[SYSTEM, ("one", Disk(both, 16)), ("two", Disk(both, 8))]);
        let all = ["system", "one", "two"];
        assert_eq!(stage.shows(), [shown(&all, &["two"], &[])]);
        stage.change(&[SYSTEM, ("one", Disk(alone, 16))]);
        assert_eq!(stage.shows(), [shown(&["system", "one"], &[], &["two"])]);
    }

    /// A volume that gets another name has another path from then on (macOS), and a drive that gets another
    /// letter too.
    #[test]
    fn a_disk_with_another_name_is_not_told_as_a_new_one() {
        let played = Played::default();
        let mut stage = Stage::with(&played, &[SYSTEM, ("old", Disk("sdb", 16))]);
        stage.change(&[SYSTEM, ("new", Disk("sdb", 16))]);
        assert_eq!(stage.shows(), [shown(&["system", "new"], &[], &["old"])]);
        // One that comes at the same time is new, and so is a stick of another size that has the name which
        // the system had for the last.
        stage.change(&[
            SYSTEM,
            ("card", Disk("sdc", 16)),
            ("old", Disk("sdb", 16)),
            ("store", Disk("sdb", 8)),
        ]);
        let all = ["system", "card", "old", "store"];
        let came = ["card", "store"];
        assert_eq!(stage.shows(), [shown(&all, &came, &["new"])]);
        // Two that change their names with each other are others where they are now.
        stage.change(&[
            SYSTEM,
            ("card", Disk("sdb", 16)),
            ("old", Disk("sdc", 16)),
            ("store", Disk("sdb", 8)),
        ]);
        let swapped = ["card", "old"];
        assert_eq!(stage.shows(), [shown(&all, &swapped, &swapped)]);
    }

    #[test]
    fn what_cannot_be_read_any_more_was_pulled_out_unless_it_is_far_away() {
        let played = Played::default();
        let (card, server) = (("card", Disk("sdc", 8)), ("server", Stays(5)));
        let mut stage = Stage::with(&played, &[SYSTEM, card.clone(), server.clone()]);
        played.servers.borrow_mut().push("server");
        stage.change(&[SYSTEM, ("card", Unreadable), ("server", Unreadable)]);
        assert_eq!(stage.shows(), [shown(&["system"], &[], &["card"])]);
        stage.change(&[SYSTEM, card.clone(), server]);
        let all = ["system", "card", "server"];
        assert_eq!(stage.shows(), [shown(&all, &["card"], &[])]);
        // Mounted at a second place too, it has one row, and is there.
        stage.change(&[SYSTEM, ("card", Twice), ("other", Disk("sdc", 8))]);
        let (came, went) = (["other"], ["server"]);
        assert_eq!(stage.shows(), [shown(&["system", "other"], &came, &went)]);
        stage.change(&[SYSTEM, card]);
        assert_eq!(stage.shows(), [shown(&["system", "card"], &[], &["other"])]);
    }

    /// The well-known folders, of which one may be on a server.
    #[test]
    fn the_folders_of_the_user_are_waited_for_as_little_as_a_drive() {
        let documents = || Place {
            label: "Documents".to_owned(),
            path: root("documents"),
            kind: PlaceKind::Favorite(KnownFolder::Documents),
            space: None,
            ejects: None,
        };
        let played = Played::default();
        let mut stage = Stage::new(&played, &[SYSTEM]);
        stage.word(Word::Wanted);
        assert_eq!(stage.shown, []);
        stage.word(Word::Favorites(vec![documents()]));
        let [computer, trash] = places::shell_places();
        let [all] = &stage.shown[..] else {
            panic!("once: {:?}", stage.shown);
        };
        let paths: Vec<&VPath> = all.all.iter().map(|place| &place.path).collect();
        let (documents, system) = (documents().path, root("system"));
        assert_eq!(paths, [&documents, &computer.path, &system, &trash.path]);

        let played = Played::default();
        let mut stage = Stage::new(&played, &[SYSTEM]);
        stage.word(Word::Wanted);
        stage.until(PATIENCE);
        assert_eq!(stage.shows(), [shown(&["system"], &[], &[])]);
        // One that hangs is asked for once.
        stage.word(Word::Wanted);
        assert_eq!(played.favorites.get(), 1);
        let _ = stage.shows();
        stage.word(Word::Favorites(vec![Place {
            path: documents,
            ..computer
        }]));
        assert_eq!(stage.shown.len(), 1);
    }

    /// Words that the test hears in place of the worker.
    fn heard_by_the_test() -> (Disks, Receiver<Word>) {
        let (tell, words) = channel();
        (Disks(Some(Rc::new(Worker(tell)))), words)
    }

    #[test]
    fn the_listener_passes_the_word_on_until_the_app_ends() {
        let (disks, words) = heard_by_the_test();
        let mut hears = None;
        let listening = hear_by(&disks, |changed| {
            hears = Some(changed);
            Ok("listening")
        });
        assert_eq!(listening.ok(), Some("listening"));
        // The places are found once it listens.
        assert!(matches!(words.try_recv(), Ok(Word::Wanted)));
        let hears = hears.expect("the listener");
        // From a thread of the system.
        thread::spawn(hears).join().expect("it is told");
        assert!(matches!(words.try_recv(), Ok(Word::Changed)));
        // All windows have the same one, and it ends with the last of them.
        drop(disks.clone());
        assert!(words.try_recv().is_err());
        drop(disks);
        assert!(matches!(words.try_recv(), Ok(Word::End)));

        // Where the system does not tell, the places are found all the same.
        let (disks, words) = heard_by_the_test();
        let none = hear_by(&disks, |_| Err::<(), _>(io::ErrorKind::Unsupported.into()));
        assert!(none.is_err());
        assert!(matches!(words.try_recv(), Ok(Word::Wanted)));
    }

    /// The worker itself, over the drives of this computer, of which one has what the tests are in.
    #[test]
    fn the_worker_finds_the_places_and_ends() {
        let (tell, words) = channel();
        let (show, shown) = channel();
        let asks = System {
            words: tell.clone(),
            look: None,
        };
        let worker = thread::spawn(move || {
            work(&words, Finder::new(asks), move |found| {
                let _ = show.send(found);
            });
        });
        tell.send(Word::Wanted).expect("the worker hears");
        let found = shown
            .recv_timeout(Duration::from_secs(60))
            .expect("the places");
        let [computer, trash] = places::shell_places();
        for place in [computer, trash] {
            assert!(found.all.contains(&place));
        }
        assert!(found.came.is_empty() && found.pulled.is_empty());
        tell.send(Word::End).expect("the worker hears");
        worker.join().expect("it ends");
    }

    /// A bench with the places of the shell and `sticks`, which were there at the start.
    fn bench_with(dir: &std::path::Path, sticks: &[&str]) -> Bench {
        let bench = Bench::new(dir, dir, dir, &[], (1280.0, 800.0));
        take(&found_at(dir, sticks, &[], &[]));
        settle();
        bench
    }

    fn settle() {
        i_slint_backend_testing::mock_elapsed_time(ROWS_SETTLE + ms(10));
    }

    fn stick_at(dir: &std::path::Path, name: &str) -> VPath {
        VPath::local(dir.join(name)).expect("a local path")
    }

    fn found_at(
        dir: &std::path::Path,
        sticks: &[&str],
        came: &[&str],
        pulled: &[&str],
    ) -> FoundPlaces {
        let paths = |names: &[&str]| names.iter().map(|name| stick_at(dir, name)).collect();
        let [computer, trash] = places::shell_places();
        let drives = sticks.iter().map(|name| Place {
            label: (*name).to_owned(),
            path: stick_at(dir, name),
            kind: PlaceKind::Drive,
            space: None,
            ejects: Some(DiskId::new(*name)),
        });
        FoundPlaces {
            all: std::iter::once(computer)
                .chain(drives)
                .chain([trash])
                .collect(),
            came: paths(came),
            pulled: paths(pulled),
        }
    }

    /// The labels of the rows of the sidebar of `c`.
    fn rows(c: &Controller) -> Vec<String> {
        let state = c.state.borrow();
        let rows = state.as_ref().expect("a state").tree().rows();
        rows.into_iter().map(|row| row.label).collect()
    }

    /// The place of the row `label` in the list of the sidebar, which has the heads of the groups too.
    fn row_of(c: &Controller, label: &str) -> i32 {
        let at = rows(c)
            .iter()
            .position(|row| row == label)
            .expect("the row");
        let mut all = 0..100;
        let at = all.find(|&i| c.tree_rows[0].slot_at(i) == RowSlot::Tree(at));
        i32::try_from(at.expect("its place")).expect("few rows")
    }

    #[test]
    fn a_disk_shows_in_every_window_and_is_told_in_the_one_in_use() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a temporary folder");
        let bench = bench_with(dir.path(), &[]);
        let beside = bench.beside();
        let tells = |window: &crate::MainWindow| {
            slint::platform::update_timers_and_animations();
            let text = words::disks_came("USB");
            let mut shown =
                i_slint_backend_testing::ElementHandle::find_by_accessible_label(window, &text);
            shown.next().is_some()
        };
        take(&found_at(dir.path(), &["USB"], &["USB"], &[]));
        windows::for_each(|c| {
            assert!(rows(c).contains(&"USB".to_owned()));
            assert_eq!(c.places.borrow().len(), 3, "a new window takes them");
        });
        // The new window is the one in use.
        assert_eq!((tells(&bench.window), tells(&beside.window)), (false, true));
        take(&found_at(dir.path(), &[], &[], &["USB"]));
        windows::for_each(|c| assert!(!rows(c).contains(&"USB".to_owned())));
        bench.finish();
    }

    /// A press that was meant for one disk must not eject the one that has just come in its place.
    #[test]
    fn a_press_as_the_rows_move_ejects_nothing() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a temporary folder");
        let bench = bench_with(dir.path(), &["USB"]);
        let c = bench.controller();
        let ejecting = || c.state.borrow().as_ref().expect("a state").ejecting();
        let at = row_of(c, "USB");
        take(&found_at(dir.path(), &["CARD", "USB"], &["CARD"], &[]));
        assert_eq!(row_of(c, "CARD"), at);
        c.eject_pressed(0, at);
        assert_eq!(ejecting(), []);
        settle();
        c.eject_pressed(0, at);
        assert_eq!(ejecting(), [stick_at(dir.path(), "CARD")]);
        // The same places again move nothing.
        take(&found_at(dir.path(), &["CARD", "USB"], &[], &[]));
        c.eject_pressed(0, at + 1);
        assert_eq!(ejecting().len(), 2);
        bench.finish();
    }

    #[test]
    fn what_is_chosen_in_a_menu_is_for_the_disk_it_opened_for() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a temporary folder");
        let bench = bench_with(dir.path(), &["USB"]);
        let c = bench.controller();
        let ejecting = || c.state.borrow().as_ref().expect("a state").ejecting();
        let eject = || c.side_row_chosen(0, crate::state::EJECT_COMMAND);
        let usb = stick_at(dir.path(), "USB");

        // Another is in its place as it is chosen, under the same path.
        c.row_menu_opens(0, row_of(c, "USB"));
        take(&found_at(dir.path(), &["USB"], &["USB"], &["USB"]));
        eject();
        assert_eq!(ejecting(), []);
        // One that came beside it changes nothing.
        c.row_menu_opens(0, row_of(c, "USB"));
        take(&found_at(dir.path(), &["CARD", "USB"], &["CARD"], &[]));
        eject();
        assert_eq!(ejecting(), [usb]);
        bench.finish();
    }

    #[test]
    fn nothing_is_dropped_on_a_row_that_has_just_moved() {
        use crate::DropPlace;

        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a temporary folder");
        let bench = bench_with(dir.path(), &["USB"]);
        let c = bench.controller();
        assert!(!c.rows_moved(DropPlace::Tree));
        take(&found_at(dir.path(), &[], &[], &["USB"]));
        assert!(c.rows_moved(DropPlace::Tree) && c.rows_moved(DropPlace::Favorites));
        assert!(!c.rows_moved(DropPlace::List), "a list has not moved");
        settle();
        assert!(!c.rows_moved(DropPlace::Tree));
        bench.finish();
    }

    /// The labels of what is on a disk that went do not show on the next one.
    #[test]
    fn a_disk_that_was_pulled_out_takes_its_labels_along() {
        use crate::stickers::Label;
        use crate::stickers::disks::DiskSeen;
        use crate::stickers::tests::{at, give, items, label_at};

        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a temporary folder");
        let bench = bench_with(dir.path(), &[]);
        let c = bench.controller();
        c.stickers.change(|all| {
            all.disk_seen(&DiskSeen::new(Some("one".to_owned()), at("usb"), true));
            all.change(&items("usb", &["a.txt"]), &give(Label::Red));
        });
        let shows = || label_at(&c.stickers.all(), "usb/a.txt");
        assert_eq!(shows(), Some(Label::Red));
        take(&FoundPlaces {
            pulled: vec![at("usb")],
            ..found_at(dir.path(), &[], &[], &[])
        });
        assert_eq!(shows(), None);
        bench.finish();
    }

    /// What was counted in a folder of a disk is not said of the folder of that name on the next one.
    #[test]
    fn what_was_counted_goes_with_its_disk() {
        use crate::counting::Sum;

        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a temporary folder");
        let bench = bench_with(dir.path(), &["CARD", "USB"]);
        let desk = &bench.controller().counter.desk;
        let folders = ["CARD", "USB"].map(|name| stick_at(dir.path(), name).join("a"));
        let folders = folders.map(|folder| folder.expect("a name"));
        for (name, folder) in ["CARD", "USB"].into_iter().zip(&folders) {
            let held = desk.hold(&stick_at(dir.path(), name));
            held.keep(vec![(folder.clone(), Sum::NONE)]);
        }
        let known = || folders.each_ref().map(|it| desk.known(it).is_some());
        // The same disks found again.
        take(&found_at(dir.path(), &["CARD", "USB"], &[], &[]));
        assert_eq!(known(), [true, true]);
        take(&found_at(dir.path(), &["CARD", "USB"], &["USB"], &["USB"]));
        assert_eq!(known(), [true, false]);
        bench.finish();
    }

    /// `SideRow` of a place is that path, whatever shows there.
    #[test]
    fn a_menu_row_keeps_its_disk() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a temporary folder");
        let bench = bench_with(dir.path(), &["USB"]);
        let c = bench.controller();
        c.row_menu_opens(0, row_of(c, "USB"));
        let row = c.menu_row.borrow().clone().expect("a row");
        assert_eq!(row.0, SideRow::Place(stick_at(dir.path(), "USB")));
        assert!(row.1.is_some());
        bench.finish();
    }
}
