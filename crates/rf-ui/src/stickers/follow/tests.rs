use std::time::{Duration, SystemTime};

use rf_core::{Error, FileId};
use rf_jobs::{
    CopiedBy, CreateKind, CreatedItem, DeleteMethod, DeleteSpec, ErrorPolicy, HistoryOrder, JobId,
    JobSpec, MovedItem, Outcome, Resumes, Stage, SyncedBy, TransferItem, TransferMode,
    TransferOptions, TransferSpec, TrashedItem, UndoRecord,
};
use rf_vfs::{NameFolding, TrashItem, TrashStamp};

use super::super::disks::DiskSeen;
use super::super::file::to_text;
use super::super::meet::Met;
use super::super::past::{Past, Said};
use super::super::tests::{add, at, give, items, label_at, tag, whole};
use super::super::{Change, Label, LabelChange, Proof, Used};
use super::*;

/// The disk `id` with its root at `root`.
fn disk(id: &str, root: &str) -> DiskSeen {
    DiskSeen::new(Some(id.to_owned()), at(root), true)
}

/// Labels for the items of `labels`, each a path: a folder when it ends in `/`. They were looked at, and are
/// on the disks `disks`.
fn known(disks: &[DiskSeen], labels: &[(&str, Label)]) -> Stickers {
    let mut all = Stickers::default();
    for disk in disks {
        all.disk_seen(disk);
    }
    for (path, label) in labels {
        label_it(&mut all, path, *label);
    }
    prove(&mut all, labels.iter().map(|(path, _)| *path));
    all
}

fn label_it(all: &mut Stickers, path: &str, label: Label) {
    let (folder, name) = in_folder(path);
    let changed = all.change(&items(folder, &[&name]), &give(label));
    assert_eq!(changed.items, 1, "{path}");
}

/// The folder that `path` is in, and its name there.
fn in_folder(path: &str) -> (&str, String) {
    let end = if path.ends_with('/') { "/" } else { "" };
    let path = path.trim_end_matches('/');
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    (folder, format!("{name}{end}"))
}

/// A worker has looked at the items at `paths`.
fn prove<'a>(all: &mut Stickers, paths: impl Iterator<Item = &'a str>) {
    let met = paths.enumerate().map(|(number, path)| Met::Renewed {
        path: at(path),
        proof: proof(number),
        as_of: None,
    });
    all.meet_them(met.collect());
    assert!(all.unasked.is_empty(), "{:?}", all.unasked);
}

fn proof(number: usize) -> Proof {
    Proof {
        file: Some(FileId(number as u128 + 1)),
        made: Some(SystemTime::UNIX_EPOCH),
    }
}

fn proof_at(all: &Stickers, path: &str) -> Option<Proof> {
    let (folder, name) = in_folder(path);
    let folder = all.folder(&at(folder))?;
    folder.get(name.trim_end_matches('/').as_ref())?.proof
}

/// The one disk of most tests.
fn one() -> [DiskSeen; 1] {
    [disk("one", "")]
}

/// A job started after all labels were given, whatever the clock of the system tells apart.
fn later() -> SystemTime {
    SystemTime::now() + Duration::from_secs(3_600)
}

/// The report of a job that did `spec` and left `undo`.
fn report(spec: &JobSpec, undo: Option<UndoRecord>) -> JobReport {
    let mut report = JobReport::new(JobId::generate(), spec);
    report.started = later();
    report.undo = undo;
    report
}

/// The report of a job of any kind that left `undo`: what it was asked for does not count.
fn left(undo: UndoRecord) -> JobReport {
    let spec = JobSpec::Create {
        parent: at("any"),
        name: "name".into(),
        kind: CreateKind::File,
    };
    report(&spec, Some(undo))
}

/// The report of the undo of `done`, which left `undo`.
fn undone(done: &JobReport, undo: UndoRecord) -> JobReport {
    let record = done.undo.clone().expect("a job to undo");
    report(&JobSpec::Undo(record), Some(undo))
}

fn pair(from: &str, to: &str) -> MovedItem {
    MovedItem {
        from: at(from),
        to: at(to),
    }
}

/// A move of `moves` that replaced nothing: it made the folders `made`, each for one of the source, and
/// removed the folders `gone`.
fn a_move(moves: &[(&str, &str)], made: &[(&str, &str)], gone: &[&str]) -> UndoRecord {
    UndoRecord::Moved {
        moves: moves.iter().map(|(from, to)| pair(from, to)).collect(),
        created_dirs: made.iter().map(|(_, to)| at(to)).collect(),
        removed_dirs: gone.iter().map(|dir| at(dir)).collect(),
        overwritten: 0,
        copied_dirs: made.iter().map(|(from, to)| pair(from, to)).collect(),
    }
}

fn renamed(from: &str, to: &str) -> UndoRecord {
    UndoRecord::Renamed {
        from: at(from),
        to: at(to),
    }
}

fn copied(paths: &[&str]) -> UndoRecord {
    let created = paths.iter().map(|path| CreatedItem {
        path: at(path),
        is_dir: path.ends_with('/'),
        size: 0,
        modified: None,
        identity: None,
    });
    UndoRecord::Copied {
        created: created.collect(),
        overwritten: 0,
        at: None,
        by: CopiedBy::Copy,
    }
}

/// Where the trash of the tests has the item `name`.
fn in_trash(name: &str) -> VPath {
    at("Trash/files").join(name).expect("a name")
}

fn stamp(file: u128) -> TrashStamp {
    TrashStamp {
        identity: Some((1, file)),
        changed: None,
        size: None,
        record: None,
    }
}

/// The item that was at `path` is `name` in the trash, with the number `file`.
fn trashed_as(path: &str, name: &str, file: u128) -> TrashedItem {
    TrashedItem {
        original: at(path),
        location: Some(in_trash(name)),
        stamp: Some(stamp(file)),
    }
}

/// The items `gone`, each a path and its name in the trash, went there.
fn to_trash(gone: &[(&str, &str)]) -> JobReport {
    let paths = gone.iter().map(|(path, _)| at(path)).collect();
    let items = gone.iter().map(|(path, name)| trashed_as(path, name, 7));
    report(
        &delete(paths, DeleteMethod::Trash),
        Some(UndoRecord::Trashed {
            items: items.collect(),
        }),
    )
}

fn delete(paths: Vec<VPath>, method: DeleteMethod) -> JobSpec {
    JobSpec::Delete(DeleteSpec {
        paths,
        method,
        errors: ErrorPolicy::default(),
        retried: false,
    })
}

/// The item `name` of the trash as a list of it has it.
fn listed(path: &str, name: &str) -> TrashItem {
    let location = in_trash(name);
    let mut item = TrashItem::at(location.as_local().expect("local").to_owned(), false);
    item.original = at(path).as_local().map(Path::to_owned);
    item.stamp = Some(stamp(7));
    item.deleted = Some(later());
    item
}

/// The item `name` of the trash, which was at `from`, was put back to `to` from the list of the trash.
fn put_back(item: TrashItem, to: &str) -> JobReport {
    let place = TrashedItem {
        original: at(to),
        location: VPath::local(&item.location).ok(),
        stamp: None,
    };
    let to = at(to).as_local().expect("local").to_owned();
    report(
        &JobSpec::RestoreFromTrash {
            items: vec![(item, to)],
        },
        Some(UndoRecord::Restored { items: vec![place] }),
    )
}

/// What the disk says of the item at `path`, which it does not delete.
fn refused(path: &str) -> Error {
    let no = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
    Error::io("delete", at(path), no)
}

fn hidden(all: &Stickers) -> usize {
    all.disks.iter().map(|disk| disk.trashed.len()).sum()
}

/// What is counted is what is there.
fn is_counted(all: &Stickers) {
    let mut used = Used::default();
    for disk in &all.disks {
        for (_, folder) in disk.folders.iter() {
            for (_, item) in folder.items() {
                used.add(&item.sticker);
            }
        }
    }
    assert_eq!(all.used(), used);
}

#[test]
fn a_renamed_folder_takes_all_its_labels() {
    let labels = [
        ("a/docs/", Label::Red),
        ("a/docs/x.txt", Label::Blue),
        ("a/docs/sub/y.txt", Label::Green),
        ("a/docs.txt", Label::Gray),
    ];
    let mut all = known(&one(), &labels);
    let before = all.used();

    let followed = all.follow(&left(renamed("a/docs", "a/papers")));

    assert_eq!(label_at(&all, "a/papers"), Some(Label::Red));
    assert_eq!(label_at(&all, "a/papers/x.txt"), Some(Label::Blue));
    assert_eq!(label_at(&all, "a/papers/sub/y.txt"), Some(Label::Green));
    assert_eq!(label_at(&all, "a/docs.txt"), Some(Label::Gray));
    for path in ["a/docs", "a/docs/x.txt", "a/docs/sub/y.txt"] {
        assert_eq!(label_at(&all, path), None, "{path}");
        assert!(followed.changed.contains(&at(path)), "{path}");
    }
    assert!(followed.changed.contains(&at("a/papers/sub/y.txt")));
    // It is the same file on the same disk, which nobody has to ask again.
    assert_eq!(proof_at(&all, "a/papers/x.txt"), Some(proof(1)));
    assert_eq!(followed.to_prove, []);
    assert_eq!(all.used(), before);
    is_counted(&all);
}

