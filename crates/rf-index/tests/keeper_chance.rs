//! Changes by chance, in a false world and in a true folder: whatever comes in between, at the end the
//! index is as the disk.

mod common;
#[path = "common/world.rs"]
mod world;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use std::{fs, io};

use rf_index::{
    Disk, Doing, Ending, Ground as _, ItemKind, Keeper, LeaveOut, Place, Places, Rest, Sentry,
    Setup, SystemClock,
};
use rf_platform::{Tell, TreeEvent, TreeMark};
use rf_vfs::CancelToken;

use common::at;
use world::{Watching, World, known, place, until, until_all};

const SECOND: Duration = Duration::from_secs(1);
const DAY: Duration = Duration::from_hours(24);

/// Numbers that look like chance, and are the same each time.
struct Chance(u64);

impl Chance {
    fn below(&mut self, most: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 >> 33).unwrap() % most
    }

    fn one_in(&mut self, count: usize) -> bool {
        self.below(count) == 0
    }

    fn of<'a, T>(&mut self, all: &'a [T]) -> &'a T {
        &all[self.below(all.len())]
    }
}

/// Few names, so that one thing often takes the name of another. In one of them nothing is searched.
const NAMES: [&str; 5] = ["a", "b", "c", "d", "node_modules"];

fn some_way(chance: &mut Chance) -> String {
    let count = 1 + chance.below(4);
    let names: Vec<&str> = (0..count).map(|_| *chance.of(&NAMES)).collect();
    names.join("/")
}

/// Folders that are left out.
fn some_ways(chance: &mut Chance) -> Vec<String> {
    (0..chance.below(3)).map(|_| some_way(chance)).collect()
}

/// Changes something, and gives what the system tells of it: Windows if it `pairs` two names in a folder,
/// else macOS.
fn change(world: &World, chance: &mut Chance, pairs: bool) -> Vec<TreeEvent> {
    let way = some_way(chance);
    let there = world.there();
    let has = |way: &str| there.iter().any(|(one, _)| one == way);
    let above_of = |way: &str| {
        way.rsplit_once('/')
            .map_or("", |(above, _)| above)
            .to_owned()
    };
    let above = above_of(&way);
    let changed = |way: &str| TreeEvent::Changed(at(way));
    let can_be = (above.is_empty() || there.contains(&(above.clone(), true))) && !has(&way);
    match chance.below(8) {
        0..3 if can_be => {
            world.make(&way);
            vec![changed(&way)]
        }
        3 if can_be => {
            // It comes from elsewhere, with all that is in it.
            world.make(&format!("{way}/{}", some_way(chance)));
            let inner = format!("{way}/{}", some_way(chance));
            let is_of = |(one, is_folder): &(String, bool)| {
                *one == inner || !is_folder && inner.starts_with(&format!("{one}/"))
            };
            if !world.there().iter().any(is_of) {
                world.make(&inner);
            }
            vec![changed(&way), TreeEvent::Below(at(&way))]
        }
        4 if can_be => {
            let sub = format!("{way}/{}", chance.of(&NAMES));
            let file = format!("{sub}/{}", chance.of(&NAMES));
            world.make(&file);
            let below = [&way, &sub].map(|folder| TreeEvent::Below(at(folder)));
            let mut events = [&way, &sub, &file].map(|way| changed(way)).to_vec();
            events.extend(below.into_iter().filter(|_| pairs));
            events
        }
        5 if has(&way) => {
            world.take(&way);
            let below = format!("{way}/");
            let gone = there.iter().map(|(one, _)| one);
            let gone = gone.filter(|one| **one == way || one.starts_with(&below));
            // What is in a folder goes first.
            gone.rev().map(|way| changed(way)).collect()
        }
        _ if !there.is_empty() && can_be => {
            let (from, is_folder) = chance.of(&there).clone();
            if way.starts_with(&from) {
                return Vec::new();
            }
            world.rename(&from, &way);
            if pairs && above_of(&from) == above {
                let (from, to) = (at(&from), at(&way));
                return vec![TreeEvent::Renamed { from, to }];
            }
            let mut events = vec![changed(&from), changed(&way)];
            if is_folder {
                events.push(TreeEvent::Below(at(&way)));
                events.extend((!pairs).then(|| TreeEvent::Below(at(&from))));
            }
            events
        }
        _ => Vec::new(),
    }
}

fn start(world: &Arc<World>, shelf: &Path, left_out: &[String]) -> Keeper {
    world.start_with(|setup| {
        setup.shelf = Some(shelf.to_path_buf());
        setup.left_out = left_out.iter().map(|way| at(way)).collect();
    })
}

