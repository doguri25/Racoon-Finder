//! The lists of what is below a folder, from the state's side: the flat view (FIND-06), what is
//! done to its rows, and the ways out of it.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use rf_jobs::{DeleteMethod, JobSpec, TransferMode};
use rf_platform::dnd::{DragMods, DroppedItems, Effects};
use rf_search::Walked;
use rf_vfs::SortKey;

use super::copies::copy_of;
use super::drag::{LEFT_LIST, the_submit};
use super::jobs::finish;
use super::*;
use crate::history::Way;
use crate::jobs::{JobEffect, Started};
use crate::loader::LoadEvent;
use crate::pane::{Asked, Deep, Flat, Recheck, Row, Touched, Walk};
use crate::pick::Validity;
use crate::state::SelectState;
use crate::words::{Blocked, JobWork};

/// The name of a row at `parts` below the list's folder, as this system writes it.
fn at(parts: &str) -> OsString {
    parts.split('/').collect::<PathBuf>().into_os_string()
}

/// The address of the item at `parts` below the left folder.
pub(super) fn below_a(parts: &str) -> VPath {
    parts
        .split('/')
        .fold(folder("a"), |path, name| path.join(name).expect("a name"))
}

/// The row of an item at `parts` below the list's folder, as a walk makes it.
fn row(parts: &str, kind: EntryKind) -> Row {
    let mut entry = Entry::new(at(parts), kind);
    entry.label = Path::new(&entry.name).file_name().map(OsString::from);
    Arc::new(entry)
}

pub(super) fn a_file(parts: &str) -> Row {
    row(parts, EntryKind::File)
}

fn a_dir(parts: &str) -> Row {
    row(parts, EntryKind::Dir)
}

/// What a walk that has read everything says at its end.
pub(super) fn whole() -> Walked {
    Walked {
        folders: 3,
        ..Walked::default()
    }
}

/// `rows` as the walk of `request` hands them over, in the request's order.
pub(super) fn found(request: &LoadRequest, mut rows: Vec<Row>, done: Option<Walked>) -> LoadEvent {
    rf_vfs::sort_entries(&mut rows, &request.sort);
    LoadEvent::Found {
        generation: request.generation,
        sort: request.sort,
        entries: rows,
        done,
    }
}

/// Runs `command` in the active pane, and what every change ends with (the views settle).
pub(super) fn run(state: &mut AppState, command: Command) -> Vec<Effect> {
    let mut effects = state
        .key(command, NONE, Paging::rows(10), Instant::now())
        .unwrap_or_default();
    state.settle_views(&mut effects);
    effects
}

/// A window whose left pane shows the flat view of `a`, the walk on its way, and its request.
pub(super) fn walking() -> (AppState, LoadRequest) {
    let mut state = ready(
        vec![dir("1월"), dir("2월"), file("x.txt")],
        vec![dir("백업")],
    );
    let effects = run(&mut state, Command::FlatView);
    let request = the_load(&effects);
    (state, request)
}

/// A window whose left pane shows the flat view of `a`, read to its end: `rows`.
pub(super) fn flat(rows: Vec<Row>) -> AppState {
    let (mut state, request) = walking();
    assert_eq!(
        state.loaded(found(&request, rows, Some(whole()))),
        Vec::new()
    );
    state
}

/// The three files of the tests: two of one name in two folders, and one in the folder itself.
pub(super) fn three_files() -> Vec<Row> {
    vec![
        a_file("1월/보고서.txt"),
        a_file("2월/보고서.txt"),
        a_file("x.txt"),
    ]
}

/// The files of [`three_files`] and the folders they are in.
fn with_folders() -> Vec<Row> {
    let mut rows = three_files();
    rows.extend([a_dir("1월"), a_dir("2월")]);
    rows
}

fn index_of(state: &AppState, parts: &str) -> usize {
    let name = at(parts);
    state.panes()[LEFT]
        .active_tab()
        .visible()
        .iter()
        .position(|entry| entry.name == name)
        .unwrap_or_else(|| panic!("{parts} is among {:?}", rows(state, LEFT)))
}

/// Selects the rows at `parts` of the left pane.
pub(super) fn choose(state: &mut AppState, parts: &[&str]) {
    let indices: Vec<usize> = parts.iter().map(|parts| index_of(state, parts)).collect();
    let (selection, rows) = state.panes[LEFT].active_tab_mut().selection_mut();
    selection.clear();
    for index in indices {
        selection.toggle(index, rows);
    }
}

pub(super) fn notices(effects: &[Effect]) -> Vec<&str> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Notice(text) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// The paths of the delete `effects` ask for.
fn trashed(effects: &[Effect]) -> Vec<VPath> {
    match effects {
        [Effect::CheckTrash { paths }] => paths.clone(),
        other => panic!("a look at the trash, got {other:?}"),
    }
}

#[test]
fn the_rows_of_a_flat_view_stand_for_files_below() {
    let (mut state, request) = walking();
    // The same folder, everything below it, and the files alone.
    assert_eq!(request.path, folder("a"));
    let deep = request.deep.as_ref().expect("a walk");
    assert_eq!(deep.query.kinds, rf_search::Kinds::Files);
    let tab = state.panes()[LEFT].active_tab();
    assert_eq!(tab.location(), &folder("a"));
    assert_eq!(tab.deep().map(Deep::walk), Some(Walk::Going));
    assert_eq!(rows(&state, LEFT), [] as [&str; 0]);
    // Where each is comes right after its name.
    assert_eq!(tab.view().columns[0].column, Column::Path);

    state.loaded(found(&request, three_files(), Some(whole())));
    let tab = state.panes()[LEFT].active_tab();
    assert_eq!(tab.deep().map(Deep::walk), Some(Walk::Ended(whole())));
    let paths: Vec<Option<VPath>> = tab
        .visible()
        .iter()
        .map(|entry| tab.path_of(entry))
        .collect();
    assert_eq!(
        paths,
        [
            Some(below_a("x.txt")),
            Some(below_a("1월/보고서.txt")),
            Some(below_a("2월/보고서.txt")),
        ]
    );
    // Enter opens the one the cursor is on, by its own address.
    choose(&mut state, &["2월/보고서.txt"]);
    let index = index_of(&state, "2월/보고서.txt");
    state.open_row(LEFT, index);
    assert_eq!(rows(&state, LEFT).len(), 3, "the list stays");
}