#[test]
fn what_no_job_touched_is_the_same_store() {
    let mut all = known(&one(), &[("a/x.txt", Label::Red)]);
    let serial = (all.serial(), all.text_serial());
    let followed = all.follow(&left(renamed("a/y.txt", "a/z.txt")));
    assert_eq!(followed, Followed::default());
    assert_eq!((all.serial(), all.text_serial()), serial);
}

#[test]
fn a_move_to_another_disk_takes_them_and_asks_for_new_proof() {
    let disks = [disk("one", "disk"), disk("two", "usb")];
    let labels = [
        ("disk/docs/", Label::Red),
        ("disk/docs/x.txt", Label::Blue),
        ("disk/docs/stays.txt", Label::Gray),
    ];
    let mut all = known(&disks, &labels);

    let moved = a_move(
        &[("disk/docs/x.txt", "usb/docs/x.txt")],
        &[("disk/docs", "usb/docs")],
        &["disk/docs"],
    );
    let mut followed = all.follow(&left(moved));

    assert_eq!(label_at(&all, "usb/docs"), Some(Label::Red));
    assert_eq!(label_at(&all, "usb/docs/x.txt"), Some(Label::Blue));
    assert_eq!(label_at(&all, "disk/docs"), None);
    assert_eq!(label_at(&all, "disk/docs/x.txt"), None);
    assert_eq!(label_at(&all, "disk/docs/stays.txt"), Some(Label::Gray));
    followed.to_prove.sort();
    assert_eq!(followed.to_prove, [at("usb/docs"), at("usb/docs/x.txt")]);
    assert_eq!(proof_at(&all, "usb/docs/x.txt"), None);
    // They come with the stick to another place.
    all.disk_gone(&at("usb"));
    assert_eq!(label_at(&all, "usb/docs"), None);
    is_counted(&all);
}

#[test]
fn what_is_on_no_disk_that_is_known_yet_comes_to_it_with_the_answer() {
    let mut all = known(&[disk("one", "disk")], &[("disk/x.txt", Label::Blue)]);
    let followed = all.follow(&left(a_move(&[("disk/x.txt", "usb/x.txt")], &[], &[])));
    assert_eq!(label_at(&all, "usb/x.txt"), Some(Label::Blue));
    assert_eq!(followed.to_prove, [at("usb/x.txt")]);

    all.disk_seen(&disk("two", "usb"));
    assert_eq!(label_at(&all, "usb/x.txt"), Some(Label::Blue));
    all.disk_gone(&at("usb"));
    assert_eq!(label_at(&all, "usb/x.txt"), None);
}

#[test]
fn two_names_exchanged_exchange_their_labels() {
    let labels = [
        ("a/one.txt", Label::Red),
        ("a/two.txt", Label::Blue),
        ("a/p/", Label::Green),
        ("a/p/in.txt", Label::Gray),
    ];
    let mut all = known(&one(), &labels);
    let many = UndoRecord::RenamedMany {
        items: vec![
            pair("a/one.txt", "a/two.txt"),
            pair("a/two.txt", "a/one.txt"),
            pair("a/p", "a/q"),
            pair("a/q", "a/p"),
            pair("a/p/in.txt", "a/p/out.txt"),
        ],
    };
    all.follow(&left(many));
    assert_eq!(label_at(&all, "a/one.txt"), Some(Label::Blue));
    assert_eq!(label_at(&all, "a/two.txt"), Some(Label::Red));
    assert_eq!(label_at(&all, "a/q"), Some(Label::Green));
    assert_eq!(label_at(&all, "a/p"), None);
    assert_eq!(label_at(&all, "a/q/out.txt"), Some(Label::Gray));
    assert_eq!(proof_at(&all, "a/one.txt"), Some(proof(1)));
    is_counted(&all);
}

#[test]
fn a_name_of_another_case_is_the_same_item() {
    let mut all = known(
        &one(),
        &[("a/x.txt", Label::Red), ("a/x.txt2", Label::Blue)],
    );
    all.follow(&left(renamed("a/x.txt", "a/X.txt")));
    assert_eq!(label_at(&all, "a/X.txt"), Some(Label::Red));
    assert_eq!(label_at(&all, "a/x.txt"), None);

    // The job says a name as the user may have typed it.
    all.follow(&left(renamed("A/x.TXT", "A/y.txt")));
    let same = NameFolding::of(Os::CURRENT).ignores_case();
    assert_eq!(label_at(&all, "a/y.txt"), same.then_some(Label::Red));
    is_counted(&all);
}

/// The disk had told how it spells a name before the job has ended that gave it.
#[test]
fn a_name_that_is_known_by_its_new_spelling_keeps_its_label() {
    let labels = [
        ("a/x.txt", Label::Red),
        ("a/dir/", Label::Blue),
        ("a/dir/in.txt", Label::Green),
    ];
    let all = known(&one(), &labels);
    let is_kept = |done: &JobReport, told: &str| {
        let mut all = all.clone();
        all.follow(done);
        for (path, label) in labels {
            let path = path.trim_end_matches('/');
            assert_eq!(label_at(&all, path), Some(label), "{told}: {path}");
            assert!(proof_at(&all, path).is_some(), "{told}: {path}");
        }
        is_counted(&all);
    };
    let of = |x: &str, dir: &str, told: &str| {
        let both = [(x, "a/x.txt"), (dir, "a/dir")];
        for (from, to) in both {
            is_kept(&left(renamed(from, to)), told);
        }
        is_kept(&left(a_move(&both, &[], &[])), told);
        let items = both.iter().map(|(from, to)| pair(from, to)).collect();
        is_kept(&left(UndoRecord::RenamedMany { items }), told);
    };
    of("a/x.txt", "a/dir", "the same name");
    if NameFolding::of(Os::CURRENT).ignores_case() {
        of("a/X.TXT", "a/Dir", "another case");
    }
}

#[test]
fn a_copy_starts_without() {
    let labels = [
        ("a/x.txt", Label::Red),
        ("a/d/", Label::Red),
        ("a/d/y.txt", Label::Red),
        // Of files that went while the app did not look.
        ("b/x.txt", Label::Gray),
        ("b/d/y.txt", Label::Gray),
    ];
    let mut all = known(&one(), &labels);
    let followed = all.follow(&left(copied(&["b/x.txt", "b/d/"])));
    for path in ["b/x.txt", "b/d", "b/d/y.txt"] {
        assert_eq!(label_at(&all, path), None, "{path}");
    }
    for path in ["a/x.txt", "a/d", "a/d/y.txt"] {
        assert_eq!(label_at(&all, path), Some(Label::Red), "{path}");
    }
    assert_eq!(followed.changed.len(), 2);
    is_counted(&all);
}

#[test]
fn a_file_that_a_copy_replaced_leaves_its_label() {
    let mut all = known(&one(), &[("a/x.txt", Label::Red), ("b/x.txt", Label::Gray)]);
    // The record has what was not there before alone.
    let UndoRecord::Copied { at, by, .. } = copied(&[]) else {
        panic!("a copy");
    };
    let over = UndoRecord::Copied {
        created: Vec::new(),
        overwritten: 1,
        at,
        by,
    };
    all.follow(&left(over));
    assert_eq!(label_at(&all, "b/x.txt"), Some(Label::Gray));
}

#[test]
fn the_one_that_arrives_wins_and_one_without_leaves_the_place() {
    let labels = [
        ("in/a.txt", Label::Red),
        ("out/a.txt", Label::Blue),
        ("out/b.txt", Label::Green),
    ];
    let mut all = known(&one(), &labels);
    all.change(&items("out", &["a.txt"]), &add(&["old"]));
    prove(&mut all, ["out/a.txt"].into_iter());
    let moves = [("in/a.txt", "out/a.txt"), ("in/b.txt", "out/b.txt")];
    let UndoRecord::Moved { moves, .. } = a_move(&moves, &[], &[]) else {
        panic!("a move");
    };
    let over = UndoRecord::Moved {
        moves,
        created_dirs: Vec::new(),
        removed_dirs: Vec::new(),
        overwritten: 2,
        copied_dirs: Vec::new(),
    };
    all.follow(&left(over));
    let arrived = all.at(&at("out/a.txt")).expect("its own");
    assert_eq!((arrived.label, arrived.tags.len()), (Some(Label::Red), 0));
    assert_eq!(label_at(&all, "out/b.txt"), Some(Label::Green));
    assert_eq!(label_at(&all, "in/a.txt"), None);
    is_counted(&all);
}

