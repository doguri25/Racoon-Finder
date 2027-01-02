//! How long the lists take with 100,000 rows that all have a label, and with 50,000 folders whose sizes are
//! known. These measure, and decide nothing: see `stickers/tests/measure.rs`, which says how they are run.

use std::collections::HashSet;
use std::sync::mpsc;

use rf_vfs::{SortKey, SortSpec, Vfs};
use slint::Model as _;

use super::*;
use crate::collections::{collection_path, row_name};
use crate::counting::desk::{Counted, Desk};
use crate::counting::tests::sum;
use crate::loader::{Loader, Snapshot};
use crate::pane::{Aside, DressRequest, Dressed, SortRequest, Wearers, put_in_order};
use crate::stickers::disks::DiskSeen;
use crate::stickers::meet::Met;
use crate::stickers::tests::measure::{Times, name_of, proof};
use crate::stickers::tests::tag;
use crate::stickers::{Change, Label, LabelChange, Stickers, Targets};
use crate::ui_bridge::PaneModels;

const MANY: usize = 100_000;

fn names() -> Vec<String> {
    (0..MANY).map(name_of).collect()
}

fn files(names: &[String]) -> Vec<Entry> {
    names.iter().map(|name| file(name)).collect()
}

/// Every one of `names` in `folder` has one of the seven labels and two tags, and was looked at.
fn all_worn(folder: &VPath, names: &[String]) -> Arc<Stickers> {
    let mut all = Stickers::default();
    all.disk_seen(&DiskSeen::new(
        Some("one".to_owned()),
        root_of(folder),
        true,
    ));
    for (number, label) in Label::ALL.into_iter().enumerate() {
        let names = names.iter().skip(number).step_by(7);
        let of = Targets {
            folder: folder.clone(),
            names: names.map(|name| (name.into(), false)).collect(),
        };
        let change = Change {
            label: LabelChange::Give(label),
            add: vec![tag("2026학년도"), tag("보고서")],
            drop: Vec::new(),
        };
        all.change(&[of], &change);
    }
    let met = names.iter().enumerate().map(|(number, name)| Met::Renewed {
        path: folder.join(name).expect("a name"),
        proof: proof(number),
        as_of: None,
    });
    all.meet_them(met.collect());
    assert_eq!(all.used().items(), names.len());
    Arc::new(all)
}

/// The root of the disk of `path`, by its name.
fn root_of(path: &VPath) -> VPath {
    let up = std::iter::successors(Some(path.clone()), VPath::parent);
    up.last().expect("itself at least")
}

/// What a worker has to do for the tabs now.
fn to_do(state: &mut AppState) -> (Option<DressRequest>, Option<SortRequest>) {
    let mut effects = Vec::new();
    state.settle_views(&mut effects);
    let (mut dress, mut sort) = (None, None);
    for effect in effects {
        match effect {
            Effect::Dress(request) => dress = Some(request),
            Effect::Sort(request) => sort = Some(request),
            _ => {}
        }
    }
    (dress, sort)
}

fn dressed(state: &mut AppState) -> Dressed {
    to_do(state).0.expect("a worker looks them up").run()
}

/// Lists `entries` in the folder `name` on the left, whose worker is done. What another one looks up for it
/// meanwhile.
fn list(
    state: &mut AppState,
    name: &str,
    entries: Vec<Entry>,
    taken: &mut Times,
) -> Option<DressRequest> {
    let request = the_load(&state.go_to(folder(name)));
    let (dress, _) = to_do(state);
    let generation = request.generation;
    taken.of(|| {
        state.loaded(LoadEvent::Listed {
            generation,
            entries,
        })
    });
    dress
}