#[test]
fn of_two_items_of_one_name_only_the_one_chosen_goes() {
    let mut state = flat(three_files());
    choose(&mut state, &["2월/보고서.txt"]);
    assert_eq!(selected(&state, LEFT).len(), 1);
    let effects = run(&mut state, Command::Trash);
    assert_eq!(trashed(&effects), [below_a("2월/보고서.txt")]);
    let effects = state.trash_checked(trashed(&effects), vec![]);
    let [
        Effect::Job(JobEffect::Submit {
            spec: JobSpec::Delete(spec),
            ..
        }),
    ] = effects.as_slice()
    else {
        panic!("one delete, got {effects:?}");
    };
    assert_eq!(spec.paths, [below_a("2월/보고서.txt")]);
    assert_eq!(spec.method, DeleteMethod::Trash);

    // Both, dragged into one folder: two items with one target, which the engine asks about
    // when it comes to the second.
    choose(&mut state, &["1월/보고서.txt", "2월/보고서.txt"]);
    let index = index_of(&state, "1월/보고서.txt");
    state.press_row(LEFT, index, false, false);
    let id = state.drag_id();
    let effects = state.drop_items(
        id,
        DropSpot::Pane {
            side: RIGHT,
            row: Some(0),
        },
    );
    let (JobSpec::Transfer(spec), _) = the_submit(&effects) else {
        panic!("a transfer");
    };
    let target = folder("b")
        .join("백업")
        .and_then(|path| path.join("보고서.txt"))
        .expect("a name");
    let items: Vec<(VPath, VPath)> = spec
        .items
        .into_iter()
        .map(|item| (item.source, item.target))
        .collect();
    assert_eq!(
        items,
        [
            (below_a("1월/보고서.txt"), target.clone()),
            (below_a("2월/보고서.txt"), target),
        ]
    );
    assert_eq!(spec.options.conflict, rf_jobs::ConflictPolicy::Ask);
}

#[test]
fn a_folder_chosen_with_what_is_in_it_goes_as_one() {
    let mut state = flat(with_folders());
    // Everything: the two folders take their files along.
    run(&mut state, Command::SelectAll);
    assert_eq!(selected(&state, LEFT).len(), 5);
    let effects = run(&mut state, Command::Trash);
    assert_eq!(
        trashed(&effects),
        [below_a("1월"), below_a("2월"), below_a("x.txt")]
    );
    // The same for a copy, and for the picker of a move.
    let effects = run(&mut state, Command::MoveTo);
    assert_eq!(notices(&effects), [] as [&str; 0]);
    let Some(Modal::Pick(picker)) = state.modal() else {
        panic!("the picker shows");
    };
    assert_eq!(
        picker.request.sources,
        [below_a("1월"), below_a("2월"), below_a("x.txt")]
    );
    // A file whose folder is not chosen goes by itself.
    let mut state = flat(with_folders());
    choose(&mut state, &["1월", "1월/보고서.txt", "2월/보고서.txt"]);
    let effects = run(&mut state, Command::Trash);
    assert_eq!(
        trashed(&effects),
        [below_a("1월"), below_a("2월/보고서.txt")]
    );
}

#[test]
fn found_rows_merge_in_the_order_of_the_tab() {
    let (mut state, request) = walking();
    state.loaded(found(&request, vec![a_file("2월/나.txt")], None));
    assert_eq!(rows(&state, LEFT).len(), 1);
    state.loaded(LoadEvent::Searching {
        generation: request.generation,
        folders: 40,
        found: 2,
    });
    let deep = state.panes()[LEFT].active_tab().deep().expect("a walk");
    assert_eq!((deep.folders(), deep.found()), (40, 2));
    // Another order while the folders are read: the walk is told, and brings its rows in it.
    let effects = {
        let mut effects = state.sort_by(LEFT, SortKey::Folder, false);
        state.settle_views(&mut effects);
        effects
    };
    let [Effect::SortFound { generation, sort }] = effects.as_slice() else {
        panic!("the walk's order, got {effects:?}");
    };
    assert_eq!(*generation, request.generation);
    assert_eq!(sort.primary.key, SortKey::Folder);
    let mut sorted = request.clone();
    sorted.sort = *sort;
    state.loaded(found(
        &sorted,
        vec![a_file("2월/나.txt"), a_file("가.txt"), a_file("1월/다.txt")],
        Some(whole()),
    ));
    // By the folders: the list's own first.
    let names: Vec<OsString> = state.panes()[LEFT]
        .active_tab()
        .visible()
        .iter()
        .map(|entry| entry.name.clone())
        .collect();
    assert_eq!(names, [at("가.txt"), at("1월/다.txt"), at("2월/나.txt")]);
}

#[test]
fn what_an_earlier_walk_still_finds_reaches_no_list() {
    // Back while the folders are read, and the late rows come.
    let (mut state, first) = walking();
    let back = the_load(&run(&mut state, Command::Back));
    assert_eq!(back.deep, None);
    assert_eq!(state.loaded(found(&first, three_files(), None)), []);
    assert_eq!(rows(&state, LEFT), [] as [&str; 0]);
    state.loaded(LoadEvent::Listed {
        generation: back.generation,
        entries: vec![file("x.txt")],
    });
    state.loaded(found(&first, three_files(), Some(whole())));
    assert_eq!(rows(&state, LEFT), ["x.txt"]);
    // Asked for again, and the old one's rows again.
    let again = the_load(&run(&mut state, Command::FlatView));
    assert!(again.generation > first.generation);
    state.loaded(found(&first, three_files(), None));
    assert_eq!(rows(&state, LEFT), [] as [&str; 0]);
    // To another folder.
    let other = the_load(&state.go_to(folder("c")));
    state.loaded(found(&again, three_files(), None));
    state.loaded(LoadEvent::Failed {
        generation: again.generation,
        kind: ErrorKind::NotFound,
    });
    assert_eq!(state.panes()[LEFT].active_tab().location(), &other.path);
    assert_eq!(
        state.panes()[LEFT].active_tab().status(),
        LoadStatus::Loading
    );
}

