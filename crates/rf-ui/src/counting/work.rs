//! What is to be counted, what is being counted, and who is next. It is all decided here, under one lock,
//! by what is known already: nothing in here reads a disk, waits, or tells anybody. The threads of the
//! [`desk`](super::desk) ask for the next thing to do, and say what came of it.
//!
//! - On one disk one thing is read at a time, whoever asked for it, and two in all. A disk that does not
//!   answer keeps the thread that waits for it, and so gets no other; after a while it does not count
//!   among the two any more. Where a link leads to another disk, whoever followed it comes back here
//!   first, so that a disk behind a link that does not answer keeps nobody from the disk with the link.
//! - What the user asked for goes before what is counted because it shows, and puts that off where it is
//!   in the way. What is put off is counted from the start again, but not what was done below it.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rf_core::VPath;
use rf_vfs::CancelToken;

use super::Sum;
use super::desk::{Counted, Pace, Why};
use super::kept::key_of;
use super::place::{Lane, Place, Seen, Spot, Way, is_in};

/// How many are read at once in all.
const AT_ONCE: usize = 2;

/// How many folders are told of before the lock is asked for again.
const TOLD_AT_ONCE: usize = 1_000;

/// Who is told what comes of a visit.
pub(super) struct Teller {
    pub(super) tell: Box<dyn Fn(Counted) + Send + Sync>,
    /// Nobody listens any more.
    pub(super) gone: AtomicBool,
}

/// When somebody was last heard of.
pub(super) struct Sign(Mutex<Instant>);

impl Sign {
    pub(super) fn give(&self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now();
    }

