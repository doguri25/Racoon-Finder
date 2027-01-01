//! A place as the keeper has it in mind ([`Site`]): its store, what is to be read of it, and when.
//!
//! What is to be read waits in three queues. Single items and folders that were told of go first
//! ([`Site::looks`], [`Site::steps`]), for they are few. Walks can wait for a better time: one below a folder
//! ([`Site::later`]), and the one through all of it ([`Site::walk`]).

use std::collections::{HashSet, VecDeque};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use rf_platform::TreeMark;

use super::follow::{Gathered, Rounds};
use super::walk::{Cause, Moved, Next, Part, Walk, id_now, renumbered};
use super::{Doing, Rest};
use crate::ground::is_absent;
use crate::index::{Index, StoreId};
use crate::left_out::{FOLDING, Outs, below, folders_of, rules_of};
use crate::places::Place;
use crate::snapshot::Header;
use crate::store::{Item, ItemId, NONE, Store};

const MINUTE: Duration = Duration::from_mins(1);
const DAY: Duration = Duration::from_hours(24);

/// How long after a walk for lost changes the next one begins.
const AFTER_LOSS: Duration = Duration::from_mins(10);

/// How old the last walk has to be for another one when somebody wants to search.
const OPENED: Duration = Duration::from_mins(10);

/// After how long without a walk saving power is no reason any more to put it off.
const AT_LAST: Duration = Duration::from_hours(3 * 24);

/// How new a change is for its folder to be looked at when a slow disk begins.
const RECENT: Duration = Duration::from_hours(30 * 24);

/// How long what has changed is not written.
const UNSAVED: Duration = Duration::from_hours(6);

/// The time of the day, and the time since the start, which nobody sets.
#[derive(Clone, Copy, Debug)]
pub(super) struct Now {
    pub(super) wall: SystemTime,
    pub(super) run: Duration,
}

impl Now {
    /// How long it is until `time` is `age` ago. Nothing if it is to come: the clock was wrong once.
    fn until(self, time: SystemTime, age: Duration) -> Duration {
        let past = self.wall.duration_since(time);
        past.map_or(Duration::ZERO, |past| age.saturating_sub(past))
    }

    fn is_ago(self, time: SystemTime, age: Duration) -> bool {
        self.until(time, age).is_zero()
    }
}

/// Who tells of changes in a place.
pub(super) enum Ear {
    /// It is to be asked for.
    Due,
    Asked,
    Live {
        _watch: Box<dyn Send>,
    },
    /// Nobody can.
    Deaf,
    /// Nobody does any more. Its disk may be about to be taken out, and is let alone until it is known
    /// whether it is still there.
    Ended,
}

/// How far to read from a folder on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Depth {
    /// The folder, and what is new in it.
    Itself,
    /// It is new, and so is all that is in it.
    New,
    /// It is known, and all that is in it is to be read anew.
    All,
}

/// A folder that is to be read.
#[derive(Clone, Copy, Debug)]
pub(super) struct Step {
    pub(super) folder: ItemId,
    /// What was told that it belongs to.
    pub(super) round: Option<u64>,
    pub(super) depth: Depth,
}

/// What is to be done with a folder that is found at a spot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reach {
    /// It is read if it is new.
    Itself,
    /// It is read.
    Below,
    /// The same, but even a new one can wait: it was left out until now.
    Back,
}

/// An item that is to be looked at.
#[derive(Debug)]
pub(super) struct Spot {
    pub(super) folder: ItemId,
    pub(super) name: OsString,
    pub(super) round: Option<u64>,
    pub(super) reach: Reach,
}

#[derive(Debug)]
pub(super) enum Look {
    /// Whether the place is there at all.
    Root,
    At(Spot),
}

/// What a folder is read for.
#[derive(Clone, Copy, Debug)]
pub(super) enum Pass {
    Walk(Part),
    Step(Option<u64>, Depth),
}