#[test]
fn stopping_keeps_what_was_found_and_nothing_comes_after() {
    let (mut state, request) = walking();
    state.loaded(found(&request, vec![a_file("1월/보고서.txt")], None));
    // Esc with a row chosen clears the selection first.
    choose(&mut state, &["1월/보고서.txt"]);
    run(&mut state, Command::ClearSelection);
    assert!(state.panes()[LEFT].active_tab().walking());
    run(&mut state, Command::ClearSelection);
    let tab = state.panes()[LEFT].active_tab();
    assert!(!tab.walking());
    assert_eq!(tab.deep().map(Deep::walk), Some(Walk::Stopped));
    assert_eq!(tab.status(), LoadStatus::Ready);
    state.loaded(found(&request, three_files(), Some(whole())));
    assert_eq!(rows(&state, LEFT).len(), 1);
    // The strip's button is the same, and does nothing more once it has stopped.
    assert_eq!(state.deep_stop(LEFT), []);
    // F5 reads the folders again.
    let again = the_load(&run(&mut state, Command::Refresh));
    assert!(again.deep.is_some());
    assert!(state.panes()[LEFT].active_tab().walking());
    state.loaded(found(&again, three_files(), Some(whole())));
    assert_eq!(rows(&state, LEFT).len(), 3);
}

#[test]
fn reading_again_keeps_the_rows_until_the_end() {
    let mut state = flat(three_files());
    choose(&mut state, &["x.txt"]);
    let again = the_load(&run(&mut state, Command::Refresh));
    assert_eq!(rows(&state, LEFT).len(), 3);
    state.loaded(found(&again, vec![a_file("x.txt")], None));
    assert_eq!(rows(&state, LEFT).len(), 3);
    state.loaded(found(
        &again,
        vec![a_file("2월/보고서.txt"), a_file("x.txt")],
        Some(whole()),
    ));
    assert_eq!(rows(&state, LEFT).len(), 2);
    assert_eq!(selected(&state, LEFT), [index_of(&state, "x.txt")]);
}

#[test]
fn up_back_and_close_leave_the_list_for_its_folder() {
    for way in ["up", "back", "close", "again"] {
        let mut state = flat(three_files());
        let effects = match way {
            "up" => run(&mut state, Command::Up),
            "back" => run(&mut state, Command::Back),
            "again" => run(&mut state, Command::FlatView),
            _ => state.deep_close(LEFT),
        };
        let request = the_load(&effects);
        assert_eq!((request.path, request.deep), (folder("a"), None), "{way}");
        let tab = state.panes()[LEFT].active_tab();
        assert!(tab.deep().is_none(), "{way}");
        // Forward is the list again.
        assert_eq!(tab.history().list(Way::Forward).count(), 1, "{way}");
        assert_eq!(tab.history().list(Way::Back).count(), 0, "{way}");
    }
}

#[test]
fn forward_searches_again() {
    let mut state = flat(three_files());
    run(&mut state, Command::Up);
    let entries = state.history_entries(Way::Forward);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].folder, folder("a"));
    assert_eq!(entries[0].asked, Some(Asked::Flat(Flat::Files)));
    let request = the_load(&run(&mut state, Command::Forward));
    assert_eq!(request.path, folder("a"));
    assert!(request.deep.is_some());
    assert!(state.panes()[LEFT].active_tab().walking());
    // A folder of the list opens as a folder, and Back is the list.
    let mut state = flat(with_folders());
    let index = index_of(&state, "2월");
    let request = the_load(&state.open_row(LEFT, index));
    assert_eq!((request.path, request.deep), (below_a("2월"), None));
    let request = the_load(&run(&mut state, Command::Back));
    assert_eq!(request.path, folder("a"));
    assert!(request.deep.is_some());
}

#[test]
fn what_makes_an_item_is_refused_in_a_deep_list_and_says_why() {
    let mut state = flat(three_files());
    let up = keys::shortcut(&Command::Up, Os::CURRENT).expect("a key");
    for (command, what) in [
        (Command::NewFolder, Blocked::NewFolder),
        (Command::Paste, Blocked::Paste),
        (Command::PasteMove, Blocked::Paste),
    ] {
        let effects = run(&mut state, command.clone());
        assert_eq!(
            effects,
            [Effect::Notice(words::deep_blocked(what, &up))],
            "{command:?}"
        );
        assert!(state.modal().is_none());
    }
    let effects = state.new_file();
    assert_eq!(
        effects,
        [Effect::Notice(words::deep_blocked(Blocked::NewFile, &up))]
    );
    assert_eq!(
        words::deep_blocked(Blocked::NewFolder, "Alt+↑"),
        "하위 폴더까지 모은 목록에는 새 폴더를 만들 수 없습니다. 위로(Alt+↑)를 누르면 폴더로 돌아갑니다"
    );
    // A paste of the item menu goes into the folder chosen, and nowhere else.
    choose(&mut state, &["x.txt"]);
    let effects = state.paste_from_menu(false);
    assert_eq!(
        notices(&effects),
        [words::deep_blocked(Blocked::Paste, &up)]
    );
    let mut state = flat(with_folders());
    choose(&mut state, &["2월"]);
    let effects = state.paste_from_menu(false);
    assert!(notices(&effects).is_empty(), "{effects:?}");
    // The folder itself takes them all, as ever.
    run(&mut state, Command::Up);
    run(&mut state, Command::NewFolder);
    assert!(state.modal().is_some());
}

#[test]
fn a_drop_goes_onto_a_folder_of_the_list_and_not_into_the_list() {
    let mut state = flat(with_folders());
    // From the other pane: nowhere in particular is no folder, and a drop there says so.
    state.activate(RIGHT);
    state.press_row(RIGHT, 0, false, false);
    let id = state.drag_id();
    assert_eq!(state.drop_offer(id, LEFT_LIST), None);
    let effects = state.drop_items(id, LEFT_LIST);
    assert_eq!(
        notices(&effects),
        ["여기에 놓을 수 없습니다: 하위 폴더까지 모은 목록입니다. 폴더 위에 놓으세요"]
    );
    let onto = DropSpot::Pane {
        side: LEFT,
        row: Some(index_of(&state, "2월")),
    };
    assert_eq!(
        state.drop_offer(id, onto).map(|offer| offer.folder),
        Some(below_a("2월"))
    );
    // A file's row is the list, as in a folder.
    let file = DropSpot::Pane {
        side: LEFT,
        row: Some(index_of(&state, "x.txt")),
    };
    assert_eq!(state.drop_offer(id, file), None);

    // Within the list: into a folder of it, but for the item that is there already.
    choose(&mut state, &["2월/보고서.txt", "x.txt"]);
    let index = index_of(&state, "x.txt");
    state.press_row(LEFT, index, false, false);
    let id = state.drag_id();
    let onto = DropSpot::Pane {
        side: LEFT,
        row: Some(index_of(&state, "2월")),
    };
    let effects = state.drop_items(id, onto);
    let (JobSpec::Transfer(spec), _) = the_submit(&effects) else {
        panic!("a transfer");
    };
    assert_eq!(spec.mode, TransferMode::Move);
    let sources: Vec<VPath> = spec.items.into_iter().map(|item| item.source).collect();
    assert_eq!(sources, [below_a("x.txt")]);
    // Let go where it began, over the list: nothing, and nothing said.
    state.press_row(LEFT, index, false, false);
    let id = state.drag_id();
    assert_eq!(state.drop_items(id, LEFT_LIST), []);
}