    fn last(&self) -> Instant {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A folder that waits to be counted.
#[derive(Clone)]
pub(super) struct Folder {
    pub(super) path: VPath,
    /// Where it is, in [`Visit::places`].
    pub(super) place: usize,
    /// Not before this.
    pub(super) due: Option<Instant>,
}

enum Sorting {
    Waits(Vec<VPath>),
    Goes,
    Done,
}

/// The keys of the folders that were left since something was asked for. A link may turn out to lead to
/// one of them only later.
#[derive(Default)]
struct Left(Vec<Arc<str>>);

impl Left {
    fn add(&mut self, root: &Arc<str>) {
        if !self.0.contains(root) {
            self.0.push(Arc::clone(root));
        }
    }

    /// Whether all at `place` is in one of them.
    fn has(&self, place: &Place) -> bool {
        self.0.iter().any(|root| place.is_in(root))
    }

    fn may_have_one_of(&self, place: &Place) -> bool {
        self.0.iter().any(|root| place.may_have(root))
    }

    /// Whether `folder` is in one of them, by its name or as what it really is.
    fn has_one(&self, folder: &VPath, place: &Place) -> bool {
        let real = place.spot(folder).real();
        let is_there = |root: &Arc<str>| is_in(folder, root) || is_in(&real, root);
        self.0.iter().any(is_there)
    }
}

/// What somebody has asked for at once.
pub(super) struct Visit {
    number: u64,
    why: Why,
    teller: Arc<Teller>,
    /// It begins then.
    from: Instant,
    /// How long was read for it.
    spent: Duration,
    sorting: Sorting,
    places: Vec<Place>,
    queue: VecDeque<Folder>,
    /// Those that go before the others, as it was said last.
    first: Vec<VPath>,
    left: Left,
    /// What is still to be told.
    news: VecDeque<Counted>,
    /// A thread is telling it.
    telling: bool,
}

impl Visit {
    /// What its teller is told when nothing comes of it: no thread is to be had.
    pub(super) fn undone(self) -> impl Iterator<Item = Counted> {
        let folders = match self.sorting {
            Sorting::Waits(folders) => folders,
            Sorting::Goes | Sorting::Done => Vec::new(),
        };
        let waiting = self.queue.into_iter().map(|folder| folder.path);
        let none = folders.into_iter().chain(waiting).map(Counted::NotCounted);
        self.news.into_iter().chain(none).chain([Counted::Ended])
    }

    fn put_first(&mut self) {
        if self.first.is_empty() {
            return;
        }
        let first = self.first.iter().enumerate();
        let ranks: HashMap<&VPath, usize> = first.map(|(rank, one)| (one, rank)).collect();
        let rank = |folder: &Folder| ranks.get(&folder.path).copied().unwrap_or(usize::MAX);
        self.queue.make_contiguous().sort_by_cached_key(rank);
    }

    /// Once it has had its time, nothing more is counted for it.
    fn mind_the_time(&mut self, pace: &Pace) {
        if self.why == Why::Shown && self.spent >= pace.visit {
            leave_out(&mut self.queue, &mut self.news, |_| true);
        }
    }

    /// Those at the places `among` that were left are not counted. It looks at the places, and not at
    /// each folder, as far as it can.
    fn mind_the_left(&mut self, among: Range<usize>) {
        enum Out {
            All,
            Some,
            None,
        }
        let (places, left) = (&self.places, &self.left);
        let is_out = |place: &Place| match place {
            _ if left.has(place) => Out::All,
            _ if left.may_have_one_of(place) => Out::Some,
            _ => Out::None,
        };
        let out: Vec<Out> = places[among.clone()].iter().map(is_out).collect();
        if out.iter().all(|out| matches!(out, Out::None)) {
            return;
        }
        leave_out(&mut self.queue, &mut self.news, |folder| {
            let at = folder.place.checked_sub(among.start);
            match at.and_then(|at| out.get(at)) {
                Some(Out::All) => true,
                Some(Out::Some) => left.has_one(&folder.path, &places[folder.place]),
                Some(Out::None) | None => false,
            }
        });
    }
}

/// The folders of `queue` that `is` is true of are not counted, as `news` says then.
fn leave_out(
    queue: &mut VecDeque<Folder>,
    news: &mut VecDeque<Counted>,
    is: impl Fn(&Folder) -> bool,
) {
    let mut folders = Vec::from(std::mem::take(queue));
    let out = folders.extract_if(.., |folder| is(folder));
    news.extend(out.map(|folder| Counted::NotCounted(folder.path)));
    *queue = folders.into();
}

/// Something that is read now: a folder, or what the system says of its disk.
struct Reading {
    number: u64,
    visit: u64,
    why: Why,
    folder: Folder,
    spot: Spot,
    since: Instant,
    stop: CancelToken,
    sign: Arc<Sign>,
}

impl Reading {
    /// Whether it reads in the folder with the key `root`, by either name of it or, where that is the top
    /// of a volume, as what is on it.
    fn is_at(&self, root: &str) -> bool {
        is_in(&self.folder.path, root)
            || is_in(&self.spot.real(), root)
            || self.spot.lane().is_of(root)
    }

    /// From when on it does not count any more, if nothing is heard of it until then.
    fn silent_from(&self, pace: &Pace) -> Option<Instant> {
        self.sign.last().checked_add(pace.folder)
    }

    /// Whether nothing was heard of it for as long as a folder may take.
    fn is_silent(&self, now: Instant, pace: &Pace) -> bool {
        now.duration_since(self.sign.last()) >= pace.folder
    }
}

/// A folder by itself, of which it is to be known where it is.
struct Single {
    number: u64,
    what: What,
    place: Place,
    state: State,
    left: Left,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum What {
    /// Nothing is counted by itself on its disk.
    Held,
    /// The user has opened it, and may so have been asked about it by the system.
    Opened,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    /// Not even its volume is known.
    New,
    Sorting,
    Sorted,
    /// The system was asked about it.
    Asked,
}

/// What a thread has to read.
pub(super) struct Read {
    pub(super) number: u64,
    pub(super) visit: u64,
    pub(super) why: Why,
    pub(super) folder: VPath,
    pub(super) spot: Spot,
    pub(super) stop: CancelToken,
    pub(super) sign: Arc<Sign>,
    /// How long it may take.
    pub(super) limit: Option<Duration>,
    /// What the user has opened of what the system asks about, by what it is called without links.
    pub(super) allowed: Arc<HashSet<Arc<str>>>,
}

/// The next thing to do.
pub(super) enum Job {
    /// Take what is gone out of what is known.
    Forget,
    /// What volume is the folder of the single on, by its name?
    Place {
        single: u64,
        folder: VPath,
    },
    /// What of the folder does the system ask about? The user has opened it.
    Opened(Read),
    /// Say what has come of the visit.
    Tell {
        visit: u64,
        telling: Telling,
    },
    /// What is known of these, and what volumes are the others on, by their names?
    Sort {
        visit: u64,
        why: Why,
        folders: Vec<VPath>,
    },
    /// What does the system say of the disk of the folder?
    Ask(Read),
    Count(Read),
}

#[derive(Clone, Copy)]
enum Choice {
    /// What volume the single is on, by its name.
    Place(usize),
    /// What the system says of it.
    Look(usize),
    Tell(u64),
    Forget,
    Sort(usize),
    Folder {
        visit: usize,
        at: usize,
    },
}

pub(super) enum Next<T> {
    Do(T),
    /// Nothing before this.
    At(Instant),
    Nothing,
}

/// What has come of something that was read.
pub(super) enum End {
    /// A link led to where another volume is, by its name. Nothing there was touched.
    Leads(Way, PathBuf),
    Seen(Way, Seen),
    /// The user may have been asked about these.
    Allowed(Vec<Arc<str>>),
    Counted(Sum),
    NotCounted,
    /// It is known, and has changed: it is not to be counted again before this.
    NotBefore(Instant),
    /// It was stopped, for another to go first.
    Stopped,
}

/// What has come of a [`Job::Sort`].
#[derive(Default)]
pub(super) struct Sorted {
    pub(super) known: Vec<(VPath, Sum)>,
    pub(super) places: Vec<Place>,
    pub(super) queue: VecDeque<Folder>,
}

/// What is to be told now.
pub(super) struct Telling {
    pub(super) teller: Arc<Teller>,
    pub(super) news: Vec<Counted>,
    /// The visit, once it is over: it goes with this, and not under the lock.
    _over: Option<Visit>,
}

/// The threads that do it.
#[derive(Default)]
pub(super) struct Crew {
    pub(super) threads: usize,
    /// One of them waits for the time of something to come.
    pub(super) waits: bool,
}

#[derive(Default)]
pub(super) struct Work {
    last: u64,
    visits: Vec<Visit>,
    readings: Vec<Reading>,
    singles: Vec<Single>,
    /// What the user has opened of what the system asks about.
    allowed: Arc<HashSet<Arc<str>>>,
    /// Something is to be taken out of what is known.
    forgets: bool,
    pub(super) crew: Crew,
    pub(super) everywhere: bool,
    resting: bool,
}

impl Work {
    fn number(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    fn visit(&mut self, number: u64) -> Option<&mut Visit> {
        self.visits.iter_mut().find(|visit| visit.number == number)
    }

    /// `folders` are to be counted, from `from` on. Gives the number of the visit.
    pub(super) fn add(
        &mut self,
        folders: Vec<VPath>,
        why: Why,
        teller: Arc<Teller>,
        from: Instant,
    ) -> u64 {
        let on_disk = |folder: &VPath| folder.as_local().is_some();
        let (folders, others): (Vec<_>, Vec<_>) = folders.into_iter().partition(on_disk);
        let number = self.number();
        self.visits.push(Visit {
            number,
            why,
            teller,
            from,
            spent: Duration::ZERO,
            sorting: Sorting::Waits(folders),
            places: Vec::new(),
            queue: VecDeque::new(),
            first: Vec::new(),
            left: Left::default(),
            news: others.into_iter().map(Counted::NotCounted).collect(),
            telling: false,
        });
        number
    }

    /// Nobody waits for the visit any more. It is given back to be dropped without the lock.
    pub(super) fn remove(&mut self, visit: u64) -> Option<Visit> {
        for reading in self.readings.iter().filter(|one| one.visit == visit) {
            reading.stop.cancel();
        }
        let at = self.visits.iter().position(|one| one.number == visit)?;
        Some(self.visits.remove(at))
    }

    /// Those of `folders` that wait go before the others of the visit.
    pub(super) fn first(&mut self, visit: u64, folders: &[VPath]) {
        if let Some(visit) = self.visit(visit) {
            visit.first = folders.to_vec();
            visit.put_first();
        }
    }

    /// Whether what shows is to wait.
    pub(super) fn rest(&mut self, on: bool) {
        if on && !self.resting {
            self.put_off_shown(|_| true);
        }
        self.resting = on;
    }

    fn put_off_shown(&self, is: impl Fn(&Reading) -> bool) {
        let shown = self.readings.iter().filter(|one| one.why == Why::Shown);
        shown
            .filter(|one| is(one))
            .for_each(|one| one.stop.cancel());
    }

    fn put_off_shown_on(&self, lane: Lane<'_>) {
        self.put_off_shown(|one| one.spot.lane().is(lane));
    }

    /// Nothing in `root` is read any more. `false` while something is that was begun before.
    ///
    /// It is for the thread of the windows too, and so has no list gone through folder by folder that is
    /// not sorted yet: what is in `root` is left out of it then.
    pub(super) fn leave(&mut self, root: &VPath) -> bool {
        let key = key_of(root);
        for visit in &mut self.visits {
            visit.left.add(&key);
            visit.mind_the_left(0..visit.places.len());
        }
        for single in &mut self.singles {
            single.left.add(&key);
        }
        self.mind_the_left_singles();
        let mut free = true;
        for at in 0..self.readings.len() {
            let reading = &mut self.readings[at];
            if !reading.is_at(&key) {
                continue;
            }
            free = false;
            reading.stop.cancel();
            // Whoever asked for it does not have to wait for the disk.
            let visit = std::mem::take(&mut reading.visit);
            let folder = reading.folder.path.clone();
            if let Some(visit) = self.visit(visit) {
                visit.news.push_back(Counted::NotCounted(folder));
            }
        }
        free
    }

    /// What is known has something in it that is to be taken out.
    pub(super) fn forget(&mut self) {
        self.forgets = true;
    }

    /// Where the singles are that were left does not matter any more.
    fn mind_the_left_singles(&mut self) {
        self.singles.retain_mut(|single| {
            let is_left = single.left.has(&single.place);
            if is_left {
                single.state = State::Asked;
            }
            !is_left || single.what == What::Held
        });
    }

    fn add_single(&mut self, folder: &VPath, what: What) -> u64 {
        let number = self.number();
        self.singles.push(Single {
            number,
            what,
            place: Place::new(folder.clone(), PathBuf::new()),
            state: State::New,
            left: Left::default(),
        });
        number
    }

    /// Nothing is counted by itself on the disk of `root`, until [`Work::let_go`].
    pub(super) fn hold(&mut self, root: &VPath) -> u64 {
        // It is not known yet which of them are on it. What they have done of it is not lost.
        self.put_off_shown(|_| true);
        self.add_single(root, What::Held)
    }

    pub(super) fn let_go(&mut self, hold: u64) {
        self.singles.retain(|one| one.number != hold);
    }

    /// The user has opened `folder`.
    pub(super) fn open(&mut self, folder: &VPath) {
        let is_it = |one: &Single| one.what == What::Opened && one.place.folder() == folder;
        if !self.singles.iter().any(is_it) {
            self.add_single(folder, What::Opened);
        }
    }

    /// The volume of the single is `keeper`, by its name.
    pub(super) fn placed(&mut self, single: u64, keeper: PathBuf) {
        let sorting = |one: &&mut Single| one.number == single && one.state == State::Sorting;
        if let Some(single) = self.singles.iter_mut().find(sorting) {
            single.place.kept_by(keeper);
            single.state = State::Sorted;
        }
        self.mind_the_left_singles();
    }

    /// The next thing to do, for a thread that does it.
    pub(super) fn next(&mut self, now: Instant, pace: &Pace) -> Next<Job> {
        self.make_way(now, pace);
        match self.choose(now, pace) {
            Next::Do(choice) => self.take(choice, now, pace).map_or(Next::Nothing, Next::Do),
            Next::At(then) => Next::At(then),
            Next::Nothing => Next::Nothing,
        }
    }

    /// Whether a thread would have something to do, or to wait for.
    pub(super) fn has_more(&self, now: Instant, pace: &Pace) -> bool {
        !matches!(self.choose(now, pace), Next::Nothing)
    }

    fn choose(&self, now: Instant, pace: &Pace) -> Next<Choice> {
        for (at, single) in self.singles.iter().enumerate() {
            match single.state {
                State::New => return Next::Do(Choice::Place(at)),
                State::Sorted if self.is_free(&single.place) => {
                    return Next::Do(Choice::Look(at));
                }
                _ => {}
            }
        }
        let has_news =
            |visit: &&Visit| !visit.telling && (!visit.news.is_empty() || self.is_over(visit));
        if let Some(visit) = self.visits.iter().find(has_news) {
            return Next::Do(Choice::Tell(visit.number));
        }
        if self.forgets {
            return Next::Do(Choice::Forget);
        }
        let mut then = None;
        for why in [Why::Asked, Why::Shown] {
            for (at, _) in self
                .visits
                .iter()
                .enumerate()
                .filter(|(_, one)| one.why == why)
            {
                match self.choose_of(at, now, pace) {
                    Next::Do(choice) => return Next::Do(choice),
                    Next::At(at) => then = Some(earlier(then, at)),
                    Next::Nothing => {}
                }
            }
        }
        then.map_or(Next::Nothing, Next::At)
    }

    /// What is next of the visit at `visit`.
    fn choose_of(&self, visit: usize, now: Instant, pace: &Pace) -> Next<Choice> {
        let of = &self.visits[visit];
        let shown = of.why == Why::Shown;
        let unknown = |single: &Single| matches!(single.state, State::New | State::Sorting);
        if shown && self.singles.iter().any(unknown) {
            return Next::Nothing;
        }
        // What was opened may be worth more than what is known of it.
        if shown && let Some(then) = self.opened_until(now, pace) {
            return Next::At(then);
        }
        match of.sorting {
            Sorting::Waits(_) if of.from <= now => return Next::Do(Choice::Sort(visit)),
            Sorting::Waits(_) => return Next::At(of.from),
            Sorting::Goes => return Next::Nothing,
            Sorting::Done => {}
        }
        if shown && self.resting {
            return Next::Nothing;
        }
        let mut then = None;
        for (at, folder) in of.queue.iter().enumerate() {
            if let Some(due) = folder.due.filter(|due| *due > now) {
                then = Some(earlier(then, due));
                continue;
            }
            let place = &of.places[folder.place];
            if !self.is_free(place) || (shown && self.is_held(place)) {
                continue;
            }
            match self.no_room_before(now, pace) {
                None => return Next::Do(Choice::Folder { visit, at }),
                Some(room) => then = Some(earlier(then, room)),
            }
            break;
        }
        then.map_or(Next::Nothing, Next::At)
    }

    /// Until when to wait for what comes of a folder that was opened and is being looked at. Not for one on
    /// a disk that does not answer.
    fn opened_until(&self, now: Instant, pace: &Pace) -> Option<Instant> {
        let is_opened = |reading: &&Reading| {
            let of = |one: &Single| one.what == What::Opened && one.number == reading.visit;
            !reading.is_silent(now, pace) && self.singles.iter().any(of)
        };
        let opened = self.readings.iter().filter(is_opened);
        opened.filter_map(|one| one.silent_from(pace)).min()
    }

    fn is_over(&self, visit: &Visit) -> bool {
        matches!(visit.sorting, Sorting::Done)
            && visit.queue.is_empty()
            && visit.news.is_empty()
            && !self.readings.iter().any(|one| one.visit == visit.number)
    }

    /// Nothing is read on the disk of `place`.
    fn is_free(&self, place: &Place) -> bool {
        let mut lanes = self.readings.iter().map(|one| one.spot.lane());
        !lanes.any(|lane| lane.is(place.lane()))
    }

    fn is_held(&self, place: &Place) -> bool {
        let mut held = self.singles.iter().filter(|one| one.what == What::Held);
        held.any(|one| one.place.lane().is(place.lane()))
    }

    /// Those that count among the [`AT_ONCE`]: not one that is stopped, or that has not been heard of for
    /// as long as a folder may take.
    fn going(&self, now: Instant, pace: &Pace) -> impl Iterator<Item = &Reading> {
        let is_going = move |one: &&Reading| !one.stop.is_cancelled() && !one.is_silent(now, pace);
        self.readings.iter().filter(is_going)
    }

    /// When one of those that are read may not count any more, as long as they are too many for another.
    fn no_room_before(&self, now: Instant, pace: &Pace) -> Option<Instant> {
        if self.going(now, pace).count() < AT_ONCE {
            return None;
        }
        let going = self.going(now, pace);
        going.filter_map(|one| one.silent_from(pace)).min()
    }

    /// Puts off what is counted because it shows, where it keeps what the user asked for from being read.
    fn make_way(&self, now: Instant, pace: &Pace) {
        let is_asked = |visit: &&Visit| visit.why == Why::Asked;
        for visit in self.visits.iter().filter(is_asked) {
            for folder in &visit.queue {
                let lane = visit.places[folder.place].lane();
                let is_there = |one: &&Reading| one.spot.lane().is(lane);
                let mut there = self.readings.iter().filter(is_there).peekable();
                if there.peek().is_some() {
                    if there.any(|one| one.why == Why::Asked) {
                        continue;
                    }
                    self.put_off_shown_on(lane);
                } else if self.no_room_before(now, pace).is_some() {
                    let last = self
                        .going(now, pace)
                        .filter(|one| one.why == Why::Shown)
                        .last();
                    last.inspect(|one| one.stop.cancel());
                }
                break;
            }
        }
    }

    fn take(&mut self, choice: Choice, now: Instant, pace: &Pace) -> Option<Job> {
        match choice {
            Choice::Place(at) => {
                let single = &mut self.singles[at];
                single.state = State::Sorting;
                Some(Job::Place {
                    single: single.number,
                    folder: single.place.folder().clone(),
                })
            }
            Choice::Look(at) => {
                let single = &mut self.singles[at];
                single.state = State::Asked;
                let (number, what) = (single.number, single.what);
                let folder = Folder {
                    path: single.place.folder().clone(),
                    place: 0,
                    due: None,
                };
                let spot = single.place.spot(&folder.path);
                let read = self.begin(number, Why::Asked, folder, spot, now);
                Some(match what {
                    What::Held => Job::Ask(read),
                    What::Opened => Job::Opened(read),
                })
            }
            Choice::Forget => {
                self.forgets = false;
                Some(Job::Forget)
            }
            Choice::Tell(visit) => {
                let telling = self.take_news(visit)?;
                Some(Job::Tell { visit, telling })
            }
            Choice::Sort(at) => {
                let visit = &mut self.visits[at];
                match std::mem::replace(&mut visit.sorting, Sorting::Goes) {
                    Sorting::Waits(folders) => Some(Job::Sort {
                        visit: visit.number,
                        why: visit.why,
                        folders,
                    }),
                    Sorting::Goes | Sorting::Done => None,
                }
            }
            Choice::Folder { visit, at } => {
                let visit = &mut self.visits[visit];
                let folder = visit.queue.remove(at)?;
                let place = &visit.places[folder.place];
                let is_known = place.is_seen();
                let spot = place.spot(&folder.path);
                let left = pace.visit.saturating_sub(visit.spent);
                let (number, why) = (visit.number, visit.why);
                let mut read = self.begin(number, why, folder, spot, now);
                read.limit = (why == Why::Shown).then(|| left.min(pace.folder));
                Some(if is_known {
                    Job::Count(read)
                } else {
                    Job::Ask(read)
                })
            }
        }
    }

    /// `folder` is read from now on.
    fn begin(&mut self, visit: u64, why: Why, folder: Folder, spot: Spot, now: Instant) -> Read {
        let read = Read {
            number: self.number(),
            visit,
            why,
            folder: folder.path.clone(),
            spot: spot.clone(),
            stop: CancelToken::new(),
            sign: Arc::new(Sign(Mutex::new(now))),
            limit: None,
            allowed: Arc::clone(&self.allowed),
        };
        self.readings.push(Reading {
            number: read.number,
            visit,
            why,
            folder,
            spot,
            since: now,
            stop: read.stop.clone(),
            sign: Arc::clone(&read.sign),
        });
        read
    }

    /// The visit is sorted.
    pub(super) fn sorted(&mut self, visit: u64, sorted: Sorted, pace: &Pace) {
        let Some(visit) = self.visit(visit) else {
            return;
        };
        let known = sorted.known.into_iter();
        visit
            .news
            .extend(known.map(|(folder, sum)| Counted::Done(folder, sum)));
        visit.places = sorted.places;
        visit.queue = sorted.queue;
        visit.sorting = Sorting::Done;
        visit.mind_the_left(0..visit.places.len());
        visit.put_first();
        visit.mind_the_time(pace);
    }

    /// The count of `folder` begins.
    pub(super) fn began(&mut self, visit: u64, folder: VPath) {
        if let Some(visit) = self.visit(visit) {
            visit.news.push_back(Counted::Began(folder));
        }
    }

    /// What was read under `number` is done with.
    pub(super) fn ended(&mut self, number: u64, end: End, pace: &Pace) {
        let Some(at) = self.readings.iter().position(|one| one.number == number) else {
            return;
        };
        let mut reading = self.readings.swap_remove(at);
        let everywhere = self.everywhere;
        let single = |one: &Single| one.number == reading.visit;
        if let Some(at) = self.singles.iter().position(single) {
            self.looked(at, end);
            return;
        }
        let Some(visit) = self.visit(reading.visit) else {
            return;
        };
        visit.spent += reading.since.elapsed();
        match end {
            End::Leads(way, keeper) => {
                let place = reading.folder.place;
                visit.places[place].leads(way, keeper);
                visit.queue.push_front(reading.folder);
                visit.mind_the_left(place..place + 1);
            }
            End::Seen(way, seen) => {
                let refused = visit.why == Why::Shown && !seen.local && !everywhere;
                let place = reading.folder.place;
                visit.places[place].saw(way, seen);
                visit.queue.push_front(reading.folder);
                visit.mind_the_left(place..place + 1);
                if refused {
                    leave_out(&mut visit.queue, &mut visit.news, |one| one.place == place);
                }
            }
            End::Counted(sum) => {
                let folder = reading.folder.path;
                visit.news.push_back(Counted::Done(folder, sum));
            }
            End::NotCounted | End::Allowed(_) => {
                let folder = reading.folder.path;
                visit.news.push_back(Counted::NotCounted(folder));
            }
            End::NotBefore(due) => {
                reading.folder.due = Some(due);
                visit.queue.push_front(reading.folder);
            }
            End::Stopped => visit.queue.push_front(reading.folder),
        }
        visit.mind_the_time(pace);
    }

    /// What has come of the look at the single at `at`.
    fn looked(&mut self, at: usize, end: End) {
        let single = &mut self.singles[at];
        match end {
            End::Leads(way, keeper) => {
                single.place.leads(way, keeper);
                single.state = State::Sorted;
            }
            End::Seen(way, seen) => single.place.saw(way, seen),
            End::Allowed(keys) => Arc::make_mut(&mut self.allowed).extend(keys),
            _ => {}
        }
        let single = &self.singles[at];
        if single.what == What::Held {
            // It may be another disk than its name said, or another volume of the same.
            self.put_off_shown_on(single.place.lane());
        } else if single.state == State::Asked {
            self.singles.remove(at);
        }
        self.mind_the_left_singles();
    }

    /// What there is to tell of the visit now, until it was [told](Work::told).
    pub(super) fn take_news(&mut self, number: u64) -> Option<Telling> {
        let at = self.visits.iter().position(|one| one.number == number)?;
        if self.visits[at].telling {
            return None;
        }
        if self.is_over(&self.visits[at]) {
            let visit = self.visits.remove(at);
            return Some(Telling {
                teller: Arc::clone(&visit.teller),
                news: vec![Counted::Ended],
                _over: Some(visit),
            });
        }
        let visit = &mut self.visits[at];
        if visit.news.is_empty() {
            return None;
        }
        visit.telling = true;
        let most = TOLD_AT_ONCE.min(visit.news.len());
        Some(Telling {
            teller: Arc::clone(&visit.teller),
            news: visit.news.drain(..most).collect(),
            _over: None,
        })
    }

    pub(super) fn told(&mut self, visit: u64) {
        if let Some(visit) = self.visit(visit) {
            visit.telling = false;
        }
    }
}

fn earlier(one: Option<Instant>, other: Instant) -> Instant {
    one.map_or(other, |one| one.min(other))
}
