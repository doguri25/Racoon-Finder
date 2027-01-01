//! The keeper of the names: what it reads and when, that no change is lost, and how it ends.

mod common;
#[path = "common/world.rs"]
mod world;

use std::fs;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rf_index::snapshot::{self, Header};
use rf_index::{Doing, Ending, Item, Keeper, Place, Rest};
use rf_platform::{DiskId, TreeEvent};

use common::{at, day, found_in, words};
use world::{
    TODAY, Watching, World, changed, known, knows, mark, place, states, until, until_all,
    until_gone, until_known,
};

const SECOND: Duration = Duration::from_secs(1);
const MINUTE: Duration = Duration::from_mins(1);
const HOUR: Duration = Duration::from_hours(1);
const DAY: Duration = Duration::from_hours(24);

/// How long an end may take: it is never this that ends it.
const AMPLE: Duration = Duration::from_mins(1);

const JOBS: Rest = Rest {
    jobs: true,
    power: false,
};
const POWER: Rest = Rest {
    jobs: false,
    power: true,
};

/// A keeper that has walked all there is in `world`.
fn settled(world: &Arc<World>) -> Keeper {
    let keeper = world.start();
    until_all(&keeper, Doing::Following);
    world.listed();
    world.looked();
    keeper
}

/// Lets a keeper walk `world` and write what it found to `shelf`.
fn saved(world: &Arc<World>, shelf: &Path) {
    let keeper = world.start_with(|setup| setup.shelf = Some(shelf.to_path_buf()));
    until_all(&keeper, Doing::Following);
    assert!(keeper.end(Ending::Save, AMPLE));
    world.listed();
    world.looked();
}

fn start_from(world: &Arc<World>, shelf: &Path) -> Keeper {
    world.start_with(|setup| setup.shelf = Some(shelf.to_path_buf()))
}

/// Tells of `events`, and lets the second go by in which more might come.
fn tell(world: &World, keeper: &Keeper, events: &[TreeEvent]) {
    world.tell(events);
    world.pass(keeper, SECOND);
}

/// Makes an item and waits until it is known: then all that was told before has been looked at, or is with
/// it, in no order.
fn until_heard(world: &World, keeper: &Keeper, names: &str) {
    world.make(names);
    tell(world, keeper, &[changed(names)]);
    until_known(keeper, names);
}

fn place_in(list: &[String], name: &str) -> usize {
    let found = list.iter().position(|one| one == name);
    found.unwrap_or_else(|| panic!("{name} is not in {list:?}"))
}

/// The header of the snapshot that `shelf` has of `place`.
fn header(shelf: &Path, place: &Place) -> Header {
    let bytes = fs::read(snapshot::file_for(shelf, &place.root)).unwrap();
    // Read from a copy: what does not fit is deleted.
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join("copy");
    fs::write(&copy, &bytes).unwrap();
    let (_, header) = snapshot::read(&copy, &place.volume, rules_in(&bytes)).unwrap();
    header
}

/// The number of the rules, which comes right behind the texts of the header.
fn rules_in(bytes: &[u8]) -> u64 {
    let mut from = 8 + 4;
    for _ in 0..2 {
        let length = u32::from_le_bytes(bytes[from..from + 4].try_into().unwrap());
        from += 4 + length as usize;
    }
    u64::from_le_bytes(bytes[from..from + 8].try_into().unwrap())
}

fn files_in(shelf: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(shelf) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries.map(|entry| entry.unwrap().path()).collect();
    files.sort();
    files
}

fn changed_on(day_of: u64) -> impl FnOnce(Item) -> Item {
    move |item| Item {
        modified: Some(day(day_of)),
        ..item
    }
}

// The first walk.

#[test]
fn near_folders_are_walked_first() {
    let world = World::new(&[
        "a/b/c",
        "users/me/desktop/d",
        "users/me/docs/deep/e",
        "users/me/other/f",
        "zoo/z",
    ]);
    world.with_place(|place| {
        // One that is not there, and one that is in another, do no harm.
        let near = [
            "users/me/desktop",
            "nowhere/at/all",
            "users/me/docs",
            "users/me",
        ];
        place.first = near.map(at).to_vec();
    });
    let keeper = world.start();
    until_all(&keeper, Doing::Following);

    let listed = world.listed();
    let place = |name: &str| place_in(&listed, name);
    assert!(place("users/me/desktop") < place("users/me/docs/deep"));
    assert!(place("users/me/docs/deep") < place("users/me/other"));
    for far in ["a", "a/b", "zoo"] {
        assert!(place("users/me/other") < place(far), "{listed:?}");
    }
    // And each of them once.
    let mut once = listed.clone();
    once.sort();
    once.dedup();
    assert_eq!(once.len(), listed.len(), "{listed:?}");
    assert_eq!(known(&keeper.index()).len(), 14);
}

#[test]
fn the_near_folders_of_all_places_come_before_the_rest_of_any() {
    let world = World::new(&["one/a/b", "one/near/c", "two/a/b", "two/near/c"]);
    let places = ["one", "two"].map(|name| Place {
        disk: Some(DiskId::new("disk")),
        first: vec![at(name).join("near")],
        ..place(name)
    });
    world.set_places(places.to_vec());
    let keeper = world.start();
    until_all(&keeper, Doing::Following);
    let listed = world.listed();
    assert_eq!(
        listed,
        ["one", "one/near", "two", "two/near", "one/a", "two/a"]
    );
}

#[test]
fn a_search_answers_during_the_first_walk() {
    let world = World::new(&["a/first", "b/second"]);
    world.hang("b");
    let keeper = world.start();
    world.until_hung("b");
    until_known(&keeper, "a/first");
    assert_eq!(states(&keeper)[0].doing, Doing::FirstWalk);
    assert_eq!(states(&keeper)[0].checked, None);
    assert!(!knows(&keeper, "b/second"));

    world.go_on();
    until_known(&keeper, "b/second");
    until_all(&keeper, Doing::Following);
    let state = &states(&keeper)[0];
    assert_eq!((state.items, state.closed), (4, 0));
    assert_eq!(state.checked, Some(day(TODAY)));
}

#[test]
fn a_change_during_the_walk_is_not_lost() {
    let world = World::new(&["a/old", "b/old", "c/d/old"]);
    world.hang("b");
    let keeper = world.start();
    // That folder has been read, and what it held then is still under way.
    world.until_hung("b");
    world.make("b/new");
    world.take("b/old");
    world.make("c/d/new");
    world.make("c/other/deep/new");
    world.take("a/old");
    let events = ["b/new", "b/old", "c/d/new", "c/other", "a/old"].map(changed);
    tell(&world, &keeper, &events);
    world.go_on();
    until("all of it is taken in", || {
        known(&keeper.index())
            == [
                "a",
                "b",
                "b/new",
                "c",
                "c/d",
                "c/d/new",
                "c/d/old",
                "c/other",
                "c/other/deep",
                "c/other/deep/new",
            ]
    });
}

#[test]
fn a_folder_with_another_name_during_the_walk_loses_nothing() {
    let world = World::new(&["a/b/c/d", "z/y"]);
    world.hang("a/b");
    let keeper = world.start();
    world.until_hung("a/b");
    world.rename("a", "n");
    let event = TreeEvent::Renamed {
        from: at("a"),
        to: at("n"),
    };
    tell(&world, &keeper, &[event]);
    world.go_on();
    until("it is known by its new name", || {
        world.pass(&keeper, SECOND);
        known(&keeper.index()) == ["n", "n/b", "n/b/c", "n/b/c/d", "z", "z/y"]
    });
    until_all(&keeper, Doing::Following);
}