#[test]
fn a_drag_of_another_app_is_told_the_same() {
    let mut state = flat(three_files());
    let path = folder("밖").join("y.txt").expect("a name");
    let dragged = DroppedItems {
        paths: vec![path.as_local().expect("a local path").to_path_buf()],
        ..DroppedItems::default()
    };
    let (keys, allowed) = (DragMods::default(), Effects::COPY | Effects::MOVE);
    // The window says why beside the pointer, and the drop does nothing.
    assert_eq!(
        state.outside_hover(Some(LEFT_LIST), &dragged, keys, allowed),
        Hover::Refused(Validity::DeepList)
    );
    let (done, effects) = state.outside_drop(Some(LEFT_LIST), dragged, keys, allowed, false);
    assert_eq!((done, effects), (None, Vec::new()));
}

#[test]
fn a_renamed_row_keeps_its_folder() {
    let mut state = flat(three_files());
    choose(&mut state, &["2월/보고서.txt"]);
    run(&mut state, Command::Rename);
    let Some(Modal::Name(dialog)) = state.modal() else {
        panic!("the name window shows");
    };
    // The name it shows is the item's own.
    assert_eq!(dialog.text, "보고서.txt");
    let effects = state.name_confirmed("요약.txt");
    let (spec, _) = the_submit(&effects);
    let JobSpec::Rename { from, to } = &spec else {
        panic!("a rename, got {spec:?}");
    };
    assert_eq!(
        (from, to),
        (&below_a("2월/보고서.txt"), &below_a("2월/요약.txt"))
    );
    let effects = ended(&mut state, &spec, JobWork::Rename, |report| {
        report.outputs = vec![below_a("2월/요약.txt")];
    });
    // What the job touched is looked at again on a worker, by the names of the rows.
    let [recheck] = rechecks(&effects)[..] else {
        panic!("one look, got {effects:?}");
    };
    assert_eq!(recheck.folder, folder("a"));
    assert_eq!(
        recheck.items,
        [
            Touched {
                name: at("2월/요약.txt"),
                was: Some(at("2월/보고서.txt")),
            },
            Touched {
                name: at("2월/보고서.txt"),
                was: None,
            },
        ]
    );
    assert_eq!(recheck.rows.len(), 3);
    // Its answer: the row under its new name, in its folder and chosen.
    state.loaded(LoadEvent::Rechecked {
        generation: recheck.generation,
        changes: vec![
            rf_vfs::Change::Removed(at("2월/보고서.txt")),
            rf_vfs::Change::Upsert(Arc::unwrap_or_clone(a_file("2월/요약.txt"))),
        ],
    });
    assert_eq!(rows(&state, LEFT).len(), 3);
    assert_eq!(selected(&state, LEFT), [index_of(&state, "2월/요약.txt")]);
}

/// Ends the job `spec`, followed as `work`, with the report `edit` makes.
pub(super) fn ended(
    state: &mut AppState,
    spec: &JobSpec,
    work: JobWork,
    edit: impl FnOnce(&mut JobReport),
) -> Vec<Effect> {
    state.track(Started {
        id: JobId(7),
        spec: Some(Arc::new(spec.clone())),
        work,
        origin: Some(LEFT),
        via_history: false,
    });
    let mut report = JobReport::new(JobId(7), spec);
    edit(&mut report);
    state.job_event(rf_jobs::JobEvent::Finished {
        id: JobId(7),
        report: Arc::new(report),
    })
}

pub(super) fn rechecks(effects: &[Effect]) -> Vec<&Recheck> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Recheck(recheck) => Some(recheck),
            _ => None,
        })
        .collect()
}

#[test]
fn what_a_job_touched_while_the_folders_were_read_is_looked_at_once_more() {
    let (mut state, request) = walking();
    state.loaded(found(&request, vec![a_file("x.txt")], None));
    let (spec, _) = copy_of(&["x.txt"]);
    // A copy into the other pane's folder touches nothing below this one.
    let effects = ended(&mut state, &spec, JobWork::Copy, |_| {});
    assert!(rechecks(&effects).is_empty(), "{effects:?}");
    let effects = trash_ended(&mut state, "1월/보고서.txt");
    let first: Vec<Recheck> = rechecks(&effects).into_iter().cloned().collect();
    assert_eq!(first.len(), 1);
    // The walk had read it before the job took it away, and hands it over at its end: it is
    // looked at once more, after the look under way.
    let effects = state.loaded(found(&request, three_files(), Some(whole())));
    assert!(rechecks(&effects).is_empty(), "{effects:?}");
    let effects = state.loaded(looked(&first[0], &["1월/보고서.txt"]));
    let [recheck] = rechecks(&effects)[..] else {
        panic!("one more look, got {effects:?}");
    };
    assert_eq!(recheck.items, first[0].items);
    let last = looked(recheck, &[]);
    assert_eq!(state.loaded(last), []);
}

/// The trash took the item at `parts` below the left folder: what the state asks for.
fn trash_ended(state: &mut AppState, parts: &str) -> Vec<Effect> {
    let gone = JobSpec::Delete(rf_jobs::DeleteSpec {
        paths: vec![below_a(parts)],
        method: DeleteMethod::Trash,
        errors: rf_jobs::ErrorPolicy::Continue,
        retried: false,
    });
    ended(state, &gone, JobWork::Trash, |_| {})
}

/// The answer of the look `recheck`: the items at `gone` are no longer there.
fn looked(recheck: &Recheck, gone: &[&str]) -> LoadEvent {
    LoadEvent::Rechecked {
        generation: recheck.generation,
        changes: gone
            .iter()
            .map(|parts| rf_vfs::Change::Removed(at(parts)))
            .collect(),
    }
}