/// The labels of a folder that was opened: what the worker takes for them, and what the window.
#[test]
#[ignore = "measures, and decides nothing"]
fn very_many_rows_get_their_labels() {
    let names = names();
    let stickers = all_worn(&folder("a"), &names);
    let models = PaneModels::default();
    let mut state = ready(Vec::new(), Vec::new());
    for with in [false, true] {
        state.set_stickers(if with {
            Arc::clone(&stickers)
        } else {
            Arc::default()
        });
        models.know_labels(state.stickers());
        let _ = to_do(&mut state);
        let [
            mut taken,
            mut view,
            mut made,
            mut worn,
            mut viewed,
            mut rows,
        ] = [(); 6].map(|()| Times::default());
        for _ in 0..9 {
            list(&mut state, "b", Vec::new(), &mut Times::default());
            let request = list(&mut state, "a", files(&names), &mut taken);
            view.of(|| models.view(&state.panes()[LEFT], true));
            if with {
                let request = request.expect("a worker looks them up");
                let dressed = made.of(|| request.run());
                worn.of(|| state.dressed(dressed));
                viewed.of(|| models.view(&state.panes()[LEFT], true));
            }
            let pane = models.view(&state.panes()[LEFT], true);
            for first in (0..MANY - 40).step_by(9_973) {
                rows.of(|| {
                    let rows = (first..first + 40).map(|row| pane.rows.row_data(row));
                    rows.flatten().map(|row| row.label).collect::<Vec<_>>()
                });
            }
        }
        println!(
            "--- 100,000 rows, {}",
            if with {
                "all with a label"
            } else {
                "no labels"
            }
        );
        taken.tell("window: the rows are taken");
        view.tell("window: the list follows");
        if with {
            made.tell("worker: what each wears");
            worn.tell("window: they wear it");
            viewed.tell("window: the list follows");
        }
        rows.tell("window: a page of 40 rows");
    }
}

/// A filter by a label, and what the window does of it, with so many rows chosen.
#[test]
#[ignore = "measures, and decides nothing"]
fn very_many_rows_are_filtered_by_their_label() {
    let names = names();
    let models = PaneModels::default();
    let mut state = ready(files(&names), Vec::new());
    state.set_stickers(all_worn(&folder("a"), &names));
    let made = dressed(&mut state);
    state.dressed(made);
    models.view(&state.panes()[LEFT], true);
    for chosen in [0, 1_000, MANY] {
        for id in ["filter-worn:label:red", "filter-worn-any"] {
            let [mut on, mut on_view, mut off, mut off_view] = [(); 4].map(|()| Times::default());
            for _ in 0..9 {
                state.click_row(LEFT, 0, false, false);
                if chosen == 0 {
                    state.click_row(LEFT, 0, true, false);
                } else {
                    state.click_row(LEFT, chosen - 1, false, true);
                }
                assert_eq!(selected(&state, LEFT).len(), chosen);
                models.view(&state.panes()[LEFT], true);
                on.of(|| state.filter_by_worn(id).expect("one of the filters"));
                on_view.of(|| models.view(&state.panes()[LEFT], true));
                let left = state.panes()[LEFT].active_tab().visible().len();
                assert_eq!(
                    left,
                    if id == "filter-worn-any" {
                        MANY
                    } else {
                        MANY.div_ceil(7)
                    }
                );
                off.of(|| state.filter_cleared());
                off_view.of(|| models.view(&state.panes()[LEFT], true));
            }
            println!("--- {id}, {chosen} of 100,000 chosen");
            on.tell("window: on");
            on_view.tell("window: the list follows");
            off.tell("window: off");
            off_view.tell("window: the list follows");
        }
    }
}

