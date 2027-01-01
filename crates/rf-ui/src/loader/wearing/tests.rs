use std::sync::mpsc::Receiver;

use rf_core::{EntryKind, FileId};

use super::super::LoadTicket;
use super::super::disks::tests::{
    Drives, QUIET, WAIT, ask, disk, kept, kinds, read_again, request, taken, until,
};
use super::*;
use crate::gathered::{Source, is_away_name, wearing_path};
use crate::stickers::Label;
use crate::stickers::tests::{at, give, items, label_at};

const RED: Wears = Wears::Label(Label::Red);

/// Asks for the list of all that is red by `stickers`.
fn ask_red(drives: &Drives, stickers: &Snapshot) -> (LoadTicket, Receiver<LoadEvent>) {
    let red = LoadRequest {
        kept: Some(Source::Wearing(stickers.clone(), RED)),
        ..request(wearing_path(&RED), stickers)
    };
    ask(&drives.loader(), red)
}

fn is_list(event: &LoadEvent) -> bool {
    matches!(event, LoadEvent::Listed { .. })
}

/// The rows of the list that `events` have.
fn rows(events: &[LoadEvent]) -> Vec<Entry> {
    let list = events.iter().find_map(|event| match event {
        LoadEvent::Listed { entries, .. } => Some(entries.clone()),
        _ => None,
    });
    list.expect("a list")
}

/// Where the rows `rows` lead, each with what is the matter with it, in the order of the places.
fn places(rows: &[Entry]) -> Vec<(Option<VPath>, Option<Missing>)> {
    let mut places: Vec<_> = rows
        .iter()
        .map(|row| (row_path(&row.name), row.missing))
        .collect();
    places.sort_by_key(|(path, _)| path.as_ref().map(ToString::to_string));
    places
}

/// What the file has of two disks, each item red.
fn on_two_disks() -> Snapshot {
    let mut all = Stickers::default();
    for (id, root) in [("one", "e"), ("two", "f")] {
        all.disk_seen(&disk(id, root));
        for folder in ["doc", "photo"] {
            let folder = format!("{root}/{folder}");
            all.change(&items(&folder, &["a.txt", "b.txt"]), &give(Label::Red));
        }
    }
    all.change(&items("e/doc", &["blue.txt"]), &give(Label::Blue));
    read_again(&all)
}

#[test]
fn a_label_lists_its_items_wherever_they_are() {
    let (drives, _open) = Drives::new();
    for (id, root) in [("one", "e"), ("two", "f")] {
        drives.mount_at(id, &at(root));
        for folder in ["doc", "photo"] {
            let files = [("a.txt", 1, 100), ("b.txt", 2, 200), ("blue.txt", 3, 300)];
            drives.fill(&at(&format!("{root}/{folder}")), &files);
        }
    }
    let (_ticket, told) = ask_red(&drives, &on_two_disks());
    let events = until(&told, "list", is_list);

    // Who keeps the labels knows the disks before the list shows.
    assert_eq!(kinds(&events), ["disk", "disk", "other", "list"]);
    let wanted = [
        "e/doc/a.txt",
        "e/doc/b.txt",
        "e/photo/a.txt",
        "e/photo/b.txt",
        "f/doc/a.txt",
        "f/doc/b.txt",
        "f/photo/a.txt",
        "f/photo/b.txt",
    ];
    let wanted = wanted.map(|path| (Some(at(path)), None));
    assert_eq!(places(&rows(&events)), wanted);
    let row = &rows(&events)[0];
    assert_eq!((row.kind, row.file_id.is_some()), (EntryKind::File, true));
    assert_eq!(drives.asked().0.len(), 2, "each disk was asked once");
}

#[test]
fn an_item_of_an_absent_stick_is_not_looked_for_on_another() {
    // The stick with the labels was at this place in an earlier run. Another one is there now, and has a file
    // of the same name, or none is.
    let stickers = kept("one", "e", "e/doc", &[("a.txt", 1, 100)]);
    for other in [Some("two"), None] {
        let (drives, _open) = Drives::new();
        if let Some(other) = other {
            drives.mount_at(other, &at("e"));
            drives.fill(&at("e/doc"), &[("a.txt", 1, 100)]);
        }
        let (_ticket, told) = ask_red(&drives, &stickers);
        let events = until(&told, "list", is_list);

        let rows = rows(&events);
        assert_eq!(places(&rows), [(None, Some(Missing::Offline))], "{other:?}");
        assert!(is_away_name(&rows[0].name));
        assert_eq!(rows[0].label.as_deref(), Some("a.txt".as_ref()));
        assert!(!drives.asked().1.contains(&at("e/doc/a.txt")), "{other:?}");
        // Nor does anything of the other stick get the label.
        assert_eq!(label_at(&taken(&stickers, &events), "e/doc/a.txt"), None);
    }
}