/// Two looks at once could answer the other way round, and the older one bring back what the
/// newer had found gone.
#[test]
fn what_jobs_touched_is_looked_at_one_look_after_another() {
    let mut state = flat(three_files());
    let effects = trash_ended(&mut state, "x.txt");
    let first = rechecks(&effects)[0].clone();
    let effects = trash_ended(&mut state, "1월/보고서.txt");
    assert!(rechecks(&effects).is_empty(), "{effects:?}");
    let effects = trash_ended(&mut state, "2월/보고서.txt");
    assert!(rechecks(&effects).is_empty(), "{effects:?}");
    // The next one takes all that came since, with the rows as they are by then. A look that
    // found nothing lets it go too.
    let effects = state.loaded(looked(&first, &["x.txt"]));
    let [second] = rechecks(&effects)[..] else {
        panic!("the next look, got {effects:?}");
    };
    let names: Vec<&OsString> = second.items.iter().map(|item| &item.name).collect();
    assert_eq!(names, [&at("1월/보고서.txt"), &at("2월/보고서.txt")]);
    assert_eq!(second.rows.len(), 2);
    assert_eq!(state.loaded(looked(second, &[])), []);
    let effects = trash_ended(&mut state, "1월/보고서.txt");
    let third = rechecks(&effects)[0].clone();
    // Another walk (F5) finds things as they are: it waits for no look of the list before it.
    let request = the_load(&run(&mut state, Command::Refresh));
    assert_eq!(state.loaded(looked(&third, &["1월/보고서.txt"])), []);
    let effects = state.loaded(found(&request, three_files(), Some(whole())));
    assert!(rechecks(&effects).is_empty(), "{effects:?}");
    assert_eq!(rechecks(&trash_ended(&mut state, "x.txt")).len(), 1);
}

/// Behind the tray icon nothing is looked at. Back from it, only the walk the rest cut off goes
/// again: a list that is whole, or that the user stopped, stays as it is, but for what jobs
/// touched.
#[test]
fn a_list_comes_back_from_the_tray_without_another_walk() {
    let hidden = |state: &mut AppState| {
        state.set_tray(true);
        state.set_resident(true);
        state.request_close();
        assert!(state.folders_rest());
    };
    let left_loads = |effects: &[Effect]| -> usize {
        let of_a = |request: &LoadRequest| request.path == folder("a");
        loads(effects)
            .into_iter()
            .filter(|request| of_a(request))
            .count()
    };
    // Stopped by the user, with a look under way that the rest stops.
    let (mut state, request) = walking();
    state.loaded(found(&request, three_files(), None));
    state.deep_stop(LEFT);
    let effects = trash_ended(&mut state, "x.txt");
    assert_eq!(rechecks(&effects).len(), 1);
    hidden(&mut state);
    let effects = trash_ended(&mut state, "1월/보고서.txt");
    assert!(rechecks(&effects).is_empty(), "{effects:?}");
    let effects = state.show_asked();
    assert_eq!(left_loads(&effects), 0, "{effects:?}");
    let [look] = rechecks(&effects)[..] else {
        panic!("one look, got {effects:?}");
    };
    let names: Vec<&OsString> = look.items.iter().map(|item| &item.name).collect();
    assert_eq!(names, [&at("x.txt"), &at("1월/보고서.txt")]);
    let deep = |state: &AppState| state.panes()[LEFT].active_tab().deep().map(Deep::walk);
    assert_eq!(deep(&state), Some(Walk::Stopped));
    // Whole, and touched by nothing.
    let mut state = flat(three_files());
    hidden(&mut state);
    let effects = state.show_asked();
    assert_eq!((left_loads(&effects), rechecks(&effects).len()), (0, 0));
    assert_eq!(deep(&state), Some(Walk::Ended(whole())));
    // Cut off.
    let (mut state, _) = walking();
    hidden(&mut state);
    assert_eq!(left_loads(&state.show_asked()), 1);
}

/// The rows move while the folders are read: a double click opens the item both its presses were
/// on, or nothing.
#[test]
fn a_double_click_opens_no_item_that_came_under_the_pointer() {
    let press = |state: &mut AppState, row: usize| {
        state.press_row(LEFT, row, false, false);
        state.release_row(LEFT, row);
    };
    let opened = |parts: &str| [Effect::OpenFile(below_a(parts))];
    let (mut state, request) = walking();
    state.loaded(found(&request, vec![a_file("x.txt")], None));
    press(&mut state, 0);
    state.loaded(found(
        &request,
        vec![a_file("1.txt"), a_file("x.txt")],
        None,
    ));
    press(&mut state, 0);
    assert_eq!(state.open_pressed(LEFT, 0), []);
    // Both on one item, which moves after the second press, or before it with the pointer.
    press(&mut state, 1);
    press(&mut state, 1);
    let three = ["0.txt", "1.txt", "x.txt"].map(a_file).to_vec();
    state.loaded(found(&request, three, None));
    assert_eq!(state.open_pressed(LEFT, 1), opened("x.txt"));
    press(&mut state, 2);
    press(&mut state, 2);
    assert_eq!(state.open_pressed(LEFT, 2), opened("x.txt"));
    // Without a press known (another way to the row), the row itself.
    assert_eq!(state.open_pressed(LEFT, 0), opened("0.txt"));
}

#[test]
fn the_view_of_the_folder_is_not_changed_by_its_flat_view() {
    let mut state = flat(three_files());
    state.sort_by(LEFT, SortKey::Size, false);
    state.toggle_column(LEFT, Column::Modified);
    let shown = state.panes()[LEFT].active_tab().view().clone();
    assert_eq!(shown.sort.primary.key, SortKey::Size);
    assert!(shown.shows(Column::Path));
    // The folder itself has the view it had.
    run(&mut state, Command::Up);
    let view = state.panes()[LEFT].active_tab().view();
    assert_eq!(view, &FolderView::default());
    assert!(!view.shows(Column::Path));
    assert_eq!(state.views().own(&folder("a")), None);
}

#[test]
fn the_folders_show_too_when_asked_for() {
    let mut state = flat(three_files());
    let effects = state.deep_folders(LEFT);
    let request = the_load(&effects);
    let deep = request.deep.as_ref().expect("a walk");
    assert_eq!(deep.query.kinds, rf_search::Kinds::All);
    assert_eq!(state.flat(), Flat::All);
    // One place of the history, not two.
    let tab = state.panes()[LEFT].active_tab();
    assert_eq!(tab.history().list(Way::Back).count(), 1);
    // The next flat view has them too, and none has them once they are off.
    state.activate(RIGHT);
    let request = the_load(&run(&mut state, Command::FlatView));
    assert_eq!(request.path, folder("b"));
    let deep = request.deep.as_ref().expect("a walk");
    assert_eq!(deep.query.kinds, rf_search::Kinds::All);
    state.deep_folders(RIGHT);
    assert_eq!(state.flat(), Flat::Files);
    // Nothing of the kind for a folder.
    run(&mut state, Command::Up);
    assert_eq!(state.deep_folders(RIGHT), []);
}

