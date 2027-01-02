//! The one place that decides what folders are counted when, shared by the windows: for the column of
//! sizes, and for what the user asks to have counted.
//!
//! [`Desk::ask`] hands over the folders of a list. They are counted one after the other, those on screen
//! first ([`Desk::first`]), each told of as it is done, until the [`Turn`] is dropped. What is known
//! already is told without a look at the disk.
//!
//! What is counted only because it shows ([`Why::Shown`]) is not to be in the way of anything: it
//! begins a moment after the list is there, stays on the disks of this machine, has a limit for each
//! folder and for each list, and rests while jobs run ([`Desk::rest`]). It never makes the system ask the
//! user about a folder (macOS): one that it would ask about is left out until the user has opened it,
//! whatever links lead to it. What the user asked for ([`Why::Asked`]) has no limits, and is always read
//! anew. Neither of them enters a folder that is online only.
//!
//! Nothing here keeps the caller waiting: the disks are read by threads that come when there is something
//! to do and end when there is not. There are two at most that count, each on a disk of its own, and no
//! disk ever has more than one, so that one that does not answer costs one thread. [`Desk::leave`] ends
//! what is read on a disk that is to be taken out.
//!
//! What is known is of the volume it was counted on. Another one may be at the same path by now, and nobody may
//! have seen that either went: whoever reads there asks which one it is ([`Desk::on_volume`]).

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{MAIN_SEPARATOR, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use rf_core::VPath;
use rf_platform::{Mounts, asked_about, disk_of, is_local};
use rf_vfs::Vfs;

use super::kept::{AT_ONCE, Kept, Known, Volume, Worth, key_of};
use super::place::{MOST_LINKS, Met, Place, Seen, Way, first_link, renamed};
use super::work::{End, Folder, Job, Next, Read, Sorted, Teller, Telling, Visit, Work};
use super::{How, Look, Step, Sum, count};
use crate::path_key::keys_of_holders;

/// How many levels below a folder that is counted the sums are kept.
const LEVELS: usize = 4;

/// After how many files a count gives a sign that it goes on.
const SIGN_EVERY: u32 = 1_024;

/// How long everything takes.
#[derive(Clone, Copy, Debug)]
pub(super) struct Pace {
    /// How long after the list what shows is counted.
    pub(super) delay: Duration,
    /// The longest that is spent on one folder that shows, and that a disk may be silent before others
    /// are read in its place.
    pub(super) folder: Duration,
    /// The longest that is spent on all folders of a list that show.
    pub(super) visit: Duration,
    /// How long after a folder was counted it is counted again by itself when it has changed.
    pub(super) again: Duration,
    /// How long a sum is good when nothing is known to have changed.
    pub(super) old: Duration,
    /// How many folders are known at most.
    pub(super) most: usize,
}

/// That of the app.
const PACE: Pace = Pace {
    delay: Duration::from_millis(300),
    folder: Duration::from_secs(30),
    visit: Duration::from_mins(3),
    again: Duration::from_mins(1),
    old: Duration::from_mins(5),
    most: 50_000,
};

/// Why folders are counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// They show: on the disks of this machine alone, unless [`Desk::set_everywhere`] says otherwise, and
    /// with the limits.
    Shown,
    /// The user asked for it.
    Asked,
}

/// What is told of the folders of an [`Desk::ask`], by another thread than the one that asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Counted {
    /// The folder is being read. Told once more when it was put off in the meantime.
    Began(VPath),
    Done(VPath, Sum),
    /// It is not counted: it is on no disk of this machine, the time was up, the disk is to be taken out, or
    /// the system would ask the user about it.
    NotCounted(VPath),
    /// Each of them was told of. Nothing comes after this.
    Ended,
}

/// What the desk has to know of the disks.
pub(super) trait Disks: Send + Sync {
    /// What keeps each of `folders` by its name, as far as it is known without a look at any disk.
    fn keepers(&self, folders: &[VPath]) -> Vec<PathBuf>;

