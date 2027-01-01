//! A false world for the keeper: disks that are a list in memory, somebody who tells of changes, and a clock
//! that only the test moves. Nothing here waits for a time: a test waits until something is so, and only
//! gives up after a minute.
#![allow(dead_code, reason = "each test program uses a part of it")]

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use rf_index::{
    Ask, Clock, Doing, Ground, Index, Item, ItemKind, Keeper, LeaveOut, Order, Place, PlaceState,
    Places, Rest, Sentry, Setup, SilentDrive,
};
use rf_platform::{DiskId, Tell, TreeEvent, TreeMark};
use rf_vfs::CancelToken;

use crate::common::{at, day, file, folder, root, shown};

/// How long a test waits before it gives up: only one that fails takes it.
pub const PATIENCE: Duration = Duration::from_mins(1);

/// What the clock says when a world begins.
pub const TODAY: u64 = 100;

/// Who tells of changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Watching {
    Nobody,
    /// What changes from now on, as Windows does.
    Live,
    /// And what has changed since a mark, as macOS does.
    History,
    /// The same, but what was before is not known any more.
    HistoryLost,
}

pub struct World {
    /// Which world it is, for [`places`], which is no closure.
    number: PathBuf,
    /// The time of the day and since the start. It is asked for while the rest is held.
    now: Mutex<(SystemTime, Duration)>,
    held: Mutex<Held>,
    moved: Condvar,
}

struct Held {
    items: BTreeMap<PathBuf, Item>,
    places: Places,
    /// How often was asked for them, and whether the answer waits.
    asked: usize,
    places_wait: bool,
    watching: Watching,
    listed: Vec<PathBuf>,
    looked: Vec<PathBuf>,
    /// What is not answered, though it was read.
    hung: HashSet<PathBuf>,
    /// Who waits for it now.
    waiting: HashSet<PathBuf>,
    /// What cannot be read, and what may not.
    denied: HashSet<PathBuf>,
    private: HashSet<PathBuf>,
    /// Another name for the same item, as Windows makes them.
    short: HashMap<PathBuf, PathBuf>,
    /// How many read at once, now and at most.
    reading: (usize, usize),
    tells: Vec<(usize, PathBuf, Tell)>,
    since: Vec<Option<TreeMark>>,
    /// How many listened before the last keeper was started.
    listened: usize,
    /// All that was told, each with its number.
    history: Vec<(u64, TreeEvent)>,
    rest: Rest,
}

static WORLDS: Mutex<Vec<(PathBuf, Arc<World>)>> = Mutex::new(Vec::new());

/// The world that the first of the recent folders is the number of.
fn places(_system_too: bool, recent: &[PathBuf]) -> Places {
    let world = {
        let worlds = WORLDS.lock().unwrap();
        let of_it = worlds.iter().find(|(number, _)| *number == recent[0]);
        Arc::clone(&of_it.expect("a world").1)
    };
    let mut held = world.held();
    held.asked += 1;
    while held.places_wait {
        held = world.moved.wait(held).unwrap();
    }
    held.places.clone()
}

/// A place for all below `names`, on a fast disk of its own.
pub fn place(names: &str) -> Place {
    Place {
        root: at(names),
        shown: format!("<{names}>"),
        volume: format!("volume of {names}"),
        disk: Some(DiskId::new(format!("disk of {names}"))),
        slow: false,
        first: Vec::new(),
        leave_out: LeaveOut::default(),
    }
}

pub fn mark(event: u64) -> TreeMark {
    TreeMark {
        event,
        journal: [7; 16],
    }
}

pub fn changed(names: &str) -> TreeEvent {
    TreeEvent::Changed(at(names))
}

