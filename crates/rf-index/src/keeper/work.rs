//! What the thread `index-keeper` does ([`Work`]): it hears what it is told, gives the readers something to
//! read, and writes what they have read to the stores and the snapshots. It touches no disk but that of the
//! snapshots.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};
use std::{fs, thread};

use rf_platform::{DiskId, TreeEvent, TreeMark};

use super::reader::{Answer, Asked, Eyes, Job, Lane, Task};
use super::site::{
    Ear, Feed, Less, Look, Now, Outcome, Site, Want, Why, outcome_of_root, take_out,
};
use super::{Doing, End, Ending, Over, PlaceState, Rest, Setup, Shared, forget, lock};
use crate::ground::Clock;
use crate::left_out::{Outs, rules_of};
use crate::places::{Place, Places};
use crate::snapshot;
use crate::store::Store;

const MINUTE: Duration = Duration::from_mins(1);

/// How long it sleeps at most if nobody says anything, and at least.
const LONGEST: Duration = Duration::from_hours(1);
const SHORTEST: Duration = Duration::from_millis(20);

/// How much is heard before something is done.
const AT_ONCE: usize = 10_000;

/// How soon after a watch has ended it is seen whether the disk is still there, and a drive is asked again
/// that did not say what it is.
const AFTER_END: Duration = Duration::from_secs(10);

/// How old the list of the places has to be to be asked for when somebody wants to search.
const OLD_PLACES: Duration = Duration::from_mins(10);

/// How long the last changes may take at the end.
const LAST: Duration = Duration::from_millis(300);

/// What the thread is told.
pub(super) enum Word {
    Rest(Rest),
    Again,
    Opened,
    LeaveOut(Vec<PathBuf>),
    /// The ending is there.
    End,
    Places(Places),
    Told {
        site: usize,
        /// The number of the watch.
        ear: u64,
        at: Duration,
        events: Vec<TreeEvent>,
        mark: Option<TreeMark>,
    },
    Answer {
        lane: usize,
        answer: Answer,
    },
}

/// Who knows what is to be searched.
struct Guide {
    ask: fn(bool, &[PathBuf]) -> Places,
    system_too: bool,
    recent: Vec<PathBuf>,
    /// When to ask.
    due: Option<Duration>,
    /// Whether the answer is on its way. Nobody else is asked then, for a drive may hang.
    is_asked: bool,
    answered: Option<Duration>,
    /// How often in a row it did not know of every drive.
    gaps: u32,
}

pub(super) struct Work {
    shared: Arc<Shared>,
    eyes: Eyes,
    clock: Arc<dyn Clock>,
    changed: Box<dyn Fn() + Send + Sync>,
    guide: Guide,
    left_out: Vec<PathBuf>,
    /// The places, those that went among them, each at the number that it has for good.
    sites: Vec<Site>,
    /// The numbers of those that are there, in their order.
    order: Vec<usize>,
    /// The drives that are not searched.
    others: Vec<String>,
    /// Those of which nobody knows yet, and nothing was known before.
    silent: Vec<String>,
    lanes: Vec<Lane>,
    rest: Rest,
    /// Until then nothing is walked.
    wait_until: Duration,
    by_hand: bool,
    ears: u64,
    is_ending: bool,
}

/// Says that it is over, even if the thread breaks down.
struct Farewell(Arc<Shared>);

impl Drop for Farewell {
    fn drop(&mut self) {
        if *lock(&self.0.over) == Over::Not {
            self.0.set_over(Over::Through);
        }
    }
}

impl Work {
    pub(super) fn new(setup: Setup, shared: Arc<Shared>, words: Sender<Word>) -> Work {
        let now = setup.clock.since_start();
        Work {
            eyes: Eyes {
                ground: setup.ground,
                sentry: setup.sentry,
                cancel: shared.cancel.clone(),
                words,
            },
            shared,
            clock: setup.clock,
            changed: setup.changed,
            guide: Guide {
                ask: setup.places,
                system_too: setup.system_too,
                recent: setup.recent,
                due: Some(now),
                is_asked: false,
                answered: None,
                gaps: 0,
            },
            left_out: setup.left_out,
            sites: Vec::new(),
            order: Vec::new(),
            others: Vec::new(),
            silent: Vec::new(),
            lanes: Vec::new(),
            rest: Rest::default(),
            wait_until: now + setup.wait,
            by_hand: setup.by_hand,
            ears: 0,
            is_ending: false,
        }
    }