/// A window whose left pane shows the flat view of `a` by folder, read to its end: `rows`.
fn by_folder(rows: Vec<Row>) -> AppState {
    let mut state = flat(three_files());
    let request = the_load(&state.deep_by_folder(LEFT));
    state.loaded(found(&request, rows, Some(whole())));
    state
}

/// The rows of the left pane by their ways from the list's folder, a folder's with a slash.
fn ways(state: &AppState) -> Vec<String> {
    let rows = state.panes()[LEFT].active_tab().visible().iter();
    rows.map(|row| {
        let names: Vec<_> = Path::new(&row.name)
            .iter()
            .map(|name| name.to_string_lossy())
            .collect();
        let mark = if row.kind == EntryKind::Dir { "/" } else { "" };
        names.join("/") + mark
    })
    .collect()
}

#[test]
fn the_files_gather_under_their_folders() {
    let mut state = flat(three_files());
    state.settle_views(&mut Vec::new());
    assert!(state.panes()[LEFT].active_tab().view().shows(Column::Path));
    state.toggle_column(LEFT, Column::Created);
    let effects = state.deep_by_folder(LEFT);
    let request = the_load(&effects);
    let deep = request.deep.as_ref().expect("a walk");
    assert_eq!(deep.query.kinds, rf_search::Kinds::All);
    assert!(request.sort.by_folder);
    assert_eq!(state.flat(), Flat::ByFolder);
    // One place of the history, as with the folders.
    let tab = state.panes()[LEFT].active_tab();
    assert_eq!(tab.history().list(Way::Back).count(), 1);
    // The heads tell where the files are, in the place of the column. The others stay.
    assert!(!tab.view().shows(Column::Path) && tab.view().shows(Column::Created));
    let mut rows = with_folders();
    rows.extend([a_file("1월/가.txt"), a_dir("빈 폴더"), a_dir("빈 폴더/안")]);
    state.loaded(found(&request, rows, Some(whole())));
    // A folder without a file of its own heads nothing.
    let sorted = [
        "x.txt",
        "1월/",
        "1월/가.txt",
        "1월/보고서.txt",
        "2월/",
        "2월/보고서.txt",
    ];
    assert_eq!(ways(&state), sorted);
    let tab = state.panes()[LEFT].active_tab();
    assert_eq!(tab.unfiltered(), 4, "the files");
    assert_eq!(tab.deep().map(Deep::found), Some(4));
    assert_eq!(tab.status_parts(None)[0], "항목 4개");
    // The other way about, the files of each folder turn, and the screen is told the order the
    // user chose, not that the folders come first of it.
    let mut effects = state.sort_by(LEFT, SortKey::Name, false);
    state.settle_views(&mut effects);
    assert_eq!(
        ways(&state),
        [
            "x.txt",
            "1월/",
            "1월/보고서.txt",
            "1월/가.txt",
            "2월/",
            "2월/보고서.txt",
        ]
    );
    assert!(!state.panes()[LEFT].active_tab().sort().by_folder);

    // The folders show anyway: whether they do is no choice now, and is as it was afterwards.
    assert_eq!(state.deep_folders(LEFT), []);
    let request = the_load(&state.deep_by_folder(LEFT));
    assert_eq!(state.flat(), Flat::Files);
    assert!(!request.sort.by_folder);
    let deep = request.deep.as_ref().expect("a walk");
    assert_eq!(deep.query.kinds, rf_search::Kinds::Files);
    let view = state.panes()[LEFT].active_tab().view();
    assert_eq!(view.columns[0].column, Column::Path);
    assert!(view.shows(Column::Created));
    // Nothing of the kind for a folder.
    run(&mut state, Command::Up);
    assert_eq!(state.deep_by_folder(LEFT), []);
    // The next run begins with the rows the last one had.
    state.set_flat(Flat::ByFolder);
    let request = the_load(&run(&mut state, Command::FlatView));
    assert!(request.sort.by_folder);
    let view = state.panes()[LEFT].active_tab().view();
    assert!(!view.shows(Column::Path));
}

/// 패턴으로 선택… counts and selects files, not the head that has the same name.
#[test]
fn a_pattern_finds_no_heads() {
    let mut state = by_folder(vec![
        a_dir("보고서"),
        a_file("보고서/a.txt"),
        a_dir("2월"),
        a_file("2월/보고서"),
        a_file("x.txt"),
    ]);
    run(&mut state, Command::SelectPattern);
    let effects = state.pattern_edited("보고서");
    let [.., Effect::MatchNames(request)] = effects.as_slice() else {
        panic!("the names to match, got {effects:?}");
    };
    assert_eq!(request.rows.len(), 3);
    let matched = request.clone().run(&|| true).expect("matched");
    state.pattern_matched(matched);
    state.pattern_confirmed("보고서");
    assert_eq!(selected(&state, LEFT), [index_of(&state, "2월/보고서")]);
}

#[test]
fn a_head_shows_only_over_rows_that_show() {
    let mut rows = with_folders();
    rows.extend([a_file("2월/메모.txt"), a_dir("3월"), a_file("3월/메모.txt")]);
    let mut state = by_folder(rows);
    assert_eq!(ways(&state).len(), 8);
    state.filter_edited("보고서");
    assert_eq!(
        ways(&state),
        ["1월/", "1월/보고서.txt", "2월/", "2월/보고서.txt"]
    );
    let tab = state.panes()[LEFT].active_tab();
    assert_eq!(tab.unfiltered(), 5);
    // Not by the name of a folder, whose files would show without a reason.
    state.filter_edited("1월");
    assert_eq!(ways(&state), [] as [&str; 0]);
    state.filter_edited("");
    assert_eq!(ways(&state).len(), 8);
}

/// The flat view of the other pane went over to the folders' heads: what 폴더도 보기 of this one says it
/// does, it does.
#[test]
fn the_box_of_one_list_does_what_it_says_whatever_the_other_shows() {
    let mut state = flat(three_files());
    state.activate(RIGHT);
    run(&mut state, Command::FlatView);
    state.deep_by_folder(RIGHT);
    assert_eq!(state.flat(), Flat::ByFolder);
    let asked = |request: &LoadRequest| request.deep.as_ref().map(|deep| deep.query.kinds);
    let request = the_load(&state.deep_folders(LEFT));
    assert_eq!(asked(&request), Some(rf_search::Kinds::All));
    assert!(!request.sort.by_folder);
    assert_eq!(state.flat(), Flat::All);
    // The other's own box takes its heads off, and they have what the last list had.
    let request = the_load(&state.deep_by_folder(RIGHT));
    assert!(!request.sort.by_folder);
    assert_eq!(state.flat(), Flat::All);
}