impl World {
    /// A world with the items at `names`, as in [`crate::common::store`], all below one place, and somebody
    /// who tells of changes.
    pub fn new(names: &[&str]) -> Arc<World> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let number = PathBuf::from(format!("world {}", NEXT.fetch_add(1, Ordering::Relaxed)));
        let world = Arc::new(World {
            number: number.clone(),
            now: Mutex::new((day(TODAY), Duration::from_secs(1_000))),
            held: Mutex::new(Held {
                items: BTreeMap::new(),
                places: Places {
                    searched: vec![place("")],
                    ..Places::default()
                },
                asked: 0,
                places_wait: false,
                watching: Watching::Live,
                listed: Vec::new(),
                looked: Vec::new(),
                hung: HashSet::new(),
                waiting: HashSet::new(),
                denied: HashSet::new(),
                private: HashSet::new(),
                short: HashMap::new(),
                reading: (0, 0),
                tells: Vec::new(),
                since: Vec::new(),
                listened: 0,
                history: Vec::new(),
                rest: Rest::default(),
            }),
            moved: Condvar::new(),
        });
        world.held().items.insert(root(), folder("top"));
        for name in names {
            world.make(name);
        }
        WORLDS.lock().unwrap().push((number, Arc::clone(&world)));
        world
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap()
    }

    /// Puts an item there, with the folders above it. Nobody is told.
    pub fn make(&self, names: &str) {
        self.make_as(names, |item| item);
    }

    pub fn make_as(&self, names: &str, make: impl FnOnce(Item) -> Item) {
        let path = at(names);
        let name = path.file_name().unwrap().to_str().unwrap();
        let item = if names.ends_with('/') {
            folder(name)
        } else {
            file(name)
        };
        let mut held = self.held();
        for above in path.ancestors().skip(1).take_while(|it| *it != root()) {
            let name = above.file_name().unwrap().to_str().unwrap();
            let item = held.items.entry(above.to_path_buf());
            item.or_insert_with(|| folder(name));
        }
        held.items.insert(path, make(item));
    }

    /// Takes an item away, with all below it. Nobody is told.
    pub fn take(&self, names: &str) {
        let gone = at(names);
        self.held().items.retain(|path, _| !path.starts_with(&gone));
    }

    /// Gives an item another name, with all below it. Nobody is told.
    pub fn rename(&self, from: &str, to: &str) {
        let (from, to) = (at(from), at(to));
        let mut held = self.held();
        let items = std::mem::take(&mut held.items);
        for (path, mut item) in items {
            let Ok(way) = path.strip_prefix(&from) else {
                held.items.insert(path, item);
                continue;
            };
            let path = if way == Path::new("") {
                to.file_name().unwrap().clone_into(&mut item.name);
                to.clone()
            } else {
                to.join(way)
            };
            held.items.insert(path, item);
        }
    }

    /// All items below the top folder, by their names, and whether each is a folder.
    pub fn there(&self) -> Vec<(String, bool)> {
        let held = self.held();
        let items = held.items.iter().filter(|(path, _)| **path != root());
        let mut all: Vec<(String, bool)> = items
            .map(|(path, item)| (shown(path), item.kind == ItemKind::Folder))
            .collect();
        all.sort();
        all
    }

    /// Tells all who listen and are concerned, in one go.
    pub fn tell(&self, events: &[TreeEvent]) {
        let mut held = self.held();
        for event in events {
            let number = held.history.len() as u64 + 1;
            held.history.push((number, event.clone()));
        }
        let number = held.history.len() as u64;
        let mark = held.has_history().then(|| mark(number));
        for (_, root, tell) in &mut held.tells {
            let of_it = |event: &&TreeEvent| match event {
                TreeEvent::Changed(path) | TreeEvent::Below(path) => path.starts_with(&*root),
                TreeEvent::Renamed { from, .. } => from.starts_with(&*root),
                _ => true,
            };
            tell(events.iter().filter(of_it).cloned().collect(), mark);
        }
    }

    pub fn set_places(&self, places: Vec<Place>) {
        self.held().places.searched = places;
    }

    /// Changes the one place there is.
    pub fn with_place(&self, change: impl FnOnce(&mut Place)) {
        change(&mut self.held().places.searched[0]);
    }

    pub fn set_left_out(&self, names: &[&str]) {
        self.held().places.left_out = names.iter().map(|&name| name.to_owned()).collect();
    }

    /// The drives with these top folders do not say what they are.
    pub fn set_silent(&self, names: &[&str]) {
        let silent = names.iter().map(|name| SilentDrive {
            root: at(name),
            shown: place(name).shown,
        });
        self.held().places.silent = silent.collect();
    }

    /// Whether who asks for the places has to wait.
    pub fn hold_places(&self, wait: bool) {
        self.held().places_wait = wait;
        self.moved.notify_all();
    }

    pub fn watching(&self, watching: Watching) {
        self.held().watching = watching;
    }

    /// Waits until the last keeper listens: before that, it does not hear what is told. The one before it may
    /// listen still, for it has ended before its watch does.
    pub fn until_listened(&self) {
        until("somebody listens", || {
            let held = self.held();
            let mut numbers = held.tells.iter().map(|(number, ..)| *number);
            numbers.any(|number| number > held.listened)
        });
    }

    /// What is read at `names` is not answered from now on, or is again.
    pub fn hang(&self, names: &str) {
        self.held().hung.insert(at(names));
    }

    pub fn go_on(&self) {
        self.held().hung.clear();
        self.moved.notify_all();
    }

    /// Waits until somebody waits for the answer about `names`.
    pub fn until_hung(&self, names: &str) {
        let path = at(names);
        until("somebody reads it", || self.held().waiting.contains(&path));
    }

    pub fn deny(&self, names: &str) {
        self.held().denied.insert(at(names));
    }

    pub fn allow(&self, names: &str) {
        self.held().denied.remove(&at(names));
    }

    pub fn forbid(&self, names: &str) {
        self.held().private.insert(at(names));
    }

    /// Makes `short` another name for what is at `names`.
    pub fn shorten(&self, names: &str, short: &str) {
        self.held().short.insert(at(short), at(names));
    }

    /// The folders that were listed since the last time this was asked for, in their order.
    pub fn listed(&self) -> Vec<String> {
        let listed = std::mem::take(&mut self.held().listed);
        listed.iter().map(|path| shown(path)).collect()
    }

    /// The same of what was looked at by itself.
    pub fn looked(&self) -> Vec<String> {
        let looked = std::mem::take(&mut self.held().looked);
        looked.iter().map(|path| shown(path)).collect()
    }

    /// How many were ever read at once.
    pub fn read_at_once(&self) -> usize {
        self.held().reading.1
    }

    /// How often was asked what is to be searched.
    pub fn asked(&self) -> usize {
        self.held().asked
    }

    /// From where on was to be told, each time.
    pub fn since(&self) -> Vec<Option<TreeMark>> {
        self.held().since.clone()
    }

    /// Lets time go by, for `keeper` to see.
    pub fn pass(&self, keeper: &Keeper, time: Duration) {
        {
            let mut now = self.now.lock().unwrap();
            now.0 += time;
            now.1 += time;
        }
        // It is told something that is no news, as it does not know of this clock.
        let rest = self.held().rest;
        keeper.rest(rest);
    }

    /// A day on which the app does not run.
    pub fn pass_without(&self, time: Duration) {
        self.now.lock().unwrap().0 += time;
    }

    pub fn rest(&self, keeper: &Keeper, rest: Rest) {
        self.held().rest = rest;
        keeper.rest(rest);
    }

    pub fn start(self: &Arc<World>) -> Keeper {
        self.start_with(|_| ())
    }

    pub fn start_with(self: &Arc<World>, change: impl FnOnce(&mut Setup)) -> Keeper {
        {
            let mut held = self.held();
            held.rest = Rest::default();
            held.listened = held.since.len();
        }
        let this = || Arc::clone(self);
        let mut setup = Setup {
            system_too: false,
            recent: vec![self.number.clone()],
            left_out: Vec::new(),
            places,
            ground: this(),
            sentry: Arc::new(Ears(this())),
            clock: this(),
            shelf: None,
            wait: Duration::ZERO,
            by_hand: false,
            changed: Box::new(|| ()),
        };
        change(&mut setup);
        Keeper::start(setup)
    }

    fn read<T>(
        &self,
        path: &Path,
        answer: impl FnOnce(&mut Held) -> io::Result<T>,
    ) -> io::Result<T> {
        let mut held = self.held();
        held.reading.0 += 1;
        held.reading.1 = held.reading.1.max(held.reading.0);
        let answer = answer(&mut held);
        while held.hung.contains(path) {
            held.waiting.insert(path.to_path_buf());
            held = self.moved.wait(held).unwrap();
        }
        held.waiting.remove(path);
        held.reading.0 -= 1;
        answer
    }
}