/// A worker sorts rows that come in no order, and the window takes them.
#[test]
#[ignore = "measures, and decides nothing"]
fn very_many_rows_are_sorted_by_their_label() {
    let names = names();
    let stickers = all_worn(&folder("a"), &names);
    let aside = Aside {
        worn: Wearers::new(&folder("a"), false, None).wear(&stickers),
        ..Aside::default()
    };
    // Each once, in an order that looks like none.
    let mixed: Vec<Entry> = (0..MANY)
        .map(|at| file(&names[at * 7_919 % MANY]))
        .collect();
    for (key, called) in [
        (SortKey::Name, "by name"),
        (SortKey::Label, "by label"),
        (SortKey::Tags, "by tags"),
    ] {
        let mut sorts = Times::default();
        let mut sort = SortSpec::default();
        sort.primary.key = key;
        for _ in 0..9 {
            let mut rows = mixed.clone();
            sorts.of(|| put_in_order(&mut rows, sort, &aside));
        }
        sorts.tell(&format!("worker: sorted {called}"));
    }
    let models = PaneModels::default();
    let mut state = ready(files(&names), Vec::new());
    state.set_stickers(stickers);
    let made = dressed(&mut state);
    state.dressed(made);
    let [mut taken, mut view] = [(); 2].map(|()| Times::default());
    for key in [SortKey::Label, SortKey::Name].repeat(5) {
        state.sort_by(LEFT, key, false);
        let request = to_do(&mut state).1.expect("a worker sorts them");
        let sorted = request.run();
        taken.of(|| state.sorted(sorted));
        view.of(|| models.view(&state.panes()[LEFT], true));
    }
    taken.tell("window: the rows are taken");
    view.tell("window: the list follows");
}

/// The worker that lists a real folder, from its start to each thing that it tells, by turns without labels
/// and with one for each file.
#[test]
#[ignore = "measures, and decides nothing"]
fn a_folder_of_very_many_files_is_opened() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let names = names();
    for name in &names {
        std::fs::write(dir.path().join(name), "").expect("a file");
    }
    let path = VPath::local(dir.path()).expect("a local path");
    let worn = all_worn(&path, &names);
    let loader = Loader::new(Vfs::with_local());
    let mut times: Vec<[Times; 4]> = (0..3).map(|_| [(); 4].map(|()| Times::default())).collect();
    // What was looked at in one round is known in the next one.
    let mut known = Arc::clone(&worn);
    for _ in 0..9 {
        for (stickers, times) in [Arc::default(), Arc::clone(&worn), Arc::clone(&known)]
            .into_iter()
            .zip(&mut times)
        {
            let knows_it = !Arc::ptr_eq(&stickers, &worn);
            let mut state = ready(Vec::new(), Vec::new());
            let mut request = the_load(&state.go_to(path.clone()));
            request.stickers = Snapshot(Arc::clone(&stickers));
            let (tell, told) = mpsc::channel();
            let since = Instant::now();
            let _ticket = loader.request(request, move |event| {
                let _ = tell.send((since.elapsed(), event));
            });
            let mut next = Stickers::clone(&stickers);
            for (when, event) in told {
                match event {
                    LoadEvent::Listed { entries, .. } => {
                        assert_eq!(entries.len(), MANY);
                        times[0].add(when);
                    }
                    LoadEvent::Disk { seen, .. } => {
                        next.disk_seen(&seen);
                        times[1].add(when);
                    }
                    LoadEvent::Met { met, .. } => {
                        next.meet_them(met);
                        times[2].add(when);
                    }
                    LoadEvent::Space { .. } => {
                        times[3].add(when);
                        break;
                    }
                    _ => {}
                }
            }
            if !knows_it {
                known = Arc::new(next);
            }
        }
    }
    let called = ["no labels", "labels that were never looked at", "labels"];
    for (called, times) in called.into_iter().zip(times) {
        println!("--- {called}");
        let what = [
            "the rows",
            "the disk",
            "each look at 2,000 files",
            "the end",
        ];
        for (what, times) in what.into_iter().zip(times) {
            if !times.is_empty() {
                times.tell(&format!("worker: {what}"));
            }
        }
    }
}

/// A tab over `many` folders, and the turn in which all of them are counted.
fn counted(state: &mut AppState, many: usize) -> u64 {
    let desk = Desk::new(Vfs::with_local());
    let tab = state.panes()[LEFT].active_tab();
    let asked = tab.to_count(0, 39).expect("some to count");
    assert_eq!(asked.look_up(&desk).len(), many);
    assert!(asked.begin(many));
    asked.turn()
}