/// What something is read for.
pub(super) enum Why {
    /// The watch goes on from a mark if `goes_on`.
    Watch {
        goes_on: bool,
    },
    List(ItemId, Pass),
    Look(Spot),
    /// Whether the place is there. With `ends` the walk is through if it is.
    Root {
        ends: bool,
    },
}

impl Why {
    /// Whether it belongs to a walk, and not to a change that was told.
    pub(super) fn is_walk(&self) -> bool {
        match self {
            Why::List(_, Pass::Walk(_)) | Why::Root { ends: true } => true,
            Why::List(_, Pass::Step(round, depth)) => round.is_none() || *depth == Depth::All,
            _ => false,
        }
    }

    /// The store was packed.
    pub(super) fn renumber(&mut self, numbers: &[u32], moved: &Moved) {
        if let Why::List(folder, _) | Why::Look(Spot { folder, .. }) = self {
            // An id that no item has: the answer finds no folder.
            *folder = renumbered(numbers, moved, *folder).unwrap_or(ItemId(NONE));
        }
    }
}

/// What is to be read next.
pub(super) enum Feed {
    Job(Why, PathBuf),
    /// It depends on an answer that is not there yet.
    Wait,
    Nothing,
}

/// What an answer means for the whole place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    Nothing,
    /// The walk is through.
    Through,
    /// The place is not there any more.
    Gone,
}

/// Whether a walk was asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Want {
    Nothing,
    Walk,
    ByHand,
}

/// What another list of the folders that are left out means for a place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Less {
    /// Nothing went.
    Nothing,
    Some,
    /// All of it is left out, or is not any more.
    Anew,
}

/// When all was walked last, and up to which mark the store has everything since. Neither is known if
/// something is missing that nobody will tell again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Standing {
    checked: Option<SystemTime>,
    mark: Option<TreeMark>,
}

/// How the items were counted last.
#[derive(Clone, Copy, Debug)]
pub(super) struct Count {
    /// What the store was like.
    stamp: (u32, u32, usize),
    at: Duration,
    doing: Doing,
    pub(super) items: usize,
    pub(super) closed: usize,
}

pub(super) struct Site {
    pub(super) index: Arc<Index>,
    pub(super) store: StoreId,
    /// It goes up with each new store: an answer that was asked for another one is none.
    pub(super) epoch: u64,
    pub(super) place: Place,
    pub(super) rules: u64,
    pub(super) outs: Outs,
    /// The folders that the user has left out, as a number.
    left_out: u64,
    /// Which of the readers reads it.
    pub(super) lane: usize,
    pub(super) is_there: bool,
    /// How often it was not there though it was to be.
    pub(super) misses: u32,

    pub(super) ear: Ear,
    /// The number of the watch that is listened to.
    pub(super) ear_number: u64,
    pub(super) gathered: Gathered,
    pub(super) rounds: Rounds,

    pub(super) looks: VecDeque<Look>,
    pub(super) steps: VecDeque<Step>,
    pub(super) later: VecDeque<Step>,
    pub(super) walk: Option<Walk>,
    /// The items that have another id by now.
    pub(super) moved: Moved,
    /// When something was read last.
    pub(super) read_at: Option<Duration>,

    pub(super) want: Want,
    /// When all was walked last. Until then the store does not have everything.
    pub(super) checked: Option<SystemTime>,
    /// Changes were lost since.
    pub(super) is_lost: bool,
    /// When the last walk for that ended.
    lost_at: Option<Duration>,

    /// The folders that could not be read.
    pub(super) closed: HashSet<ItemId>,
    pub(super) count: Option<Count>,
    /// When the store is to be written.
    pub(super) save_at: Option<Duration>,
    /// What its snapshot says of it.
    pub(super) saved: Standing,
    /// When it is to be seen whether the store is to be packed.
    pub(super) pack_at: Option<Duration>,
}