#[test]
fn what_is_new_in_a_folder_that_was_read_and_renamed_is_read_too() {
    let world = World::new(&["a/b", "z/y"]);
    world.hang("z");
    let keeper = world.start();
    world.until_hung("z");
    until_known(&keeper, "a/b");
    // So late after that, the new name alone is no reason to read it again.
    world.pass(&keeper, 6 * SECOND);
    world.rename("a", "n");
    let event = TreeEvent::Renamed {
        from: at("a"),
        to: at("n"),
    };
    tell(&world, &keeper, &[event]);
    until_known(&keeper, "n/b");
    world.make("n/new/file");
    tell(&world, &keeper, &[changed("n/new"), changed("n/new/file")]);
    world.go_on();
    until_known(&keeper, "n/new/file");
    until_all(&keeper, Doing::Following);
}

#[test]
fn a_folder_that_goes_while_it_is_walked_goes_from_the_index() {
    let world = World::new(&["a/b/c", "z/y"]);
    world.hang("a");
    let keeper = world.start();
    world.until_hung("a");
    // Nobody tells of it.
    world.take("a");
    world.go_on();
    until_all(&keeper, Doing::Following);
    until("it is gone", || known(&keeper.index()) == ["z", "z/y"]);
}

#[test]
fn nothing_is_walked_before_the_wait_is_over() {
    let world = World::new(&["a/b"]);
    let keeper = world.start_with(|setup| setup.wait = 2 * MINUTE);
    until_all(&keeper, Doing::Resting);
    world.until_listened();
    // Changes are taken in, but that is no way to walk the rest.
    tell(&world, &keeper, &[changed("a"), changed("a/b")]);
    until_known(&keeper, "a");
    until_heard(&world, &keeper, "new");
    assert_eq!(known(&keeper.index()), ["a", "new"]);
    assert_eq!(world.listed(), Vec::<String>::new());
    world.pass(&keeper, 2 * MINUTE);
    until_known(&keeper, "a/b");
}

// Changes.

#[test]
fn a_new_folder_is_walked_below() {
    let world = World::new(&["a/b"]);
    let keeper = settled(&world);
    world.make("new/sub/deep/file");
    tell(&world, &keeper, &[changed("new")]);
    until_known(&keeper, "new/sub/deep/file");
    assert_eq!(world.listed(), ["new", "new/sub", "new/sub/deep"]);

    // One that came with all that is in it, in a folder that was not known either.
    world.make("more/and/more/file");
    tell(&world, &keeper, &[TreeEvent::Below(at("more/and"))]);
    until_known(&keeper, "more/and/more/file");
}

#[test]
fn a_change_is_looked_at_and_its_folder_is_not_read() {
    let world = World::new(&["a/b", "a/c", "a/d/e"]);
    let keeper = settled(&world);
    world.make_as("a/b", |item| Item { size: 7, ..item });
    world.take("a/c");
    world.make("a/f");
    world.take("a/d");
    let events = ["a/b", "a/c", "a/f", "a/f", "a/d"].map(changed);
    tell(&world, &keeper, &events);
    until("all of it is taken in", || {
        known(&keeper.index()) == ["a", "a/b", "a/f"]
    });
    assert_eq!(world.listed(), Vec::<String>::new());
    let mut looked = world.looked();
    looked.sort();
    assert_eq!(looked, ["a/b", "a/c", "a/d", "a/f"]);
    let large = rf_index::Ask {
        size: (Some(7), None),
        ..words(&["b"])
    };
    // Its answer may be the last of them.
    until("its size is known", || {
        found_in(&keeper.index(), &large, rf_index::Order::Path) == ["a/b"]
    });
}

#[test]
fn many_changes_in_a_folder_list_it_once() {
    let world = World::new(&["many/old", "few/old"]);
    let keeper = settled(&world);
    let of = |folder: &str, count: usize| -> Vec<String> {
        (0..count).map(|at| format!("{folder}/{at}")).collect()
    };
    let (many, few) = (of("many", 1_000), of("few", 64));
    let all = || many.iter().chain(&few);
    all().for_each(|name| world.make(name));
    let events: Vec<TreeEvent> = all().map(|name| changed(name)).collect();
    for some in events.chunks(100) {
        world.tell(some);
    }
    world.pass(&keeper, SECOND);
    until("all are known", || known(&keeper.index()).len() == 1_068);
    assert_eq!(world.listed(), ["many"]);
    assert_eq!(world.looked().len(), 64);
}

#[test]
fn more_folders_than_can_be_kept_in_mind_are_walked_as_a_whole() {
    let world = World::new(&["a/old"]);
    let keeper = settled(&world);
    world.make("a/new");
    world.make("b/c/new");
    let events: Vec<TreeEvent> = (0..30_000)
        .map(|number| changed(&format!("gone/{number}/file")))
        .collect();
    tell(&world, &keeper, &events);
    until_known(&keeper, "b/c/new");
    until_known(&keeper, "a/new");
    until_all(&keeper, Doing::Following);
    assert!(world.looked().len() < 1_000);
}

#[test]
fn lost_walks_again_and_the_old_answers_stay() {
    let world = World::new(&["a/old", "b/stays"]);
    let keeper = settled(&world);
    world.make("a/new");
    world.take("a/old");
    world.hang("a");
    tell(&world, &keeper, &[TreeEvent::Lost]);
    world.until_hung("a");
    assert!(knows(&keeper, "a/old") && knows(&keeper, "b/stays"));
    until_all(&keeper, Doing::CatchingUp);
    world.go_on();
    until("it is as it is", || {
        known(&keeper.index()) == ["a", "a/new", "b", "b/stays"]
    });
    until_all(&keeper, Doing::Following);
}

#[test]
fn what_is_lost_again_and_again_is_walked_every_ten_minutes_at_most() {
    let world = World::new(&["a/b"]);
    let keeper = settled(&world);
    tell(&world, &keeper, &[TreeEvent::Lost]);
    until("it is walked", || world.listed().contains(&"a".to_owned()));
    until_all(&keeper, Doing::Following);
    world.make("a/new");
    for round in 0..5 {
        world.tell(&[TreeEvent::Lost]);
        until_heard(&world, &keeper, &format!("{round}"));
    }
    assert_eq!(world.listed(), Vec::<String>::new());
    assert!(!knows(&keeper, "a/new"));
    world.pass(&keeper, 10 * MINUTE);
    until_known(&keeper, "a/new");
}

#[test]
fn a_moved_folder_is_not_walked_again() {
    let world = World::new(&["a/b/c/d", "z/"]);
    let keeper = settled(&world);
    // Long after it was read: it cannot have been read by the name of another.
    world.pass(&keeper, MINUTE);
    world.rename("a/b", "a/n");
    let event = TreeEvent::Renamed {
        from: at("a/b"),
        to: at("a/n"),
    };
    // What is in it was changed just before, and is told of by its old name.
    world.make("a/n/c/e");
    tell(&world, &keeper, &[changed("a/b/c/e"), event]);
    until("all is by its new name", || {
        known(&keeper.index()) == ["a", "a/n", "a/n/c", "a/n/c/d", "a/n/c/e", "z"]
    });
    until_heard(&world, &keeper, "last");
    assert_eq!(world.listed(), Vec::<String>::new());
}

#[test]
fn a_folder_from_elsewhere_that_gets_another_name_at_once_is_read() {
    let world = World::new(&["a/x/old", "b"]);
    let keeper = settled(&world);
    world.pass(&keeper, MINUTE);
    // Another folder takes the name of the one that was known, and then a new one.
    world.take("a/x");
    world.make("a/x/new");
    world.rename("a/x", "a/y");
    let named = TreeEvent::Renamed {
        from: at("a/x"),
        to: at("a/y"),
    };
    let events = [changed("a/x"), TreeEvent::Below(at("a/x")), named];
    tell(&world, &keeper, &events);
    until("it has what is in it", || {
        known(&keeper.index()) == ["a", "a/y", "a/y/new", "b"]
    });
}