#[test]
fn one_without_that_comes_to_a_free_place_has_none() {
    // The file that had the label of that place went while the app did not look.
    for record in [
        renamed("a/new.txt", "a/x.txt"),
        a_move(&[("b/new.txt", "a/x.txt")], &[], &[]),
        UndoRecord::Created {
            path: at("a/x.txt"),
            kind: CreateKind::File,
        },
    ] {
        let mut all = known(&one(), &[("a/x.txt", Label::Gray)]);
        all.follow(&left(record));
        assert_eq!(label_at(&all, "a/x.txt"), None);
        is_counted(&all);
    }
}

/// The record of the folders `paths` that a job made.
fn folders_made(paths: &[&str]) -> UndoRecord {
    UndoRecord::FoldersMade {
        at: paths.iter().map(|path| at(path)).collect(),
    }
}

#[test]
fn a_new_folder_has_nothing_of_one_that_was_there_before() {
    // Another program took the first two away while the app did not look. The job passed the third over.
    let labels = [
        ("a/1/", Label::Red),
        ("a/1/x.txt", Label::Blue),
        ("a/2/", Label::Green),
        ("a/3/", Label::Gray),
    ];
    let mut all = known(&one(), &labels);
    let followed = all.follow(&left(folders_made(&["a/1", "a/2"])));
    assert!(followed.changed.contains(&at("a/1")), "{followed:?}");
    for path in ["a/1", "a/1/x.txt", "a/2"] {
        assert_eq!(label_at(&all, path), None, "{path}");
    }
    assert_eq!(label_at(&all, "a/3"), Some(Label::Gray));
    is_counted(&all);
}

#[test]
fn a_label_given_to_a_new_folder_while_others_are_made_stays() {
    let mut all = known(&one(), &[("a/2/", Label::Gray)]);
    let mut done = left(folders_made(&["a/1", "a/2"]));
    done.started = SystemTime::UNIX_EPOCH;
    label_it(&mut all, "a/1/", Label::Red);
    all.follow(&done);
    assert_eq!(label_at(&all, "a/1"), Some(Label::Red));
}

#[test]
fn folders_that_an_undo_took_away_leave_nothing_to_those_made_again() {
    let mut all = known(&one(), &[("a/1/", Label::Red), ("a/2/", Label::Blue)]);
    let done = left(folders_made(&["a/1", "a/2"]));
    // The second was not empty any more.
    let removed = UndoRecord::FoldersRemoved {
        at: vec![at("a/1")],
    };
    let back = undone(&done, removed);
    all.follow(&back);
    assert_eq!(label_at(&all, "a/1"), None);
    assert_eq!(label_at(&all, "a/2"), Some(Label::Blue));
    all.follow(&undone(&back, folders_made(&["a/1"])));
    assert_eq!(label_at(&all, "a/1"), None);
    is_counted(&all);
}

#[test]
fn what_the_user_gave_while_the_job_ran_stays() {
    // It shows in the list before the job has ended.
    let labels = [("a/x.txt", Label::Red), ("b/y.txt", Label::Gray)];
    let mut all = known(&one(), &labels);
    label_it(&mut all, "b/x.txt", Label::Blue);
    let mut moved = left(a_move(
        &[("a/x.txt", "b/x.txt"), ("a/y.txt", "b/y.txt")],
        &[],
        &[],
    ));
    moved.started = SystemTime::UNIX_EPOCH;
    all.follow(&moved);
    assert_eq!(label_at(&all, "b/x.txt"), Some(Label::Blue));
    assert_eq!(label_at(&all, "b/y.txt"), Some(Label::Gray));
    assert_eq!(label_at(&all, "a/x.txt"), None);
    is_counted(&all);
}

/// The user does `change` to the item at `path` in a window, a minute after the job of `done` began.
fn on_the_way(all: &mut Stickers, done: &JobReport, path: &str, change: &Change) {
    all.asked_at(Some(done.started + Duration::from_secs(60)));
    let (folder, name) = in_folder(path);
    let order = HistoryOrder::default();
    let targets = items(folder, &[&name]);
    let (changed, _) = all.change_in_step(&targets, change, Said::Label, order, None);
    assert_eq!(changed.items, 1, "{path}");
    all.asked_at(None);
}

/// Ctrl+Z, or `again` Ctrl+Y, for the labels and tags: the items that it was done to.
fn turn(all: &mut Stickers, again: bool) -> Vec<VPath> {
    let turned = all.turn(again, HistoryOrder::default()).expect("a step");
    turned.paths
}

/// The label and the tags of the item at `path`.
fn worn(all: &Stickers, path: &str) -> (Option<Label>, Vec<String>) {
    let sticker = all.at(&at(path)).cloned().unwrap_or_default();
    let tags = sticker.tags.iter().map(|tag| tag.text().to_owned());
    (sticker.label, tags.collect())
}

/// What [`worn`] gives for the label `label` and the tags `tags`.
fn wears(label: Option<Label>, tags: &[&str]) -> (Option<Label>, Vec<String>) {
    (label, tags.iter().map(|tag| (*tag).to_owned()).collect())
}

fn take_off() -> Change {
    Change {
        label: LabelChange::TakeOff,
        ..Change::default()
    }
}

fn drop_tag(text: &str) -> Change {
    Change {
        drop: vec![tag(text)],
        ..Change::default()
    }
}

/// The file shows at its new place before the job tells of it, with nothing of its own yet: what the user
/// gives it there comes on top of what it brings along.
#[test]
fn what_the_user_gave_on_the_way_takes_nothing_from_what_comes() {
    let mut all = known(&one(), &[("a/y.txt", Label::Blue)]);
    all.change(&items("a", &["x.txt"]), &add(&["trip", "work"]));
    all.change(&items("a", &["y.txt"]), &add(&["trip"]));
    let moves = [("a/x.txt", "b/x.txt"), ("a/y.txt", "b/y.txt")];
    let moved = left(a_move(&moves, &[], &[]));
    on_the_way(&mut all, &moved, "b/x.txt", &give(Label::Red));
    on_the_way(&mut all, &moved, "b/y.txt", &add(&["new"]));
    all.follow(&moved);

    assert_eq!(
        worn(&all, "b/x.txt"),
        wears(Some(Label::Red), &["trip", "work"])
    );
    assert_eq!(
        worn(&all, "b/y.txt"),
        wears(Some(Label::Blue), &["trip", "new"])
    );
    assert_eq!(all.used().items(), 2, "nothing is left at the old places");
    is_counted(&all);

    // An undo takes what the user gave, and leaves what the file had.
    assert_eq!(turn(&mut all, false), [at("b/y.txt")]);
    assert_eq!(worn(&all, "b/y.txt"), wears(Some(Label::Blue), &["trip"]));
    assert_eq!(turn(&mut all, false), [at("b/x.txt")]);
    assert_eq!(worn(&all, "b/x.txt"), wears(None, &["trip", "work"]));
    assert_eq!(turn(&mut all, true), [at("b/x.txt")]);
    assert_eq!(
        worn(&all, "b/x.txt"),
        wears(Some(Label::Red), &["trip", "work"])
    );
    is_counted(&all);

    // All of it goes back with the file, and the undo finds it there.
    let back = a_move(&[("b/x.txt", "a/x.txt")], &[], &[]);
    let mut back = undone(&moved, back);
    back.started += Duration::from_secs(600);
    all.follow(&back);
    assert_eq!(
        worn(&all, "a/x.txt"),
        wears(Some(Label::Red), &["trip", "work"])
    );
    assert_eq!(turn(&mut all, false), [at("a/x.txt")]);
    assert_eq!(worn(&all, "a/x.txt"), wears(None, &["trip", "work"]));
    is_counted(&all);
}

/// What was undone before the job told of it can be done again all the same.
#[test]
fn what_the_user_undid_on_the_way_is_done_again_to_what_came() {
    let mut all = known(&one(), &[("a/x.txt", Label::Blue)]);
    let moved = left(a_move(&[("a/x.txt", "b/x.txt")], &[], &[]));
    on_the_way(&mut all, &moved, "b/x.txt", &add(&["new"]));
    all.asked_at(Some(moved.started + Duration::from_secs(90)));
    assert_eq!(turn(&mut all, false), [at("b/x.txt")]);
    all.asked_at(None);
    all.follow(&moved);
    assert_eq!(worn(&all, "b/x.txt"), wears(Some(Label::Blue), &[]));
    assert_eq!(turn(&mut all, true), [at("b/x.txt")]);
    assert_eq!(worn(&all, "b/x.txt"), wears(Some(Label::Blue), &["new"]));
    is_counted(&all);
}

