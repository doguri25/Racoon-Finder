//! What goes on under its new name when a job renames a folder: tabs, their histories, closed tabs,
//! favorites, recent folders, and the folders' views.

use rf_jobs::{JobEvent, JobReport, JobSpec, MovedItem, NewName, UndoRecord};

use super::jobs::finish;
use super::*;
use crate::history::Way;
use crate::jobs::Started;
use crate::settings::{Favorite, Settings};
use crate::state::ViewMode;
use crate::words::JobWork;

/// `path` with `/` between its folders, in the folder of the tests.
fn at(path: &str) -> VPath {
    let mut parts = path.split('/');
    let first = folder(parts.next().expect("a name"));
    parts.fold(first, |path, name| path.join(name).expect("a name"))
}

fn rename(from: &str, to: &str) -> JobSpec {
    let (from, to) = (at(from), at(to));
    JobSpec::Rename { from, to }
}

/// Ends the rename `from` → `to`, which worked.
fn renamed(state: &mut AppState, id: u64, from: &str, to: &str) -> Vec<Effect> {
    finish(state, id, &rename(from, to), JobWork::Rename, |report| {
        done(report, from, to);
    })
}

/// The job number `id` of `spec`, asked for in the left pane.
fn started(id: u64, spec: &JobSpec, work: JobWork) -> Started {
    Started {
        id: JobId(id),
        spec: Some(Arc::new(spec.clone())),
        work,
        origin: Some(LEFT),
        via_history: false,
    }
}

fn done(report: &mut JobReport, from: &str, to: &str) {
    report.outputs = vec![at(to)];
    report.undo = Some(UndoRecord::Renamed {
        from: at(from),
        to: at(to),
    });
}

fn location(state: &AppState, side: usize) -> VPath {
    state.panes()[side].active_tab().location().clone()
}

/// Lists `path` with `entries` for the load that `effects` ask for.
fn listed(state: &mut AppState, effects: &[Effect], path: &VPath, entries: Vec<Entry>) {
    let request = the_load(effects);
    assert_eq!(request.path, *path);
    let _ = state.loaded(LoadEvent::Listed {
        generation: request.generation,
        entries,
    });
}

/// The folders that `way` leads to in the left pane.
fn history(state: &AppState, way: Way) -> Vec<VPath> {
    let tab = state.panes()[LEFT].active_tab();
    let places = tab.history().list(way);
    places.map(|place| place.folder.clone()).collect()
}

#[test]
fn a_tab_in_a_renamed_folder_follows() {
    let mut state = ready(vec![dir("sub"), file("x")], vec![]);
    let effects = state.go_to(at("a/sub"));
    listed(
        &mut state,
        &effects,
        &at("a/sub"),
        vec![file("1"), file("2")],
    );
    state.click_row(LEFT, 1, false, false);

    let effects = renamed(&mut state, 1, "a", "z");
    // It is the same folder: the rows and the selection stay until it is listed at its new place.
    assert_eq!(location(&state, LEFT), at("z/sub"));
    assert_eq!(rows(&state, LEFT), ["1", "2"]);
    assert_eq!(selected(&state, LEFT), [1]);
    assert_eq!(history(&state, Way::Back), [at("z")]);
    listed(
        &mut state,
        &effects,
        &at("z/sub"),
        vec![file("1"), file("2")],
    );
    assert_eq!(selected(&state, LEFT), [1]);
    assert_eq!(location(&state, RIGHT), folder("b"));

    // The undo takes it back.
    let undo = JobSpec::Undo(UndoRecord::Renamed {
        from: at("a"),
        to: at("z"),
    });
    let _ = finish(&mut state, 2, &undo, JobWork::Undo, |report| {
        done(report, "z", "a");
    });
    assert_eq!(location(&state, LEFT), at("a/sub"));
    assert_eq!(history(&state, Way::Back), [at("a")]);
}

#[test]
fn a_tab_in_a_joined_folder_follows() {
    let mut state = ready(vec![dir("s1")], vec![]);
    let effects = state.go_to(at("a/s1/s2"));
    listed(&mut state, &effects, &at("a/s1/s2"), vec![]);
    let spec = JobSpec::ComposeNames {
        items: vec![at("a/s1")],
        inside: true,
        given: Vec::new(),
    };
    // What is in a folder has its name before the folder has.
    let items = [("a/s1/s2", "a/s1/j2"), ("a/s1", "a/j1")];
    let items = items.map(|(from, to)| MovedItem {
        from: at(from),
        to: at(to),
    });
    let effects = finish(&mut state, 1, &spec, JobWork::Compose, |report| {
        report.outputs = vec![at("a/j1")];
        report.undo = Some(UndoRecord::RenamedMany {
            items: items.to_vec(),
        });
    });
    assert_eq!(location(&state, LEFT), at("a/j1/j2"));
    assert_eq!(the_load(&effects).path, at("a/j1/j2"));
}