#[test]
fn folders_that_take_over_the_names_of_others_are_read() {
    // With a folder in them that is left out they get no other name by themselves: that one would be searched
    // by its new name.
    for left_out in [vec![], vec![at("c/private"), at("d/private")]] {
        let world = World::new(&["b/x", "c/y", "d/z"]);
        let keeper = world.start_with(|setup| setup.left_out = left_out);
        until_all(&keeper, Doing::Following);
        world.pass(&keeper, MINUTE);
        world.take("b");
        world.rename("c", "b");
        world.rename("d", "c");
        let renamed = |from: &str, to: &str| TreeEvent::Renamed {
            from: at(from),
            to: at(to),
        };
        let events = [changed("b"), renamed("c", "b"), renamed("d", "c")];
        tell(&world, &keeper, &events);
        until("each has its own", || {
            known(&keeper.index()) == ["b", "b/y", "c", "c/z"]
        });
    }
}

#[test]
fn a_new_name_that_lets_a_folder_be_searched_or_not_counts() {
    let world = World::new(&["a/node_modules/x", "b/y"]);
    world.with_place(|place| place.leave_out.names.push("node_modules".into()));
    let keeper = settled(&world);
    assert_eq!(known(&keeper.index()), ["a", "a/node_modules", "b", "b/y"]);
    world.rename("a/node_modules", "a/open");
    world.rename("b", "node_modules");
    let events = [("a/node_modules", "a/open"), ("b", "node_modules")];
    let events = events.map(|(from, to)| TreeEvent::Renamed {
        from: at(from),
        to: at(to),
    });
    tell(&world, &keeper, &events);
    until("each is as it is called", || {
        known(&keeper.index()) == ["a", "a/open", "a/open/x", "node_modules"]
    });
}

#[test]
fn a_short_name_makes_no_second_item() {
    let world = World::new(&["a/a long name.txt"]);
    world.shorten("a/a long name.txt", "a/ALONGN~1.TXT");
    let keeper = settled(&world);
    world.make("a/b");
    tell(&world, &keeper, &[changed("a/ALONGN~1.TXT")]);
    until_known(&keeper, "a/b");
    assert_eq!(known(&keeper.index()), ["a", "a/a long name.txt", "a/b"]);
    assert_eq!(world.listed(), ["a"]);
    assert_eq!(world.looked(), Vec::<String>::new());

    // One that is called so is looked at like any other.
    world.make("a/REAL~1");
    tell(&world, &keeper, &[changed("a/REAL~1")]);
    until_known(&keeper, "a/REAL~1");
    world.take("a/REAL~1");
    tell(&world, &keeper, &[changed("a/REAL~1")]);
    until_gone(&keeper, "a/REAL~1");
}

#[test]
fn a_file_deleted_by_its_short_name_goes() {
    let world = World::new(&["a/a long name.txt", "a/b"]);
    let keeper = settled(&world);
    world.take("a/a long name.txt");
    tell(&world, &keeper, &[changed("a/ALONGN~1.TXT")]);
    until_gone(&keeper, "a/a long name.txt");
    assert!(knows(&keeper, "a/b"));
}

#[test]
fn a_short_folder_name_in_the_path_lists_the_folder_above() {
    let world = World::new(&["a/b"]);
    world.shorten("a/a long folder", "a/ALONGF~1");
    world.shorten("a/a long folder/new", "a/ALONGF~1/new");
    let keeper = settled(&world);
    world.make("a/a long folder/new");
    tell(&world, &keeper, &[changed("a/ALONGF~1/new")]);
    until_known(&keeper, "a/a long folder/new");
    assert_eq!(
        known(&keeper.index()),
        ["a", "a/a long folder", "a/a long folder/new", "a/b"]
    );
}

#[test]
fn a_name_in_other_letters_reads_the_folder() {
    let world = World::new(&["a/name"]);
    let keeper = settled(&world);
    world.rename("a/name", "a/NAME");
    // As on a disk that takes the two for one name, and is told of the new one alone.
    world.shorten("a/NAME", "a/name");
    tell(&world, &keeper, &[changed("a/NAME")]);
    until("it is written as it is", || {
        known(&keeper.index()) == ["a", "a/NAME"]
    });
}

// The snapshot.

#[test]
fn a_snapshot_answers_before_anything_is_read() {
    let shelf = tempfile::tempdir().unwrap();
    let world = World::new(&["a/b"]);
    saved(&world, shelf.path());
    world.hang("");
    let keeper = start_from(&world, shelf.path());
    until_known(&keeper, "a/b");
    world.until_hung("");
    assert_eq!(states(&keeper)[0].items, 2);
    world.go_on();
}

#[test]
fn a_damaged_snapshot_walks_that_place_only() {
    let shelf = tempfile::tempdir().unwrap();
    let world = World::new(&["one/a/b", "two/c/d"]);
    // On a slow disk a place that is known is not walked again at the start.
    let places = ["one", "two"].map(|name| Place {
        slow: true,
        ..place(name)
    });
    world.set_places(places.to_vec());
    saved(&world, shelf.path());
    let file = snapshot::file_for(shelf.path(), &at("one"));
    let mut bytes = fs::read(&file).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 1;
    fs::write(&file, bytes).unwrap();

    let keeper = start_from(&world, shelf.path());
    until_known(&keeper, "one/a/b");
    until_all(&keeper, Doing::Following);
    assert!(knows(&keeper, "two/c/d"));
    assert_eq!(world.listed(), ["one", "one/a"]);
}

#[test]
fn another_disk_in_the_same_place_is_walked_anew() {
    let shelf = tempfile::tempdir().unwrap();
    let world = World::new(&["a/b"]);
    world.with_place(|place| place.slow = true);
    saved(&world, shelf.path());
    world.with_place(|place| place.volume = "another".to_owned());
    world.take("a");
    world.make("c/d");
    let keeper = start_from(&world, shelf.path());
    until("only what is there is known", || {
        known(&keeper.index()) == ["c", "c/d"]
    });
}

#[test]
fn other_rules_walk_again() {
    let shelf = tempfile::tempdir().unwrap();
    let world = World::new(&["a/b", "node_modules/c"]);
    world.with_place(|place| place.slow = true);
    saved(&world, shelf.path());
    world.with_place(|place| place.leave_out.names.push("node_modules".into()));
    let keeper = start_from(&world, shelf.path());
    until("what is in it is not known", || {
        known(&keeper.index()) == ["a", "a/b", "node_modules"]
    });
}

#[test]
fn what_is_of_no_place_any_more_is_deleted() {
    let shelf = tempfile::tempdir().unwrap();
    let world = World::new(&["one/a", "two/b"]);
    world.set_places(vec![place("one"), place("two")]);
    saved(&world, shelf.path());
    assert_eq!(files_in(shelf.path()).len(), 2);
    world.set_places(vec![place("two")]);
    let keeper = start_from(&world, shelf.path());
    until_known(&keeper, "two/b");
    let left = [snapshot::file_for(shelf.path(), &at("two"))];
    until("the other is deleted", || files_in(shelf.path()) == left);
}

#[test]
fn a_walk_that_is_through_is_written_and_later_changes_every_six_hours() {
    let shelf = tempfile::tempdir().unwrap();
    let world = World::new(&["a/b"]);
    let keeper = start_from(&world, shelf.path());
    let file = snapshot::file_for(shelf.path(), &at(""));
    until("it is written", || file.exists());
    until_all(&keeper, Doing::Following);
    let first = fs::read(&file).unwrap();
    until_heard(&world, &keeper, "a/new");
    world.pass(&keeper, 5 * HOUR);
    until_heard(&world, &keeper, "a/more");
    assert_eq!(fs::read(&file).unwrap(), first);
    world.pass(&keeper, 2 * HOUR);
    until("it is written again", || fs::read(&file).unwrap() != first);
}