impl Held {
    fn has_history(&self) -> bool {
        matches!(self.watching, Watching::History | Watching::HistoryLost)
    }

    fn real<'a>(&'a self, path: &'a Path) -> &'a Path {
        self.short.get(path).map_or(path, PathBuf::as_path)
    }
}

impl Ground for World {
    fn list(&self, path: &Path, _cancel: &CancelToken) -> io::Result<Vec<Item>> {
        self.read(path, |held| {
            held.listed.push(path.to_path_buf());
            if held.denied.contains(path) {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            match held.items.get(path).map(|item| item.kind) {
                Some(ItemKind::Folder) => {}
                Some(_) => return Err(io::ErrorKind::NotADirectory.into()),
                None => return Err(io::ErrorKind::NotFound.into()),
            }
            let items = held.items.iter();
            Ok(items
                .filter(|(other, _)| other.parent() == Some(path) && *other != path)
                .map(|(_, item)| item.clone())
                .collect())
        })
    }

    fn look(&self, path: &Path) -> io::Result<Option<Item>> {
        self.read(path, |held| {
            held.looked.push(path.to_path_buf());
            let item = held.items.get(held.real(path)).cloned();
            // As a disk does: it is there by the name that it was asked for.
            Ok(item.map(|item| Item {
                name: path.file_name().unwrap().to_owned(),
                ..item
            }))
        })
    }

    fn may_read(&self, folder: &Path) -> bool {
        !self.held().private.contains(folder)
    }
}

impl Clock for World {
    fn now(&self) -> SystemTime {
        self.now.lock().unwrap().0
    }