/// Two folders change names, and so do two folders in one of them: all at once, so that each place goes one
/// step and not two.
#[test]
fn places_follow_names_that_change_places() {
    let mut state = ready(vec![dir("f"), dir("g")], vec![]);
    let effects = state.go_to(at("a/f/x"));
    listed(&mut state, &effects, &at("a/f/x"), vec![]);
    state.active = RIGHT;
    let effects = state.go_to(at("a/g"));
    listed(&mut state, &effects, &at("a/g"), vec![]);
    let items = [
        ("a/f/x", "a/f/y"),
        ("a/f/y", "a/f/x"),
        ("a/f", "a/g"),
        ("a/g", "a/f"),
    ];
    let spec = JobSpec::RenameMany {
        items: items
            .iter()
            .map(|(from, to)| NewName {
                path: at(from),
                name: to.rsplit('/').next().unwrap().to_owned(),
            })
            .collect(),
        before: None,
    };
    let items = items.map(|(from, to)| MovedItem {
        from: at(from),
        to: at(to),
    });
    let _ = finish(&mut state, 1, &spec, JobWork::Rename, |report| {
        report.outputs = ["a/g/y", "a/g/x", "a/g", "a/f"].map(at).to_vec();
        report.undo = Some(UndoRecord::RenamedMany {
            items: items.to_vec(),
        });
    });
    assert_eq!(location(&state, LEFT), at("a/g/y"));
    assert_eq!(location(&state, RIGHT), at("a/f"));
}

/// The watch of the folder tells that it is gone, and the tab goes to the folder above, all before the
/// job that has renamed the folder has ended.
#[test]
fn a_tab_that_was_sent_away_during_the_job_comes_back() {
    for stays in [true, false] {
        let mut state = ready(vec![dir("sub")], vec![]);
        let effects = state.go_to(at("a/sub"));
        listed(&mut state, &effects, &at("a/sub"), vec![]);
        let spec = rename("a/sub", "a/new");
        state.track(Started {
            origin: Some(RIGHT),
            ..started(1, &spec, JobWork::Rename)
        });
        let generation = state.panes()[LEFT].active_tab().generation();
        let _ = state.loaded(LoadEvent::Vanished { generation });
        let found = Some(at("a"));
        let effects = state.found_existing(generation, &at("a/sub"), found, Instant::now());
        listed(&mut state, &effects, &at("a"), vec![dir("new")]);
        if !stays {
            // The user goes on from there.
            let effects = state.go_to(at("other"));
            listed(&mut state, &effects, &at("other"), vec![]);
        }
        let mut report = JobReport::new(JobId(1), &spec);
        done(&mut report, "a/sub", "a/new");
        let effects = state.job_event(JobEvent::Finished {
            id: JobId(1),
            report: Arc::new(report),
        });
        if stays {
            assert_eq!(location(&state, LEFT), at("a/new"));
            assert_eq!(the_load(&effects).path, at("a/new"));
            // It has never been anywhere else.
            assert_eq!(history(&state, Way::Back), [at("a")]);
            assert_eq!(history(&state, Way::Forward), []);
        } else {
            assert_eq!(location(&state, LEFT), at("other"));
            assert_eq!(history(&state, Way::Back), [at("a"), at("a/new"), at("a")]);
        }
    }
}

/// A folder that is deleted is no renamed one, and a move takes the folder to another place, where the
/// user may not want to go.
/// A tab left a folder that another program deleted, while a job ran that has nothing to do with it. What
/// a later job does to a folder of that name is no way back.
#[test]
fn a_tab_comes_back_by_no_job_that_began_after_it_left() {
    let mut state = ready(vec![dir("sub")], vec![]);
    let long = rename("a/x1", "a/x2");
    state.track(started(9, &long, JobWork::Copy));
    let effects = state.go_to(at("a/sub"));
    listed(&mut state, &effects, &at("a/sub"), vec![]);
    let gone = state.panes()[LEFT].active_tab().generation();
    let _ = state.loaded(LoadEvent::Vanished { generation: gone });
    let effects = state.found_existing(gone, &at("a/sub"), Some(at("a")), Instant::now());
    listed(&mut state, &effects, &at("a"), vec![dir("sub")]);
    let _ = renamed(&mut state, 2, "a/sub", "a/new");
    assert_eq!(location(&state, LEFT), at("a"));
}