#[test]
fn a_slow_disk_checks_only_near_and_recent_folders_at_the_start() {
    let shelf = tempfile::tempdir().unwrap();
    let world = World::new(&["near/a", "near/deep/a", "other/b"]);
    world.make_as("fresh/file", changed_on(TODAY - 3));
    world.make_as("old/file", changed_on(TODAY - 40));
    world.make_as("emptied/", changed_on(TODAY - 2));
    world.with_place(|place| {
        place.slow = true;
        place.first = vec![at("near")];
    });
    saved(&world, shelf.path());
    for name in ["near/new/file", "fresh/new", "old/new", "other/new"] {
        world.make(name);
    }
    world.pass_without(HOUR);
    let keeper = start_from(&world, shelf.path());
    until_known(&keeper, "near/new/file");
    until_known(&keeper, "fresh/new");
    until_all(&keeper, Doing::Following);
    assert!(!knows(&keeper, "old/new") && !knows(&keeper, "other/new"));
    let mut listed = world.listed();
    listed.sort();
    assert_eq!(listed, ["emptied", "fresh", "near", "near/new"]);
}

#[test]
fn a_slow_disk_is_walked_whole_once_a_day() {
    let shelf = tempfile::tempdir().unwrap();
    let world = World::new(&["a/b"]);
    world.with_place(|place| place.slow = true);
    saved(&world, shelf.path());
    world.make("a/new");
    world.pass_without(23 * HOUR);
    let keeper = start_from(&world, shelf.path());
    until_all(&keeper, Doing::Following);
    assert!(!knows(&keeper, "a/new"));
    world.pass(&keeper, HOUR);
    until_known(&keeper, "a/new");
    until_all(&keeper, Doing::Following);
    assert!(keeper.end(Ending::Save, AMPLE));

    world.make("a/more");
    world.pass_without(2 * DAY);
    let keeper = start_from(&world, shelf.path());
    until_known(&keeper, "a/more");
}

#[test]
fn history_that_fits_needs_no_walk() {
    let shelf = tempfile::tempdir().unwrap();
    let world = World::new(&["a/old", "b/c"]);
    world.watching(Watching::History);
    saved(&world, shelf.path());
    // While the app does not run.
    world.make("a/new");
    world.take("a/old");
    world.tell(&[changed("a/new"), changed("a/old")]);
    world.pass_without(DAY);
    let keeper = start_from(&world, shelf.path());
    until("the clock goes on", || {
        world.pass(&keeper, SECOND);
        known(&keeper.index()) == ["a", "a/new", "b", "b/c"]
    });
    until_all(&keeper, Doing::Following);
    assert_eq!(world.listed(), Vec::<String>::new());
    assert_eq!(world.since(), [None, Some(mark(0))]);
}

#[test]
fn history_that_is_not_there_any_more_needs_one() {
    let shelf = tempfile::tempdir().unwrap();
    let world = World::new(&["a/old"]);
    world.watching(Watching::History);
    saved(&world, shelf.path());
    world.make("a/new");
    world.watching(Watching::HistoryLost);
    let keeper = start_from(&world, shelf.path());
    until("the clock goes on", || {
        world.pass(&keeper, SECOND);
        knows(&keeper, "a/new")
    });
    until_all(&keeper, Doing::Following);
    assert!(keeper.end(Ending::Save, AMPLE));
    assert_eq!(header(shelf.path(), &place("")).mark, Some((0, [7; 16])));
}

#[test]
fn history_that_fits_is_checked_by_a_walk_once_a_week() {
    let shelf = tempfile::tempdir().unwrap();
    let world = World::new(&["a/old"]);
    world.watching(Watching::History);
    saved(&world, shelf.path());
    // The system says nothing of it.
    world.make("a/new");
    world.pass_without(6 * DAY);
    let keeper = start_from(&world, shelf.path());
    until_all(&keeper, Doing::Following);
    until_heard(&world, &keeper, "x");
    assert!(!knows(&keeper, "a/new"));
    assert!(keeper.end(Ending::Save, AMPLE));
    world.pass_without(DAY);
    let keeper = start_from(&world, shelf.path());
    until_known(&keeper, "a/new");
}

#[test]
fn a_mark_is_never_ahead_of_what_was_applied() {
    let shelf = tempfile::tempdir().unwrap();
    let world = World::new(&["a/old", "b/old"]);
    world.watching(Watching::History);
    let keeper = start_from(&world, shelf.path());
    until_all(&keeper, Doing::Following);
    until_heard(&world, &keeper, "a/one");
    world.pass(&keeper, 6 * HOUR);
    until("the mark is written", || {
        header(shelf.path(), &place("")).mark == Some((1, [7; 16]))
    });

    // The next one is being read, and the one after it is known already.
    world.hang("b/two");
    world.make("b/two");
    world.make("a/three");
    tell(&world, &keeper, &[changed("b/two")]);
    world.until_hung("b/two");
    tell(&world, &keeper, &[changed("a/three")]);
    assert!(keeper.end(Ending::Save, AMPLE));
    assert_eq!(header(shelf.path(), &place("")).mark, Some((1, [7; 16])));
    world.go_on();

    world.listed();
    let keeper = start_from(&world, shelf.path());
    until("both are told of again", || {
        world.pass(&keeper, SECOND);
        knows(&keeper, "b/two") && knows(&keeper, "a/three")
    });
    assert_eq!(world.listed(), Vec::<String>::new());
}

#[test]
fn there_is_no_mark_before_the_first_walk_is_through() {
    let shelf = tempfile::tempdir().unwrap();
    let world = World::new(&["a/old", "b/old"]);
    world.watching(Watching::History);
    world.hang("b");
    let keeper = start_from(&world, shelf.path());
    world.until_hung("b");
    until_known(&keeper, "a/old");
    world.make("a/new");
    tell(&world, &keeper, &[changed("a/new")]);
    assert!(keeper.end(Ending::Save, AMPLE));
    world.go_on();
    let header = header(shelf.path(), &place(""));
    assert_eq!((header.mark, header.checked), (None, None));

    // The rest is walked then.
    let keeper = start_from(&world, shelf.path());
    until_known(&keeper, "b/old");
    until_known(&keeper, "a/new");
}

#[test]
fn a_watch_that_begins_after_the_walk_gives_no_mark_before_the_next() {
    let shelf = tempfile::tempdir().unwrap();
    let world = World::new(&["a/old"]);
    world.watching(Watching::Nobody);
    let keeper = start_from(&world, shelf.path());
    until_all(&keeper, Doing::Following);
    // Nobody tells of it, and then somebody tells of all that comes after it.
    world.make("a/new");
    world.watching(Watching::History);
    world.pass(&keeper, 10 * MINUTE);
    world.hang("");
    keeper.opened();
    world.until_hung("");
    world.pass(&keeper, SECOND);
    assert!(keeper.end(Ending::Save, AMPLE));
    world.go_on();
    assert_eq!(header(shelf.path(), &place("")).mark, None);
}

#[test]
fn an_end_takes_in_what_was_told_just_before() {
    let shelf = tempfile::tempdir().unwrap();
    let world = World::new(&["a/old"]);
    world.with_place(|place| place.slow = true);
    let keeper = start_from(&world, shelf.path());
    until_all(&keeper, Doing::Following);
    world.make("a/new");
    world.tell(&[changed("a/new")]);
    assert!(keeper.end(Ending::Save, AMPLE));
    // It may be found or not, for the disk may be slow. But then it is known that something is missing.
    let has = known(&keeper.index()).contains(&"a/new".to_owned());
    let checked = header(shelf.path(), &place("")).checked;
    assert_eq!(checked.is_some(), has);
    let keeper = start_from(&world, shelf.path());
    until_known(&keeper, "a/new");
}