/// Where the file took the place of another one, the sticker of that one showed until the job told: only what
/// the user has done to it goes to the file that is there now.
#[test]
fn what_the_user_did_to_a_place_goes_to_the_file_that_took_it() {
    let names = ["tag", "label", "off", "drop", "all"];
    let mut all = known(&one(), &[]);
    let old = names.map(|name| format!("{name}.txt"));
    let old: Vec<&str> = old.iter().map(String::as_str).collect();
    for (folder, label, tags) in [
        ("a", Label::Red, ["same", "its"]),
        ("b", Label::Gray, ["same", "old"]),
    ] {
        all.change(&items(folder, &old), &give(label));
        all.change(&items(folder, &old), &add(&tags));
    }
    let moves = old
        .iter()
        .map(|name| pair(&format!("a/{name}"), &format!("b/{name}")));
    let moved = left(UndoRecord::Moved {
        moves: moves.collect(),
        created_dirs: Vec::new(),
        removed_dirs: Vec::new(),
        overwritten: old.len() as u64,
        copied_dirs: Vec::new(),
    });
    on_the_way(&mut all, &moved, "b/tag.txt", &add(&["new"]));
    on_the_way(&mut all, &moved, "b/label.txt", &give(Label::Green));
    on_the_way(&mut all, &moved, "b/off.txt", &take_off());
    on_the_way(&mut all, &moved, "b/drop.txt", &drop_tag("same"));
    for change in [give(Label::Green), add(&["new"]), drop_tag("same")] {
        on_the_way(&mut all, &moved, "b/all.txt", &change);
    }
    all.follow(&moved);

    let red = Some(Label::Red);
    for (name, is) in [
        ("tag", wears(red, &["same", "its", "new"])),
        ("label", wears(Some(Label::Green), &["same", "its"])),
        ("off", wears(None, &["same", "its"])),
        ("drop", wears(red, &["its"])),
        ("all", wears(Some(Label::Green), &["its", "new"])),
    ] {
        assert_eq!(worn(&all, &format!("b/{name}.txt")), is, "{name}");
    }
    is_counted(&all);
    // One after another, back to what the file had.
    for _ in 0..3 {
        assert_eq!(turn(&mut all, false), [at("b/all.txt")]);
    }
    assert_eq!(worn(&all, "b/all.txt"), wears(red, &["same", "its"]));
    for name in ["drop", "off", "label", "tag"] {
        let path = format!("b/{name}.txt");
        assert_eq!(turn(&mut all, false), [at(&path)]);
        assert_eq!(worn(&all, &path), wears(red, &["same", "its"]), "{name}");
    }
    is_counted(&all);
}

/// What the user has taken off leaves nothing to come: the place keeps what it has.
#[test]
fn a_label_that_was_taken_off_does_not_come_back_with_the_file() {
    let labels = [("a/x.txt", Label::Red), ("b/x.txt", Label::Gray)];
    let mut all = known(&one(), &labels);
    all.change(&items("b", &["x.txt"]), &add(&["old"]));
    let moved = left(a_move(&[("a/x.txt", "b/x.txt")], &[], &[]));
    on_the_way(&mut all, &moved, "b/x.txt", &take_off());
    all.follow(&moved);
    assert_eq!(worn(&all, "b/x.txt"), wears(None, &["old"]));
    assert_eq!(label_at(&all, "a/x.txt"), None);
    is_counted(&all);
}

/// Two files have exchanged their names: what the user did to one of them by its old name is of that one.
#[test]
fn what_the_user_gave_before_names_were_exchanged_goes_along() {
    let mut all = known(&one(), &[("a/x", Label::Red), ("a/y", Label::Blue)]);
    let exchanged = left(UndoRecord::RenamedMany {
        items: vec![pair("a/y", "a/x"), pair("a/x", "a/y")],
    });
    on_the_way(&mut all, &exchanged, "a/x", &add(&["new"]));
    all.follow(&exchanged);
    assert_eq!(worn(&all, "a/x"), wears(Some(Label::Blue), &[]));
    assert_eq!(worn(&all, "a/y"), wears(Some(Label::Red), &["new"]));
    assert_eq!(turn(&mut all, false), [at("a/y")]);
    assert_eq!(worn(&all, "a/y"), wears(Some(Label::Red), &[]));
    is_counted(&all);
}

#[test]
fn what_the_user_gave_to_a_folder_on_the_way_stays_with_what_both_had() {
    let labels = [("in/pics/", Label::Red), ("out/pics/", Label::Blue)];
    let mut all = known(&one(), &labels);
    all.change(&items("in", &["pics/"]), &add(&["trip"]));
    all.change(&items("out", &["pics/"]), &add(&["home"]));
    let merged = left(a_move(
        &[("in/pics/x.jpg", "out/pics/x.jpg")],
        &[],
        &["in/pics"],
    ));
    on_the_way(&mut all, &merged, "out/pics/", &give(Label::Green));
    all.follow(&merged);
    assert_eq!(
        worn(&all, "out/pics"),
        wears(Some(Label::Green), &["home", "trip"])
    );
    is_counted(&all);

    // The undo of the move parts them again, and that of the label comes after it.
    let back = UndoRecord::Moved {
        moves: vec![pair("out/pics/x.jpg", "in/pics/x.jpg")],
        created_dirs: vec![at("in/pics")],
        removed_dirs: Vec::new(),
        overwritten: 0,
        copied_dirs: Vec::new(),
    };
    let mut back = undone(&merged, back);
    back.started += Duration::from_secs(600);
    all.follow(&back);
    assert_eq!(worn(&all, "in/pics"), wears(Some(Label::Red), &["trip"]));
    assert_eq!(worn(&all, "out/pics"), wears(Some(Label::Green), &["home"]));
    assert_eq!(turn(&mut all, false), [at("out/pics")]);
    assert_eq!(worn(&all, "out/pics"), wears(Some(Label::Blue), &["home"]));
    is_counted(&all);
}

/// The same for what comes back from the trash.
#[test]
fn what_the_user_gave_while_it_came_back_takes_nothing_from_it() {
    let mut all = known(&one(), &[]);
    all.change(&items("a", &["x.txt"]), &add(&["trip"]));
    all.follow(&to_trash(&[("a/x.txt", "x.txt")]));
    let back = put_back(listed("a/x.txt", "x.txt"), "a/x.txt");
    on_the_way(&mut all, &back, "a/x.txt", &give(Label::Red));
    all.follow(&back);
    assert_eq!(worn(&all, "a/x.txt"), wears(Some(Label::Red), &["trip"]));
    assert_eq!(turn(&mut all, false), [at("a/x.txt")]);
    assert_eq!(worn(&all, "a/x.txt"), wears(None, &["trip"]));
    is_counted(&all);
}

#[test]
fn what_the_user_gave_after_the_job_is_not_followed() {
    // The report waited for a disk, and the old place has another file by now.
    let mut all = known(&one(), &[("a/x.txt", Label::Red), ("a/y.txt", Label::Gray)]);
    let moved = left(a_move(
        &[("a/x.txt", "b/x.txt"), ("a/y.txt", "b/y.txt")],
        &[],
        &[],
    ));
    label_it(&mut all, "a/x.txt", Label::Blue);
    all.follow_heard(&moved, Some(SystemTime::UNIX_EPOCH));
    assert_eq!(label_at(&all, "a/x.txt"), Some(Label::Blue));
    assert_eq!(label_at(&all, "b/x.txt"), None);

    let mut all = known(&one(), &[("a/y.txt", Label::Gray)]);
    all.follow_heard(&moved, Some(later()));
    assert_eq!(label_at(&all, "b/y.txt"), Some(Label::Gray));
}

/// A worker finds while the job of `done` runs that `moves` came about, one after another, and tells the
/// places `looked` anew.
fn meanwhile(all: &mut Stickers, done: &JobReport, moves: &[(&str, &str)], looked: &[&str]) {
    all.asked_at(Some(done.started + Duration::from_secs(1)));
    for (from, to) in moves {
        let moved = Met::Moved {
            from: at(from),
            to: at(to),
            proof: proof_at(all, from).expect("a proof"),
            as_of: None,
        };
        assert_eq!(all.meet_them(vec![moved]), [at(from), at(to)]);
    }
    let looked = looked.iter().map(|path| Met::Renewed {
        path: at(path),
        proof: proof(100),
        as_of: None,
    });
    all.meet_them(looked.collect());
    all.asked_at(None);
}

#[test]
fn what_a_list_has_found_while_the_job_ran_stays() {
    // The folder that the job fills shows, and a list of it came before the job has ended.
    let labels = [
        ("a/d/", Label::Red),
        ("a/d/in.txt", Label::Blue),
        ("a/x.txt", Label::Green),
        ("a/y.txt", Label::Gray),
    ];
    let mut all = known(&one(), &labels);
    let moves = [
        ("a/d", "b/d"),
        ("a/x.txt", "b/x.txt"),
        ("a/y.txt", "b/y.txt"),
    ];
    let moved = left(a_move(&moves, &[], &[]));
    meanwhile(&mut all, &moved, &moves[..2], &[]);
    assert_eq!(label_at(&all, "b/d/in.txt"), Some(Label::Blue));
    let heard = moved.started + Duration::from_secs(60);
    all.follow_heard(&moved, Some(heard));
    for (path, label) in labels {
        let path = path.replacen('a', "b", 1);
        assert_eq!(label_at(&all, path.trim_end_matches('/')), Some(label));
    }
    is_counted(&all);
}