    pub(super) fn run(mut self, heard: &Receiver<Word>) {
        let _farewell = Farewell(Arc::clone(&self.shared));
        loop {
            // All that was said until now is heard before anything is done that is due now.
            self.hear_all(heard);
            // It is there before its word is. So the word is not waited for when it was heard already.
            if self.shared.ending().is_some() {
                break;
            }
            // Only now: by an older time it would sleep over what has become due since.
            let now = self.now();
            let wait = self.turn(now);
            if let Ok(word) = heard.recv_timeout(wait) {
                let now = self.now();
                self.hear(word, now);
            }
        }
        self.finish(heard);
    }

    fn now(&self) -> Now {
        Now {
            wall: self.clock.now(),
            run: self.clock.since_start(),
        }
    }

    // What it is told.

    fn hear_all(&mut self, heard: &Receiver<Word>) {
        for word in heard.try_iter().take(AT_ONCE) {
            let now = self.now();
            self.hear(word, now);
        }
    }

    fn hear(&mut self, word: Word, now: Now) {
        match word {
            Word::Rest(rest) => self.rest = rest,
            Word::Again => {
                self.wait_until = now.run;
                self.guide.due = Some(now.run);
                for at in self.order.clone() {
                    self.sites[at].renew();
                }
                self.forgive();
            }
            Word::Opened => {
                let answered = self.guide.answered;
                if answered.is_some_and(|at| at + OLD_PLACES <= now.run) {
                    self.guide.due = Some(now.run);
                }
                for at in self.order.clone() {
                    self.sites[at].open(now);
                }
                self.forgive();
            }
            Word::LeaveOut(folders) => self.leave_out(folders, now),
            Word::End => {}
            Word::Places(places) => self.settle(places, now),
            Word::Told {
                site,
                ear,
                at,
                events,
                mark,
            } => {
                let site = &mut self.sites[site];
                if site.ear_number == ear && site.hear(events, mark, at) {
                    self.ask_places_at(now.run + AFTER_END);
                }
            }
            Word::Answer { lane, answer } => {
                if let Some(asked) = self.lanes[lane].answered(now.run) {
                    self.take(asked, answer, now);
                }
            }
        }
    }

    fn take(&mut self, asked: Asked, answer: Answer, now: Now) {
        let Asked {
            site: at,
            epoch,
            why,
            path,
        } = asked;
        let site = &mut self.sites[at];
        if site.epoch != epoch {
            return;
        }
        let outcome = match (why, answer) {
            (Why::Watch { goes_on }, Answer::Watch(watch)) => {
                // It may have been told already that nothing more will be.
                if matches!(site.ear, Ear::Asked) {
                    site.set_ear(watch, goes_on, now);
                }
                Outcome::Nothing
            }
            (Why::List(folder, pass), Answer::List(listed)) => {
                site.take_list(folder, pass, &path, listed, now)
            }
            (Why::Look(spot), Answer::Look(found)) => {
                site.take_look(spot, &path, found, now);
                Outcome::Nothing
            }
            (Why::Root { ends }, Answer::Look(found)) => outcome_of_root(&found, ends),
            // An answer is always of the kind of its question.
            _ => Outcome::Nothing,
        };
        match outcome {
            Outcome::Nothing => {}
            Outcome::Through => {
                self.sites[at].end_walk(now);
                self.pack_if_wanted(at);
                self.save(at, now);
            }
            Outcome::Gone => {
                let misses = self.sites[at].misses;
                self.vanish(at);
                self.sites[at].misses = misses + 1;
                // It may be back in a moment, or never.
                if misses < 4 {
                    self.ask_places_at(now.run + AFTER_END * 6_u32.pow(misses));
                }
            }
        }
    }

    // The places.

    fn ask_places_at(&mut self, at: Duration) {
        let due = self.guide.due;
        self.guide.due = Some(due.map_or(at, |due| due.min(at)));
    }

