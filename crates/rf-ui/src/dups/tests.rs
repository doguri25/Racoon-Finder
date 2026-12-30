//! The window that finds duplicate files (DUP-01 to DUP-03), over groups made up here: what is in them
//! is the search's to find (`rf_sync::dups`), and what becomes of them the job's.

use std::time::{Duration, SystemTime};

use rf_core::{ErrorKind, FileId, Os, VolumeId};
use rf_jobs::{Alike, ErrorPolicy, MovedItem, TrashedItem, UndoRecord};
use rf_preview::media::Media;
use rf_sync::dups::{Dups, Group, Missed};

use super::*;
use crate::keys::DupsKey as Key;
use crate::preview::MediaPreview;
use crate::words;

#[cfg(unix)]
mod jobs;

/// A path of the system the test runs on.
fn at(way: &str) -> VPath {
    let root = if cfg!(windows) { "C:\\" } else { "/" };
    VPath::local(std::path::Path::new(root).join(way)).expect("a path")
}

/// A file of 100 bytes, changed `day` days after the first, on the volume `volume`.
fn file(way: &str, day: u64, volume: u64) -> File {
    let id = way
        .bytes()
        .fold(0_u128, |sum, byte| sum * 251 + u128::from(byte));
    File {
        path: at(way),
        size: 100,
        modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(86_400 * (20_000 + day))),
        identity: Some((VolumeId(volume), FileId(id))),
        other_names: 0,
        online: false,
    }
}

fn dups(groups: Vec<Vec<File>>) -> Dups {
    let files = groups.iter().map(|files| files.len() as u64).sum();
    Dups {
        groups: groups.into_iter().map(|files| Group { files }).collect(),
        missed: Missed::default(),
        files,
        folders: vec![at("a"), at("b")],
    }
}

/// A job that did `record` ended.
fn did(record: UndoRecord) -> JobReport {
    let spec = JobSpec::RestoreFromTrash { items: Vec::new() };
    let mut report = JobReport::new(JobId(9), &spec);
    report.undo = Some(record);
    report
}

/// Three alike and two alike, all on one disk.
fn five() -> Dups {
    dups(vec![
        vec![file("a/1", 3, 1), file("b/deep/1", 1, 1), file("b/1", 2, 1)],
        vec![file("a/2", 1, 1), file("b/2", 1, 1)],
    ])
}

fn table_of(dups: Dups) -> Table {
    Table::new(dups, By::Content, &|_| true)
}

/// The lines, each with `-` before the files that are to go.
fn lines(table: &Table) -> Vec<String> {
    (0..table.len())
        .map(|line| match table.line(line).expect("a line") {
            Line::Head(head) => format!("{} of {}, {}", head.going, head.files, head.spare),
            Line::File { file, going } => {
                let way = file.path.as_local().expect("a path of a disk");
                let ways = way
                    .components()
                    .skip_while(|part| !matches!(part, std::path::Component::Normal(_)));
                let ways: Vec<String> = ways
                    .map(|part| part.as_os_str().to_string_lossy().into_owned())
                    .collect();
                format!("{}{}", if going { "-" } else { "" }, ways.join("/"))
            }
        })
        .collect()
}

fn trashed(ways: &[&str]) -> Vec<TrashedItem> {
    let item = |way: &&str| TrashedItem {
        original: at(way),
        location: None,
        stamp: None,
    };
    ways.iter().map(item).collect()
}

/// A window that found `dups` in the folders a and b, with room for the preview.
fn found(dups: Dups) -> Duplicates {
    let mut window = Duplicates::new(vec![at("a"), at("b")]);
    window.has_room(true);
    let effects = window.find();
    assert!(matches!(effects.as_slice(), [DupsEffect::Find(_)]));
    window.told(Ok(table_of(dups)));
    window
}

fn shown(window: &Duplicates) -> Vec<String> {
    lines(window.table().expect("a table"))
}

#[test]
fn a_group_has_a_line_of_its_own_over_its_files() {
    let table = table_of(five());
    assert_eq!(
        lines(&table),
        [
            "0 of 3, 200",
            "a/1",
            "b/deep/1",
            "b/1",
            "0 of 2, 100",
            "a/2",
            "b/2"
        ]
    );
    let sums = Sums {
        groups: 2,
        files: 5,
        spare: 300,
        going: 0,
        going_bytes: 0,
    };
    assert_eq!(table.sums(), sums);
    assert_eq!(table.current(), Some(0));
    assert!(table_of(dups(Vec::new())).current().is_none());
}