/// The column that the heads take the place of comes back where it was and as wide.
#[test]
fn the_column_of_the_folders_comes_back_as_it_was() {
    let mut state = flat(three_files());
    state.settle_views(&mut Vec::new());
    state.move_column(LEFT, 0, 2);
    state.set_column_width(LEFT, Column::Path, 300);
    let columns = |state: &AppState| state.panes()[LEFT].active_tab().view().columns.clone();
    let before = columns(&state);
    let at = before.iter().position(|shown| shown.column == Column::Path);
    assert_ne!(at, Some(0));
    let mut effects = state.deep_by_folder(LEFT);
    state.settle_views(&mut effects);
    assert_eq!(columns(&state).len(), before.len() - 1);
    let mut effects = state.deep_by_folder(LEFT);
    state.settle_views(&mut effects);
    assert_eq!(columns(&state), before);
}

/// A step may lead from a list by folder at once to one without heads: its rows tell their folders.
#[test]
fn a_step_to_a_list_without_heads_brings_the_column_of_the_folders() {
    let mut state = flat(three_files());
    for name in ["b", "a"] {
        state.go_to(folder(name));
    }
    state.set_flat(Flat::ByFolder);
    let mut effects = run(&mut state, Command::FlatView);
    state.settle_views(&mut effects);
    let shows = |state: &AppState| {
        let tab = state.panes()[LEFT].active_tab();
        (tab.by_folder(), tab.view().shows(Column::Path))
    };
    assert_eq!(shows(&state), (true, false));
    // Behind it are the folder, the other one, and the list without heads.
    let mut effects = state.go(LEFT, Step::Jump(Way::Back, 2));
    state.settle_views(&mut effects);
    assert_eq!(shows(&state), (false, true));
}

/// Tab in the window of a head's new name goes to the next folder: the rows of its files are not at
/// their old places once it has it.
#[test]
fn the_rename_after_a_heads_is_not_of_what_is_in_it() {
    let mut rows = with_folders();
    rows.extend([a_dir("1월/안"), a_file("1월/안/가.txt")]);
    let mut state = by_folder(rows);
    choose(&mut state, &["1월"]);
    run(&mut state, Command::Rename);
    let effects = state.name_tabbed("정월", false);
    let (spec, origin) = the_submit(&effects);
    let to = below_a("정월");
    assert!(
        matches!(&spec, JobSpec::Rename { from, to: name } if *from == below_a("1월") && *name == to)
    );
    assert_eq!(origin, Some(LEFT));
    finish(&mut state, 1, &spec, JobWork::Rename, |_| {});
    let next = |state: &AppState| match state.modal() {
        Some(Modal::Name(dialog)) => dialog.renames().map(|(from, _)| from.clone()),
        _ => None,
    };
    assert_eq!(next(&state), Some(below_a("2월")));
    // Back from there is the last file before it, whose folder has its name still.
    state.dialog_cancelled();
    let mut state = by_folder(with_folders());
    choose(&mut state, &["2월"]);
    run(&mut state, Command::Rename);
    let (spec, _) = the_submit(&state.name_tabbed("이월", true));
    finish(&mut state, 1, &spec, JobWork::Rename, |_| {});
    assert_eq!(next(&state), Some(below_a("1월/보고서.txt")));
}

/// "All" leaves the head that was chosen before, so no command goes to it.
#[test]
fn no_command_acts_on_the_head_that_all_left_out() {
    let mut state = by_folder(with_folders());
    state.press_row(LEFT, index_of(&state, "1월"), false, false);
    run(&mut state, Command::SelectAll);
    assert_eq!(run(&mut state, Command::Rename), []);
    assert!(
        !matches!(state.modal(), Some(Modal::Name(dialog)) if dialog.renames().is_some_and(|(from, _)| *from == below_a("1월")))
    );
}

/// A head shows its way from the list's folder: what is typed finds it by the start of that, and by its
/// own name.
#[test]
fn typing_finds_a_head_by_what_it_shows() {
    let mut state = by_folder(vec![
        a_file("2024/여름/a.png"),
        a_file("2025/여름/b.png"),
        a_file("2025/여름/2025.png"),
    ]);
    let tab = state.panes[LEFT].active_tab_mut();
    let now = Instant::now();
    let head = tab.type_to_select("2025", now).expect("a row");
    assert_eq!(tab.visible()[head].kind, EntryKind::Dir);
    let own = tab
        .type_to_select("여름", now + Duration::from_secs(60))
        .expect("a row");
    assert!(own < head);
}

/// The status line counts the items, and a head beside them as the folder it is.
#[test]
fn a_head_is_a_folder_beside_the_items_and_none_of_them() {
    let mut state = by_folder(with_folders());
    let parts = |state: &AppState| state.panes()[LEFT].active_tab().status_parts(None);
    run(&mut state, Command::SelectAll);
    assert_eq!(parts(&state)[0], "3개 선택");
    state.press_row(LEFT, index_of(&state, "1월"), true, false);
    let all = parts(&state);
    assert_eq!(all[0], "3개 선택");
    assert!(all.contains(&"+폴더 1개".to_owned()), "{all:?}");
    assert_eq!(all.last().map(String::as_str), Some("항목 3개"));
    state.click_row(LEFT, index_of(&state, "1월"), false, false);
    assert_eq!(parts(&state)[0], "1개 선택");
}

/// The list may know nothing but the name of a folder that heads its files: its window asks the disk.
#[test]
fn the_window_of_a_head_the_list_made_asks_for_its_dates() {
    let mut own = Entry::new("2월", EntryKind::Dir);
    own.modified = Some(SystemTime::UNIX_EPOCH);
    let mut state = by_folder(vec![
        a_file("1월/보고서.txt"),
        a_file("2월/보고서.txt"),
        Row::new(own),
    ]);
    let mut asked = |name: &str| {
        choose(&mut state, &[name]);
        let effects = run(&mut state, Command::Properties);
        let entry = effects.iter().find_map(|effect| match effect {
            Effect::Measure(request) => Some(request.items[0].entry.is_some()),
            _ => None,
        });
        state.dialog_cancelled();
        entry
    };
    assert_eq!(asked("1월"), Some(false));
    assert_eq!(asked("2월"), Some(true));
}