#[test]
fn what_a_list_has_found_while_names_were_exchanged_stays() {
    let mut all = known(&one(), &[("a/x", Label::Red), ("a/y", Label::Blue)]);
    let (x, y) = (proof_at(&all, "a/x"), proof_at(&all, "a/y"));
    let exchanged = left(UndoRecord::RenamedMany {
        items: vec![pair("a/y", "a/x"), pair("a/x", "a/y")],
    });
    let heard = Some(exchanged.started + Duration::from_secs(60));
    let mut met = all.clone();
    meanwhile(
        &mut met,
        &exchanged,
        &[("a/y", "a/w"), ("a/x", "a/y"), ("a/w", "a/x")],
        &[],
    );
    met.follow_heard(&exchanged, heard);
    assert_eq!(label_at(&met, "a/x"), Some(Label::Blue));
    assert_eq!(label_at(&met, "a/y"), Some(Label::Red));
    assert_eq!((proof_at(&met, "a/x"), proof_at(&met, "a/y")), (y, x));
    is_counted(&met);

    // What was told of a place may be of the file that has come there: it does not go along.
    meanwhile(&mut all, &exchanged, &[], &["a/x"]);
    let followed = all.follow_heard(&exchanged, heard);
    assert_eq!(label_at(&all, "a/y"), Some(Label::Red));
    assert_eq!((proof_at(&all, "a/x"), proof_at(&all, "a/y")), (y, None));
    assert_eq!(followed.to_prove, [at("a/y")]);
}

#[test]
fn a_merged_folder_keeps_both() {
    let labels = [
        ("in/pics/", Label::Red),
        ("in/pics/x.jpg", Label::Red),
        ("out/pics/", Label::Blue),
        ("out/pics/y.jpg", Label::Green),
        ("in/plain/", Label::Yellow),
    ];
    let mut all = known(&one(), &labels);
    all.change(&items("in", &["pics/"]), &add(&["trip"]));
    all.change(&items("out", &["pics/"]), &add(&["home"]));
    prove(&mut all, ["in/pics", "out/pics"].into_iter());
    let merged = left(a_move(
        &[
            ("in/pics/x.jpg", "out/pics/x.jpg"),
            ("in/plain/z.jpg", "out/plain/z.jpg"),
        ],
        &[],
        &["in/pics", "in/plain"],
    ));
    all.follow(&merged);
    let both = all.at(&at("out/pics")).expect("that of both").clone();
    assert_eq!(both.label, Some(Label::Red));
    assert_eq!(both.tags, [tag("home"), tag("trip")]);
    assert_eq!(label_at(&all, "out/pics/x.jpg"), Some(Label::Red));
    assert_eq!(label_at(&all, "out/pics/y.jpg"), Some(Label::Green));
    assert_eq!(label_at(&all, "out/plain"), Some(Label::Yellow));
    assert_eq!(label_at(&all, "in/pics"), None);
    is_counted(&all);

    // The user gives one of them another before the undo.
    label_it(&mut all, "out/plain/", Label::Gray);
    let back = UndoRecord::Moved {
        moves: vec![
            pair("out/pics/x.jpg", "in/pics/x.jpg"),
            pair("out/plain/z.jpg", "in/plain/z.jpg"),
        ],
        created_dirs: vec![at("in/pics"), at("in/plain")],
        removed_dirs: Vec::new(),
        overwritten: 0,
        copied_dirs: Vec::new(),
    };
    let followed = all.follow(&undone(&merged, back));
    let first = all.at(&at("in/pics")).expect("its own again");
    assert_eq!(
        (first.label, &first.tags[..]),
        (Some(Label::Red), &[tag("trip")][..])
    );
    let other = all.at(&at("out/pics")).expect("its own again");
    assert_eq!(
        (other.label, &other.tags[..]),
        (Some(Label::Blue), &[tag("home")][..])
    );
    assert_eq!(label_at(&all, "in/pics/x.jpg"), Some(Label::Red));
    assert_eq!(label_at(&all, "out/pics/y.jpg"), Some(Label::Green));
    assert_eq!(label_at(&all, "in/plain"), Some(Label::Yellow));
    assert_eq!(label_at(&all, "out/plain"), Some(Label::Gray));
    assert!(followed.to_prove.contains(&at("in/pics")));
    is_counted(&all);
}

#[test]
fn the_trash_hides_them_and_a_restore_brings_them_back() {
    let labels = [
        ("a/x.txt", Label::Red),
        ("a/d/", Label::Blue),
        ("a/d/in/y.txt", Label::Green),
        ("a/d.txt", Label::Gray),
    ];
    let mut all = known(&one(), &labels);
    let trashed = to_trash(&[("a/x.txt", "x.txt"), ("a/d", "d.2")]);
    let followed = all.follow(&trashed);
    for path in ["a/x.txt", "a/d", "a/d/in/y.txt"] {
        assert_eq!(label_at(&all, path), None, "{path}");
        assert!(followed.changed.contains(&at(path)), "{path}");
    }
    assert_eq!(label_at(&all, "a/d.txt"), Some(Label::Gray));
    assert_eq!(all.used().items(), 1);
    is_counted(&all);

    // The app was closed in between.
    let text = to_text(&all);
    let mut next = whole(&text);
    assert_eq!(to_text(&next), text);
    next.disk_seen(&disk("one", ""));

    for mut all in [all, next] {
        let mut folder = listed("a/d", "d.2");
        folder.is_dir = true;
        let followed = all.follow(&put_back(folder, "a/d"));
        assert_eq!(label_at(&all, "a/d"), Some(Label::Blue));
        assert_eq!(label_at(&all, "a/d/in/y.txt"), Some(Label::Green));
        assert_eq!(label_at(&all, "a/x.txt"), None);
        // On some systems it is a copy.
        assert_eq!(proof_at(&all, "a/d"), None);
        assert!(followed.to_prove.contains(&at("a/d/in/y.txt")));
        all.follow(&put_back(listed("a/x.txt", "x.txt"), "a/x.txt"));
        assert_eq!(label_at(&all, "a/x.txt"), Some(Label::Red));
        assert_eq!(hidden(&all), 0);
        is_counted(&all);
    }
}

#[test]
fn the_undo_of_a_delete_brings_them_back() {
    let mut all = known(&one(), &[("a/x.txt", Label::Red)]);
    let trashed = to_trash(&[("a/x.txt", "x.txt")]);
    all.follow(&trashed);
    let back = UndoRecord::Restored {
        items: vec![trashed_as("a/x.txt", "x.txt", 7)],
    };
    let back = undone(&trashed, back);
    all.follow(&back);
    assert_eq!(label_at(&all, "a/x.txt"), Some(Label::Red));
    // And once more.
    let again = UndoRecord::Trashed {
        items: vec![trashed_as("a/x.txt", "x.txt", 7)],
    };
    all.follow(&undone(&back, again));
    assert_eq!(label_at(&all, "a/x.txt"), None);
    assert_eq!(hidden(&all), 1);
}

#[test]
fn a_trash_that_does_not_say_where_it_has_them_goes_by_where_they_were() {
    let mut all = known(&one(), &[("a/x.txt", Label::Red)]);
    let unknown = || TrashedItem {
        original: at("a/x.txt"),
        location: None,
        stamp: None,
    };
    let trashed = left(UndoRecord::Trashed {
        items: vec![unknown()],
    });
    all.follow(&trashed);
    assert_eq!(label_at(&all, "a/x.txt"), None);
    let back = UndoRecord::Restored {
        items: vec![unknown()],
    };
    all.follow(&undone(&trashed, back));
    assert_eq!(label_at(&all, "a/x.txt"), Some(Label::Red));
}

#[test]
fn a_new_file_at_the_old_place_has_none() {
    let mut all = known(&one(), &[("a/x.txt", Label::Red)]);
    all.follow(&to_trash(&[("a/x.txt", "x.txt")]));
    let new = UndoRecord::Created {
        path: at("a/x.txt"),
        kind: CreateKind::File,
    };
    all.follow(&left(new));
    assert_eq!(label_at(&all, "a/x.txt"), None);
    // The new one has one of its own, and the old one comes back beside it.
    label_it(&mut all, "a/x.txt", Label::Blue);
    all.follow(&put_back(listed("a/x.txt", "x.txt"), "a/x (2).txt"));
    assert_eq!(label_at(&all, "a/x.txt"), Some(Label::Blue));
    assert_eq!(label_at(&all, "a/x (2).txt"), Some(Label::Red));
}

#[test]
fn a_restore_under_another_name_finds_them() {
    let labels = [("a/d/", Label::Blue), ("a/d/y.txt", Label::Green)];
    let mut all = known(&one(), &labels);
    all.follow(&to_trash(&[("a/d", "d")]));
    let followed = all.follow(&put_back(listed("a/d", "d"), "other/name"));
    assert_eq!(label_at(&all, "other/name"), Some(Label::Blue));
    assert_eq!(label_at(&all, "other/name/y.txt"), Some(Label::Green));
    assert_eq!(label_at(&all, "a/d"), None);
    assert!(followed.changed.contains(&at("other/name/y.txt")));
}