    /// Where the link at `path` leads, as it is written in it. `None` for what is no link.
    fn target(&self, path: &Path) -> Option<PathBuf>;

    /// What the system says of the disk of `folder`, in whose path there is no link.
    fn look(&self, folder: &VPath) -> Seen;

    /// What the system would ask the user about before `folder` is read, each by itself. No link is in
    /// its path.
    fn questions(&self, folder: &VPath) -> Vec<VPath>;

    /// Whether it ever asks.
    fn may_ask(&self) -> bool;
}

struct System;

impl Disks for System {
    fn keepers(&self, folders: &[VPath]) -> Vec<PathBuf> {
        let mounts = Mounts::now();
        let keeper = |folder: &VPath| folder.as_local().map(|path| mounts.keeper_of(path));
        let keepers = folders
            .iter()
            .map(|folder| keeper(folder).unwrap_or_default());
        keepers.collect()
    }

    fn target(&self, path: &Path) -> Option<PathBuf> {
        path.read_link().ok()
    }

    fn look(&self, folder: &VPath) -> Seen {
        // A drive of Windows may stand for a folder of a server.
        let path = folder.as_local().map(|path| {
            let real = path.canonicalize();
            real.unwrap_or_else(|_| path.to_path_buf())
        });
        let path = path.unwrap_or_default();
        Seen {
            keeper: Mounts::now().keeper_of(&path),
            disk: disk_of(&path).ok(),
            local: is_local(&path),
        }
    }

    fn questions(&self, folder: &VPath) -> Vec<VPath> {
        let asked = folder.as_local().map(asked_about).unwrap_or_default();
        asked
            .into_iter()
            .filter_map(|one| VPath::local(one).ok())
            .collect()
    }

    fn may_ask(&self) -> bool {
        cfg!(target_os = "macos")
    }
}

/// Counts folders for the windows. Its clones are one.
#[derive(Clone)]
pub struct Desk(Arc<Shared>);

struct Shared {
    vfs: Vfs,
    disks: Arc<dyn Disks>,
    pace: Pace,
    /// Never held together with `kept`.
    work: Mutex<Work>,
    kept: Mutex<Kept>,
    /// Wakes the thread that waits for something to be due.
    wake: Condvar,
    /// Who hears of a volume that is another one ([`Desk::when_swapped`]).
    swapped: OnceLock<TellRoot>,
}

/// Is told the top folder of a volume.
type TellRoot = Box<dyn Fn(VPath) + Send + Sync>;

/// Folders that are being counted for somebody. Dropped, it stops, and nothing more is told.
pub struct Turn {
    desk: Arc<Shared>,
    visit: u64,
    teller: Arc<Teller>,
}

/// A disk on which nothing is counted by itself ([`Desk::hold`]).
pub struct Held {
    desk: Arc<Shared>,
    hold: u64,
}

impl fmt::Debug for Desk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Desk").finish_non_exhaustive()
    }
}

impl fmt::Debug for Turn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Turn").field(&self.visit).finish()
    }
}

impl fmt::Debug for Held {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Held").field(&self.hold).finish()
    }
}

impl Desk {
    /// Counts what `vfs` lists. No thread is started before there is something to count.
    pub fn new(vfs: Vfs) -> Desk {
        Desk::with(vfs, Arc::new(System), PACE)
    }

    pub(super) fn with(vfs: Vfs, disks: Arc<dyn Disks>, pace: Pace) -> Desk {
        Desk(Arc::new(Shared {
            vfs,
            disks,
            pace,
            work: Mutex::default(),
            kept: Mutex::new(Kept::new(pace.most, pace.old, pace.again)),
            wake: Condvar::new(),
            swapped: OnceLock::new(),
        }))
    }

    /// What is known of `folder`, and whether that is stale: it has changed since, is old, or the time was
    /// up before all of it was counted.
    pub fn known(&self, folder: &VPath) -> Option<(Sum, bool)> {
        self.0.kept().get(&key_of(folder), Instant::now())
    }