    /// What was not there so often that it is not asked for any more may be tried again.
    fn forgive(&mut self) {
        self.guide.gaps = 0;
        for site in &mut self.sites {
            site.misses = 0;
        }
    }

    /// Asks what is to be searched, on a thread of its own: a drive may take its time, or never answer.
    fn ask_places(&mut self, now: Now) {
        let guide = &mut self.guide;
        if guide.is_asked || guide.due.is_none_or(|due| due > now.run) {
            return;
        }
        guide.due = None;
        let (ask, system_too, recent) = (guide.ask, guide.system_too, guide.recent.clone());
        let words = self.eyes.words.clone();
        let asked = thread::Builder::new()
            .name("index-places".to_owned())
            .spawn(move || {
                // If nobody hears it, nobody wants to know.
                let _ = words.send(Word::Places(ask(system_too, &recent)));
            });
        guide.is_asked = asked.is_ok();
        if asked.is_err() {
            guide.due = Some(now.run + MINUTE);
        }
    }

    /// Searches just `places` from now on, and what it knows of the drives that are silent: a disk that
    /// sleeps is as good as it was.
    fn settle(&mut self, places: Places, now: Now) {
        let is_first = self.guide.answered.is_none();
        self.guide.is_asked = false;
        self.guide.answered = Some(now.run);
        self.others = places.left_out;
        let mut silent = places.silent;
        let has_gaps = !silent.is_empty();
        let mut roots: HashSet<PathBuf> = silent.iter().map(|drive| drive.root.clone()).collect();
        let mut stays = Vec::new();
        for at in self.order.clone() {
            let root = &self.sites[at].place.root;
            if roots.contains(root) {
                silent.retain(|drive| drive.root != *root);
                stays.push(at);
            } else if places.searched.iter().all(|place| place.root != *root) {
                self.vanish(at);
            }
        }
        self.order.clear();
        for place in places.searched {
            if roots.insert(place.root.clone()) {
                let at = self.place(place, now);
                self.order.push(at);
            }
        }
        self.order.extend(stays);
        // What the user has asked for by hand is not all there before the last of them is.
        self.by_hand &= !silent.is_empty();
        self.silent = silent.into_iter().map(|drive| drive.shown).collect();
        if !has_gaps {
            self.guide.gaps = 0;
        } else if self.guide.gaps < 4 {
            // It may wake in a moment, or never.
            self.ask_places_at(now.run + AFTER_END * 6_u32.pow(self.guide.gaps));
            self.guide.gaps += 1;
        }
        // With those of the silent drives: they will be wanted.
        if let (Some(shelf), true) = (&self.shared.shelf, is_first) {
            let keep = roots.iter().map(|root| snapshot::file_for(shelf, root));
            // What cannot be deleted now may be the next time.
            let _ = snapshot::tidy(shelf, &keep.collect::<Vec<PathBuf>>());
        }
    }

    /// Searches `place`, and gives its number.
    fn place(&mut self, place: Place, now: Now) -> usize {
        let mut sites = self.sites.iter();
        let at = sites.position(|site| site.place.root == place.root);
        if let Some(at) = at {
            let site = &mut self.sites[at];
            if site.is_there
                && site.place.volume == place.volume
                && site.rules == rules_of(&place.leave_out)
            {
                site.place = place;
                if matches!(site.ear, Ear::Ended) {
                    site.ear = Ear::Due;
                }
                return at;
            }
        }
        self.load(at, place, now)
    }