#[test]
fn the_keys_go_by_lines_by_pages_and_by_groups() {
    let mut table = table_of(five());
    let mut goes = |way| {
        table.go(way, 3);
        table.current().expect("a line")
    };
    assert_eq!(goes(Way::Up), 0);
    assert_eq!(goes(Way::Down), 1);
    assert_eq!(goes(Way::GroupAfter), 4);
    assert_eq!(goes(Way::GroupAfter), 6);
    assert_eq!(goes(Way::GroupBefore), 4);
    assert_eq!(goes(Way::GroupBefore), 0);
    assert_eq!(goes(Way::PageDown), 3);
    assert_eq!(goes(Way::PageDown), 6);
    assert_eq!(goes(Way::Down), 6);
    assert_eq!(goes(Way::PageUp), 3);
    assert_eq!(goes(Way::Bottom), 6);
    assert_eq!(goes(Way::Top), 0);
}

#[test]
fn one_file_of_each_group_stays_whatever_is_chosen() {
    let mut table = table_of(five());
    assert!(table.toggle(1) && table.toggle(3));
    assert_eq!(
        lines(&table)[..4],
        ["2 of 3, 200", "-a/1", "b/deep/1", "-b/1"]
    );
    let (sums, look) = (table.sums(), table.looks());
    assert_eq!((sums.going, sums.going_bytes), (2, 200));
    assert!(!table.toggle(2), "the last one goes");
    assert_eq!((table.sums(), table.looks()), (sums, look));
    // The box of the group lets them stay, and then all but the first go.
    assert!(table.toggle(0));
    assert_eq!(table.sums().going, 0);
    assert!(table.toggle(0) && table.toggle(4));
    assert_eq!(
        lines(&table),
        [
            "2 of 3, 200",
            "a/1",
            "-b/deep/1",
            "-b/1",
            "1 of 2, 100",
            "a/2",
            "-b/2"
        ]
    );
    table.keep_alone(3);
    assert_eq!(
        lines(&table)[..4],
        ["2 of 3, 200", "-a/1", "-b/deep/1", "b/1"]
    );
    table.keep_all();
    assert_eq!(table.sums().going, 0);
}

#[test]
fn a_rule_chooses_in_every_group() {
    let mut table = table_of(five());
    assert_eq!(table.keep(&Keep::Oldest), 3);
    assert_eq!(
        lines(&table),
        [
            "2 of 3, 200",
            "-a/1",
            "b/deep/1",
            "-b/1",
            "1 of 2, 100",
            "a/2",
            "-b/2"
        ]
    );
    table.keep(&Keep::Newest);
    assert_eq!(lines(&table)[1..4], ["a/1", "-b/deep/1", "-b/1"]);
    // What is in the folder stays, more than one too.
    assert_eq!(table.keep(&Keep::In(at("b"))), 2);
    assert_eq!(lines(&table)[1..4], ["-a/1", "b/deep/1", "b/1"]);
    // A rule goes by what is still there.
    let items = trashed(&["b/deep/1"]);
    assert!(table.follow(&did(UndoRecord::Trashed { items })));
    table.keep(&Keep::Oldest);
    assert_eq!(lines(&table)[..3], ["1 of 2, 100", "-a/1", "b/1"]);
}

/// The files that go for each that stays, as a job is told.
fn thinned(table: &Table, act: DedupeAct) -> Vec<(VPath, Vec<VPath>)> {
    let Asked::Thin { act: asked, alike } = table.chosen().thin(act) else {
        panic!("another job");
    };
    assert_eq!(asked, act);
    let ways = |alike: Alike| {
        let go = alike.go.into_iter().map(|go| go.path);
        (alike.keep.path, go.collect())
    };
    alike.into_iter().map(ways).collect()
}

#[test]
fn a_job_is_told_which_file_stays_in_the_place_of_which() {
    let mut table = table_of(five());
    table.keep(&Keep::Oldest);
    let wanted = vec![
        (at("b/deep/1"), vec![at("a/1"), at("b/1")]),
        (at("a/2"), vec![at("b/2")]),
    ];
    assert_eq!(thinned(&table, DedupeAct::Trash), wanted);
    assert_eq!(thinned(&table, DedupeAct::Link), wanted);
    assert_eq!(table.reach(DedupeAct::Link), (3, 300, 0));
    // Each is told as it was found.
    let Asked::Thin { alike, .. } = table.chosen().thin(DedupeAct::Trash) else {
        panic!("another job");
    };
    let (kept, was) = (&alike[0].keep, file("b/deep/1", 1, 1));
    assert_eq!(
        (kept.size, kept.modified, kept.is_dir),
        (100, was.modified, false)
    );
    assert_eq!(
        kept.identity,
        was.identity.map(|(volume, id)| (volume.0, id.0))
    );
}

#[test]
fn a_hard_link_is_to_a_file_of_its_own_disk() {
    let files = vec![
        file("a/1", 1, 1),
        file("b/1", 2, 2),
        file("a/x", 3, 1),
        file("b/x", 4, 2),
        file("b/y", 5, 3),
    ];
    let mut table = table_of(dups(vec![files]));
    for line in [3, 4, 5] {
        assert!(table.toggle(line));
    }
    assert_eq!(
        thinned(&table, DedupeAct::Link),
        [(at("a/1"), vec![at("a/x")]), (at("b/1"), vec![at("b/x")])]
    );
    assert_eq!(table.reach(DedupeAct::Link), (2, 200, 1));
    assert_eq!(table.reach(DedupeAct::Trash), (3, 300, 0));
}