impl Site {
    /// The place whose store is `store`, as its snapshot says.
    /// `left_out` are the folders that the user does not want to be searched.
    pub(super) fn new(
        index: &Arc<Index>,
        store: StoreId,
        place: Place,
        left_out: &[PathBuf],
        known: Option<&Header>,
    ) -> Site {
        let outs = Outs::new(&place.root, &place.leave_out, left_out);
        let left_out = folders_of(&place.root, left_out);
        let checked = known.and_then(|header| header.checked);
        // A folder that is not left out any more may be missing, and no history tells of that. What is there
        // is as good as before.
        let lacks = checked.is_some() && known.is_some_and(|header| header.left_out != left_out);
        // Before all is known there is no mark.
        let said = checked.and(known).and_then(|header| header.mark);
        let said = said.map(|(event, journal)| TreeMark { event, journal });
        let mark = said.filter(|_| !lacks);
        let closed = known.map_or(&[][..], |header| &header.closed);
        let closed = index.read(store, |store| {
            let closed = closed.iter().filter_map(|folder| store.find(folder));
            closed.collect()
        });
        Site {
            index: Arc::clone(index),
            store,
            epoch: 0,
            rules: rules_of(&place.leave_out),
            // Nobody has to listen where nothing is searched.
            ear: if outs.is_all() { Ear::Deaf } else { Ear::Due },
            place,
            outs,
            left_out,
            lane: 0,
            is_there: true,
            misses: 0,
            ear_number: 0,
            gathered: Gathered::default(),
            rounds: Rounds::from(mark),
            looks: VecDeque::new(),
            steps: VecDeque::new(),
            later: VecDeque::new(),
            walk: None,
            moved: Moved::new(),
            read_at: None,
            want: Want::Nothing,
            checked,
            is_lost: lacks,
            lost_at: None,
            closed: closed.unwrap_or_default(),
            count: None,
            save_at: None,
            saved: Standing {
                checked,
                mark: said,
            },
            pack_at: None,
        }
    }

    /// What a snapshot that is written now says.
    pub(super) fn standing(&self) -> Standing {
        let mark = self.rounds.mark;
        let is_behind = self.is_lost || self.rounds.is_open() || !self.gathered.is_empty();
        // What is missing is told again from the mark on. Without one, only a walk finds it.
        let is_whole = !self.rounds.owes() && (mark.is_some() || !is_behind);
        let checked = self.checked.filter(|_| is_whole);
        Standing {
            checked,
            mark: checked.and(mark),
        }
    }

    pub(super) fn header(&self) -> Header {
        let Standing { checked, mark } = self.standing();
        let closed = self.index.read(self.store, |store| {
            let closed = self.closed.iter().filter(|id| store.has(**id));
            let mut closed: Vec<PathBuf> = closed.map(|id| store.path_of(*id)).collect();
            closed.sort();
            closed
        });
        Header {
            root: self.place.root.clone(),
            volume: self.place.volume.clone(),
            rules: self.rules,
            left_out: self.left_out,
            checked,
            mark: mark.map(|mark| (mark.event, mark.journal)),
            closed: closed.unwrap_or_default(),
        }
    }

    // What is to be walked, and when.

    /// Whether walks wait for a better time.
    pub(super) fn rests(&self, rest: Rest, now: Now) -> bool {
        let is_by_hand = self.want == Want::ByHand
            || self.walk.as_ref().is_some_and(|it| it.cause == Cause::Hand);
        let is_old = self.checked.is_none_or(|time| now.is_ago(time, AT_LAST));
        rest.jobs || rest.power && !is_by_hand && !is_old
    }

    /// Whether it is known who tells of changes: only then is anything walked.
    pub(super) fn is_ready(&self) -> bool {
        matches!(self.ear, Ear::Live { .. } | Ear::Deaf)
    }