    /// Counts `folders`, in this order unless [`Desk::first`] gives another, and tells `tell` of each:
    /// [`Counted::Done`] or [`Counted::NotCounted`], and [`Counted::Ended`] at the end. `tell` is called
    /// by threads of the desk, one at a time, or by this one when there is none to be had.
    pub fn ask(
        &self,
        folders: Vec<VPath>,
        why: Why,
        tell: impl Fn(Counted) + Send + Sync + 'static,
    ) -> Turn {
        let teller = Arc::new(Teller {
            tell: Box::new(tell),
            gone: AtomicBool::new(false),
        });
        let now = Instant::now();
        let from = match why {
            Why::Shown => now + self.0.pace.delay,
            Why::Asked => now,
        };
        let mut work = self.0.work();
        let visit = work.add(folders, why, Arc::clone(&teller), from);
        if !self.0.see_to_it(work) {
            let undone = self.0.work().remove(visit);
            let news = undone.into_iter().flat_map(Visit::undone);
            news.for_each(|one| (teller.tell)(one));
        }
        Turn {
            desk: Arc::clone(&self.0),
            visit,
            teller,
        }
    }

    /// Those of `folders` that are not counted yet go before the others of `turn`: they are on screen.
    pub fn first(&self, turn: &Turn, folders: &[VPath]) {
        self.0.work().first(turn.visit, folders);
    }

    /// Something in `folders` has changed: the sums of these and of all above them are stale.
    pub fn touched(&self, folders: &[VPath]) {
        self.0.mark(folders, Worth::Changed);
    }

    /// Any of `folders` may be another one than it was, or have changed anywhere below: the sums of these, of
    /// all above them and of all below them are stale.
    pub fn changed(&self, folders: &[VPath]) {
        self.touched(folders);
        for folder in folders {
            let key = key_of(folder);
            let mut from = None;
            loop {
                from = self.0.kept().mark_below(&key, from.as_ref());
                if from.is_none() {
                    break;
                }
            }
        }
    }

    /// The user has opened `folder`. What the system had to ask about for that is no secret any more: it is
    /// counted by itself too from now on.
    pub fn opened(&self, folder: &VPath) {
        if !self.0.disks.may_ask() || folder.as_local().is_none() {
            return;
        }
        let mut work = self.0.work();
        work.open(folder);
        self.0.see_to_it(work);
    }

    /// Whether what shows is counted on servers and the like too, from the next [`Desk::ask`] on.
    pub fn set_everywhere(&self, on: bool) {
        self.0.work().everywhere = on;
    }

    /// Nothing is counted by itself while it is `on`: jobs use the disks. What the user asked for goes on.
    pub fn rest(&self, on: bool) {
        let mut work = self.0.work();
        work.rest(on);
        self.0.see_to_it(work);
    }

    /// The volume of `root` is to be taken out, or is gone: nothing there is counted any more, of all that
    /// was asked for until now, and what was known of it is forgotten, for another may come in its place.
    /// What leads there by a link is left too. It does not wait: `false` while something is still being read
    /// there, which stops as soon as the disk answers.
    pub fn leave(&self, root: &VPath) -> bool {
        let free = self.0.work().leave(root);
        // After that: what was begun there is stopped by now, and adds nothing behind this.
        self.0.kept().leave(key_of(root));
        let mut work = self.0.work();
        work.forget();
        self.0.see_to_it(work);
        free
    }

    /// From now on `tell` is told the top folder of each volume that is found to be another one than what was
    /// known there was counted on. It is forgotten by then. The first who wants to hear of it is the only one; the
    /// thread that found it out calls.
    pub fn when_swapped(&self, tell: impl Fn(VPath) + Send + Sync + 'static) {
        let _ = self.0.swapped.set(Box::new(tell));
    }

    /// Asks the system which volume `folder` is on now: what was counted there on another one is forgotten. For
    /// whoever counts there, before that begins. It blocks: call it on a worker thread.
    pub fn on_volume(&self, folder: &VPath) {
        self.0.on_volume(folder);
    }