#[test]
fn what_has_no_trash_stays_where_it_is() {
    let trash = |path: &VPath| path.starts_with(&at("a"));
    let mut table = Table::new(five(), By::Content, &trash);
    table.keep(&Keep::Newest);
    assert_eq!(table.reach(DedupeAct::Trash), (0, 0, 3));
    assert!(table.chosen().thin(DedupeAct::Trash).is_empty());
    table.keep(&Keep::In(at("b")));
    assert_eq!(table.reach(DedupeAct::Trash), (2, 200, 0));
    // They can be moved all the same, but for what is there already.
    table.keep(&Keep::Newest);
    let Asked::Move(items) = table.chosen().moves(&at("b")) else {
        panic!("another job");
    };
    let ways: Vec<_> = items
        .into_iter()
        .map(|item| (item.source, item.target))
        .collect();
    assert_eq!(ways, [(at("b/deep/1"), at("b/1"))]);
}

#[test]
fn what_a_job_took_away_is_in_the_table_no_longer() {
    let mut table = table_of(five());
    table.keep(&Keep::Oldest);
    table.go_to(6);
    let shape = table.looks().0;
    let record = UndoRecord::Trashed {
        items: trashed(&["a/1", "b/1", "other"]),
    };
    assert!(table.follow(&did(record.clone())));
    // One alone is no duplicate; the keys stay on the file they were on.
    assert_eq!(lines(&table), ["1 of 2, 100", "a/2", "-b/2"]);
    assert_eq!(table.current(), Some(2));
    assert_ne!(table.looks().0, shape);
    assert_eq!(table.sums().going, 1);
    assert!(!table.follow(&did(record.clone())), "nothing is new");
    // They are back, and none of them is chosen.
    let items = trashed(&["a/1", "b/1"]);
    assert!(table.follow(&did(UndoRecord::Restored { items })));
    assert_eq!(
        lines(&table),
        [
            "0 of 3, 200",
            "a/1",
            "b/deep/1",
            "b/1",
            "1 of 2, 100",
            "a/2",
            "-b/2"
        ]
    );
    assert_eq!(table.current(), Some(6));
    let elsewhere = trashed(&["elsewhere"]);
    assert!(!table.follow(&did(UndoRecord::Trashed { items: elsewhere })));
    // Also when there was no line left to be on.
    let all = ["a/1", "b/deep/1", "a/2"];
    let items = trashed(&all);
    assert!(table.follow(&did(UndoRecord::Trashed { items })));
    assert_eq!((table.len(), table.current()), (0, None));
    let items = trashed(&all);
    assert!(table.follow(&did(UndoRecord::Restored { items })));
    assert_eq!((table.len(), table.current()), (7, Some(0)));
}

/// Another file with the name of one that went was never compared.
#[test]
fn another_file_with_the_name_of_one_that_went_is_not_that_one() {
    let three = ["0 of 2, 100", "b/deep/1", "b/1"];
    let renamed = |from: &str, to: &str| {
        did(UndoRecord::Renamed {
            from: at(from),
            to: at(to),
        })
    };
    let mut table = table_of(five());
    let items = trashed(&["a/1"]);
    assert!(table.follow(&did(UndoRecord::Trashed { items })));
    assert!(!table.follow(&renamed("c/other", "a/1")));
    assert_eq!(lines(&table)[..3], three);
    // Nor when it goes again; the one that went still comes back.
    assert!(!table.follow(&renamed("a/1", "c/other")));
    let items = trashed(&["a/1"]);
    assert!(table.follow(&did(UndoRecord::Restored { items })));
    assert_eq!(lines(&table)[..2], ["0 of 3, 200", "a/1"]);
    // The trash may have had another of the name since, and tells where it had each.
    let kept = |place: &str| {
        let mut items = trashed(&["a/1"]);
        items[0].location = Some(at(place));
        items
    };
    let items = kept("trash/1");
    assert!(table.follow(&did(UndoRecord::Trashed { items })));
    let items = kept("trash/1.2");
    assert!(!table.follow(&did(UndoRecord::Restored { items })));
    let items = kept("trash/1");
    assert!(table.follow(&did(UndoRecord::Restored { items })));
    // A file that a job moved comes back from where it went, by whatever way.
    assert!(table.follow(&renamed("a/1", "c/1")));
    assert!(!table.follow(&renamed("d/1", "a/1")));
    assert!(!table.follow(&renamed("a/1", "d/1")));
    assert!(!table.follow(&renamed("c/1", "e/1")));
    let items = trashed(&["e/1"]);
    assert!(!table.follow(&did(UndoRecord::Trashed { items })));
    assert_eq!(lines(&table)[..3], three);
    let items = trashed(&["e/1"]);
    assert!(!table.follow(&did(UndoRecord::Restored { items })));
    assert!(table.follow(&renamed("e/1", "a/1")));
    assert_eq!(lines(&table)[..2], ["0 of 3, 200", "a/1"]);
}