    /// How long it is until all is to be walked. `None` if it is not.
    pub(super) fn walk_in(&self, now: Now) -> Option<Duration> {
        if self.outs.is_all() {
            return None;
        }
        let Some(checked) = self.checked.filter(|_| self.want == Want::Nothing) else {
            return Some(Duration::ZERO);
        };
        let has_history = self.rounds.mark.is_some();
        let after = match self.ear {
            Ear::Deaf if !self.place.slow => None,
            _ if self.place.slow && !has_history => Some(DAY),
            // Who tells of changes may be wrong once in a while.
            _ => Some(7 * DAY),
        };
        let by_time = after.map(|after| now.until(checked, after));
        let after_loss = self.lost_at.map_or(Duration::ZERO, |at| at + AFTER_LOSS);
        let by_loss = self.is_lost.then(|| after_loss.saturating_sub(now.run));
        by_time.into_iter().chain(by_loss).min()
    }

    pub(super) fn begin_walk(&mut self) {
        let cause = match self.want {
            Want::ByHand => Cause::Hand,
            _ if self.is_lost => Cause::Loss,
            _ => Cause::Time,
        };
        // Who wants one from now on wants another one.
        self.want = Want::Nothing;
        let root = self.index.read(self.store, Store::root_id);
        self.walk = root.map(|root| Walk::new(root, &self.place.first, cause));
    }

    pub(super) fn end_walk(&mut self, now: Now) {
        let Some(walk) = self.walk.take() else {
            return;
        };
        self.checked = Some(now.wall);
        self.misses = 0;
        if walk.cause == Cause::Loss {
            self.lost_at = Some(now.run);
        }
        if walk.is_sound {
            self.is_lost = false;
            self.rounds.is_sound = true;
            self.rounds.settle();
        }
    }

    /// It is known now who tells of changes, and whether what was not seen is told too.
    pub(super) fn set_ear(&mut self, watch: io::Result<Box<dyn Send>>, goes_on: bool, now: Now) {
        let goes_on = goes_on && watch.is_ok();
        self.ear = match watch {
            Ok(watch) => Ear::Live { _watch: watch },
            Err(_) => Ear::Deaf,
        };
        if goes_on {
            self.try_closed();
            return;
        }
        // Nobody has told what was before. So no mark holds until all is walked again.
        self.rounds.is_sound = false;
        if let Some(walk) = &mut self.walk {
            walk.is_sound = false;
        }
        if self.want != Want::Nothing || self.is_lost || self.checked.is_none() {
            return;
        }
        if self.place.slow {
            // First: it takes note of what is still to be read below them.
            self.try_closed();
            self.check_near(now);
        } else {
            self.want = Want::Walk;
        }
    }

    /// Looks where something may well have changed: in the folders that are near to the user, and in those
    /// that had changes lately.
    fn check_near(&mut self, now: Now) {
        let since = now.wall.checked_sub(RECENT).unwrap_or(now.wall);
        let (first, outs) = (&self.place.first, &self.outs);
        let folders = self.index.read(self.store, |store| {
            let mut folders: Vec<ItemId> = first.iter().map(|path| store.nearest(path)).collect();
            folders.extend(store.folders_changed_since(since));
            let mut seen = HashSet::new();
            folders.retain(|id| {
                let is_entered = *id == store.root_id()
                    || store.item(*id).is_some_and(|item| outs.enters_item(&item));
                is_entered && seen.insert(*id)
            });
            folders
        });
        let folders = folders.into_iter().flatten();
        self.later.extend(folders.map(|folder| Step {
            folder,
            round: None,
            depth: Depth::Itself,
        }));
    }

    /// Reads the folders again that could not be read, where no walk comes by: the user may have allowed it
    /// while nothing ran, and nobody tells of that.
    fn try_closed(&mut self) {
        // They belong to no round. One that waits is known to be closed, and is tried the next time; so an
        // end before that is no reason to walk all.
        let closed = self.closed.iter().map(|folder| Step {
            folder: *folder,
            round: None,
            depth: Depth::All,
        });
        self.later.extend(closed);
    }