#[test]
fn an_end_before_a_change_is_looked_at_says_that_something_is_missing() {
    let shelf = tempfile::tempdir().unwrap();
    let world = World::new(&["a"]);
    let keeper = start_from(&world, shelf.path());
    until_all(&keeper, Doing::Following);
    let checked = || header(shelf.path(), &place("")).checked;
    assert!(checked().is_some());
    // Nothing was read since that was written, and nothing is until the end.
    world.hang("new");
    world.make("new");
    world.tell(&[changed("new")]);
    assert!(keeper.end(Ending::Save, AMPLE));
    world.go_on();
    assert_eq!(checked(), None);
}

// Rest.

#[test]
fn while_resting_nothing_is_walked() {
    let world = World::new(&["a/b"]);
    world.hold_places(true);
    let keeper = world.start();
    world.rest(&keeper, JOBS);
    world.hold_places(false);
    until_all(&keeper, Doing::Resting);
    world.until_listened();
    until_heard(&world, &keeper, "new");
    assert_eq!(world.listed(), Vec::<String>::new());
    assert!(!knows(&keeper, "a/b"));
    world.rest(&keeper, Rest::default());
    until_known(&keeper, "a/b");
    until_all(&keeper, Doing::Following);
}

#[test]
fn a_walk_that_has_begun_rests_too() {
    let world = World::new(&["a/b/c/d/e/f"]);
    world.hang("a/b");
    let keeper = world.start();
    world.until_hung("a/b");
    world.rest(&keeper, JOBS);
    world.go_on();
    until_known(&keeper, "a/b/c");
    until_all(&keeper, Doing::Resting);
    until_heard(&world, &keeper, "new");
    assert_eq!(world.listed(), ["", "a", "a/b"]);
    world.rest(&keeper, Rest::default());
    until_known(&keeper, "a/b/c/d/e/f");
}

#[test]
fn while_resting_a_new_file_is_still_found() {
    let world = World::new(&["a/b", "moved/"]);
    let keeper = settled(&world);
    world.rest(&keeper, JOBS);
    world.make("a/new");
    world.make("folder/with/more");
    tell(&world, &keeper, &[changed("a/new"), changed("folder")]);
    until_known(&keeper, "a/new");
    until_known(&keeper, "folder/with/more");
    until_all(&keeper, Doing::Following);

    // What is known already is not walked again now.
    world.listed();
    world.make("moved/unseen");
    tell(&world, &keeper, &[TreeEvent::Below(at("moved"))]);
    until_all(&keeper, Doing::Resting);
    until_heard(&world, &keeper, "last");
    assert_eq!(world.listed(), Vec::<String>::new());
    world.rest(&keeper, Rest::default());
    until_known(&keeper, "moved/unseen");
    until_all(&keeper, Doing::Following);
}

/// A world that was walked a day ago, where somebody saves power now.
fn a_day_later(shelf: &Path, by_hand: bool) -> (Arc<World>, Keeper) {
    let world = World::new(&["a/b"]);
    saved(&world, shelf);
    world.make("a/new");
    world.pass_without(DAY);
    world.hold_places(true);
    let keeper = world.start_with(|setup| {
        setup.shelf = Some(shelf.to_path_buf());
        setup.by_hand = by_hand;
    });
    world.rest(&keeper, POWER);
    world.hold_places(false);
    (world, keeper)
}

#[test]
fn turned_on_by_hand_it_collects_in_power_saving_too() {
    let shelf = tempfile::tempdir().unwrap();
    let (_, keeper) = a_day_later(shelf.path(), true);
    until_known(&keeper, "a/new");

    let shelf = tempfile::tempdir().unwrap();
    let (world, keeper) = a_day_later(shelf.path(), false);
    until_all(&keeper, Doing::Resting);
    world.until_listened();
    until_heard(&world, &keeper, "x");
    assert!(!knows(&keeper, "a/new"));
    // That is asked for by hand too, but it does not get in the way of a job.
    let both = Rest {
        jobs: true,
        power: true,
    };
    world.rest(&keeper, both);
    keeper.again();
    until_heard(&world, &keeper, "y");
    assert!(!knows(&keeper, "a/new"));
    world.rest(&keeper, POWER);
    until_known(&keeper, "a/new");
}

#[test]
fn a_drive_that_wakes_late_was_turned_on_by_hand_too() {
    let shelf = tempfile::tempdir().unwrap();
    let world = World::new(&["one/a", "two/b"]);
    world.set_places(vec![place("one"), place("two")]);
    saved(&world, shelf.path());
    world.make("one/new");
    world.make("two/new");
    world.pass_without(DAY);
    world.set_places(vec![place("one")]);
    world.set_silent(&["two"]);
    world.hold_places(true);
    let keeper = world.start_with(|setup| {
        setup.shelf = Some(shelf.path().to_path_buf());
        setup.by_hand = true;
    });
    world.rest(&keeper, POWER);
    world.hold_places(false);
    until_known(&keeper, "one/new");
    world.set_places(vec![place("one"), place("two")]);
    world.set_silent(&[]);
    world.pass(&keeper, 10 * SECOND);
    until_known(&keeper, "two/new");
}

#[test]
fn after_three_days_power_saving_does_not_hold_it_back() {
    let shelf = tempfile::tempdir().unwrap();
    let (world, keeper) = a_day_later(shelf.path(), false);
    until_all(&keeper, Doing::Resting);
    world.until_listened();
    world.pass(&keeper, DAY);
    until_heard(&world, &keeper, "x");
    assert!(!knows(&keeper, "a/new"));
    world.pass(&keeper, DAY + HOUR);
    until_known(&keeper, "a/new");
}

#[test]
fn ending_while_resting_loses_no_change() {
    for watching in [Watching::History, Watching::Live] {
        let shelf = tempfile::tempdir().unwrap();
        let world = World::new(&["moved/old", "b/c"]);
        world.watching(watching);
        world.with_place(|place| place.slow = true);
        let keeper = start_from(&world, shelf.path());
        until_all(&keeper, Doing::Following);
        world.rest(&keeper, JOBS);
        world.make("moved/new/file");
        tell(&world, &keeper, &[TreeEvent::Below(at("moved"))]);
        until_all(&keeper, Doing::Resting);
        assert!(keeper.end(Ending::Save, AMPLE));

        let keeper = start_from(&world, shelf.path());
        until("it is found after all", || {
            world.pass(&keeper, SECOND);
            knows(&keeper, "moved/new/file")
        });
    }
}

// Disks.

#[test]
fn two_places_of_one_disk_are_read_in_turn() {
    let names: Vec<String> = ["one", "two"]
        .iter()
        .flat_map(|top| (0..40).map(move |at| format!("{top}/{}/{at}/file", at % 7)))
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let world = World::new(&names);
    let places = ["one", "two"].map(|name| Place {
        disk: Some(DiskId::new("disk")),
        ..place(name)
    });
    world.set_places(places.to_vec());
    let keeper = world.start();
    until_all(&keeper, Doing::Following);
    assert_eq!(world.read_at_once(), 1);
    let listed = world.listed();
    let first_of_two = place_in(&listed, "two");
    assert!(
        listed[first_of_two..]
            .iter()
            .all(|name| name.starts_with("two"))
    );
}

#[test]
fn a_folder_that_never_answers_holds_up_neither_the_end_nor_turning_off() {
    for how in [Ending::Save, Ending::Leave, Ending::Forget] {
        let shelf = tempfile::tempdir().unwrap();
        let shelf = shelf.path().join("shelf");
        let world = World::new(&["a/b", "z/y"]);
        world.hang("z");
        let keeper = start_from(&world, &shelf);
        world.until_hung("z");
        until_known(&keeper, "a/b");
        assert!(keeper.end(how, AMPLE));
        assert_eq!(knows(&keeper, "a/b"), how == Ending::Save);
        assert_eq!(shelf.exists(), how == Ending::Save);
        world.go_on();
    }
}