/// The names that a gathering in one folder gives may be those of files that went from there.
#[test]
fn a_file_of_another_group_does_not_take_the_place_of_one_that_went() {
    let mut table = table_of(dups(vec![
        vec![file("a/1", 1, 1), file("b/1", 1, 1), file("c/1", 1, 1)],
        vec![file("x/1", 1, 1), file("y/1", 1, 1)],
    ]));
    let items = trashed(&["a/1"]);
    table.follow(&did(UndoRecord::Trashed { items }));
    let there = vec![MovedItem {
        from: at("x/1"),
        to: at("a/1"),
    }];
    table.follow(&did(UndoRecord::RenamedMany { items: there }));
    assert_eq!(lines(&table), ["0 of 2, 100", "b/1", "c/1"]);
    let back = vec![MovedItem {
        from: at("a/1"),
        to: at("x/1"),
    }];
    table.follow(&did(UndoRecord::RenamedMany { items: back }));
    assert_eq!(
        lines(&table),
        ["0 of 2, 100", "b/1", "c/1", "0 of 2, 100", "x/1", "y/1"]
    );
}

fn moved(ways: &[(&str, &str)]) -> JobReport {
    let ways = ways.iter().map(|(from, to)| MovedItem {
        from: at(from),
        to: at(to),
    });
    did(UndoRecord::Moved {
        moves: ways.collect(),
        created_dirs: Vec::new(),
        removed_dirs: Vec::new(),
        overwritten: 0,
        copied_dirs: Vec::new(),
    })
}

/// A job tells of the folder that went, and not of what was in it.
#[test]
fn files_of_a_folder_that_went_leave_the_table() {
    let mut table = table_of(five());
    let all = lines(&table);
    let items = trashed(&["b"]);
    assert!(table.follow(&did(UndoRecord::Trashed { items })));
    assert!(table.is_empty(), "{:?}", lines(&table));
    let items = trashed(&["b"]);
    assert!(table.follow(&did(UndoRecord::Restored { items })));
    assert_eq!(lines(&table), all);
    // One in the folder that moves goes first, and is not in it any more when that comes back.
    assert!(table.follow(&moved(&[("b/deep", "c/deep")])));
    assert_eq!(lines(&table)[..3], ["0 of 2, 100", "a/1", "b/1"]);
    assert!(table.follow(&moved(&[("b", "d/b")])));
    assert!(table.is_empty());
    assert!(table.follow(&moved(&[("d/b", "b")])));
    assert_eq!(lines(&table)[..3], ["0 of 2, 100", "a/1", "b/1"]);
    assert!(table.follow(&moved(&[("c/deep/1", "b/deep/1")])));
    assert_eq!(lines(&table), all);
    // A folder whose name only begins like that of another is another.
    let items = trashed(&["b/dee", "b/1x", "a/"]);
    let others = items[..2].to_vec();
    assert!(!table.follow(&did(UndoRecord::Trashed { items: others })));
    assert!(table.follow(&did(UndoRecord::Trashed { items })));
}

/// Names are made anew in the folder that one of the others made anew.
#[test]
fn a_file_and_its_folder_get_other_names_at_once() {
    let mut table = table_of(five());
    let all = lines(&table);
    let items = [("b/deep", "b/low"), ("b/deep/1", "b/deep/2")];
    let items = items.map(|(from, to)| MovedItem {
        from: at(from),
        to: at(to),
    });
    let items = items.to_vec();
    assert!(table.follow(&did(UndoRecord::RenamedMany { items })));
    assert_eq!(lines(&table)[..3], ["0 of 2, 100", "a/1", "b/1"]);
    assert!(table.follow(&moved(&[("b/low/2", "b/deep/1")])));
    assert_eq!(lines(&table), all);
}

/// A job keeps no time from before 1970, and so may not be told one: it would take the file for another.
#[test]
fn a_file_from_before_1970_is_told_without_its_time() {
    let mut old = file("a/1", 1, 1);
    old.modified = SystemTime::UNIX_EPOCH.checked_sub(Duration::from_secs(1));
    let mut table = table_of(dups(vec![vec![old, file("b/1", 1, 1)]]));
    table.keep(&Keep::In(at("a")));
    let Asked::Thin { alike, .. } = table.chosen().thin(DedupeAct::Trash) else {
        panic!("another job");
    };
    assert_eq!(alike[0].keep.modified, None);
    assert_eq!(alike[0].go[0].modified, file("b/1", 1, 1).modified);
}