#[test]
fn another_file_at_its_place_in_the_trash_gets_nothing() {
    // The trash was emptied by another program, which sent a file of that name there.
    let hide = || {
        let mut all = known(&one(), &[("a/x.txt", Label::Red)]);
        all.follow(&to_trash(&[("a/x.txt", "x.txt")]));
        all
    };
    let mut number = listed("b/x.txt", "x.txt");
    number.stamp = Some(stamp(8));
    let mut time = listed("b/x.txt", "x.txt");
    time.stamp = None;
    time.deleted = Some(later() + Duration::from_secs(600));
    for other in [number, time] {
        let mut all = hide();
        all.follow(&put_back(other, "b/x.txt"));
        assert_eq!(label_at(&all, "b/x.txt"), None);
        assert_eq!(label_at(&all, "a/x.txt"), None);
    }

    // The app sent another one there itself, which has no label.
    let mut all = hide();
    all.follow(&to_trash(&[("b/x.txt", "x.txt")]));
    all.follow(&put_back(listed("b/x.txt", "x.txt"), "b/x.txt"));
    assert_eq!(label_at(&all, "b/x.txt"), None);
    assert_eq!(hidden(&all), 0);
}

#[test]
fn deleted_for_good_is_gone() {
    let labels = [
        ("a/d/", Label::Blue),
        ("a/d/y.txt", Label::Green),
        ("a/x.txt", Label::Red),
    ];
    let mut all = known(&one(), &labels);
    let spec = delete(vec![at("a/d")], DeleteMethod::Permanent);
    let followed = all.follow(&report(&spec, None));
    assert_eq!(label_at(&all, "a/d"), None);
    assert_eq!(label_at(&all, "a/d/y.txt"), None);
    assert_eq!(label_at(&all, "a/x.txt"), Some(Label::Red));
    assert_eq!(hidden(&all), 0);
    assert_eq!(followed.unsure, []);
    is_counted(&all);
}

#[test]
fn a_delete_that_stopped_says_what_to_look_for() {
    let labels = [
        ("a/d/", Label::Blue),
        ("a/d/y.txt", Label::Green),
        ("a/x.txt", Label::Red),
    ];
    let mut all = known(&one(), &labels);
    let spec = delete(vec![at("a/d")], DeleteMethod::Permanent);
    let mut stopped = report(&spec, None);
    stopped.outcome = Outcome::Cancelled;
    let mut followed = all.follow(&stopped);
    followed.unsure.sort();
    assert_eq!(followed.unsure, [at("a/d"), at("a/d/y.txt")]);
    assert_eq!(label_at(&all, "a/d/y.txt"), Some(Label::Green));

    // A worker found that one is gone, and the user has labeled the other meanwhile.
    let gone = all.forget(&[at("a/d/y.txt"), at("a/d")], later());
    assert_eq!(gone.len(), 2);
    is_counted(&all);
    let mut all = known(&one(), &labels);
    let gone = all.forget(&[at("a/d/y.txt")], SystemTime::UNIX_EPOCH);
    assert_eq!(gone, []);
    assert_eq!(label_at(&all, "a/d/y.txt"), Some(Label::Green));
}

#[test]
fn what_the_trash_did_not_take_is_gone() {
    let labels = [("a/x.txt", Label::Red), ("a/y.txt", Label::Blue)];
    let mut all = known(&one(), &labels);
    let spec = delete(vec![at("a/x.txt"), at("a/y.txt")], DeleteMethod::Trash);
    let mut deleted = report(&spec, None);
    let error = refused("a/x.txt");
    let mut warning = rf_jobs::ItemFailure::new(Stage::Delete, Some(&at("a/x.txt")), None, &error);
    warning.reason = Some(FailureReason::DeletedNotTrashed);
    deleted.warnings.push(warning);
    all.follow(&deleted);
    assert_eq!(label_at(&all, "a/x.txt"), None);
    assert_eq!(label_at(&all, "a/y.txt"), Some(Label::Blue));
}

#[test]
fn an_emptied_trash_forgets_them() {
    let labels = [("a/x.txt", Label::Red), ("a/y.txt", Label::Blue)];
    let mut all = known(&one(), &labels);
    all.follow(&to_trash(&[("a/x.txt", "x.txt"), ("a/y.txt", "y.txt")]));
    let items = vec![listed("a/x.txt", "x.txt"), listed("a/y.txt", "y.txt")];
    let empties = JobSpec::DeleteFromTrash { items };
    let mut some = report(&empties, None);
    some.outcome = Outcome::CompletedWithErrors;
    let error = refused("Trash/files/y.txt");
    some.failures.push(rf_jobs::ItemFailure::new(
        Stage::Delete,
        Some(&in_trash("y.txt")),
        None,
        &error,
    ));
    let serial = all.text_serial();
    all.follow(&some);
    assert_eq!(hidden(&all), 1);
    assert_ne!(all.text_serial(), serial, "the file is written again");
    all.follow(&put_back(listed("a/y.txt", "y.txt"), "a/y.txt"));
    assert_eq!(label_at(&all, "a/y.txt"), Some(Label::Blue));

    all.follow(&to_trash(&[("a/y.txt", "y.txt")]));
    all.follow(&report(&empties, None));
    assert_eq!(hidden(&all), 0);
}

#[test]
fn an_undone_move_brings_them_back() {
    let labels = [("a/d/", Label::Blue), ("a/d/y.txt", Label::Green)];
    let mut all = known(&one(), &labels);
    let moved = left(a_move(
        &[("a/d/y.txt", "b/d/y.txt")],
        &[("a/d", "b/d")],
        &["a/d"],
    ));
    all.follow(&moved);
    assert_eq!(label_at(&all, "b/d"), Some(Label::Blue));
    let back = a_move(&[("b/d/y.txt", "a/d/y.txt")], &[("b/d", "a/d")], &["b/d"]);
    all.follow(&undone(&moved, back));
    assert_eq!(label_at(&all, "a/d"), Some(Label::Blue));
    assert_eq!(label_at(&all, "a/d/y.txt"), Some(Label::Green));
    assert_eq!(all.used().items(), 2);
    is_counted(&all);
}

#[test]
fn a_job_that_stopped_half_way_moves_those_that_moved() {
    let labels = [
        ("a/d/", Label::Blue),
        ("a/d/x.txt", Label::Red),
        ("a/d/y.txt", Label::Green),
    ];
    let mut all = known(&one(), &labels);
    // The folder is in both places now.
    let mut moved = left(a_move(
        &[("a/d/x.txt", "b/d/x.txt")],
        &[("a/d", "b/d")],
        &[],
    ));
    moved.outcome = Outcome::Cancelled;
    all.follow(&moved);
    assert_eq!(label_at(&all, "b/d/x.txt"), Some(Label::Red));
    assert_eq!(label_at(&all, "a/d/x.txt"), None);
    assert_eq!(label_at(&all, "a/d/y.txt"), Some(Label::Green));
    assert_eq!(label_at(&all, "a/d"), Some(Label::Blue));
    assert_eq!(label_at(&all, "b/d"), None);
}

/// The report of a move of the folder `d` and the file `f` from `a` to `b` that goes on: the run before had
/// moved `f`, and all that was in `d`.
fn move_goes_on() -> JobReport {
    let item = |from: &str, to: &str| TransferItem {
        source: at(from),
        target: at(to),
    };
    let spec = JobSpec::Transfer(TransferSpec {
        mode: TransferMode::Move,
        items: vec![item("a/d", "b/d"), item("a/f", "b/f")],
        options: TransferOptions::default(),
        retried: false,
        to_open: false,
        resumes: Some(Box::new(Resumes {
            since: SystemTime::UNIX_EPOCH,
            named: Vec::new(),
            partials: Vec::new(),
            places: Vec::new(),
            unswept: Vec::new(),
        })),
    });
    let mut resumed = report(&spec, None);
    resumed.moved_before = vec![pair("a/f", "b/f")];
    resumed.undo = Some(UndoRecord::Moved {
        moves: Vec::new(),
        created_dirs: Vec::new(),
        removed_dirs: vec![at("a/d")],
        overwritten: 0,
        copied_dirs: Vec::new(),
    });
    resumed
}

#[test]
fn a_move_that_goes_on_takes_what_the_first_run_moved() {
    let labels = [
        ("a/d/", Label::Blue),
        ("a/d/x.txt", Label::Red),
        ("a/f", Label::Green),
    ];
    let mut all = known(&one(), &labels);
    all.follow(&move_goes_on());
    assert_eq!(label_at(&all, "b/d"), Some(Label::Blue));
    assert_eq!(label_at(&all, "b/d/x.txt"), Some(Label::Red));
    assert_eq!(label_at(&all, "b/f"), Some(Label::Green));
    is_counted(&all);
}