#[test]
fn an_item_that_is_gone_says_so() {
    let (drives, _open) = Drives::new();
    drives.mount_at("one", &at("e"));
    drives.fill(&at("e/doc"), &[("b.txt", 2, 200)]);
    let files = [("a.txt", 1, 100), ("b.txt", 2, 200)];
    let stickers = kept("one", "e", "e/doc", &files);
    let (_ticket, told) = ask_red(&drives, &stickers);
    let events = until(&told, "list", is_list);
    assert_eq!(
        places(&rows(&events)),
        [
            (Some(at("e/doc/a.txt")), Some(Missing::Gone)),
            (Some(at("e/doc/b.txt")), None),
        ]
    );
}

#[test]
fn an_item_renamed_outside_is_found_from_the_list_of_its_label() {
    let (drives, _open) = Drives::new();
    drives.mount_at("one", &at("e"));
    drives.fill(&at("e/doc"), &[("new.txt", 1, 100), ("b.txt", 2, 200)]);
    let files = [("a.txt", 1, 100), ("b.txt", 2, 200), ("lost.txt", 3, 300)];
    let stickers = kept("one", "e", "e/doc", &files);
    let (_ticket, told) = ask_red(&drives, &stickers);
    let events = until(&told, "what was met", |event| {
        matches!(event, LoadEvent::Met { .. })
    });
    let now = taken(&stickers, &events);
    assert_eq!(label_at(&now, "e/doc/new.txt"), Some(Label::Red));
    assert_eq!(label_at(&now, "e/doc/a.txt"), None);
    // The list by what is known now has it, and looks for the other one again, once.
    let (_ticket, told) = ask_red(&drives, &Snapshot(Arc::new(now)));
    let events = until(&told, "list", is_list);
    assert_eq!(
        places(&rows(&events)),
        [
            (Some(at("e/doc/b.txt")), None),
            (Some(at("e/doc/lost.txt")), Some(Missing::Gone)),
            (Some(at("e/doc/new.txt")), None),
        ]
    );
}

#[test]
fn a_disk_that_does_not_answer_holds_nothing_up() {
    let (drives, open) = Drives::new();
    for (id, root) in [("one", "e"), ("two", "f")] {
        drives.mount_at(id, &at(root));
        let files = [("a.txt", 1, 100), ("b.txt", 2, 200)];
        drives.fill(&at(&format!("{root}/doc")), &files);
    }
    drives.known().silent.insert(at("f"));
    let mut all = Stickers::default();
    for (id, root) in [("one", "e"), ("two", "f")] {
        all.disk_seen(&disk(id, root));
        all.change(
            &items(&format!("{root}/doc"), &["a.txt"]),
            &give(Label::Red),
        );
    }
    let (_ticket, told) = ask_red(&drives, &read_again(&all));
    let list = rows(&until(&told, "list", is_list));
    let here = (Some(at("e/doc/a.txt")), None);
    // It is nowhere, as long as nobody knows which disk is there.
    assert_eq!(places(&list), [(None, Some(Missing::Offline)), here]);
    let away = list.iter().find(|row| row.missing.is_some());
    let away = away.expect("a row").name.clone();

    drives.known().silent.clear();
    // Each question that waits is answered.
    for _ in 0..9 {
        let _ = open.send(());
    }
    let more = until(&told, "the other", |event| {
        matches!(event, LoadEvent::Changes { .. })
    });
    let Some(LoadEvent::Changes { changes, .. }) = more.last() else {
        unreachable!("it was waited for");
    };
    let [Change::Removed(gone), Change::Upsert(new)] = changes.as_slice() else {
        panic!("not one for the other: {changes:?}");
    };
    assert_eq!(*gone, away);
    assert_eq!(
        (row_path(&new.name), new.file_id, new.missing),
        (Some(at("f/doc/a.txt")), Some(FileId(1)), None)
    );
    // Its disk was told before.
    assert_eq!(kinds(&more), ["disk", "other", "other"]);
}

#[test]
fn what_nothing_wears_is_an_empty_list() {
    let (drives, _open) = Drives::new();
    let (_ticket, told) = ask_red(&drives, &Snapshot::default());
    let events = until(&told, "list", is_list);
    assert_eq!(rows(&events), []);
    assert_eq!(drives.asked(), (Vec::new(), Vec::new()));
    let more: Vec<LoadEvent> = told.recv_timeout(QUIET).into_iter().collect();
    assert!(more.is_empty(), "{more:?}");
    assert!(WAIT > LONGEST, "a test waits for longer than a list does");
}