/// When the file that stays goes by another job, one of those that were to go stays in its place.
#[test]
fn one_stays_also_when_the_one_that_was_to_stay_went() {
    let mut table = table_of(five());
    table.keep(&Keep::Oldest);
    assert_eq!(
        lines(&table)[..4],
        ["2 of 3, 200", "-a/1", "b/deep/1", "-b/1"]
    );
    let items = trashed(&["b/deep/1", "a/2"]);
    table.follow(&did(UndoRecord::Trashed { items }));
    assert_eq!(lines(&table), ["1 of 2, 100", "a/1", "-b/1"]);
    // The one left of a group has no line, and does not go either.
    let Asked::Move(items) = table.chosen().moves(&at("c")) else {
        panic!("another job");
    };
    let sources: Vec<_> = items.into_iter().map(|item| item.source).collect();
    assert_eq!(sources, [at("b/1")]);
}

#[test]
fn a_file_that_went_does_not_come_back_chosen() {
    let mut table = table_of(five());
    let items = trashed(&["a/1"]);
    table.follow(&did(UndoRecord::Trashed {
        items: items.clone(),
    }));
    table.keep_alone(1);
    assert_eq!(lines(&table)[..3], ["1 of 2, 100", "b/deep/1", "-b/1"]);
    table.follow(&did(UndoRecord::Restored { items }));
    assert_eq!(
        lines(&table)[..4],
        ["1 of 3, 200", "a/1", "b/deep/1", "-b/1"]
    );
}

/// Whether two files are on one volume is not known without its number.
#[test]
fn files_of_a_volume_that_is_not_known_make_no_links() {
    let mut files = vec![file("a/1", 1, 1), file("b/1", 2, 1)];
    for file in &mut files {
        file.identity = None;
    }
    let mut table = table_of(dups(vec![files]));
    table.keep(&Keep::Oldest);
    assert_eq!(table.reach(DedupeAct::Link), (0, 0, 1));
    assert!(table.chosen().thin(DedupeAct::Link).is_empty());
}

/// A folder may have another volume in it, whose files have another trash, or none.
#[test]
fn each_volume_in_a_folder_is_asked_for_its_trash() {
    let trash = |path: &VPath| !path.starts_with(&at("a/usb"));
    let files = vec![file("a/1", 1, 1), file("a/2", 2, 1), file("a/usb/1", 3, 2)];
    let mut table = Table::new(dups(vec![files]), By::Content, &trash);
    table.keep(&Keep::Oldest);
    assert_eq!(table.reach(DedupeAct::Trash), (1, 100, 1));
}

#[test]
fn the_folders_and_the_terms_are_chosen_before_the_search() {
    let mut window = Duplicates::new(vec![at("a"), at("a")]);
    assert_eq!(
        window.terms(),
        &Terms {
            folders: vec![at("a")],
            by: By::Content,
            least: 1,
            everything: false,
        }
    );
    window.add(vec![at("b"), at("a"), at("b")]);
    assert_eq!(window.terms().folders, [at("a"), at("b")]);
    window.remove(0);
    window.remove(7);
    assert_eq!(window.terms().folders, [at("b")]);
    window.remove(0);
    assert!(!window.can_find() && window.find().is_empty());
    assert_eq!(
        words::dups_message(&window).as_deref(),
        Some("찾아볼 폴더를 더하세요")
    );
    window.add(vec![at("a")]);
    window.find_by(By::Name);
    window.leave_out_below(LEAST[3]);
    window.look_everywhere(true);
    let [DupsEffect::Find(terms)] = &window.find()[..] else {
        panic!("no search");
    };
    assert_eq!(terms, window.terms());
    assert_eq!(
        (terms.by, terms.least, terms.everything),
        (By::Name, 1 << 20, true)
    );
}

#[test]
fn a_search_under_way_can_be_stopped_and_nothing_else_changes_then() {
    let mut window = Duplicates::new(vec![at("a")]);
    window.find();
    assert!(window.is_busy() && window.can_stop() && !window.can_find());
    window.add(vec![at("b")]);
    assert_eq!(window.note(), Some(Note::Busy));
    window.find_by(By::Name);
    window.remove(0);
    assert_eq!(window.terms(), Duplicates::new(vec![at("a")]).terms());
    // The folder is there already: there is nothing to say.
    window.note_seen();
    window.add(vec![at("a")]);
    assert_eq!(window.note(), None);
    window.stage(Stage::Comparing {
        files: 1200,
        of: 3000,
        bytes: 1,
        of_bytes: 2,
    });
    let Now::Finding(stage) = window.now() else {
        panic!("no search");
    };
    assert_eq!(words::dups_stage(*stage), "내용을 비교하는 중… 1,200/3,000");
    // Esc stops it, and then it closes the window.
    assert!(matches!(window.key(Key::Back, 9)[..], [DupsEffect::Stop]));
    assert_eq!(
        words::dups_message(&window).as_deref(),
        Some("찾기를 중지했습니다")
    );
    // What comes late is not looked at.
    window.told(Ok(table_of(five())));
    assert!(window.table().is_none());
    assert!(matches!(window.key(Key::Back, 9)[..], [DupsEffect::Close]));
}

