use std::sync::mpsc::Receiver;

use rf_core::{Entry, EntryKind, Os};
use rf_search::Scope;
use rf_vfs::{CancelToken, Change, NameFolding};

use super::super::disks::tests::{
    Drives, QUIET, WAIT, ask, disk, kinds, read_again, request, taken, until,
};
use super::super::{LoadEvent, LoadRequest, LoadTicket};
use super::*;
use crate::pane::Touched;
use crate::search::{SearchLabel, Sought};
use crate::stickers::tests::{at, give, items, label_at, moved_by_a_job, tag};
use crate::stickers::{self, Label};

fn red() -> DeepRequest {
    DeepRequest {
        query: Query::default(),
        scope: Scope::default(),
        sought: Some(Arc::new(Sought {
            label: SearchLabel::Is(Label::Red),
            tags: Vec::new(),
        })),
    }
}

/// Searches `folder` for what `deep` says by `stickers`.
fn search(
    drives: &Drives,
    folder: &str,
    deep: DeepRequest,
    stickers: &Snapshot,
) -> (LoadTicket, Receiver<LoadEvent>) {
    let deep = LoadRequest {
        deep: Some(Arc::new(deep)),
        ..request(at(folder), stickers)
    };
    ask(&drives.loader(), deep)
}

fn is_done(event: &LoadEvent) -> bool {
    matches!(event, LoadEvent::Found { done: Some(_), .. })
}

/// A way from the folder of a search.
fn way(parts: &str) -> OsString {
    parts.split('/').collect::<PathBuf>().into_os_string()
}

fn ways(parts: &[&str]) -> Vec<OsString> {
    parts.iter().map(|parts| way(parts)).collect()
}

/// The rows that `events` end with, in the order of their ways.
fn rows(events: &[LoadEvent]) -> Vec<OsString> {
    let Some(LoadEvent::Found { entries, .. }) = events.last() else {
        panic!("no rows at the end of {events:?}");
    };
    let mut rows: Vec<OsString> = entries.iter().map(|row| row.name.clone()).collect();
    rows.sort();
    rows
}

/// All that the search for what is red below `folder` finds.
fn found(drives: &Drives, folder: &str, stickers: &Snapshot) -> Vec<OsString> {
    let (_ticket, told) = search(drives, folder, red(), stickers);
    rows(&until(&told, "end", is_done))
}

/// The disk "one" is at `e` with the folders `e`, `e/doc`, `e/doc/new` and `e/photo`, and two files in each but
/// the first; of these `a.txt` is red, and `b.txt` only in `e/doc`.
fn one_disk() -> (Drives, Snapshot) {
    let (drives, _open) = Drives::new();
    let stickers = fill_one(&drives);
    (drives, stickers)
}

fn fill_one(drives: &Drives) -> Snapshot {
    drives.mount_at("one", &at("e"));
    drives.fill(&at("e"), &[]);
    let mut all = Stickers::default();
    all.disk_seen(&disk("one", "e"));
    for folder in ["e/doc", "e/doc/new", "e/photo"] {
        drives.fill(&at(folder), &[("a.txt", 1, 100), ("b.txt", 2, 100)]);
        all.change(&items(folder, &["a.txt"]), &give(Label::Red));
    }
    all.change(&items("e/doc", &["b.txt"]), &give(Label::Red));
    all.change(&items("e/photo", &["b.txt"]), &give(Label::Blue));
    read_again(&all)
}

#[test]
fn what_wears_it_is_found_and_no_folder_is_listed() {
    let (drives, stickers) = one_disk();
    let (_ticket, told) = search(&drives, "e", red(), &stickers);
    let events = until(&told, "end", is_done);
    assert_eq!(
        rows(&events),
        ways(&["doc/a.txt", "doc/b.txt", "doc/new/a.txt", "photo/a.txt"])
    );
    assert_eq!(drives.known().list, [], "no folder was walked");
    let (mount, stat) = drives.asked();
    assert_eq!(mount.len(), 1, "one disk is asked once what it is");
    for file in [
        "e/doc/a.txt",
        "e/doc/b.txt",
        "e/doc/new/a.txt",
        "e/photo/a.txt",
    ] {
        let looks = stat.iter().filter(|path| **path == at(file)).count();
        assert_eq!(looks, 1, "{file} is looked at once");
    }
    assert!(!stat.contains(&at("e/photo/b.txt")), "it is blue");
    // The rows wear their labels as they come: the disk is told of before them.
    let kinds = kinds(&events);
    let first = |kind| kinds.iter().position(|one| *one == kind);
    assert!(first("disk").expect("the disk") < first("found").expect("the rows"));
    assert_eq!(kinds.iter().filter(|kind| **kind == "disk").count(), 1);
    let now = taken(&stickers, &events);
    assert_eq!(label_at(&now, "e/doc/a.txt"), Some(Label::Red));
    assert_eq!(label_at(&stickers.0, "e/doc/a.txt"), None, "not before");

    // Below one of the folders alone, and for a tag that nothing has.
    assert_eq!(
        found(&drives, "e/doc", &stickers),
        ways(&["a.txt", "b.txt", "new/a.txt"])
    );
    let other = DeepRequest {
        sought: Some(Arc::new(Sought {
            label: SearchLabel::Any,
            tags: vec![tag("trip")],
        })),
        ..red()
    };
    let before = drives.asked();
    let (_ticket, told) = search(&drives, "e", other, &stickers);
    assert_eq!(rows(&until(&told, "end", is_done)), [""; 0]);
    let (mount, stat) = drives.asked();
    assert_eq!(
        mount.len(),
        before.0.len(),
        "no disk is asked about nothing"
    );
    assert!(stat[before.1.len()..].iter().all(|path| *path == at("e")));
}