/// The stickers `all` as the next start of the app has them: nobody knows any more when what was given.
fn next_start(all: &Stickers) -> Stickers {
    let mut next = whole(&to_text(all));
    for disk in one() {
        next.disk_seen(&disk);
    }
    next
}

/// The report of a job that gave `items` their names, where a run before this one had given those at `before`
/// theirs.
fn names_go_on(items: &[(&str, &str)], before: &[&str]) -> JobReport {
    let spec = JobSpec::RenameMany {
        items: Vec::new(),
        before: Some(Vec::new()),
    };
    let items = items.iter().map(|(from, to)| pair(from, to));
    let undo = UndoRecord::RenamedMany {
        items: items.collect(),
    };
    let mut names = report(&spec, Some(undo));
    names.done_before = before.iter().map(|path| at(path)).collect();
    names
}

/// A list has found that `from` is called `to` now, before the job goes on that did it.
fn found_at(all: &mut Stickers, from: &str, to: &str) {
    let moved = Met::Moved {
        from: at(from),
        to: at(to),
        proof: proof_at(all, from).expect("a proof"),
        as_of: None,
    };
    assert_eq!(all.meet_them(vec![moved]), [at(from), at(to)]);
}

#[test]
fn what_a_list_has_found_before_a_job_goes_on_stays() {
    let labels = [
        ("a/1", Label::Red),
        ("a/2", Label::Blue),
        ("a/3", Label::Green),
        ("a/f/x", Label::Gray),
    ];
    let mut all = next_start(&known(&one(), &labels));
    for (from, to) in [("a/2", "a/3b"), ("a/1", "a/2"), ("a/f/x", "a/f/y")] {
        found_at(&mut all, from, to);
    }
    let used = all.used();
    // The folder, and what nobody had found, get their names now.
    let names = [
        ("a/2", "a/3b"),
        ("a/1", "a/2"),
        ("a/3", "a/4"),
        ("a/f/x", "a/f/y"),
        ("a/f", "a/g"),
    ];
    all.follow(&names_go_on(&names, &["a/2", "a/1", "a/f/x"]));
    let now = [
        ("a/3b", Label::Blue),
        ("a/2", Label::Red),
        ("a/4", Label::Green),
        ("a/g/y", Label::Gray),
    ];
    for (path, label) in now {
        assert_eq!(label_at(&all, path), Some(label), "{path}");
    }
    assert_eq!(all.used(), used);
    is_counted(&all);
}

#[test]
fn what_the_user_gave_before_a_job_goes_on_stays() {
    let labels = [
        ("a/1", Label::Red),
        ("a/2", Label::Blue),
        ("a/4", Label::Blue),
        ("a/f/x", Label::Red),
    ];
    let mut all = next_start(&known(&one(), &labels));
    // To the user these are the files that have the names by now.
    let order = HistoryOrder::default();
    let green = give(Label::Green);
    all.change_in_step(&items("a", &["2", "5"]), &green, Said::Label, order, None);
    label_it(&mut all, "a/f/y", Label::Green);
    let names = [
        ("a/2", "a/3"),
        ("a/1", "a/2"),
        ("a/4", "a/5"),
        ("a/f/x", "a/f/y"),
        ("a/f", "a/g"),
    ];
    all.follow(&names_go_on(&names, &["a/2", "a/1", "a/4", "a/f/x"]));
    for path in ["a/2", "a/5", "a/g/y"] {
        assert_eq!(label_at(&all, path), Some(Label::Green), "{path}");
    }
    for path in ["a/1", "a/3", "a/4", "a/f/x", "a/f/y", "a/g/x"] {
        assert_eq!(label_at(&all, path), None, "{path}");
    }
    is_counted(&all);
    // The step is of them as well.
    let turned = all.turn(false, order).expect("a step");
    assert_eq!(turned.paths, [at("a/2"), at("a/5")]);
}

/// The places that the run before has filled had the old files of those names, as far as the stickers know.
#[test]
fn what_nobody_has_seen_before_a_job_goes_on_follows() {
    let labels = [("a/1", Label::Red), ("a/2", Label::Blue)];
    let mut all = next_start(&known(&one(), &labels));
    all.follow(&names_go_on(
        &[("a/2", "a/1"), ("a/1", "a/2")],
        &["a/1", "a/2"],
    ));
    assert_eq!(label_at(&all, "a/1"), Some(Label::Blue));
    assert_eq!(label_at(&all, "a/2"), Some(Label::Red));
    assert_eq!(proof_at(&all, "a/1"), Some(proof(1)));

    // A list told of the place since what file is there now.
    let mut all = next_start(&known(&one(), &labels));
    all.meet_them(vec![Met::Renewed {
        path: at("a/1"),
        proof: proof(100),
        as_of: None,
    }]);
    let followed = all.follow(&names_go_on(&[("a/1", "a/3")], &["a/1"]));
    assert_eq!(label_at(&all, "a/3"), Some(Label::Red));
    assert_eq!(proof_at(&all, "a/3"), None);
    assert_eq!(followed.to_prove, [at("a/3")]);
}

#[test]
fn what_the_user_gave_before_a_move_or_an_undo_goes_on_stays() {
    let before = known(&one(), &[("a/f", Label::Red), ("a/d/x", Label::Red)]);
    let mut all = next_start(&before);
    label_it(&mut all, "b/f", Label::Green);
    label_it(&mut all, "b/d/x", Label::Green);
    all.follow(&move_goes_on());
    for path in ["b/f", "b/d/x"] {
        assert_eq!(label_at(&all, path), Some(Label::Green), "{path}");
    }
    assert!(all.at(&at("a/f")).is_none() && all.at(&at("a/d/x")).is_none());
    is_counted(&all);

    // The undo of a delete had brought back one of two.
    let mut all = known(&one(), &[("a/x", Label::Red), ("a/y", Label::Blue)]);
    let trashed = to_trash(&[("a/x", "x"), ("a/y", "y")]);
    all.follow(&trashed);
    let mut all = next_start(&all);
    label_it(&mut all, "a/x", Label::Green);
    let items = ["x", "y"].map(|name| trashed_as(&format!("a/{name}"), name, 7));
    let mut back = undone(
        &trashed,
        UndoRecord::Restored {
            items: items.to_vec(),
        },
    );
    back.done_before = vec![at("a/x")];
    all.follow(&back);
    assert_eq!(label_at(&all, "a/x"), Some(Label::Green));
    assert_eq!(label_at(&all, "a/y"), Some(Label::Blue));
    assert_eq!(hidden(&all), 0);
    is_counted(&all);
}

#[test]
fn a_job_on_another_stick_moves_no_label_of_the_first() {
    let mut all = known(&[disk("first", "usb")], &[("usb/d/x.txt", Label::Red)]);
    all.disk_gone(&at("usb"));
    all.disk_seen(&disk("second", "usb"));
    let serial = all.serial();
    let renames = [
        renamed("usb/d", "usb/e"),
        a_move(&[("usb/d/x.txt", "b/x.txt")], &[], &[]),
    ];
    for record in renames {
        let followed = all.follow(&left(record));
        assert_eq!(followed, Followed::default());
    }
    all.follow(&to_trash(&[("usb/d", "d")]));
    let spec = delete(vec![at("usb/d")], DeleteMethod::Permanent);
    all.follow(&report(&spec, None));
    assert_eq!(all.serial(), serial);
    // And back.
    all.disk_gone(&at("usb"));
    all.disk_seen(&disk("first", "usb"));
    assert_eq!(label_at(&all, "usb/d/x.txt"), Some(Label::Red));
}

#[test]
fn what_went_into_an_archive_comes_back_with_the_undo() {
    let labels = [("a/d/", Label::Blue), ("a/d/x.txt", Label::Red)];
    let mut all = known(&one(), &labels);
    let inside = |file: &str, way: &str| {
        let file = VPath::archive(&at(file));
        way.split('/')
            .fold(file, |path, name| path.join(name).expect("a name"))
    };
    let packed = left(UndoRecord::Moved {
        moves: vec![MovedItem {
            from: at("a/d"),
            to: inside("b.zip", "d"),
        }],
        created_dirs: Vec::new(),
        removed_dirs: Vec::new(),
        overwritten: 0,
        copied_dirs: Vec::new(),
    });
    let followed = all.follow(&packed);
    assert_eq!(label_at(&all, "a/d"), None);
    assert_eq!(all.used().items(), 0);
    assert_eq!(followed.to_prove, []);
    // The file has nothing of it: what it is for ends with the app.
    assert!(!to_text(&all).contains("x.txt"));

    all.follow(&left(renamed("b.zip", "c.zip")));
    let back = UndoRecord::Moved {
        moves: vec![MovedItem {
            from: inside("c.zip", "d"),
            to: at("a/d"),
        }],
        created_dirs: Vec::new(),
        removed_dirs: Vec::new(),
        overwritten: 0,
        copied_dirs: Vec::new(),
    };
    let followed = all.follow(&undone(&packed, back));
    assert_eq!(label_at(&all, "a/d"), Some(Label::Blue));
    assert_eq!(label_at(&all, "a/d/x.txt"), Some(Label::Red));
    assert_eq!(followed.to_prove.len(), 2);
    assert!(all.packed.is_empty());
    is_counted(&all);
}