/// What is done to "all" is done to the files on screen: a head chosen with them would take along
/// what its folder has besides, filtered out or hidden.
#[test]
fn all_that_is_chosen_leaves_the_heads_out() {
    let mut rows = with_folders();
    rows.push(a_file("1월/메모.txt"));
    let mut state = by_folder(rows);
    state.filter_edited("보고서");
    let files = [below_a("1월/보고서.txt"), below_a("2월/보고서.txt")];
    run(&mut state, Command::SelectAll);
    assert_eq!(state.selection_state(LEFT), SelectState::All);
    let effects = run(&mut state, Command::Trash);
    assert_eq!(trashed(&effects), files);
    // The head's box takes all off, and puts all on.
    state.toggle_all(LEFT);
    assert_eq!(state.selection_state(LEFT), SelectState::None);
    state.toggle_all(LEFT);
    assert_eq!(trashed(&run(&mut state, Command::Trash)), files);
    // From the first row to the last with Shift, over the second head.
    let last = index_of(&state, "2월/보고서.txt");
    state.press_row(LEFT, index_of(&state, "1월/보고서.txt"), false, false);
    state.press_row(LEFT, last, false, true);
    assert_eq!(trashed(&run(&mut state, Command::Trash)), files);
    // The others than the first.
    choose(&mut state, &["1월/보고서.txt"]);
    run(&mut state, Command::InvertSelection);
    assert_eq!(trashed(&run(&mut state, Command::Trash)), files[1..]);
    // The folder itself, by a click on it.
    state.press_row(LEFT, index_of(&state, "2월"), false, false);
    assert_eq!(trashed(&run(&mut state, Command::Trash)), [below_a("2월")]);
}

#[test]
fn what_jobs_do_brings_heads_and_takes_them() {
    let mut state = by_folder(with_folders());
    let looked = |state: &mut AppState, changes: Vec<rf_vfs::Change>| {
        let effects = trash_ended(state, "1월/보고서.txt");
        let recheck = rechecks(&effects)[0].clone();
        state.loaded(LoadEvent::Rechecked {
            generation: recheck.generation,
            changes,
        });
    };
    // The last file of a folder is gone.
    looked(
        &mut state,
        vec![rf_vfs::Change::Removed(at("1월/보고서.txt"))],
    );
    assert_eq!(ways(&state), ["x.txt", "2월/", "2월/보고서.txt"]);
    // A file came into a folder whose own row did not.
    let new = Entry::clone(&a_file("1월/새 폴더/a.txt"));
    looked(&mut state, vec![rf_vfs::Change::Upsert(new)]);
    assert_eq!(
        ways(&state),
        [
            "x.txt",
            "1월/새 폴더/",
            "1월/새 폴더/a.txt",
            "2월/",
            "2월/보고서.txt",
        ]
    );
    let head = &state.panes()[LEFT].active_tab().visible()[1];
    assert_eq!(head.shown_name(), "새 폴더");
}

#[test]
fn the_place_of_an_item_opens_in_a_new_tab_with_the_item_chosen() {
    let mut state = flat(three_files());
    choose(&mut state, &["2월/보고서.txt"]);
    let effects = run(&mut state, Command::OpenLocation);
    let request = the_load(&effects);
    assert_eq!((request.path, request.deep), (below_a("2월"), None));
    assert_eq!(state.panes()[LEFT].tabs().len(), 2);
    assert_eq!(state.panes()[LEFT].active(), 1);
    let effects = state.loaded(LoadEvent::Listed {
        generation: request.generation,
        entries: vec![file("가.txt"), file("보고서.txt")],
    });
    assert_eq!(selected(&state, LEFT), [1]);
    assert!(
        effects.contains(&Effect::ScrollTo { side: LEFT, row: 1 }),
        "{effects:?}"
    );
    // The list stays in its tab.
    assert!(state.panes()[LEFT].tabs()[0].deep().is_some());
    // Nothing for several items, nor in a folder.
    let mut state = flat(three_files());
    run(&mut state, Command::SelectAll);
    assert_eq!(run(&mut state, Command::OpenLocation), []);
    let mut state = ready(vec![file("x.txt")], vec![]);
    run(&mut state, Command::SelectAll);
    assert_eq!(run(&mut state, Command::OpenLocation), []);
}

#[test]
fn the_trash_and_the_computer_have_no_flat_view() {
    let mut state = ready(vec![], vec![]);
    state.go_to(rf_vfs::ShellPlace::Trash.path());
    let effects = run(&mut state, Command::FlatView);
    assert_eq!(notices(&effects).len(), 1, "{effects:?}");
    assert!(state.panes()[LEFT].active_tab().deep().is_none());
}

#[test]
fn the_other_pane_follows_folders_and_not_the_lists_below_them() {
    let mut state = ready(vec![dir("sub")], vec![dir("sub")]);
    run(&mut state, Command::SyncNavigation);
    assert!(state.syncing());
    // Into the list and out of it: the same folder all along, so the other pane stays.
    let effects = run(&mut state, Command::FlatView);
    assert_eq!(loads(&effects).len(), 1);
    let effects = run(&mut state, Command::Back);
    assert_eq!(loads(&effects).len(), 1);
    assert!(state.syncing());
    let effects = run(&mut state, Command::Forward);
    assert_eq!(loads(&effects).len(), 1);
    assert!(state.syncing());
    let effects = run(&mut state, Command::Up);
    assert_eq!(loads(&effects).len(), 1);
    assert!(state.syncing());
}

#[test]
fn a_pinned_tab_shows_its_own_flat_view() {
    let mut state = ready(vec![file("x.txt")], vec![]);
    state.toggle_pin(LEFT, 0);
    run(&mut state, Command::FlatView);
    // The tab keeps its folder, so it is no other place for a tab beside it.
    assert_eq!(state.panes()[LEFT].tabs().len(), 1);
    assert!(state.panes()[LEFT].active_tab().deep().is_some());
    run(&mut state, Command::Up);
    assert_eq!(state.panes()[LEFT].tabs().len(), 1);
    assert!(state.panes()[LEFT].active_tab().deep().is_none());
}

#[test]
fn the_filter_box_narrows_the_flat_view_by_the_items_own_names() {
    let mut state = flat(three_files());
    state.filter_edited("보고서");
    assert_eq!(rows(&state, LEFT).len(), 2);
    // Not by the folder a row is in.
    state.filter_edited("1월");
    assert_eq!(rows(&state, LEFT), [] as [&str; 0]);
}