#[test]
fn an_item_that_is_gone_is_no_result() {
    let (drives, stickers) = one_disk();
    drives.fill(&at("e/doc"), &[("b.txt", 2, 100)]);
    assert_eq!(
        found(&drives, "e", &stickers),
        ways(&["doc/b.txt", "doc/new/a.txt", "photo/a.txt"])
    );
}

/// A stick was labeled, and another one that has the same names is in its place.
#[test]
fn a_file_of_another_disk_at_the_same_place_is_no_result() {
    let (drives, stickers) = one_disk();
    drives.mount_at("two", &at("e"));
    assert_eq!(found(&drives, "e", &stickers), [""; 0]);
    // A disk that is mounted in the folder now hides what was labeled there.
    drives.mount_at("one", &at("e"));
    drives.mount_at("two", &at("e/doc"));
    assert_eq!(found(&drives, "e", &stickers), ways(&["photo/a.txt"]));
    drives.unmount(&at("e/doc"));
    assert_eq!(found(&drives, "e", &stickers).len(), 4);
}

/// Two sticks were labeled at the same place. Each has its own.
#[test]
fn what_the_disk_that_is_there_has_is_found() {
    let (drives, _open) = Drives::new();
    drives.fill(&at("e"), &[]);
    drives.fill(
        &at("e/doc"),
        &[("one", 1, 100), ("two", 2, 100), ("both", 3, 100)],
    );
    let mut all = Stickers::default();
    for id in ["one", "two"] {
        all.disk_seen(&disk(id, "e"));
        all.change(&items("e/doc", &[id, "both"]), &give(Label::Red));
        // In another run each: what was given just before a disk tells its name is taken for its own.
        all = Stickers::clone(&read_again(&all).0);
    }
    let stickers = Snapshot(Arc::new(all));
    for id in ["one", "two"] {
        drives.mount_at(id, &at("e"));
        let mut names = ways(&["doc/both"]);
        names.push(way(&format!("doc/{id}")));
        assert_eq!(found(&drives, "e", &stickers), names);
    }
}

/// Two disks that had the same place may write its name each in its own way: it is one file all the same.
#[test]
fn a_place_that_two_disks_have_had_is_one_place() {
    let (drives, _open) = Drives::new();
    drives.fill(&at("e"), &[]);
    let other = if NameFolding::of(Os::CURRENT).ignores_case() {
        "Both"
    } else {
        "both"
    };
    let mut all = Stickers::default();
    for (id, name) in [("one", "both"), ("two", other)] {
        all.disk_seen(&disk(id, "e"));
        all.change(&items("e/doc", &[name]), &give(Label::Red));
        all = Stickers::clone(&read_again(&all).0);
    }
    let (query, _) = query_below(
        &drives.loader().vfs,
        &at("e"),
        &red(),
        &Snapshot(Arc::new(all)),
    );
    let places = query.places.expect("the places of what is red").0;
    assert_eq!(places.below(&at("e")).len(), 1);
}

#[test]
fn a_disk_that_is_not_there_has_no_results() {
    let (drives, _open) = Drives::new();
    drives.mount_at("root", &at(""));
    drives.fill(&at("e"), &[]);
    drives.fill(&at("e/near"), &[("a.txt", 1, 100)]);
    let mut all = Stickers::default();
    all.disk_seen(&disk("root", ""));
    all.change(&items("e/near", &["a.txt"]), &give(Label::Red));
    all.disk_seen(&disk("one", "e/stick"));
    all.change(
        &items("e/stick/doc", &["a.txt", "b.txt"]),
        &give(Label::Red),
    );
    let stickers = read_again(&all);
    // It was taken out, and its folder with it.
    assert_eq!(found(&drives, "e", &stickers), ways(&["near/a.txt"]));
    // The folder that it was mounted at is there still, with a file of that name.
    drives.fill(&at("e/stick"), &[]);
    drives.fill(&at("e/stick/doc"), &[("a.txt", 1, 100)]);
    assert_eq!(found(&drives, "e", &stickers), ways(&["near/a.txt"]));
    drives.mount_at("one", &at("e/stick"));
    assert_eq!(
        found(&drives, "e", &stickers),
        ways(&["near/a.txt", "stick/doc/a.txt"])
    );
}