#[test]
fn what_does_not_even_say_where_it_is_holds_up_no_end() {
    let world = World::new(&["a"]);
    world.hold_places(true);
    let keeper = world.start();
    until("it is asked", || world.asked() == 1);
    assert!(keeper.end(Ending::Save, AMPLE));
    assert_eq!(keeper.state(), (Vec::new(), Vec::new()));
    world.hold_places(false);
}

#[test]
fn the_other_disks_go_on_while_one_does_not_answer() {
    let world = World::new(&["one/a/b", "two/c/d"]);
    world.set_places(vec![place("one"), place("two")]);
    world.hang("one/a");
    let keeper = world.start();
    world.until_hung("one/a");
    until_known(&keeper, "two/c/d");
    world.pass(&keeper, 29 * SECOND);
    until_heard(&world, &keeper, "two/new");
    world.pass(&keeper, 31 * SECOND);
    let doing = |at: usize| states(&keeper)[at].doing;
    until("it is silent", || doing(0) == Doing::Silent);
    assert_eq!(doing(1), Doing::Following);
    until_heard(&world, &keeper, "two/more");
    world.go_on();
    until_known(&keeper, "one/a/b");
    until("it goes on", || doing(0) == Doing::Following);
}

#[test]
fn a_drive_that_does_not_say_what_it_is_holds_up_no_other() {
    let shelf = tempfile::tempdir().unwrap();
    let world = World::new(&["one/a", "two/b"]);
    world.set_places(vec![place("one"), place("two")]);
    saved(&world, shelf.path());
    world.set_places(vec![place("one")]);
    world.set_silent(&["two"]);
    world.make("one/new");
    let keeper = start_from(&world, shelf.path());
    until_known(&keeper, "one/new");
    until("it is said", || {
        let states = states(&keeper).into_iter();
        let states: Vec<_> = states.map(|state| (state.shown, state.doing)).collect();
        let shown = [("<one>", Doing::Following), ("<two>", Doing::Silent)];
        states == shown.map(|(shown, doing)| (shown.to_owned(), doing))
    });

    // It is asked again by itself. What was known of it is found then before anything is read.
    world.set_places(vec![place("one"), place("two")]);
    world.set_silent(&[]);
    world.hang("two");
    world.pass(&keeper, 10 * SECOND);
    until_known(&keeper, "two/b");
    world.go_on();
    until_all(&keeper, Doing::Following);
    assert_eq!(states(&keeper).len(), 2);
}

#[test]
fn what_is_known_of_a_drive_stays_while_it_does_not_say_what_it_is() {
    let world = World::new(&["one/a", "two/b"]);
    world.set_places(vec![place("one"), place("two")]);
    let keeper = settled(&world);
    world.set_places(vec![place("one")]);
    world.set_silent(&["two"]);
    world.pass(&keeper, 10 * MINUTE);
    keeper.opened();
    // By the third time the second answer was heard.
    until("it is asked again", || {
        world.pass(&keeper, 10 * SECOND);
        world.asked() == 3
    });
    assert!(knows(&keeper, "two/b"));
    until_heard(&world, &keeper, "two/new");
    assert_eq!(states(&keeper).len(), 2);
}

#[test]
fn a_silent_drive_is_asked_again_four_times_and_then_when_somebody_searches() {
    let world = World::new(&["one/a"]);
    world.set_places(vec![place("one")]);
    world.set_silent(&["two"]);
    let keeper = world.start();
    until("it is asked again", || {
        world.pass(&keeper, MINUTE);
        world.asked() == 5
    });
    world.pass(&keeper, DAY);
    until_heard(&world, &keeper, "one/new");
    assert_eq!(world.asked(), 5);
    until("it is asked once more", || {
        // The last answer may have come after the day.
        world.pass(&keeper, 10 * MINUTE);
        keeper.opened();
        world.asked() > 5
    });
}

#[test]
fn a_late_answer_writes_nothing() {
    let shelf = tempfile::tempdir().unwrap();
    let world = World::new(&["a/b", "z/y"]);
    world.hang("z");
    let keeper = start_from(&world, shelf.path());
    world.until_hung("z");
    until_known(&keeper, "a/b");
    assert!(keeper.end(Ending::Forget, AMPLE));
    world.go_on();
    until("the last one has read", || Arc::strong_count(&world) <= 3);
    assert_eq!(known(&keeper.index()), Vec::<String>::new());
    assert!(!shelf.path().exists());
}

#[test]
fn a_folder_that_cannot_be_read_is_counted_and_keeps_its_old_items() {
    let world = World::new(&["a/b/c", "d/e"]);
    let keeper = settled(&world);
    world.deny("a");
    world.make("d/new");
    keeper.again();
    until_known(&keeper, "d/new");
    until("it is counted", || states(&keeper)[0].closed == 1);
    assert!(knows(&keeper, "a/b/c"));
    world.allow("a");
    keeper.again();
    until("it is not any more", || states(&keeper)[0].closed == 0);
}

#[test]
fn a_folder_that_may_not_be_read_is_counted_as_closed_and_not_touched() {
    let world = World::new(&["private/a", "b/c"]);
    world.forbid("private");
    let keeper = world.start();
    until_all(&keeper, Doing::Following);
    assert_eq!(states(&keeper)[0].closed, 1);
    assert_eq!(known(&keeper.index()), ["b", "b/c", "private"]);
    tell(&world, &keeper, &[changed("private/a")]);
    until_heard(&world, &keeper, "new");
    let touched: Vec<String> = world.listed().into_iter().chain(world.looked()).collect();
    assert!(touched.iter().all(|name| !name.starts_with("private")));
}

#[test]
fn a_folder_that_could_not_be_read_is_tried_again_at_the_next_start() {
    for (watching, slow) in [(Watching::History, false), (Watching::Live, true)] {
        let shelf = tempfile::tempdir().unwrap();
        let world = World::new(&["a/b/c", "d/e"]);
        world.watching(watching);
        world.with_place(|place| place.slow = slow);
        world.deny("a");
        saved(&world, shelf.path());

        // It still cannot be, and is not forgotten.
        let keeper = start_from(&world, shelf.path());
        until_all(&keeper, Doing::Following);
        assert_eq!(states(&keeper)[0].closed, 1);
        assert!(keeper.end(Ending::Save, AMPLE));
        assert_eq!(world.listed(), ["a"]);

        // Nobody tells that it can be now.
        world.allow("a");
        let keeper = start_from(&world, shelf.path());
        until_known(&keeper, "a/b/c");
        until("it is not counted any more", || {
            world.pass(&keeper, SECOND);
            states(&keeper)[0].closed == 0
        });
        // And nothing else is read for that.
        until_all(&keeper, Doing::Following);
        assert_eq!(world.listed(), ["a", "a/b"]);
    }
}

#[test]
fn such_a_folder_that_has_to_wait_is_remembered_and_costs_no_walk() {
    let shelf = tempfile::tempdir().unwrap();
    let world = World::new(&["a/b", "d/e"]);
    world.watching(Watching::History);
    world.deny("a");
    saved(&world, shelf.path());
    world.allow("a");
    world.hold_places(true);
    let keeper = start_from(&world, shelf.path());
    world.rest(&keeper, POWER);
    world.hold_places(false);
    until_known(&keeper, "d/e");
    world.until_listened();
    until_heard(&world, &keeper, "new");
    assert!(keeper.end(Ending::Save, AMPLE));
    assert_eq!(world.listed(), Vec::<String>::new());
    let header = header(shelf.path(), &place(""));
    assert!(header.checked.is_some() && header.mark.is_some());
    assert_eq!(header.closed, [at("a")]);
}