    /// The same for a folder that was just listed, or looked at for a list, before what is known shows with that.
    /// The system is asked only when something is known there.
    pub fn listed(&self, folder: &VPath) {
        let knows = self.0.kept().knows(&key_of(folder));
        if knows {
            self.0.on_volume(folder);
        }
    }

    /// The same for the volumes that are mounted on folders in `folder`. One of them may take long to answer.
    pub fn listed_mounts(&self, folder: &VPath) {
        let mounted = self.0.kept().mounted_in(&key_of(folder));
        for top in mounted {
            self.0.on_volume(&top);
        }
    }

    /// While it is held, nothing is counted by itself on the disk of `root`: another counts there.
    pub fn hold(&self, root: &VPath) -> Held {
        let mut work = self.0.work();
        let hold = work.hold(root);
        self.0.see_to_it(work);
        self.0.kept().begin(hold);
        Held {
            desk: Arc::clone(&self.0),
            hold,
        }
    }
}

#[cfg(test)]
impl Desk {
    /// What is counted at `top` from now on is taken to be of the volume `id`, which is mounted there.
    pub(crate) fn was_on(&self, top: &VPath, id: &str) {
        let mount = rf_platform::Mount::new(top.as_local().expect("a local path"), id);
        let _ = self.0.kept().is_on(top, top, Volume::of(&mount));
    }

    /// How many sums take room, those that are no longer good for anything too.
    pub(super) fn kept(&self) -> usize {
        self.0.kept().len()
    }
}

impl Held {
    /// The holder has counted these since it holds the disk, each after those below it.
    pub fn keep(&self, sums: Vec<(VPath, Sum)>) {
        let mut sums = sums.into_iter().peekable();
        while sums.peek().is_some() {
            let some = sums.by_ref().take(AT_ONCE);
            let some: Vec<_> = some.map(|(folder, sum)| (key_of(&folder), sum)).collect();
            self.desk.kept().insert(self.hold, some, None);
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.desk.kept().end(self.hold);
        let mut work = self.desk.work();
        work.let_go(self.hold);
        self.desk.see_to_it(work);
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.teller.gone.store(true, Ordering::Release);
        let mut work = self.desk.work();
        let gone = work.remove(self.visit);
        self.desk.see_to_it(work);
        drop(gone);
    }
}

/// What `what` gives, or `None` when it panicked: the thread goes on with the others.
fn caught<T>(what: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(what)).ok()
}

impl Shared {
    fn work(&self) -> MutexGuard<'_, Work> {
        self.work.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sees to it that there is a thread for what is to be done now, or later. `false` when there is none
    /// to be had.
    fn see_to_it(self: &Arc<Self>, mut work: MutexGuard<'_, Work>) -> bool {
        if work.crew.waits {
            self.wake.notify_one();
            return true;
        }
        if !work.has_more(Instant::now(), &self.pace) {
            return true;
        }
        work.crew.threads += 1;
        drop(work);
        let shared = Arc::clone(self);
        let thread = thread::Builder::new().name("rf-counting".to_owned());
        if thread.spawn(move || shared.work_off()).is_ok() {
            return true;
        }
        let mut work = self.work();
        work.crew.threads -= 1;
        work.crew.threads > 0
    }

    /// What a thread does: one thing after the other, until there is nothing more.
    fn work_off(self: Arc<Self>) {
        let mut work = self.work();
        loop {
            let now = Instant::now();
            match work.next(now, &self.pace) {
                Next::Do(job) => {
                    // This one is busy now: another disk, or a list whose time comes, gets a thread too.
                    self.see_to_it(work);
                    self.run(job);
                    work = self.work();
                }
                Next::At(then) if !work.crew.waits => {
                    work.crew.waits = true;
                    let left = then.saturating_duration_since(now);
                    let woken = self.wake.wait_timeout(work, left);
                    work = woken.unwrap_or_else(PoisonError::into_inner).0;
                    work.crew.waits = false;
                }
                next => {
                    if matches!(next, Next::At(_)) {
                        // Another waits already, maybe for something that comes later than this.
                        self.wake.notify_one();
                    }
                    work.crew.threads -= 1;
                    return;
                }
            }
        }
    }