/// The sizes of 50,000 folders beside as many files come in, and all of them are to be counted again.
#[test]
#[ignore = "measures, and decides nothing"]
fn very_many_folders_are_counted() {
    let many = MANY / 2;
    let folders: Vec<Entry> = (0..many)
        .map(|number| dir(&format!("폴더 {number:06}")))
        .collect();
    let entries = || {
        let files = (0..many).map(|number| {
            let mut file = file(&name_of(number));
            file.size = number as u64;
            file
        });
        folders.iter().cloned().chain(files).collect::<Vec<Entry>>()
    };
    let models = PaneModels::default();
    for by_size in [false, true] {
        let [
            mut told,
            mut view,
            mut last,
            mut page,
            mut marked,
            mut again,
        ] = [(); 6].map(|()| Times::default());
        for _ in 0..5 {
            let mut state = ready(Vec::new(), Vec::new());
            list(&mut state, "c", entries(), &mut Times::default());
            if by_size {
                state.sort_by(LEFT, SortKey::Size, false);
                if let Some(request) = to_do(&mut state).1 {
                    state.sorted(request.run());
                }
            }
            let turn = counted(&mut state, many);
            let place = folder("c");
            let mut numbers = (0..many).rev();
            loop {
                let some: Vec<Counted> = numbers
                    .by_ref()
                    .take(2_000)
                    .map(|number| {
                        let path = place.join(&folders[number].name).expect("a name");
                        Counted::Done(path, sum(number as u64 * 1_000, 3, 1))
                    })
                    .collect();
                if some.is_empty() {
                    break;
                }
                told.of(|| state.tab_mut(LEFT).counted(turn, some));
                view.of(|| models.view(&state.panes()[LEFT], true));
                let pane = models.view(&state.panes()[LEFT], true);
                page.of(|| (0..40).filter_map(|row| pane.rows.row_data(row)).count());
            }
            last.of(|| {
                state.tab_mut(LEFT).counted(turn, vec![Counted::Ended]);
                to_do(&mut state)
            });
            marked.of(|| {
                let changed = HashSet::from([place.clone()]);
                state.panes()[LEFT].active_tab().changed_within(&changed);
            });
            let _ = counted(&mut state, many);
            let request = state.tab_mut(LEFT).refresh();
            let entries = entries();
            again.of(|| {
                state.loaded(LoadEvent::Listed {
                    generation: request.generation,
                    entries,
                })
            });
        }
        println!(
            "--- 50,000 folders and 50,000 files, {}",
            if by_size { "by size" } else { "by name" }
        );
        told.tell("window: the sizes of 2,000 folders");
        view.tell("window: the list follows");
        page.tell("window: a page of 40 rows");
        last.tell("window: the end of it");
        marked.tell("window: all of them are to be counted again");
        again.tell("window: the folder is listed again");
    }
    marked_in_a_collection(&folders);
}

/// The folders are in a collection, each with its whole path.
fn marked_in_a_collection(folders: &[Entry]) {
    let place = folder("c");
    let rows = folders.iter().map(|one| {
        let path = place.join(&one.name).expect("a name");
        Entry::new(row_name(&path), EntryKind::Dir)
    });
    let rows: Vec<Entry> = rows.collect();
    let mut marked = Times::default();
    for _ in 0..9 {
        let mut state = ready(Vec::new(), Vec::new());
        let request = the_load(&state.go_to(collection_path("measured")));
        state.loaded(LoadEvent::Listed {
            generation: request.generation,
            entries: rows.clone(),
        });
        let turn = counted(&mut state, rows.len());
        let all = folders
            .iter()
            .map(|one| place.join(&one.name).expect("a name"));
        let all = all.map(|path| Counted::Done(path, sum(1, 1, 0)));
        state.tab_mut(LEFT).counted(turn, all.collect());
        let changed = HashSet::from([place.clone()]);
        marked.of(|| state.panes()[LEFT].active_tab().changed_within(&changed));
        assert!(state.panes()[LEFT].active_tab().to_count(0, 39).is_some());
    }
    println!("--- 50,000 folders in a collection");
    marked.tell("window: all of them are to be counted again");
}