    /// The user is about to search.
    pub(super) fn open(&mut self, now: Now) {
        let is_old = self.checked.is_none_or(|time| now.is_ago(time, OPENED));
        if matches!(self.ear, Ear::Deaf) && self.walk.is_none() && is_old && !self.outs.is_all() {
            self.ear = Ear::Due;
            if self.want == Want::Nothing {
                self.want = Want::Walk;
            }
        }
    }

    /// The user wants all of it to be read, whatever was before.
    pub(super) fn renew(&mut self) {
        self.want = Want::ByHand;
        self.lost_at = None;
    }

    /// What it is busy with. `is_read` tells whether something of a walk is being read.
    pub(super) fn doing(&self, rests: bool, is_read: bool, now: Now) -> Doing {
        let is_due = self.is_lost || self.walk_in(now).is_some_and(|time| time.is_zero());
        let is_busy =
            is_read || is_due || !self.is_ready() || self.walk.is_some() || !self.later.is_empty();
        if self.outs.is_all() || !is_busy {
            Doing::Following
        } else if rests {
            Doing::Resting
        } else if self.checked.is_none() {
            Doing::FirstWalk
        } else {
            Doing::CatchingUp
        }
    }

    // What is read next.

    pub(super) fn next_look(&mut self) -> Option<(Why, PathBuf)> {
        while let Some(look) = self.looks.pop_front() {
            let Look::At(mut spot) = look else {
                return Some((Why::Root { ends: false }, self.place.root.clone()));
            };
            spot.folder = id_now(&self.moved, spot.folder);
            if let Some(folder) = self.path_of(spot.folder) {
                let path = folder.join(&spot.name);
                return Some((Why::Look(spot), path));
            }
            self.rounds.done(spot.round);
        }
        None
    }

    // Both go on in a loop over the folders that are gone: there may be as many as were ever asked for.

    pub(super) fn next_step(&mut self) -> Option<(Why, PathBuf)> {
        while let Some(step) = self.steps.pop_front() {
            if let Some(job) = self.job_of(step) {
                return Some(job);
            }
        }
        None
    }

    pub(super) fn next_later(&mut self) -> Option<(Why, PathBuf)> {
        while let Some(step) = self.later.pop_front() {
            if let Some(job) = self.job_of(step) {
                return Some(job);
            }
        }
        None
    }

    fn job_of(&mut self, step: Step) -> Option<(Why, PathBuf)> {
        let folder = id_now(&self.moved, step.folder);
        let Some(path) = self.path_of(folder) else {
            self.rounds.done(step.round);
            return None;
        };
        let pass = Pass::Step(step.round, step.depth);
        Some((Why::List(folder, pass), path))
    }

    /// The next folder of the walk that is near to the user.
    pub(super) fn next_near(&mut self) -> Feed {
        let (Some(walk), moved, outs) = (&mut self.walk, &self.moved, &self.outs) else {
            return Feed::Nothing;
        };
        let next = self.index.read(self.store, |store| {
            let enters = |id: ItemId| {
                id == store.root_id() || store.item(id).is_some_and(|item| outs.enters_item(&item))
            };
            walk.next_near(store, moved, enters)
        });
        self.feed_of(next.as_ref())
    }

    /// The next of its other folders, or at the end whether the place is still there.
    pub(super) fn next_of_rest(&mut self) -> Feed {
        let (Some(walk), moved) = (&mut self.walk, &self.moved) else {
            return Feed::Nothing;
        };
        if walk.is_closing {
            return Feed::Wait;
        }
        let next = self
            .index
            .read(self.store, |store| walk.next_of_rest(store, moved));
        if next == Some(Next::Nothing) && walk.is_through() {
            walk.is_closing = true;
            return Feed::Job(Why::Root { ends: true }, self.place.root.clone());
        }
        self.feed_of(next.as_ref())
    }