/// A drive that does not answer keeps the search waiting, and nobody who stops it: it is over then, whatever the
/// drive answers later.
#[test]
fn a_search_stops_while_a_drive_does_not_answer() {
    let (drives, open) = Drives::new();
    let stickers = fill_one(&drives);
    let mut all = Stickers::clone(&stickers.0);
    all.disk_seen(&disk("far", "e/zzz"));
    all.change(&items("e/zzz", &["a.txt"]), &give(Label::Red));
    drives.mount_at("far", &at("e/zzz"));
    drives.fill(&at("e/zzz"), &[("a.txt", 1, 100)]);
    drives.known().silent.insert(at("e/zzz"));
    let (ticket, told) = search(&drives, "e", red(), &read_again(&all));
    let asks = || drives.known().stat.contains(&at("e/zzz"));
    let start = std::time::Instant::now();
    while !asks() {
        assert!(start.elapsed() < WAIT, "it is asked");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(told.try_iter().all(|event| !is_done(&event)), "it waits");
    drop(ticket);
    drop(open);
    while let Ok(event) = told.recv_timeout(QUIET) {
        assert!(!is_done(&event), "it is not done");
    }
}

/// What a look at `touched`, each with what it was called, says by `stickers` for the list of `rows` of what is
/// red below `e`.
fn looked(
    drives: &Drives,
    stickers: &Snapshot,
    rows: &[&str],
    touched: &[(&str, Option<&str>)],
) -> Vec<Change> {
    let asked = Recheck {
        generation: 1,
        folder: at("e"),
        deep: Arc::new(red()),
        items: touched
            .iter()
            .map(|(name, was)| Touched {
                name: way(name),
                was: was.map(way),
            })
            .collect(),
        rows: rows
            .iter()
            .map(|name| Arc::new(Entry::new(way(name), EntryKind::File)))
            .collect(),
        stickers: stickers.clone(),
    };
    drives.loader().recheck(&asked, &CancelToken::new())
}

/// The name of each change, and whether the item is there.
fn told(changes: &[Change]) -> Vec<(OsString, bool)> {
    let mut told: Vec<_> = changes
        .iter()
        .map(|change| match change {
            Change::Upsert(entry) => (entry.name.clone(), true),
            Change::Removed(name) => (name.clone(), false),
            Change::Renamed { .. } => panic!("no rename of a file system"),
        })
        .collect();
    told.sort();
    told
}

#[test]
fn a_look_at_some_items_is_by_what_they_wear_now() {
    let (drives, stickers) = one_disk();
    let mut all = Stickers::clone(&stickers.0);
    all.disk_seen(&disk("one", "e"));
    let off = stickers::Change {
        label: stickers::LabelChange::TakeOff,
        ..stickers::Change::default()
    };
    all.change(&items("e/doc", &["a.txt"]), &off);
    all.change(&items("e/photo", &["b.txt"]), &give(Label::Red));
    let now = Snapshot(Arc::new(all.clone()));
    let rows = ["doc/a.txt", "doc/b.txt"];
    let changes = looked(
        &drives,
        &now,
        &rows,
        &[
            ("doc/a.txt", None),
            ("doc/b.txt", None),
            ("photo/b.txt", None),
        ],
    );
    assert_eq!(
        told(&changes),
        [
            (way("doc/a.txt"), false),
            (way("doc/b.txt"), true),
            (way("photo/b.txt"), true)
        ]
    );
    // A folder that a job touched: what is red in it, and it is not walked.
    let changes = looked(&drives, &now, &rows, &[("doc", None)]);
    assert_eq!(
        told(&changes),
        [
            (way("doc"), false),
            (way("doc/a.txt"), false),
            (way("doc/b.txt"), true),
            (way("doc/new/a.txt"), true)
        ]
    );
    assert_eq!(drives.known().list, []);
    // Another disk is there.
    drives.mount_at("two", &at("e"));
    let changes = looked(&drives, &now, &rows, &[("doc/b.txt", None)]);
    assert_eq!(told(&changes), [(way("doc/b.txt"), false)]);
}

/// A rename shows at once, whether the label has followed the file by then or not.
#[test]
fn a_row_that_was_renamed_stays_before_its_label_has_followed() {
    let (drives, stickers) = one_disk();
    let mut all = Stickers::clone(&stickers.0);
    all.disk_seen(&disk("one", "e"));
    let before = Snapshot(Arc::new(all.clone()));
    moved_by_a_job(&mut all, &[("e/photo/a.txt", "e/photo/c.txt")]);
    let after = Snapshot(Arc::new(all));
    drives.fill(&at("e/photo"), &[("c.txt", 1, 100), ("b.txt", 2, 100)]);
    let touched = [("photo/c.txt", Some("photo/a.txt"))];
    for stickers in [&before, &after] {
        let changes = looked(&drives, stickers, &["photo/a.txt"], &touched);
        assert_eq!(told(&changes), [(way("photo/c.txt"), true)]);
    }
    // One that was no row stays none: nobody knows that it was red.
    drives.fill(&at("e/photo"), &[("d.txt", 2, 100)]);
    let changes = looked(
        &drives,
        &before,
        &["photo/a.txt"],
        &[("photo/d.txt", Some("photo/b.txt"))],
    );
    assert_eq!(told(&changes), [(way("photo/d.txt"), false)]);
}