/// A life with about `count` changes. Panics if the index does not become what the world is.
fn live(seed: u64, count: usize, watching: Watching, is_slow: bool) {
    let mut chance = Chance(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let shelf = tempfile::tempdir().unwrap();
    let world = World::new(&["a/b/c", "b/a", "c/d/a/b", "d"]);
    world.watching(watching);
    world.set_places(vec![Place {
        slow: is_slow,
        first: vec![at("c")],
        leave_out: LeaveOut {
            names: vec!["node_modules".into()],
            ..LeaveOut::default()
        },
        ..place("")
    }]);
    let mut left_out: Vec<String> = Vec::new();
    let mut keeper = start(&world, shelf.path(), &left_out);
    for _ in 0..count {
        let mut events = Vec::new();
        for _ in 0..chance.below(5) {
            events.extend(change(&world, &mut chance, watching == Watching::Live));
        }
        match chance.below(30) {
            0 => world.tell(&[TreeEvent::Lost]),
            1 => world.hang(&some_way(&mut chance)),
            2..5 => world.go_on(),
            5 => world.rest(
                &keeper,
                Rest {
                    jobs: chance.one_in(2),
                    power: chance.one_in(2),
                },
            ),
            6 => keeper.again(),
            7 => {
                // Nobody hears what is told while nothing runs, but for who reads the history.
                world.tell(&std::mem::take(&mut events));
                let how = *chance.of(&[Ending::Save, Ending::Save, Ending::Leave]);
                assert!(keeper.end(how, DAY));
                if chance.one_in(2) {
                    events = change(&world, &mut chance, watching == Watching::Live);
                    world.tell(&std::mem::take(&mut events));
                }
                if chance.one_in(4) {
                    left_out = some_ways(&mut chance);
                }
                keeper = start(&world, shelf.path(), &left_out);
            }
            8 => world.pass(&keeper, 7 * DAY / 2),
            9..15 => world.pass(&keeper, SECOND),
            15..20 => std::thread::yield_now(),
            20 => std::thread::sleep(Duration::from_millis(3)),
            21 => {
                left_out = some_ways(&mut chance);
                keeper.leave_out(left_out.iter().map(|way| at(way)).collect());
            }
            // For a while nobody can tell of changes, if it is asked for anew then.
            22 => world.watching(Watching::Nobody),
            23 => world.watching(watching),
            24 => keeper.opened(),
            _ => {}
        }
        world.tell(&events);
    }
    world.go_on();
    world.watching(watching);
    world.rest(&keeper, Rest::default());
    let searched = || {
        let there = world.there().into_iter().map(|(way, _)| way);
        let is_out = |way: &str| {
            let mut left_out = left_out.iter();
            left_out.any(|out| way == out || way.starts_with(&format!("{out}/")))
        };
        let is_in = |way: &String| !way.contains("node_modules/") && !is_out(way);
        there.filter(is_in).collect::<Vec<String>>()
    };
    // Lost changes are looked for after ten minutes, and a slow disk is walked once a day. But no more time
    // goes by than that: after a week all is walked anyway, and nobody would see what was missing.
    if is_slow {
        world.pass(&keeper, DAY);
    }
    let what = format!("life {seed}, {watching:?}, slow: {is_slow}");
    let began = Instant::now();
    let mut passes = 0;
    loop {
        if passes < 60 {
            world.pass(&keeper, 600 * SECOND);
            keeper.opened();
            passes += 1;
        }
        let (states, known) = (world::states(&keeper), known(&keeper.index()));
        let follows = states.iter().all(|state| state.doing == Doing::Following);
        if follows && known == searched() {
            break;
        }
        let is_late = began.elapsed() > world::PATIENCE;
        assert!(
            !is_late,
            "{what}: {known:?} for {:?}, {states:?}",
            searched()
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    // And it stays so.
    world.pass(&keeper, DAY);
    until_all(&keeper, Doing::Following);
    assert_eq!(known(&keeper.index()), searched(), "{what}");
}

#[test]
fn whatever_happens_the_index_becomes_as_the_disk() {
    // To try more of them, and others.
    let number = |name: &str| std::env::var(name).ok()?.parse().ok();
    let (from, count) = (number("FROM").unwrap_or(0), number("LIVES").unwrap_or(60));
    for seed in from..from + count {
        for watching in [Watching::Live, Watching::History] {
            println!("life {seed}, {watching:?}");
            live(seed, 40, watching, seed % 2 == 0);
        }
    }
}

// A true folder.

/// Who tells of changes in a true folder: the system, or where it cannot, the test itself.
struct Ears(Arc<Mutex<Option<Tell>>>);

impl Sentry for Ears {
    fn watch(
        &self,
        place: &Place,
        since: Option<TreeMark>,
        mut tell: Tell,
    ) -> io::Result<Box<dyn Send>> {
        if !cfg!(target_os = "linux") {
            return Disk.watch(place, since, tell);
        }
        tell(Vec::new(), None);
        *self.0.lock().unwrap() = Some(tell);
        Ok(Box::new(()))
    }
}

/// The places, which come from a closure nowhere else either: the first of the recent folders is the one.
fn the_first(_system_too: bool, recent: &[PathBuf]) -> Places {
    Places {
        searched: vec![Place {
            root: recent[0].clone(),
            shown: "here".to_owned(),
            volume: "volume".to_owned(),
            disk: None,
            slow: false,
            first: Vec::new(),
            leave_out: LeaveOut::default(),
        }],
        ..Places::default()
    }
}

/// All that is below `folder`, with what kind it is.
fn on_disk(folder: &Path, found: &mut Vec<(PathBuf, ItemKind)>) {
    for item in Disk.list(folder, &CancelToken::new()).unwrap() {
        let path = folder.join(&item.name);
        found.push((path.clone(), item.kind));
        if item.kind == ItemKind::Folder {
            on_disk(&path, found);
        }
    }
}

/// So many items are left at the end, or more: below that nothing is deleted.
const ENOUGH: usize = 40;

/// Changes something in `root`, and tells which paths were concerned.
fn change_on_disk(root: &Path, chance: &mut Chance, number: usize) -> Vec<PathBuf> {
    let mut there = Vec::new();
    on_disk(root, &mut there);
    // Each system lists a folder in an order of its own, and chance takes them by their number.
    there.sort_by(|(one, _), (other, _)| one.cmp(other));
    let folders = there
        .iter()
        .filter(|(_, kind)| *kind == ItemKind::Folder)
        .map(|(path, _)| path.clone());
    let mut folders: Vec<PathBuf> = folders.collect();
    folders.push(root.to_path_buf());
    // Longer than a short name can be, and some of them taken again and again.
    let name = format!(
        "name {} of some",
        if chance.one_in(2) { number % 7 } else { number }
    );
    let to = chance.of(&folders).join(name);
    if there.iter().any(|(path, _)| *path == to) {
        return Vec::new();
    }
    match chance.below(10) {
        0..4 => {
            fs::write(&to, "text").unwrap();
            vec![to]
        }
        4..6 => {
            fs::create_dir(&to).unwrap();
            vec![to]
        }
        _ if there.is_empty() => Vec::new(),
        6..8 if there.len() > ENOUGH => {
            let (path, kind) = chance.of(&there).clone();
            // On Windows neither this nor a new name is always possible while a folder in it is read. Then
            // it stays as it is, or goes in part: what counts is what is there at the end.
            let _ = if kind == ItemKind::Folder {
                fs::remove_dir_all(&path)
            } else {
                fs::remove_file(&path)
            };
            vec![path]
        }
        _ => {
            let (from, _) = chance.of(&there).clone();
            if to.starts_with(&from) {
                return Vec::new();
            }
            let _ = fs::rename(&from, &to);
            vec![from, to]
        }
    }
}

#[test]
fn random_changes_on_a_disk_leave_no_difference() {
    let dir = tempfile::tempdir().unwrap();
    // As the system calls it, for the folder of temporary files may be a link, or have a short name.
    let root = fs::canonicalize(dir.path()).unwrap();
    let root = match root.to_str().and_then(|path| path.strip_prefix(r"\\?\")) {
        Some(plain) => PathBuf::from(plain),
        None => root,
    };
    fs::create_dir(root.join("old")).unwrap();
    fs::write(root.join("old").join("one"), "text").unwrap();
    let ears = Arc::new(Mutex::new(None));
    let keeper = Keeper::start(Setup {
        system_too: false,
        recent: vec![root.clone()],
        left_out: Vec::new(),
        places: the_first,
        ground: Arc::new(Disk),
        sentry: Arc::new(Ears(Arc::clone(&ears))),
        clock: Arc::new(SystemClock::default()),
        shelf: None,
        wait: Duration::ZERO,
        by_hand: false,
        changed: Box::new(|| ()),
    });
    let mut chance = Chance(7);
    let count = || {
        let mut there = Vec::new();
        on_disk(&root, &mut there);
        there.len()
    };
    // The last change may have been a folder with nearly all in it.
    for number in (0..).take_while(|number| *number < 2_000 || count() <= ENOUGH) {
        let concerned = change_on_disk(&root, &mut chance, number);
        if let Some(tell) = ears.lock().unwrap().as_mut() {
            tell(
                concerned.into_iter().map(TreeEvent::Changed).collect(),
                None,
            );
        }
    }
    let mut there = Vec::new();
    on_disk(&root, &mut there);
    let mut there: Vec<PathBuf> = there.into_iter().map(|(path, _)| path).collect();
    there.sort();
    until("the index is as the disk", || {
        world::paths(&keeper.index()) == there
    });
    assert!(keeper.end(Ending::Leave, DAY));
}