    fn feed_of(&self, next: Option<&Next>) -> Feed {
        match next {
            Some(Next::Read(folder, part)) => match self.path_of(*folder) {
                Some(path) => Feed::Job(Why::List(*folder, Pass::Walk(*part)), path),
                None => Feed::Nothing,
            },
            Some(Next::Wait) => Feed::Wait,
            Some(Next::Nothing) | None => Feed::Nothing,
        }
    }

    // What was read.

    /// Takes in what is in a folder, which was read at `path`.
    pub(super) fn take_list(
        &mut self,
        folder: ItemId,
        pass: Pass,
        path: &Path,
        listed: io::Result<Vec<Item>>,
        now: Now,
    ) -> Outcome {
        let folder = id_now(&self.moved, folder);
        match self.path_of(folder) {
            None => {
                self.give_up(pass);
                return Outcome::Nothing;
            }
            Some(path_now) if path_now != path => {
                self.ask_again(folder, pass);
                return Outcome::Nothing;
            }
            Some(_) => {}
        }
        let is_root = path == self.place.root;
        match listed {
            Ok(items) => self.set_folder(folder, pass, path, items),
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                self.closed.insert(folder);
                self.go_on(folder, pass, Vec::new());
            }
            Err(_) if is_root => return Outcome::Gone,
            Err(error) if is_absent(&error) => self.ask_whether_gone(folder, pass),
            Err(_) => {
                self.closed.insert(folder);
                self.go_on(folder, pass, Vec::new());
            }
        }
        self.has_read(now);
        Outcome::Nothing
    }

    /// Something was read, and may have changed the store.
    pub(super) fn has_read(&mut self, now: Now) {
        self.read_at = Some(now.run);
        self.save_at.get_or_insert(now.run + UNSAVED);
        self.pack_at.get_or_insert(now.run + 10 * MINUTE);
    }

    fn set_folder(&mut self, folder: ItemId, pass: Pass, path: &Path, mut items: Vec<Item>) {
        self.outs.sift(&self.way_of(path), &mut items);
        let away = self.index.read(self.store, |store| {
            let folders = store.folders_in(folder).into_iter();
            let away = folders.filter(|(_, is_away)| *is_away).map(|(id, _)| id);
            away.collect::<HashSet<ItemId>>()
        });
        let new = self.index.set_folder(self.store, folder, items);
        let (Some(mut fresh), Some(new)) = (away, new) else {
            return;
        };
        let was_closed = self.closed.remove(&folder);
        let pass = match pass {
            // From now on it is not known by itself any more that something is missing below it.
            Pass::Step(None, Depth::All) if was_closed => {
                let round = Some(self.rounds.begin(None, true));
                self.rounds.add(round, 1);
                Pass::Step(round, Depth::All)
            }
            pass => pass,
        };
        // One that was with a cloud alone until now is as good as new.
        fresh.extend(new);
        let is_all = !matches!(pass, Pass::Step(_, Depth::Itself));
        let outs = &self.outs;
        let folders = self.index.read(self.store, |store| {
            let folders = store.folders_in(folder).into_iter().map(|(id, _)| id);
            folders
                .filter(|id| is_all || fresh.contains(id))
                .filter(|id| store.item(*id).is_some_and(|item| outs.enters_item(&item)))
                .collect()
        });
        self.go_on(folder, pass, folders.unwrap_or_default());
    }

    /// The folder was read, and `folders` are those in it to be read after it.
    fn go_on(&mut self, folder: ItemId, pass: Pass, mut folders: Vec<ItemId>) {
        let (round, depth) = match pass {
            Pass::Walk(part) => {
                if let Some(walk) = &mut self.walk {
                    walk.answered(folder, part, folders);
                }
                return;
            }
            Pass::Step(round, depth) => (round, depth),
        };
        if depth == Depth::Itself && !self.goes_below(folder) {
            folders.clear();
        }
        if depth != Depth::Itself
            && let Some(walk) = &mut self.walk
        {
            walk.leave(folder);
        }
        self.rounds.add(round, folders.len());
        self.rounds.done(round);
        let (queue, depth) = match depth {
            Depth::All => (&mut self.later, Depth::All),
            Depth::Itself | Depth::New => (&mut self.steps, Depth::New),
        };
        queue.extend(folders.into_iter().map(|folder| Step {
            folder,
            round,
            depth,
        }));
    }

    /// Whether what is new in `folder` is to be read right away. If the first walk has not come there yet, it
    /// will read that.
    pub(super) fn goes_below(&self, folder: ItemId) -> bool {
        let walk = self.walk.as_ref();
        self.checked.is_some() || walk.is_some_and(|walk| walk.has_read(folder))
    }

    /// The folder is not there any more. Its disk may have gone, and then nothing is to be taken from the
    /// store; so the top folder is looked at first.
    fn ask_whether_gone(&mut self, folder: ItemId, pass: Pass) {
        let round = match pass {
            Pass::Walk(_) => None,
            Pass::Step(round, _) => round,
        };
        // One of those above it may be what has gone.
        let spots = self.index.read(self.store, |store| {
            let mut spots = Vec::new();
            let mut at = folder;
            while let Some(item) = store.item(at) {
                at = store.folder_of(at);
                spots.push(Spot {
                    folder: at,
                    name: item.name,
                    round,
                    reach: Reach::Itself,
                });
            }
            spots
        });
        for spot in spots.unwrap_or_default() {
            self.rounds.add(round, 1);
            self.looks.push_front(Look::At(spot));
        }
        self.looks.push_front(Look::Root);
        self.go_on(folder, pass, Vec::new());
    }

    fn give_up(&mut self, pass: Pass) {
        match (pass, &mut self.walk) {
            (Pass::Walk(part), Some(walk)) => walk.come_back(part),
            (Pass::Walk(_), None) => {}
            (Pass::Step(round, _), _) => self.rounds.done(round),
        }
    }

    /// The folder has had another name since it was asked for.
    fn ask_again(&mut self, folder: ItemId, pass: Pass) {
        match (pass, &mut self.walk) {
            (Pass::Walk(part), Some(walk)) => walk.ask_again(folder, part),
            (Pass::Walk(_), None) => {}
            (Pass::Step(round, depth), _) => {
                let is_later = round.is_none() || depth == Depth::All;
                let queue = if is_later {
                    &mut self.later
                } else {
                    &mut self.steps
                };
                queue.push_front(Step {
                    folder,
                    round,
                    depth,
                });
            }
        }
    }

    // The store.

    /// Where the item is, unless it is gone.
    pub(super) fn path_of(&self, id: ItemId) -> Option<PathBuf> {
        let path = self
            .index
            .read(self.store, |store| store.has(id).then(|| store.path_of(id)));
        path.flatten()
    }

    /// The way from the top folder to `path`, which a store has told.
    pub(super) fn way_of(&self, path: &Path) -> PathBuf {
        below(path, &self.place.root, FOLDING).unwrap_or_default()
    }

    /// The user has another list of folders that are left out.
    pub(super) fn leave_out(&mut self, old: &[PathBuf], new: &[PathBuf], now: Now) -> Less {
        let left_out = folders_of(&self.place.root, new);
        if left_out != self.left_out {
            self.left_out = left_out;
            self.save_at.get_or_insert(now.run + UNSAVED);
        }
        let outs = Outs::new(&self.place.root, &self.place.leave_out, new);
        let before = std::mem::replace(&mut self.outs, outs);
        if self.outs.is_all() || before.is_all() {
            return if self.outs.is_all() == before.is_all() {
                Less::Nothing
            } else {
                Less::Anew
            };
        }
        let mut less = Less::Nothing;
        for folder in new.iter().filter(|folder| !old.contains(folder)) {
            if below(folder, &self.place.root, FOLDING).is_some() {
                less = Less::Some;
            }
        }
        if less == Less::Some {
            let outs = &self.outs;
            self.index.change(self.store, |store| {
                take_out(store, new, outs);
            });
        }
        for folder in old.iter().filter(|folder| !new.contains(folder)) {
            self.put_back(folder);
        }
        less
    }

    /// The store was packed.
    pub(super) fn renumber(&mut self, numbers: &[u32]) {
        let moved = std::mem::take(&mut self.moved);
        if let Some(walk) = &mut self.walk {
            walk.renumber(numbers, &moved);
        }
        let closed = std::mem::take(&mut self.closed).into_iter();
        self.closed = closed
            .filter_map(|id| renumbered(numbers, &moved, id))
            .collect();
        // One that is gone is found to be so when it is its turn.
        let now = |id: ItemId| renumbered(numbers, &moved, id).unwrap_or(ItemId(NONE));
        for step in self.steps.iter_mut().chain(&mut self.later) {
            step.folder = now(step.folder);
        }
        for look in &mut self.looks {
            if let Look::At(spot) = look {
                spot.folder = now(spot.folder);
            }
        }
    }

    /// Counts the items if there may be others: once a second at most, or if it does something else now.
    /// `None` if the count is as it was; then it tells when to count again.
    pub(super) fn recount(&mut self, doing: Doing, now: Now) -> Option<Duration> {
        let stamp = self.index.read(self.store, Store::stamp);
        let (written, removed) = stamp.unwrap_or_default();
        let stamp = (written, removed, self.closed.len());
        if let Some(count) = self.count {
            if count.stamp == stamp && count.doing == doing {
                return None;
            }
            let due = count.at + Duration::from_secs(1);
            if count.doing == doing && now.run < due {
                return Some(due);
            }
        }
        let closed = &self.closed;
        let counts = self.index.read(self.store, |store| {
            let closed = closed.iter().filter(|id| store.has(**id));
            (store.len(), closed.count())
        });
        let (items, closed) = counts.unwrap_or_default();
        self.count = Some(Count {
            stamp,
            at: now.run,
            doing,
            items,
            closed,
        });
        None
    }
}