    fn run(self: &Arc<Self>, job: Job) {
        match job {
            Job::Forget => while self.kept().forget() {},
            Job::Place { single, folder } => {
                let keeper = caught(|| self.keeper(&folder));
                self.work().placed(single, keeper.unwrap_or_default());
            }
            Job::Opened(mut read) => {
                let end = caught(|| self.look_at_opened(&mut read));
                self.end(&read, end.unwrap_or(End::NotCounted));
            }
            Job::Tell { visit, telling } => {
                self.tell_these(visit, telling);
                self.tell(visit);
            }
            Job::Sort {
                visit,
                why,
                folders,
            } => {
                let sorted = self.sort(why, folders);
                self.work().sorted(visit, sorted, &self.pace);
                self.tell(visit);
            }
            Job::Ask(mut read) => {
                let end = caught(|| self.ask_about(&mut read));
                self.end(&read, end.unwrap_or(End::NotCounted));
            }
            Job::Count(read) => {
                let end = caught(|| self.count(&read));
                self.end(&read, end.unwrap_or(End::NotCounted));
            }
        }
    }

    fn end(&self, read: &Read, end: End) {
        self.work().ended(read.number, end, &self.pace);
        self.tell(read.visit);
    }

    /// Tells what there is to tell of `visit`, unless another thread is at it, which then tells this too.
    fn tell(&self, visit: u64) {
        loop {
            let Some(telling) = self.work().take_news(visit) else {
                return;
            };
            self.tell_these(visit, telling);
        }
    }

    fn tell_these(&self, visit: u64, telling: Telling) {
        for one in telling.news {
            if telling.teller.gone.load(Ordering::Acquire) {
                break;
            }
            caught(|| (telling.teller.tell)(one));
        }
        self.work().told(visit);
    }

    /// Finds out which of `folders` are known already, and where the others are by their names.
    fn sort(&self, why: Why, folders: Vec<VPath>) -> Sorted {
        let mut sorted = Sorted::default();
        let mut others = Vec::with_capacity(folders.len());
        let mut dues = Vec::with_capacity(folders.len());
        let now = Instant::now();
        let mut folders = folders.into_iter().peekable();
        while folders.peek().is_some() {
            let some = folders.by_ref().take(AT_ONCE);
            if why == Why::Asked {
                others.extend(some);
                continue;
            }
            let some: Vec<_> = some.map(|folder| (key_of(&folder), folder)).collect();
            let kept = self.kept();
            for (key, folder) in some {
                let due = match kept.look_up(&key, now) {
                    Known::Good(sum, _) => {
                        sorted.known.push((folder, sum));
                        continue;
                    }
                    Known::NotBefore(due) => Some(due),
                    Known::No => None,
                };
                others.push(folder);
                dues.push(due);
            }
        }
        let keepers = caught(|| self.disks.keepers(&others)).unwrap_or_default();
        let mut keepers = keepers.into_iter();
        let mut dues = dues.into_iter();
        let mut known: HashMap<(PathBuf, VPath), usize> = HashMap::new();
        for path in others {
            let keeper = keepers.next().unwrap_or_default();
            let folder = path.parent().unwrap_or_else(|| path.clone());
            let places = &mut sorted.places;
            let place = *known
                .entry((keeper.clone(), folder.clone()))
                .or_insert_with(|| {
                    places.push(Place::new(folder, keeper));
                    places.len() - 1
                });
            let due = dues.next().flatten();
            sorted.queue.push_back(Folder { path, place, due });
        }
        sorted
    }

    /// What keeps `folder`, by its name.
    fn keeper(&self, folder: &VPath) -> PathBuf {
        let keepers = self.disks.keepers(std::slice::from_ref(folder));
        keepers.into_iter().next().unwrap_or_default()
    }