#[test]
fn what_was_found_stays_until_another_search_ends() {
    let mut window = found(five());
    let looks = window.looks();
    window.find();
    window.stop();
    assert_eq!(
        (window.note(), window.looks()),
        (Some(Note::Stopped), looks)
    );
    assert!(window.can_change() && !window.is_outdated());
    window.find_by(By::Name);
    assert!(window.is_outdated());
    let (a, b) = (at("a"), at("b"));
    assert_eq!(window.found_in(), [(&a, &a), (&b, &b)]);
    window.find_by(By::Content);
    assert!(!window.is_outdated());
    window.find();
    window.told(Err(Refused::TooMany));
    assert!(window.table().is_none() && window.found_in().is_empty());
    assert_ne!(window.looks().0, looks.0);
    let says = words::dups_message(&window).expect("why");
    assert!(says.contains("1,000,000"), "{says}");
    // Why there is none is of the terms before.
    window.leave_out_below(0);
    assert!(matches!(window.now(), Now::Still));
}

#[test]
fn it_asks_before_anything_happens() {
    let mut window = found(five());
    window.ask(Act::Trash);
    assert_eq!(
        (window.note(), window.question()),
        (Some(Note::NothingToDo), None)
    );
    window.keep(&Keep::Oldest);
    assert_eq!(window.note(), Some(Note::Chosen(3)));
    window.key(Key::Trash, 9);
    let question = window.question().expect("a question").clone();
    assert_eq!((question.files, question.bytes, question.left), (3, 300, 0));
    let (title, says, button) = words::dups_question(&question, Os::Windows);
    assert_eq!(title, "3개(300 바이트)를 휴지통으로 보낼까요?");
    assert_eq!((says.len(), button.as_str()), (1, "휴지통으로 보내기"));
    // Nothing else is done until it is answered.
    assert!(window.key(Key::Find, 9).is_empty() && !window.can_find() && !window.can_act());
    window.press(1, true);
    assert_eq!(shown(&window)[1], "-a/1");
    assert!(window.answered(false).is_empty());
    assert!(window.question().is_none() && window.can_act());

    window.ask(Act::Link);
    let effects = window.answered(true);
    let [
        DupsEffect::Gather {
            chosen,
            act: Act::Link,
        },
    ] = &effects[..]
    else {
        panic!("{effects:?}");
    };
    let asked = chosen.thin(DedupeAct::Link);
    assert!(matches!(window.now(), Now::Gathering(Act::Link)) && window.can_stop());
    let effects = window.gathered(Some(asked.clone()));
    assert!(matches!(&effects[..], [DupsEffect::Submit(job)] if *job == asked));
    assert!(window.is_busy() && !window.can_stop());
    // It did not start.
    window.not_started();
    assert!(window.can_act());
}

#[test]
fn the_question_counts_the_files_that_move() {
    let mut window = found(five());
    window.keep(&Keep::In(at("a")));
    window.ask(Act::Move(at("b")));
    let question = window.question().expect("a question").clone();
    // Two of the three are in it already, though one with that name is not.
    assert_eq!((question.files, question.bytes, question.left), (1, 100, 2));
    let (title, says, _) = words::dups_question(&question, Os::Other);
    let place = crate::format::location_text(&at("b"));
    assert_eq!(
        title,
        format!("1개(100 바이트)를 ‘{place}’ 폴더로 옮길까요?")
    );
    assert_eq!(says[1], "이미 그 폴더에 있는 2개는 그대로 둡니다.");
    let effects = window.answered(true);
    let [DupsEffect::Gather { chosen, .. }] = &effects[..] else {
        panic!("{effects:?}");
    };
    let Asked::Move(items) = chosen.moves(&at("b")) else {
        panic!("another job");
    };
    assert_eq!(items.len(), question.files);
}

#[test]
fn a_move_of_files_that_are_all_there_is_not_asked_about() {
    let mut window = found(five());
    window.keep(&Keep::In(at("b/deep")));
    window.press(1, true);
    assert_eq!(shown(&window)[1..4], ["a/1", "b/deep/1", "-b/1"]);
    window.ask(Act::Move(at("b")));
    assert_eq!(
        (window.note(), window.question()),
        (Some(Note::AllThere), None)
    );
}

/// What a search found is seen anew, also when the keys stay on the file.
#[test]
fn another_search_makes_the_preview_anew() {
    let mut window = found(five());
    window.follow_preview();
    window.previewed(Previewed {
        generation: 1,
        content: PreviewContent::Plain,
    });
    window.find();
    let mut other = five();
    for file in &mut other.groups[0].files {
        file.size = 777;
    }
    window.told(Ok(table_of(other)));
    let effects = window.follow_preview();
    assert!(
        matches!(effects[..], [DupsEffect::Preview(_)]),
        "{effects:?}"
    );
    assert_eq!(window.preview().expect("a preview").entry.size, 777);
    // The same once more is the same.
    window.find();
    let mut other = five();
    for file in &mut other.groups[0].files {
        file.size = 777;
    }
    window.told(Ok(table_of(other)));
    assert!(window.follow_preview().is_empty());
}