#[test]
fn an_end_while_such_a_folder_is_read_at_last_forgets_nothing() {
    let shelf = tempfile::tempdir().unwrap();
    let world = World::new(&["a/b/c", "d/e"]);
    world.watching(Watching::History);
    world.deny("a");
    saved(&world, shelf.path());
    world.allow("a");
    world.hang("a/b");
    let keeper = start_from(&world, shelf.path());
    world.until_hung("a/b");
    assert!(keeper.end(Ending::Save, AMPLE));
    world.go_on();
    let keeper = start_from(&world, shelf.path());
    until_known(&keeper, "a/b/c");
}

#[test]
fn a_package_is_an_item_and_is_not_entered() {
    let world = World::new(&["Some.app/inside", "b/node_modules/inside"]);
    world.with_place(|place| {
        place.leave_out.packages.push("app".to_owned());
        place.leave_out.names.push("node_modules".into());
    });
    let keeper = settled(&world);
    let all = ["Some.app", "b", "b/node_modules"];
    assert_eq!(known(&keeper.index()), all);
    let inside = ["Some.app/inside", "b/node_modules/inside"];
    tell(&world, &keeper, &inside.map(changed));
    tell(&world, &keeper, &[TreeEvent::Below(at("b/node_modules"))]);
    until_heard(&world, &keeper, "new");
    assert_eq!(
        known(&keeper.index()),
        ["Some.app", "b", "b/node_modules", "new"]
    );
}

#[test]
fn an_online_only_folder_is_not_entered() {
    let world = World::new(&["cloud/far/file", "cloud/here/file"]);
    world.make_as("cloud/far/", |item| Item { away: true, ..item });
    let keeper = world.start();
    until_all(&keeper, Doing::Following);
    tell(
        &world,
        &keeper,
        &[changed("cloud/far"), changed("cloud/far/file")],
    );
    until_heard(&world, &keeper, "new");
    assert!(!world.listed().contains(&"cloud/far".to_owned()));
    assert!(!knows(&keeper, "cloud/far/file") && knows(&keeper, "cloud/here/file"));

    // It is fetched.
    world.make("cloud/far/");
    tell(&world, &keeper, &[changed("cloud/far")]);
    until_known(&keeper, "cloud/far/file");
}

#[test]
fn a_place_that_went_gives_no_answers() {
    let shelf = tempfile::tempdir().unwrap();
    let world = World::new(&["one/a", "two/b"]);
    world.set_places(vec![place("one"), place("two")]);
    let keeper = start_from(&world, shelf.path());
    until_all(&keeper, Doing::Following);
    let file = snapshot::file_for(shelf.path(), &at("one"));
    until("it is written", || file.exists());

    world.set_places(vec![place("two")]);
    world.take("one");
    world.tell(&[TreeEvent::Ended]);
    until("it is not there any more", || {
        world.pass(&keeper, MINUTE);
        known(&keeper.index()) == ["two", "two/b"] || known(&keeper.index()) == ["two/b"]
    });
    until("it is not shown", || {
        let states = states(&keeper);
        states.len() == 1 && states[0].shown == "<two>"
    });
    // It may come again, and is known then.
    assert!(file.exists());
    world.make("one/a");
    world.make("one/new");
    world.set_places(vec![place("one"), place("two")]);
    until("it is there again", || {
        // An answer from before may still be on its way.
        world.pass(&keeper, 10 * MINUTE);
        keeper.opened();
        knows(&keeper, "one/new") && knows(&keeper, "one/a")
    });
}

#[test]
fn a_drive_that_goes_during_the_walk_spoils_no_snapshot() {
    let shelf = tempfile::tempdir().unwrap();
    let world = World::new(&["one/a/b", "one/c/d"]);
    world.set_places(vec![place("one")]);
    saved(&world, shelf.path());
    let file = snapshot::file_for(shelf.path(), &at("one"));
    let before = fs::read(&file).unwrap();
    world.hang("one/a");
    let keeper = start_from(&world, shelf.path());
    world.until_hung("one/a");
    world.take("one");
    world.set_places(Vec::new());
    world.go_on();
    until("nothing is known", || {
        world.pass(&keeper, MINUTE);
        known(&keeper.index()).is_empty() && states(&keeper).is_empty()
    });
    assert!(keeper.end(Ending::Save, AMPLE));
    assert_eq!(fs::read(&file).unwrap(), before);
}

#[test]
fn the_window_opened_walks_where_nothing_is_watched() {
    let world = World::new(&["a/b"]);
    world.watching(Watching::Nobody);
    let keeper = world.start();
    until_all(&keeper, Doing::Following);
    world.listed();
    world.make("a/new");
    keeper.opened();
    world.pass(&keeper, 9 * MINUTE);
    keeper.opened();
    world.pass(&keeper, MINUTE);
    keeper.opened();
    until_known(&keeper, "a/new");
    until_all(&keeper, Doing::Following);
    assert_eq!(world.listed(), ["", "a"]);
    // Once is enough here too.
    world.make("a/more");
    keeper.opened();
    world.pass(&keeper, 10 * MINUTE);
    keeper.opened();
    until_known(&keeper, "a/more");
    assert_eq!(world.listed(), ["", "a"]);
}

#[test]
fn places_that_are_shown_as_one_are_one() {
    let world = World::new(&["one/a/b", "two/c", "three/d"]);
    let of = |name: &str, shown: &str| Place {
        shown: shown.to_owned(),
        ..place(name)
    };
    world.set_places(vec![of("one", "/"), of("two", "/"), of("three", "Data")]);
    world.set_left_out(&["E:"]);
    world.forbid("two");
    let keeper = world.start();
    until_all(&keeper, Doing::Following);
    let (states, left_out) = keeper.state();
    let shown: Vec<_> = states
        .iter()
        .map(|state| (state.shown.as_str(), state.items, state.closed))
        .collect();
    assert_eq!(shown, [("/", 2, 1), ("Data", 1, 0)]);
    assert_eq!(left_out, ["E:"]);
}

// Folders that are left out.

/// Whether the bytes of `name` are in a file of `shelf`.
fn is_written(shelf: &Path, name: &str) -> bool {
    // A file may get its true name between the list and the look at it. Then all is looked at once more.
    let all = loop {
        let files = files_in(shelf);
        let read: std::io::Result<Vec<Vec<u8>>> = files.iter().map(fs::read).collect();
        match read {
            Ok(all) => break all,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => panic!("{error}"),
        }
    };
    let mut some = all.iter().flat_map(|bytes| bytes.windows(name.len()));
    some.any(|some| some == name.as_bytes())
}

#[test]
fn a_folder_left_out_goes_from_the_index_and_the_snapshot_at_once() {
    let shelf = tempfile::tempdir().unwrap();
    let world = World::new(&["a/private/letters/someone", "a/other", "b/c"]);
    let keeper = start_from(&world, shelf.path());
    until_all(&keeper, Doing::Following);
    until("it is written", || is_written(shelf.path(), "someone"));
    world.listed();
    keeper.leave_out(vec![at("a/private")]);
    until("it is written without", || {
        !is_written(shelf.path(), "someone")
    });
    assert_eq!(known(&keeper.index()), ["a", "a/other", "b", "b/c"]);
    assert!(!is_written(shelf.path(), "private"));

    // Nor does it come back by a change, or by a walk.
    world.make("a/private/letters/new");
    world.make("b/new");
    let events = ["a/private", "a/private/letters/new"].map(changed);
    tell(&world, &keeper, &events);
    keeper.again();
    until_known(&keeper, "b/new");
    until_all(&keeper, Doing::Following);
    assert_eq!(
        known(&keeper.index()),
        ["a", "a/other", "b", "b/c", "b/new"]
    );
    assert!(!world.listed().iter().any(|name| name.contains("private")));
}