/// Whether the place is there, by what was found at its top folder.
pub(super) fn outcome_of_root(found: &io::Result<Option<Item>>, ends: bool) -> Outcome {
    match found {
        Ok(None) => Outcome::Gone,
        Err(error) if error.kind() != io::ErrorKind::PermissionDenied => Outcome::Gone,
        _ if ends => Outcome::Through,
        _ => Outcome::Nothing,
    }
}

/// Takes the folders that the user has left out from a store.
pub(super) fn take_out(store: &mut Store, folders: &[PathBuf], outs: &Outs) -> bool {
    let root = store.root().to_path_buf();
    let mut is_less = false;
    for folder in folders {
        // A name that is only alike may be another folder's.
        let found = store.find(folder).filter(|id| {
            let way = below(&store.path_of(*id), &root, FOLDING);
            way.is_some_and(|way| outs.has(&way))
        });
        if let Some(id) = found {
            store.remove(id);
            is_less = true;
        }
    }
    is_less
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::places::LeaveOut;

    fn site() -> Site {
        let root = PathBuf::from(if cfg!(windows) { r"T:\top" } else { "/top" });
        let index = Arc::new(Index::new());
        let store = index.add(Store::new(root.clone()));
        let place = Place {
            root,
            shown: "top".to_owned(),
            volume: "disk".to_owned(),
            disk: None,
            slow: false,
            first: Vec::new(),
            leave_out: LeaveOut::default(),
        };
        Site::new(&index, store, place, &[], None)
    }

    #[test]
    fn a_great_many_folders_that_are_gone_do_no_harm() {
        let mut site = site();
        // As they are when the store was packed while they waited.
        let gone = Step {
            folder: ItemId(NONE),
            round: None,
            depth: Depth::All,
        };
        site.steps = std::iter::repeat_n(gone, 200_000).collect();
        site.later = site.steps.clone();
        assert!(site.next_step().is_none());
        assert!(site.next_later().is_none());
        assert!(site.steps.is_empty() && site.later.is_empty());
    }
}