/// While it asks, it is the question that is in the way of a folder more.
#[test]
fn it_is_not_busy_while_it_asks() {
    let mut window = found(five());
    window.key(Key::Toggle, 9);
    window.ask(Act::Trash);
    window.add(vec![at("c")]);
    assert!(!window.is_busy() && !window.terms().folders.contains(&at("c")));
    assert_eq!(window.note(), Some(Note::Asked));
}

/// The table under a question may not change: the question is of the files as they were.
#[test]
fn a_job_that_changes_the_table_takes_the_question_away() {
    let mut window = found(five());
    window.keep(&Keep::Oldest);
    window.ask(Act::Trash);
    let elsewhere = trashed(&["elsewhere"]);
    window.job_ended(&did(UndoRecord::Trashed { items: elsewhere }));
    assert!(window.question().is_some());
    let items = trashed(&["a/1"]);
    window.job_ended(&did(UndoRecord::Trashed { items }));
    assert!(window.question().is_none());
    // An answer that comes late begins nothing.
    assert!(window.answered(true).is_empty());
}

/// A second job of the same kind is not the window's own.
#[test]
fn the_window_keeps_to_its_own_job() {
    let mut window = found(five());
    window.keep(&Keep::Oldest);
    window.ask(Act::Trash);
    let table = window.table().expect("a table");
    let asked = table.chosen().thin(DedupeAct::Trash);
    window.answered(true);
    window.gathered(Some(asked.clone()));
    let spec = dedupe(asked);
    window.job_started(&spec, JobId(7));
    window.job_started(&spec, JobId(8));
    assert!(matches!(window.stop()[..], [DupsEffect::Cancel(JobId(7))]));
}

#[test]
fn names_alone_make_no_hard_links_and_say_so() {
    let mut window = Duplicates::new(vec![at("a"), at("b")]);
    window.find_by(By::Name);
    window.find();
    let table = Table::new(five(), By::Name, &|_| true);
    window.told(Ok(table));
    window.keep(&Keep::Newest);
    assert!(window.can_act() && !window.can_link());
    window.ask(Act::Link);
    assert_eq!(
        (window.note(), window.question()),
        (Some(Note::NoLinks), None)
    );
    window.ask(Act::Trash);
    let question = window.question().expect("a question");
    let (_, says, _) = words::dups_question(question, Os::MacOs);
    assert!(says[0].starts_with("내용을 비교하지 않고"), "{says:?}");
}

fn dedupe(asked: Asked) -> JobSpec {
    let Asked::Thin { act, alike } = asked else {
        panic!("another job");
    };
    JobSpec::Dedupe(Box::new(rf_jobs::DedupeSpec {
        alike,
        act,
        errors: ErrorPolicy::Continue,
        resumed: false,
    }))
}

#[test]
fn it_follows_its_job_and_what_that_took_away_leaves_the_table() {
    let mut window = found(five());
    window.keep(&Keep::Oldest);
    window.ask(Act::Trash);
    let asked = window
        .table()
        .expect("a table")
        .chosen()
        .thin(DedupeAct::Trash);
    window.answered(true);
    window.gathered(Some(asked.clone()));
    let spec = dedupe(asked);
    // Another job that starts meanwhile is not its own.
    let other = JobSpec::RestoreFromTrash { items: Vec::new() };
    window.job_started(&other, JobId(3));
    assert!(!window.can_stop());
    window.job_started(&spec, JobId(7));
    window.job_goes_on(JobId(3), 0.9);
    window.job_goes_on(JobId(7), 0.5);
    let says = words::dups_foot(window.now(), window.table().map(Table::sums));
    assert_eq!(says, "휴지통으로 보내는 중… 50%");
    window.job_is(JobId(7), JobState::Paused);
    let says = words::dups_foot(window.now(), None);
    assert_eq!(says, "작업이 일시정지되어 있습니다");
    // Esc closes the window, and the job goes on.
    assert!(matches!(window.key(Key::Back, 9)[..], [DupsEffect::Close]));
    assert!(matches!(window.stop()[..], [DupsEffect::Cancel(JobId(7))]));

    let mut report = JobReport::new(JobId(7), &spec);
    report.outcome = Outcome::Completed;
    report.undo = Some(UndoRecord::Trashed {
        items: trashed(&["a/1", "b/1", "b/2"]),
    });
    window.job_ended(&report);
    assert_eq!(window.note(), Some(Note::Done));
    assert!(shown(&window).is_empty() && window.can_change() && !window.can_act());
    let says = words::dups_message(&window);
    assert_eq!(says.as_deref(), Some("남은 중복 파일이 없습니다"));
    // It is undone in the main window.
    let mut undone = JobReport::new(JobId(8), &other);
    undone.outcome = Outcome::Completed;
    undone.undo = Some(UndoRecord::Restored {
        items: trashed(&["a/1", "b/1", "b/2"]),
    });
    window.job_ended(&undone);
    assert_eq!(shown(&window).len(), 7);
    assert_eq!(window.note(), Some(Note::Done), "that job is not its own");
}