    /// Begins with a place, with what its snapshot has of it.
    fn load(&mut self, at: Option<usize>, place: Place, now: Now) -> usize {
        let outs = Outs::new(&place.root, &place.leave_out, &self.left_out);
        let shelf = self.shared.shelf.as_ref();
        let file = shelf.map(|shelf| snapshot::file_for(shelf, &place.root));
        let mut known = None;
        if let Some(file) = &file {
            if outs.is_all() {
                // If it cannot be deleted, it is not read at least.
                let _ = fs::remove_file(file);
            } else {
                let rules = rules_of(&place.leave_out);
                known = snapshot::read(file, &place.volume, rules).ok();
            }
        }
        let mut is_less = false;
        let (mut store, header) = match known {
            Some((store, header)) => (store, Some(header)),
            None => (Store::new(place.root.clone()), None),
        };
        if take_out(&mut store, &self.left_out, &outs) {
            store = store.packed();
            is_less = true;
        }

        let lane = self.lane_for(at, place.disk.as_ref());
        let index = &self.shared.index;
        let store = match at {
            Some(at) => {
                index.swap(self.sites[at].store, store);
                self.sites[at].store
            }
            None => index.add(store),
        };
        let mut site = Site::new(index, store, place, &self.left_out, header.as_ref());
        site.lane = lane;
        if self.by_hand {
            site.want = Want::ByHand;
        }
        let at = if let Some(at) = at {
            site.epoch = self.sites[at].epoch + 1;
            site.misses = self.sites[at].misses;
            self.sites[at] = site;
            at
        } else {
            self.sites.push(site);
            self.sites.len() - 1
        };
        if is_less {
            self.save_without(at, now);
        }
        at
    }

    /// The reader for a place on `disk`: each disk has one, and a place that comes again the one it had.
    fn lane_for(&mut self, at: Option<usize>, disk: Option<&DiskId>) -> usize {
        if let Some(lane) = at.map(|at| self.sites[at].lane)
            && self.lanes[lane].disk.as_ref() == disk
        {
            return lane;
        }
        let mut lanes = self.lanes.iter();
        let same = lanes.position(|lane| disk.is_some() && lane.disk.as_ref() == disk);
        same.unwrap_or_else(|| {
            let number = self.lanes.len();
            let lane = Lane::start(number, disk.cloned(), self.eyes.clone());
            self.lanes.push(lane);
            number
        })
    }

    /// The place is not there any more, and nothing is found of it. Its snapshot stays: it may come back.
    fn vanish(&mut self, at: usize) {
        let old = &self.sites[at];
        let place = old.place.clone();
        let index = &self.shared.index;
        index.swap(old.store, Store::new(place.root.clone()));
        let mut site = Site::new(index, old.store, place, &[], None);
        site.epoch = old.epoch + 1;
        site.lane = old.lane;
        site.is_there = false;
        site.ear = Ear::Ended;
        self.sites[at] = site;
        self.order.retain(|one| *one != at);
    }

    fn leave_out(&mut self, folders: Vec<PathBuf>, now: Now) {
        let old = std::mem::replace(&mut self.left_out, folders);
        for at in self.order.clone() {
            match self.sites[at].leave_out(&old, &self.left_out, now) {
                Less::Nothing => {}
                Less::Some => {
                    self.pack(at);
                    self.save_without(at, now);
                }
                Less::Anew => {
                    let place = self.sites[at].place.clone();
                    self.load(Some(at), place, now);
                }
            }
        }
    }

    // What it does.

    /// Does what is due, and tells how long it can wait then.
    fn turn(&mut self, now: Now) -> Duration {
        self.ask_places(now);
        // While they are asked for, it is the answer that wakes it.
        let asks = self.guide.due.filter(|_| !self.guide.is_asked);
        let mut dues: Vec<Duration> = asks.into_iter().collect();
        if self.wait_until > now.run {
            dues.push(self.wait_until);
        }
        for at in self.order.clone() {
            self.tend(at, now, &mut dues);
        }
        for lane in &mut self.lanes {
            match lane.silent_at() {
                Some(at) if at <= now.run => lane.set_silent(),
                at => dues.extend(at),
            }
        }
        self.feed(now);
        self.publish(now, &mut dues);
        let next = dues.into_iter().min();
        let wait = next.map_or(LONGEST, |next| next.saturating_sub(now.run));
        wait.clamp(SHORTEST, LONGEST)
    }