/// The steps of a sync that put a new file at `place`, where another one went to the trash as `old`.
fn synced(place: &str, old: &str) -> JobReport {
    left(UndoRecord::Synced {
        items: 1,
        steps: vec![
            UndoRecord::Trashed {
                items: vec![trashed_as(place, old, 7)],
            },
            copied(&[place]),
        ],
        by: SyncedBy::Sync,
    })
}

#[test]
fn a_file_that_a_sync_replaced_leaves_its_label() {
    let mut all = known(&one(), &[("b/x.txt", Label::Red), ("b/y.txt", Label::Blue)]);
    let done = synced("b/x.txt", "x.txt");
    all.follow(&done);
    assert_eq!(label_at(&all, "b/x.txt"), Some(Label::Red));
    // The old one has it in the trash too.
    let mut other = all.clone();
    other.follow(&put_back(listed("b/x.txt", "x.txt"), "b/old.txt"));
    assert_eq!(label_at(&other, "b/old.txt"), Some(Label::Red));
    assert_eq!(label_at(&other, "b/x.txt"), Some(Label::Red));
    is_counted(&other);

    let back = UndoRecord::Synced {
        items: 1,
        steps: vec![
            UndoRecord::Trashed {
                items: vec![trashed_as("b/x.txt", "x.2.txt", 8)],
            },
            UndoRecord::Restored {
                items: vec![trashed_as("b/x.txt", "x.txt", 7)],
            },
        ],
        by: SyncedBy::Sync,
    };
    // The place keeps what it has, also what the user has made of it since.
    label_it(&mut all, "b/x.txt", Label::Green);
    all.follow(&undone(&done, back));
    assert_eq!(label_at(&all, "b/x.txt"), Some(Label::Green));
    assert_eq!(hidden(&all), 1);
    is_counted(&all);
}

#[test]
fn a_folder_that_gave_way_to_a_file_takes_its_labels_along() {
    let labels = [("b/x/", Label::Red), ("b/x/in.txt", Label::Blue)];
    let mut all = known(&one(), &labels);
    let done = synced("b/x", "x");
    all.follow(&done);
    assert_eq!(label_at(&all, "b/x"), None);
    let back = UndoRecord::Synced {
        items: 1,
        steps: vec![
            UndoRecord::Trashed {
                items: vec![trashed_as("b/x", "x.2", 8)],
            },
            UndoRecord::Restored {
                items: vec![trashed_as("b/x", "x", 7)],
            },
        ],
        by: SyncedBy::Sync,
    };
    all.follow(&undone(&done, back));
    assert_eq!(label_at(&all, "b/x"), Some(Label::Red));
    assert_eq!(label_at(&all, "b/x/in.txt"), Some(Label::Blue));
    is_counted(&all);
}

#[test]
fn what_no_worker_has_looked_at_is_asked_for_at_its_new_place() {
    let mut all = Stickers::default();
    label_it(&mut all, "a/d/x.txt", Label::Red);
    let followed = all.follow(&left(renamed("a/d", "a/e")));
    assert_eq!(followed.to_prove, [at("a/e/x.txt")]);
    assert_eq!(all.unasked.len(), 1);
    // The answer brings it to its disk.
    all.disk_seen(&disk("one", ""));
    prove(&mut all, ["a/e/x.txt"].into_iter());
    assert_eq!(label_at(&all, "a/e/x.txt"), Some(Label::Red));
}

#[test]
fn a_later_version_s_items_go_with_their_folder() {
    let mut all = known(&one(), &[("a/d/x.txt", Label::Red)]);
    let text = to_text(&all).replace("\"red\"", "\"pink\"");
    all = whole(&text);
    all.disk_seen(&disk("one", ""));
    all.follow(&left(renamed("a/d", "a/e")));
    let text = to_text(&all);
    assert!(text.contains("\"pink\""), "{text}");
    let folder = all.disks[0].folders.iter().next().expect("one folder");
    assert!(folder.0.ends_with("a/e"), "{}", folder.0);
}

#[test]
fn what_lies_in_the_trash_goes_in_time() {
    let mut all = known(&one(), &[("a/new.txt", Label::Red)]);
    let day = 24 * 60 * 60;
    let now = later()
        .duration_since(SystemTime::UNIX_EPOCH)
        .expect("after 1970")
        .as_secs();
    let now = i64::try_from(now).expect("a time");
    let old = |name: &str, at: i64, items: usize| {
        let item = Item {
            sticker: Sticker {
                label: Some(Label::Blue),
                tags: Vec::new(),
            },
            ..Item::default()
        };
        Arc::new(Trashed {
            way: PathBuf::from("a"),
            name: name.into(),
            at,
            items: (0..items)
                .map(|number| (PathBuf::from(number.to_string()), item.clone()))
                .collect(),
            ..Trashed::default()
        })
    };
    let names = |all: &Stickers| -> Vec<String> {
        let trashed = all.disks.iter().flat_map(|disk| &disk.trashed);
        trashed
            .map(|one| one.name.to_string_lossy().into_owned())
            .collect()
    };
    all.disks[0].trashed = vec![
        old("too old", now - 91 * day, 1),
        old("old", now - 89 * day, 1),
    ];
    let mut many = all.clone();
    all.follow(&to_trash(&[("a/new.txt", "new.txt")]));
    assert_eq!(names(&all), ["old", "new.txt"]);

    // With the newest ones there are as many as there may be.
    many.disks[0].trashed = vec![
        old("newer", now - day, MOST_HIDDEN - 1),
        old("older", now - 2 * day, 1),
    ];
    many.follow(&to_trash(&[("a/new.txt", "new.txt")]));
    assert_eq!(names(&many), ["newer", "new.txt"]);
}

#[test]
fn few_and_many_paths_find_the_same() {
    let mut all = Stickers::default();
    for folder in 0..40 {
        let name = format!("a/{folder}");
        all.change(&items(&name, &["x", "y", "sub/"]), &give(Label::Red));
        all.change(&items(&format!("{name}/sub"), &["z"]), &give(Label::Blue));
    }
    let paths: Vec<VPath> = (0..40)
        .flat_map(|n| match n % 4 {
            0 => vec![at(&format!("a/{n}"))],
            1 => vec![at(&format!("a/{n}/sub")), at(&format!("a/{n}/sub/z"))],
            2 => vec![at(&format!("a/{n}/y")), at(&format!("a/{n}/none"))],
            _ => Vec::new(),
        })
        .collect();
    let paths: Vec<&VPath> = paths.iter().collect();
    let found = |worn: Vec<Worn>| {
        let mut found: Vec<VPath> = worn.into_iter().map(|worn| worn.path).collect();
        found.sort();
        found
    };
    let few = found(all.worn(&paths, Search::Few));
    let many = found(all.worn(&paths, Search::Many));
    assert_eq!(few.len(), 10 * 4 + 10 * 2 + 10);
    assert_eq!(few, many);
}

/// A window waits for what it follows itself: what goes with a job counts, not only what the job names.
#[test]
fn a_folder_with_very_many_labels_takes_long() {
    let names: Vec<String> = (0..=MUCH).map(|number| number.to_string()).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut all = known(&one(), &[("near/x", Label::Red), ("near/y", Label::Red)]);
    let much = |all: &Stickers, undo| all.is_much(&left(undo));
    assert!(!much(&all, renamed("near", "new")));
    all.change(&items("top/far", &names), &give(Label::Blue));
    for (from, is) in [("top", true), ("top/far", true), ("near", false)] {
        assert_eq!(much(&all, renamed(from, "new")), is, "{from}");
    }
    assert!(!much(&all, renamed("top/far/7", "top/far/new")));
    // What is known below a place that something comes to is looked at as well.
    assert!(much(&all, renamed("near", "top")));
    let delete = report(&delete(vec![at("top")], DeleteMethod::Permanent), None);
    assert!(all.is_much(&delete));

    // So is what comes back from the trash with one folder.
    all.follow(&to_trash(&[("top", "top")]));
    assert!(!much(&all, renamed("top", "new")));
    let items = vec![trashed_as("top", "top", 1)];
    assert!(much(&all, UndoRecord::Restored { items }));
    // And what may be undone, which goes with the files too.
    all.past = Past::default();
    let order = HistoryOrder::default();
    let some: Vec<&str> = names.iter().copied().take(MUCH).collect();
    for folder in ["one", "two", "three"] {
        let targets = super::super::tests::items(folder, &some);
        all.change_in_step(&targets, &give(Label::Red), Said::Label, order, None);
    }
    assert!(much(&all, renamed("near", "new")));
}