#[test]
fn a_folder_left_out_while_it_is_read_does_not_come_back() {
    let world = World::new(&["a/private/letter", "b/c", "z/y"]);
    world.hang("a");
    let keeper = world.start();
    world.until_hung("a");
    keeper.leave_out(vec![at("a/private"), at("b")]);
    until_gone(&keeper, "b");
    world.go_on();
    until_known(&keeper, "z/y");
    until_all(&keeper, Doing::Following);
    assert_eq!(known(&keeper.index()), ["a", "z", "z/y"]);
}

#[test]
fn what_was_left_out_while_nothing_ran_is_not_in_the_index() {
    let shelf = tempfile::tempdir().unwrap();
    let world = World::new(&["private/letter", "b/c"]);
    world.with_place(|place| place.slow = true);
    saved(&world, shelf.path());
    world.hold_places(true);
    let keeper = world.start_with(|setup| {
        setup.shelf = Some(shelf.path().to_path_buf());
        setup.left_out = vec![at("private")];
    });
    world.hold_places(false);
    until_known(&keeper, "b/c");
    assert_eq!(known(&keeper.index()), ["b", "b/c"]);
    until("it is written without", || {
        !is_written(shelf.path(), "letter")
    });
}

#[test]
fn what_was_put_back_before_the_places_are_known_is_found() {
    // The list of the folders is another one in the settings already, or is changed just after the start.
    for is_late in [false, true] {
        let shelf = tempfile::tempdir().unwrap();
        let world = World::new(&["private/letter", "b/c"]);
        world.watching(Watching::History);
        let start = |left_out: Vec<PathBuf>| {
            world.start_with(|setup| {
                setup.shelf = Some(shelf.path().to_path_buf());
                setup.left_out = left_out;
            })
        };
        let keeper = start(vec![at("private")]);
        until_all(&keeper, Doing::Following);
        assert!(keeper.end(Ending::Save, AMPLE));

        world.hold_places(true);
        world.hang("");
        let keeper = start(if is_late {
            vec![at("private")]
        } else {
            Vec::new()
        });
        keeper.leave_out(Vec::new());
        world.hold_places(false);
        // What was known is found meanwhile.
        until_known(&keeper, "b/c");
        world.go_on();
        until_known(&keeper, "private/letter");
        until_all(&keeper, Doing::Following);
        assert!(keeper.end(Ending::Save, AMPLE));
        world.listed();
        let keeper = start(Vec::new());
        until_known(&keeper, "private/letter");
        until_all(&keeper, Doing::Following);
        assert_eq!(world.listed(), Vec::<String>::new());
    }
}

#[test]
fn a_snapshot_that_lacks_what_was_put_back_says_so() {
    let shelf = tempfile::tempdir().unwrap();
    let world = World::new(&["private/letter", "b/secret"]);
    world.watching(Watching::History);
    let start = |left_out: &str| {
        world.start_with(|setup| {
            setup.shelf = Some(shelf.path().to_path_buf());
            setup.left_out = vec![at(left_out)];
        })
    };
    let keeper = start("private");
    until_all(&keeper, Doing::Following);
    assert!(keeper.end(Ending::Save, AMPLE));
    assert!(header(shelf.path(), &place("")).checked.is_some());

    // It is written anew without what is left out now, before anything is read.
    world.hang("");
    let keeper = start("b");
    until("it is written without", || {
        !is_written(shelf.path(), "secret")
    });
    assert!(keeper.end(Ending::Leave, AMPLE));
    world.go_on();
    let header = header(shelf.path(), &place(""));
    assert_eq!((header.checked, header.mark), (None, None));
}

#[test]
fn a_folder_put_back_is_walked_alone() {
    let world = World::new(&["a/private/letters/someone", "a/other", "b/c"]);
    let private = vec![at("a/private"), at("b")];
    let keeper = world.start_with(|setup| setup.left_out = private);
    until_all(&keeper, Doing::Following);
    assert_eq!(known(&keeper.index()), ["a", "a/other"]);
    world.listed();
    keeper.leave_out(vec![at("b")]);
    until("the second goes by", || {
        world.pass(&keeper, SECOND);
        knows(&keeper, "a/private/letters/someone")
    });
    assert_eq!(world.listed(), ["a/private", "a/private/letters"]);
    assert!(!knows(&keeper, "b"));
}

#[test]
fn a_folder_put_back_just_before_the_end_is_not_forgotten() {
    let shelf = tempfile::tempdir().unwrap();
    let world = World::new(&["a/private/letter", "b/c"]);
    world.watching(Watching::History);
    let keeper = world.start_with(|setup| {
        setup.shelf = Some(shelf.path().to_path_buf());
        setup.left_out = vec![at("a/private")];
    });
    until_all(&keeper, Doing::Following);
    world.hang("a/private");
    keeper.leave_out(Vec::new());
    world.until_hung("a/private");
    assert!(keeper.end(Ending::Save, AMPLE));
    world.go_on();
    // Nobody tells of it, for nothing has changed there.
    let keeper = start_from(&world, shelf.path());
    until_known(&keeper, "a/private/letter");
}

#[test]
fn a_whole_place_can_be_left_out_and_put_back() {
    let world = World::new(&["one/a", "two/b"]);
    world.set_places(vec![place("one"), place("two")]);
    let keeper = settled(&world);
    keeper.leave_out(vec![at("one")]);
    until("it is gone", || known(&keeper.index()) == ["two/b"]);
    keeper.again();
    until_all(&keeper, Doing::Following);
    assert!(!world.listed().iter().any(|name| name.starts_with("one")));
    keeper.leave_out(Vec::new());
    until_known(&keeper, "one/a");
}

// Files.

#[test]
fn without_a_shelf_no_file_is_written() {
    let world = World::new(&["a/b"]);
    let keeper = settled(&world);
    assert!(keeper.end(Ending::Save, AMPLE));
    // So there is nothing to begin with.
    world.hang("a");
    let keeper = world.start();
    world.until_hung("a");
    until_known(&keeper, "a");
    assert!(!knows(&keeper, "a/b"));
    world.go_on();
    until_known(&keeper, "a/b");
    assert!(keeper.end(Ending::Forget, AMPLE));
}

#[test]
fn forgetting_leaves_no_file_and_no_half_written_one() {
    let dir = tempfile::tempdir().unwrap();
    let shelf = dir.path().join("shelf");
    let world = World::new(&["a/b"]);
    let keeper = start_from(&world, &shelf);
    until_all(&keeper, Doing::Following);
    until("it is written", || files_in(&shelf).len() == 1);
    let mut half = files_in(&shelf)[0].as_os_str().to_owned();
    half.push(".new");
    fs::write(&half, "half").unwrap();
    assert!(keeper.end(Ending::Forget, AMPLE));
    assert!(!shelf.exists());
    drop(keeper);

    // It can be ended so after it has ended otherwise, too.
    let keeper = start_from(&world, &shelf);
    until_all(&keeper, Doing::Following);
    assert!(keeper.end(Ending::Save, AMPLE));
    assert_eq!(files_in(&shelf).len(), 1);
    assert!(keeper.end(Ending::Forget, AMPLE));
    assert!(!shelf.exists());
    assert_eq!(known(&keeper.index()), Vec::<String>::new());
}

#[test]
fn who_keeps_it_is_told_when_the_state_is_another() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let world = World::new(&["a/b"]);
    let told = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&told);
    let keeper = world.start_with(|setup| {
        setup.changed = Box::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        });
    });
    until_all(&keeper, Doing::Following);
    until_heard(&world, &keeper, "new");
    until("the count is told", || {
        world.pass(&keeper, SECOND);
        states(&keeper)[0].items == 3
    });
    let before = told.load(Ordering::SeqCst);
    assert!(before > 0);
    // Nothing happens, and so nothing is told.
    for _ in 0..20 {
        world.pass(&keeper, SECOND);
    }
    until_heard(&world, &keeper, "last");
    assert!(told.load(Ordering::SeqCst) <= before + 2);
}