    fn tend(&mut self, at: usize, now: Now, dues: &mut Vec<Duration>) {
        let rests = self.rests(at, now);
        let site = &mut self.sites[at];
        // Else an answer is waited for, and what is told meanwhile is gathered.
        if site.looks.is_empty()
            && let Some(due) = site.gathered.due
        {
            if due <= now.run {
                site.flush();
            } else {
                dues.push(due);
            }
        }
        if site.walk.is_none() && site.is_ready() {
            match site.walk_in(now) {
                Some(Duration::ZERO) if rests => {}
                Some(Duration::ZERO) => site.begin_walk(),
                left => dues.extend(left.map(|left| now.run + left)),
            }
        }
        match site.pack_at {
            Some(due) if due <= now.run => {
                // A walk packs at its end.
                if site.walk.is_none() {
                    site.pack_at = None;
                    self.pack_if_wanted(at);
                }
            }
            due => dues.extend(due),
        }
        match self.sites[at].save_at {
            Some(due) if due <= now.run => self.save(at, now),
            due => dues.extend(due),
        }
    }

    fn rests(&self, at: usize, now: Now) -> bool {
        now.run < self.wait_until || self.sites[at].rests(self.rest, now)
    }

    /// Gives each reader as much as it takes.
    fn feed(&mut self, now: Now) {
        for lane in 0..self.lanes.len() {
            while self.lanes[lane].has_room() {
                let Some((site, why, path)) = self.next_job(lane, now) else {
                    break;
                };
                let task = match &why {
                    Why::Watch { .. } => self.watch(site),
                    Why::List(..) => Task::List,
                    Why::Look(_) | Why::Root { .. } => Task::Look,
                };
                let asked = Asked {
                    site,
                    epoch: self.sites[site].epoch,
                    why,
                    path: path.clone(),
                };
                self.lanes[lane].ask(asked, Job { path, task }, now.run);
            }
        }
    }

    /// What a reader reads next. Of two places on a disk one is walked after the other, once what is near to
    /// the user was read in both.
    fn next_job(&mut self, lane: usize, now: Now) -> Option<(usize, Why, PathBuf)> {
        let of_it = |at: &usize| self.sites[*at].lane == lane;
        let sites: Vec<usize> = self.order.iter().copied().filter(of_it).collect();
        for at in &sites {
            let site = &mut self.sites[*at];
            if matches!(site.ear, Ear::Due) && !self.is_ending {
                site.ear = Ear::Asked;
                let goes_on = site.rounds.mark.is_some();
                return Some((*at, Why::Watch { goes_on }, site.place.root.clone()));
            }
        }
        let is_let = |site: &Site| !matches!(site.ear, Ear::Ended);
        for next in [Site::next_look, Site::next_step] {
            for at in &sites {
                let site = &mut self.sites[*at];
                if is_let(site)
                    && let Some((why, path)) = next(site)
                {
                    return Some((*at, why, path));
                }
            }
        }

        let can_walk = |at: &usize| self.sites[*at].is_ready() && !self.rests(*at, now);
        let sites: Vec<usize> = sites.into_iter().filter(can_walk).collect();
        if self.is_ending {
            return None;
        }
        let later = |site: &mut Site| match site.next_later() {
            Some((why, path)) => Feed::Job(why, path),
            None => Feed::Nothing,
        };
        for next in [Site::next_near, later, Site::next_of_rest] {
            for at in &sites {
                match next(&mut self.sites[*at]) {
                    Feed::Job(why, path) => return Some((*at, why, path)),
                    Feed::Wait => return None,
                    Feed::Nothing => {}
                }
            }
        }
        None
    }

    /// Lets somebody tell of what changes in the place.
    fn watch(&mut self, at: usize) -> Task {
        self.ears += 1;
        let (ear, words) = (self.ears, self.eyes.words.clone());
        let clock = Arc::clone(&self.clock);
        let site = &mut self.sites[at];
        site.ear_number = ear;
        Task::Watch {
            place: Box::new(site.place.clone()),
            since: site.rounds.mark,
            tell: Box::new(move |events, mark| {
                // It is told a last time after the end, too.
                let _ = words.send(Word::Told {
                    site: at,
                    ear,
                    at: clock.since_start(),
                    events,
                    mark,
                });
            }),
        }
    }

    // The stores.

    fn pack_if_wanted(&mut self, at: usize) {
        let store = self.sites[at].store;
        if self.shared.index.read(store, Store::wants_packing) == Some(true) {
            self.pack(at);
        }
    }