    fn since_start(&self) -> Duration {
        self.now.lock().unwrap().1
    }
}

struct Ears(Arc<World>);

/// Ends a watch when it is dropped.
struct Ear {
    world: Arc<World>,
    number: usize,
}

impl Drop for Ear {
    fn drop(&mut self) {
        let mut held = self.world.held();
        held.tells.retain(|(number, ..)| *number != self.number);
    }
}

impl Sentry for Ears {
    fn watch(
        &self,
        place: &Place,
        since: Option<TreeMark>,
        mut tell: Tell,
    ) -> io::Result<Box<dyn Send>> {
        let mut held = self.0.held();
        if held.watching == Watching::Nobody {
            return Err(io::ErrorKind::Unsupported.into());
        }
        held.since.push(since);
        let now = held.history.len() as u64;
        let number = held.since.len();
        match (held.watching, since) {
            (Watching::Live | Watching::Nobody, _) => tell(Vec::new(), None),
            (Watching::History, Some(since)) => {
                tell(Vec::new(), Some(since));
                let after = held.history.iter().filter(|(at, _)| *at > since.event);
                let mut events: Vec<TreeEvent> = after.map(|(_, event)| event.clone()).collect();
                events.push(TreeEvent::CaughtUp);
                tell(events, Some(mark(now)));
            }
            (Watching::HistoryLost, Some(_)) => tell(vec![TreeEvent::Lost], Some(mark(now))),
            (_, None) => tell(Vec::new(), Some(mark(now))),
        }
        held.tells.push((number, place.root.clone(), tell));
        Ok(Box::new(Ear {
            world: Arc::clone(&self.0),
            number,
        }))
    }
}

/// Waits until `is` so.
#[track_caller]
pub fn until(what: &str, mut is: impl FnMut() -> bool) {
    let began = Instant::now();
    while !is() {
        assert!(began.elapsed() < PATIENCE, "it never came to this: {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// All that is known, by the paths, hidden or not.
pub fn known(index: &Index) -> Vec<String> {
    let mut names: Vec<String> = paths(index).iter().map(|path| shown(path)).collect();
    names.sort();
    names
}

pub fn paths(index: &Index) -> Vec<PathBuf> {
    let all = Ask {
        hidden: true,
        ..Ask::default()
    };
    let found = index
        .search(&all, Order::Path, usize::MAX, &CancelToken::new())
        .expect("it was not cancelled");
    let mut paths: Vec<PathBuf> = found.hits.into_iter().map(|hit| hit.path).collect();
    paths.sort();
    paths
}

/// Whether the item at `names` is found.
pub fn knows(keeper: &Keeper, names: &str) -> bool {
    known(&keeper.index()).iter().any(|name| name == names)
}

/// Waits until the item at `names` is found, or is not any more.
#[track_caller]
pub fn until_known(keeper: &Keeper, names: &str) {
    until(names, || knows(keeper, names));
}

#[track_caller]
pub fn until_gone(keeper: &Keeper, names: &str) {
    until(names, || !knows(keeper, names));
}

pub fn states(keeper: &Keeper) -> Vec<PlaceState> {
    keeper.state().0
}

/// Waits until all places do that.
#[track_caller]
pub fn until_all(keeper: &Keeper, doing: Doing) {
    until(&format!("all are {doing:?}"), || {
        let states = states(keeper);
        !states.is_empty() && states.iter().all(|state| state.doing == doing)
    });
}