    /// Whether the system would ask the user about something before `folder` is read, in whose path there is
    /// no link, and the user has not opened that.
    fn is_guarded(&self, folder: &VPath, allowed: &HashSet<Arc<str>>) -> bool {
        let is_new = |one: &VPath| !allowed.contains(&key_of(one));
        self.disks.may_ask() && self.disks.questions(folder).iter().any(is_new)
    }

    /// Follows the links in the way of what is read, as long as they stay on the disk that `read` has to
    /// itself. `None` when there are none any more.
    fn follow(&self, read: &mut Read) -> Option<End> {
        loop {
            if read.stop.is_cancelled() {
                return Some(End::Stopped);
            }
            let is_shut =
                |folder: &VPath| read.why == Why::Shown && self.is_guarded(folder, &read.allowed);
            let way = &read.spot.way;
            let to = match first_link(&way.to, |path| self.disks.target(path), is_shut) {
                Met::Link(to) if way.links < MOST_LINKS => to,
                Met::Link(_) | Met::Shut => return Some(End::NotCounted),
                Met::Nothing => return None,
            };
            let links = way.links + 1;
            read.spot.way = Way { to, links };
            let keeper = self.keeper(&read.spot.real());
            if keeper.as_os_str() != read.spot.keeper.as_os_str() {
                return Some(End::Leads(read.spot.way.clone(), keeper));
            }
        }
    }

    /// See [`Desk::on_volume`].
    fn on_volume(self: &Arc<Self>, folder: &VPath) {
        let provider = self.vfs.provider(folder).ok();
        let mount = provider.and_then(|provider| provider.mount(folder));
        // One that does not say which it is cannot be told from the one before.
        let Some(mount) = mount else {
            return;
        };
        let Ok(top) = VPath::local(mount.root()) else {
            return;
        };
        let went = self.kept().is_on(folder, &top, Volume::of(&mount));
        let Some(root) = went else {
            return;
        };
        let mut work = self.work();
        work.forget();
        self.see_to_it(work);
        if let Some(tell) = self.swapped.get() {
            tell(root);
        }
    }

    /// Asks about the disk of the folder.
    fn ask_about(self: &Arc<Self>, read: &mut Read) -> End {
        if let Some(end) = self.follow(read) {
            return end;
        }
        let real = read.spot.real();
        if read.why == Why::Shown && self.is_guarded(&real, &read.allowed) {
            return End::NotCounted;
        }
        let is_link = |path: &Path| self.disks.target(path).is_some();
        if read.spot.name.is_some() && real.as_local().is_some_and(is_link) {
            // What it leads to is not in it, and may be on a disk that does not answer.
            return End::Counted(Sum::UNREAD);
        }
        self.on_volume(&read.folder);
        End::Seen(read.spot.way.clone(), self.disks.look(&real))
    }

    fn count(&self, read: &Read) -> End {
        if read.stop.is_cancelled() {
            return End::Stopped;
        }
        let is_guarded = || self.is_guarded(&read.spot.real(), &read.allowed);
        if read.why == Why::Shown {
            // It may have been counted for another list, or with the folder above it.
            let known = self.kept().look_up(&key_of(&read.folder), Instant::now());
            match known {
                Known::Good(sum, _) => return End::Counted(sum),
                Known::NotBefore(due) => return End::NotBefore(due),
                Known::No if is_guarded() => return End::NotCounted,
                Known::No => {}
            }
        }
        self.work().began(read.visit, read.folder.clone());
        self.tell(read.visit);
        self.kept().begin(read.number);
        let sum = caught(|| self.walk(read));
        self.kept().end(read.number);
        match sum {
            Some(Some(sum)) => End::Counted(sum),
            Some(None) => End::Stopped,
            None => End::NotCounted,
        }
    }