    /// Makes the store anew without what is gone.
    fn pack(&mut self, at: usize) {
        let site = &mut self.sites[at];
        let packed = self.shared.index.read(site.store, Store::packed_anew);
        let Some((store, numbers)) = packed else {
            return;
        };
        self.shared.index.swap(site.store, store);
        let asked = self.lanes[site.lane].asked_mut();
        for asked in asked.filter(|it| it.site == at && it.epoch == site.epoch) {
            asked.why.renumber(&numbers, &site.moved);
        }
        site.renumber(&numbers);
    }

    /// Writes the snapshot of a place, if there is a shelf. Whether it was written.
    fn write(&mut self, at: usize) -> bool {
        let site = &mut self.sites[at];
        site.save_at = None;
        let Some(shelf) = &self.shared.shelf else {
            return true;
        };
        let is_to_write = self
            .shared
            .ending()
            .is_none_or(|end| end.how == Ending::Save);
        if !is_to_write || site.outs.is_all() {
            return true;
        }
        let header = site.header();
        let file = snapshot::file_for(shelf, &site.place.root);
        let written = self.shared.index.read(site.store, |store| {
            snapshot::write(store, &header, &file).is_ok()
        });
        if written == Some(true) {
            site.saved = site.standing();
        }
        // Without a store it is over, and nothing is to be written.
        written.unwrap_or(true)
    }

    fn save(&mut self, at: usize, now: Now) {
        if !self.write(at) {
            self.sites[at].save_at = Some(now.run + 10 * MINUTE);
        }
    }

    /// Writes the snapshot because something has gone that it still has. If that cannot be, it is to have
    /// nothing.
    fn save_without(&mut self, at: usize, now: Now) {
        if !self.write(at) {
            self.sites[at].save_at = Some(now.run + 10 * MINUTE);
            if let Some(shelf) = &self.shared.shelf {
                let file = snapshot::file_for(shelf, &self.sites[at].place.root);
                let _ = fs::remove_file(file);
            }
        }
    }

    // What it says.

    /// Says what the places are busy with, if that is something else than before.
    fn publish(&mut self, now: Now, dues: &mut Vec<Duration>) {
        let mut states: Vec<PlaceState> = Vec::new();
        for at in self.order.clone() {
            let lane = &self.lanes[self.sites[at].lane];
            let is_read = lane
                .asked()
                .any(|asked| asked.site == at && asked.why.is_walk());
            let is_silent = lane.is_silent();
            let rests = self.rests(at, now);
            let site = &mut self.sites[at];
            let doing = if is_silent {
                Doing::Silent
            } else {
                site.doing(rests, is_read, now)
            };
            dues.extend(site.recount(doing, now));
            let (items, closed) = site
                .count
                .map_or((0, 0), |count| (count.items, count.closed));
            add_state(
                &mut states,
                PlaceState {
                    shown: site.place.shown.clone(),
                    items,
                    doing,
                    checked: site.checked,
                    closed,
                },
            );
        }
        for shown in &self.silent {
            add_state(
                &mut states,
                PlaceState {
                    shown: shown.clone(),
                    items: 0,
                    doing: Doing::Silent,
                    checked: None,
                    closed: 0,
                },
            );
        }
        {
            let mut state = lock(&self.shared.state);
            // Who ends it otherwise has emptied it, or will when this lock is free.
            let is_over = self
                .shared
                .ending()
                .is_some_and(|end| end.how != Ending::Save);
            if is_over || state.0 == states && state.1 == self.others {
                return;
            }
            *state = (states, self.others.clone());
        }
        (self.changed)();
    }

    // The end.

    fn finish(mut self, heard: &Receiver<Word>) {
        let end = self.shared.ending();
        if let Some(End {
            how: Ending::Save,
            within,
        }) = end
        {
            self.take_in(heard, within);
            self.shared.cancel.cancel();
            for at in self.order.clone() {
                let site = &self.sites[at];
                // Something may have been told that was not read: then nothing else is new, but that it is
                // missing.
                if site.save_at.is_some() || site.saved != site.standing() {
                    self.write(at);
                }
            }
        }
        let is_to_go = |end: End| end.how == Ending::Forget;
        let is_forgotten = self.shared.ending().is_some_and(is_to_go)
            && self
                .shared
                .shelf
                .as_ref()
                .is_none_or(|shelf| forget(shelf).is_ok());
        self.shared.set_over(if is_forgotten {
            Over::Forgotten
        } else {
            Over::Through
        });
    }