#[test]
fn the_preview_follows_the_keys_and_downloads_nothing() {
    let mut files = five();
    files.groups[0].files[1].online = true;
    let mut window = found(files);
    let asked = |effects: &[DupsEffect]| match effects {
        [DupsEffect::Preview(request)] => Some((request.path.clone(), request.generation)),
        [] | [DupsEffect::StopPreview] => None,
        _ => panic!("{effects:?}"),
    };
    // The head of a group shows the first of it.
    assert_eq!(asked(&window.follow_preview()), Some((at("a/1"), 1)));
    window.key(Key::Move(Way::Down), 9);
    assert!(window.follow_preview().is_empty(), "it is the same file");
    window.key(Key::Move(Way::Down), 9);
    assert!(matches!(
        window.follow_preview()[..],
        [DupsEffect::StopPreview]
    ));
    let content = window.preview().expect("a preview").content;
    assert_eq!(content, Some(&PreviewContent::OnlineOnly));
    window.key(Key::Move(Way::Down), 9);
    assert_eq!(asked(&window.follow_preview()), Some((at("b/1"), 3)));
    // What was made for another file is not shown.
    let made = |generation| Previewed {
        generation,
        content: PreviewContent::Plain,
    };
    window.previewed(made(1));
    assert_eq!(window.preview().expect("a preview").content, None);
    window.previewed(made(3));
    let content = window.preview().expect("a preview").content;
    assert_eq!(content, Some(&PreviewContent::Plain));
    window.has_room(false);
    assert!(window.follow_preview().is_empty() && window.preview().is_none());
}

/// The picture of a video comes after what is said of it.
#[test]
fn a_video_shows_a_picture_once_there_is_one() {
    let mut window = found(five());
    window.follow_preview();
    let previewed = Previewed {
        generation: 1,
        content: PreviewContent::Media(Box::new(MediaPreview {
            kind: MediaKind::Video,
            about: Media::default(),
            still: None,
        })),
    };
    let effects = window.previewed(previewed);
    let [DupsEffect::Preview(request)] = &effects[..] else {
        panic!("{effects:?}");
    };
    assert_eq!((request.ask, request.generation), (Ask::Still, 1));
    // The system could make none.
    window.previewed(Previewed {
        generation: 1,
        content: PreviewContent::Plain,
    });
    let content = window.preview().expect("a preview").content;
    assert!(matches!(content, Some(PreviewContent::Media(_))));
}

#[test]
fn the_words_say_what_was_found_and_what_was_not_looked_at() {
    let table = table_of(five());
    let Some(Line::Head(head)) = table.line(0) else {
        panic!("no head");
    };
    let says = [By::Content, By::NameAndSize, By::Name].map(|by| words::dups_head(&head, by));
    assert_eq!(
        says,
        [
            "3개 · 하나에 100 바이트 · 200 바이트 줄일 수 있음",
            "1 · 3개 · 하나에 100 바이트 · 200 바이트 줄일 수 있음",
            "1 · 3개",
        ]
    );
    let foot = words::dups_foot(&Now::Still, Some(table.sums()));
    assert_eq!(foot, "묶음 2개, 파일 5개 · 300 바이트 줄일 수 있음");
    let missed = Missed {
        folders: 1,
        files: 0,
        changing: 2,
        online: 1200,
        some: Vec::new(),
    };
    assert_eq!(
        words::dups_missed(&missed),
        "읽지 못한 폴더 1개 · 찾는 동안 바뀐 파일 2개 · 온라인에만 있어 비교하지 않은 파일 1,200개"
    );
    assert_eq!(words::dups_missed(&Missed::default()), "");
    let one = words::dups_missed_one("/x", ErrorKind::PermissionDenied);
    assert!(one.starts_with("/x: ") && one.len() > 6, "{one}");
    assert_eq!(words::dups_least(LEAST[2]), "100 KB 이상만");
}

#[test]
fn a_place_too_long_for_its_column_keeps_its_end() {
    let place = "/home/user/사진/2026/여행";
    // A syllable takes two cells.
    assert_eq!(words::dups_place(place, 25), place);
    assert_eq!(words::dups_place(place, 24), "/…/user/사진/2026/여행");
    assert_eq!(words::dups_place(place, 12), "/…/2026/여행");
    // The last folder stays, whatever the room.
    assert_eq!(words::dups_place(place, 3), "/…/여행");
    assert_eq!(words::dups_place(r"C:\사진\여행", 0), r"C:\…\여행");
    assert_eq!(words::dups_place("/", 0), "/");
}