    /// Counts the folder and keeps the sums of what is below it. What was done when it is stopped stays
    /// known.
    fn walk(&self, read: &Read) -> Option<Sum> {
        // The age of the oldest of the known sums that are in those found.
        let as_of: Cell<Option<Instant>> = Cell::new(None);
        let real = read.spot.real();
        let may_ask = self.disks.may_ask();
        let is_guarded = |folder: &VPath| {
            may_ask && self.is_guarded(&renamed(folder, &read.folder, &real), &read.allowed)
        };
        let look = |folder: &VPath| {
            if read.why == Why::Asked {
                return Look::Enter;
            }
            let known = self.kept().look_up(&key_of(folder), Instant::now());
            match known {
                Known::Good(sum, then) => {
                    as_of.set(Some(as_of.get().map_or(then, |before| before.min(then))));
                    Look::Known(sum)
                }
                _ if is_guarded(folder) => Look::LeaveOut,
                _ => Look::Enter,
            }
        };
        let how = How {
            until: read
                .limit
                .and_then(|limit| Instant::now().checked_add(limit)),
            online: false,
            link: false,
            look: &look,
        };
        let keep = |found: &mut Vec<(Arc<str>, Sum)>| {
            self.kept()
                .insert(read.number, found.drain(..), as_of.get());
        };
        let near = Near::new(&read.folder);
        let mut found = Vec::new();
        let mut files = 0_u32;
        let sum = count(
            &self.vfs,
            &read.folder,
            &how,
            &read.stop,
            &mut |step| match step {
                Step::File { .. } => {
                    files = files.wrapping_add(1);
                    if files.is_multiple_of(SIGN_EVERY) {
                        read.sign.give();
                    }
                }
                Step::Done { folder, sum } => {
                    read.sign.give();
                    if near.has(folder) {
                        found.push((key_of(folder), sum));
                    }
                    if found.len() == AT_ONCE {
                        keep(&mut found);
                    }
                }
                Step::LeftOut { .. } => {}
            },
        );
        let mut kept = self.kept();
        kept.insert(read.number, found.drain(..), as_of.get());
        // The limit stops it as anybody else would, but leaves a sum.
        if sum.is_some_and(|sum| !sum.whole) && read.stop.is_cancelled() {
            kept.cut_short(&key_of(&read.folder));
        }
        sum
    }

    /// The user has opened the folder: what does the system ask about for that?
    fn look_at_opened(&self, read: &mut Read) -> End {
        if let Some(end) = self.follow(read) {
            return end;
        }
        let asked = self.disks.questions(&read.spot.real());
        let is_new = |one: &VPath| !read.allowed.contains(&key_of(one));
        if asked.iter().any(is_new) {
            // There is more to be read in all that is above it, by either name.
            self.mark(&asked, Worth::Short);
            self.mark(std::slice::from_ref(&read.folder), Worth::Short);
        }
        End::Allowed(asked.iter().map(key_of).collect())
    }

    /// The sums of `folders` and of all above them are worth no more than `worth`.
    fn mark(&self, folders: &[VPath], worth: Worth) {
        let keys = folders.iter().flat_map(keys_of_holders);
        let keys: HashSet<Arc<str>> = keys.map(Into::into).collect();
        let keys: Vec<Arc<str>> = keys.into_iter().collect();
        for some in keys.chunks(AT_ONCE) {
            self.kept().mark(some, worth);
        }
    }
}

/// Tells the folders that are no more than [`LEVELS`] below one.
struct Near {
    /// How long the path of that one is, and how many separators may come behind it.
    start: usize,
    most: usize,
}

impl Near {
    fn new(top: &VPath) -> Near {
        let text = top
            .as_local()
            .map(|path| path.as_os_str().as_encoded_bytes());
        let text = text.unwrap_or_default();
        // A root is written with the separator at its end.
        let is_root = text.last() == Some(&(MAIN_SEPARATOR as u8));
        Near {
            start: text.len(),
            most: LEVELS - usize::from(is_root),
        }
    }

    fn has(&self, folder: &VPath) -> bool {
        let text = folder
            .as_local()
            .map(|path| path.as_os_str().as_encoded_bytes());
        let rest = text
            .and_then(|text| text.get(self.start..))
            .unwrap_or_default();
        let levels = rest.iter().filter(|byte| **byte == MAIN_SEPARATOR as u8);
        levels.count() <= self.most
    }
}