    /// Takes in what was told last, if the disks let it: that is a moment, and saves a walk at the next
    /// start.
    fn take_in(&mut self, heard: &Receiver<Word>, within: Duration) {
        self.is_ending = true;
        let until = Instant::now() + LAST.min(within / 4);
        loop {
            self.hear_all(heard);
            let now = self.now();
            for at in &self.order {
                let site = &mut self.sites[*at];
                if site.looks.is_empty() && site.gathered.due.is_some() {
                    site.flush();
                }
            }
            self.feed(now);
            let left = until.saturating_duration_since(Instant::now());
            let is_kept = self
                .shared
                .ending()
                .is_some_and(|end| end.how == Ending::Save);
            if left.is_zero() || !is_kept || !self.is_taking_in() {
                return;
            }
            if let Ok(word) = heard.recv_timeout(left) {
                self.hear(word, now);
            }
        }
    }

    /// Whether something that was told is still being read, or is to be.
    fn is_taking_in(&self) -> bool {
        let mut lanes = self.lanes.iter().flat_map(Lane::asked);
        let mut sites = self.order.iter().map(|at| &self.sites[*at]);
        lanes.any(|asked| !asked.why.is_walk() && !matches!(asked.why, Why::Watch { .. }))
            || sites.any(|site| {
                let is_asked = |look: &Look| matches!(look, Look::At(_));
                let has_room = !matches!(site.ear, Ear::Ended);
                has_room
                    && (site.looks.iter().any(is_asked)
                        || !site.steps.is_empty()
                        || !site.gathered.is_empty())
            })
    }
}

/// Adds the state of a place to those of the places that are shown by the same name.
fn add_state(states: &mut Vec<PlaceState>, state: PlaceState) {
    let Some(one) = states.iter_mut().find(|one| one.shown == state.shown) else {
        states.push(state);
        return;
    };
    one.items += state.items;
    one.closed += state.closed;
    one.checked = one.checked.min(state.checked);
    let weight = |doing: Doing| match doing {
        Doing::Silent => 0,
        Doing::FirstWalk => 1,
        Doing::CatchingUp => 2,
        Doing::Resting => 3,
        Doing::Following => 4,
    };
    one.doing = std::cmp::min_by_key(one.doing, state.doing, |doing| weight(*doing));
}

#[cfg(test)]
mod tests {
    use std::sync::{Condvar, Mutex, mpsc};

    use rf_vfs::CancelToken;

    use super::*;
    use crate::ground::{Disk, SystemClock};

    /// A keeper that is not running, and what it is told.
    fn work() -> (Work, Receiver<Word>) {
        let (words, heard) = mpsc::channel();
        let shared = Shared {
            index: Arc::default(),
            shelf: None,
            state: Mutex::default(),
            ending: Mutex::new(None),
            over: Mutex::new(Over::Not),
            is_over: Condvar::new(),
            cancel: CancelToken::new(),
        };
        let setup = Setup {
            system_too: false,
            recent: Vec::new(),
            left_out: Vec::new(),
            places: |_, _| Places::default(),
            ground: Arc::new(Disk),
            sentry: Arc::new(Disk),
            clock: Arc::new(SystemClock::default()),
            shelf: None,
            wait: Duration::ZERO,
            by_hand: false,
            changed: Box::new(|| ()),
        };
        (Work::new(setup, Arc::new(shared), words), heard)
    }

    #[test]
    fn it_sleeps_while_it_waits_for_the_places() {
        let (mut work, _heard) = work();
        let now = work.now();
        work.guide.is_asked = true;
        // Somebody wants them again, which has to wait for the answer.
        work.guide.due = Some(now.run);
        assert_eq!(work.turn(now), LONGEST);
        // And once that is there, they are asked for.
        work.settle(Places::default(), now);
        work.turn(now);
        assert!(work.guide.is_asked && work.guide.due.is_none());
    }
}