/// Two windows at one folder with a view of its own: both show it as before under its new name, whichever
/// hears first that the job has ended.
#[test]
fn a_renamed_folder_keeps_its_view_in_every_window() {
    let update = |state: &mut AppState, change: &dyn Fn(&mut AppState) -> Vec<Effect>| {
        let mut effects = change(state);
        state.note_visits();
        state.settle_views(&mut effects);
    };
    let share = |from: &AppState, to: &mut AppState| {
        let mut settings = Settings::default();
        from.save_sidebar(&mut settings);
        settings.set_views(from.views());
        update(to, &|state| state.take_shared(&settings));
    };
    let mode = |state: &AppState| state.panes()[LEFT].active_tab().view().mode;
    for owner_first in [true, false] {
        let (mut owner, mut other) = (ready(vec![], vec![]), ready(vec![], vec![]));
        update(&mut owner, &|state| {
            state.set_view_mode(LEFT, ViewMode::Tiles)
        });
        share(&owner, &mut other);
        assert_eq!([mode(&owner), mode(&other)], [ViewMode::Tiles; 2]);
        let spec = rename("a", "z");
        owner.track(started(1, &spec, JobWork::Rename));
        other.track_other(started(1, &spec, JobWork::Rename));
        let mut report = JobReport::new(JobId(1), &spec);
        done(&mut report, "a", "z");
        let report = Arc::new(report);
        let ended = |state: &mut AppState| {
            let report = Arc::clone(&report);
            state.job_event(JobEvent::Finished {
                id: JobId(1),
                report,
            })
        };
        if !owner_first {
            update(&mut other, &ended);
            assert_eq!(mode(&other), ViewMode::Tiles);
        }
        update(&mut owner, &ended);
        share(&owner, &mut other);
        if owner_first {
            update(&mut other, &ended);
        }
        for state in [&owner, &other] {
            assert_eq!(location(state, LEFT), at("z"));
            assert_eq!(mode(state), ViewMode::Tiles, "{owner_first}");
        }
    }
}

#[test]
fn a_tab_in_a_folder_that_is_moved_goes_to_the_folder_above() {
    let mut state = ready(vec![dir("sub")], vec![]);
    let effects = state.go_to(at("a/sub"));
    listed(&mut state, &effects, &at("a/sub"), vec![]);
    let undo = UndoRecord::Moved {
        moves: vec![MovedItem {
            from: at("a/sub"),
            to: at("b/sub"),
        }],
        created_dirs: Vec::new(),
        removed_dirs: Vec::new(),
        overwritten: 0,
        copied_dirs: Vec::new(),
    };
    let spec = JobSpec::Undo(undo.clone());
    let _ = finish(&mut state, 1, &spec, JobWork::Undo, |report| {
        report.undo = Some(undo);
    });
    assert_eq!(location(&state, LEFT), at("a/sub"));
}

#[test]
fn a_closed_tab_opens_where_its_folder_is_now() {
    let mut state = ready(vec![dir("sub")], vec![]);
    let effects = state.add_tab(LEFT);
    listed(&mut state, &effects, &at("a"), vec![dir("sub")]);
    let effects = state.go_to(at("a/sub"));
    listed(&mut state, &effects, &at("a/sub"), vec![]);
    let at_tab = state.panes()[LEFT].active();
    let _ = state.close_tab(LEFT, at_tab);
    let _ = renamed(&mut state, 1, "a/sub", "a/new");
    let effects = state.reopen_tab(LEFT);
    assert_eq!(the_load(&effects).path, at("a/new"));
}

#[test]
fn favorites_and_recent_folders_follow() {
    let mut state = ready(vec![], vec![]);
    let kept = vec![
        Favorite::new("sub".to_owned(), &at("a/sub")),
        Favorite::new("내 폴더".to_owned(), &at("a/sub/deep")),
        Favorite::new("other".to_owned(), &at("other")),
    ];
    state.set_favorites(kept, true);
    let _ = state.set_recent_folders(vec![at("a/sub"), at("other"), at("a/new")]);
    let _ = renamed(&mut state, 1, "a/sub", "a/new");
    // A name that is the folder's changes with it, one that the user gave stays.
    assert_eq!(
        state.favorites(),
        [
            Favorite::new("new".to_owned(), &at("a/new")),
            Favorite::new("내 폴더".to_owned(), &at("a/new/deep")),
            Favorite::new("other".to_owned(), &at("other")),
        ]
    );
    assert_eq!(state.recent_folders(), [at("a/new"), at("other")]);
    // Another window's rename leaves the lists as they are: that window changes them, and this one
    // reads them from the settings.
    let mut other = JobReport::new(JobId(7), &rename("other", "else"));
    done(&mut other, "other", "else");
    let _ = state.other_job_ended(&other);
    assert_eq!(state.recent_folders(), [at("a/new"), at("other")]);
}

#[test]
fn a_folder_keeps_its_view() {
    let mut state = ready(vec![dir("sub")], vec![]);
    let _ = state.set_view_mode(LEFT, ViewMode::Tiles);
    let _ = renamed(&mut state, 1, "a", "z");
    let view = state.panes()[LEFT].active_tab().view().mode;
    assert_eq!(view, ViewMode::Tiles);
    let folders: Vec<VPath> = state.views().folders().collect();
    assert_eq!(folders, [at("z")]);
}
