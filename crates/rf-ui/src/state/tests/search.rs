//! The search window (FIND-02) and the list of what a search found (FIND-03, FIND-04), from the
//! state's side.

use super::deep::{
    a_file, below_a, choose, flat, found, notices, run, three_files, walking, whole,
};
use super::*;
use crate::dialogs::{Modal, SearchDialog};
use crate::loader::LoadEvent;
use crate::pane::{Asked, Deep, Flat, Walk};
use crate::search::{SearchError, SearchField, SearchForm, SearchKind, SearchLabel};
use crate::settings::FilterBy;
use crate::stickers::Label;
use crate::words;

/// The search window that shows.
pub(super) fn shown(state: &AppState) -> &SearchDialog {
    match state.modal() {
        Some(Modal::Search(dialog)) => dialog,
        other => panic!("the search window, got {other:?}"),
    }
}

/// 찾기, and what every change ends with.
pub(super) fn confirm(state: &mut AppState) -> Vec<Effect> {
    let mut effects = state.search_confirmed();
    state.settle_views(&mut effects);
    effects
}

/// A window whose left pane searches `a` for `form`, the walk on its way, and its request.
pub(super) fn searching(change: impl FnOnce(&mut SearchForm)) -> (AppState, LoadRequest) {
    let mut state = ready(vec![dir("1월"), dir("2월"), file("x.txt")], vec![]);
    assert_eq!(run(&mut state, Command::Search), []);
    state.search_changed(change);
    let request = the_load(&confirm(&mut state));
    (state, request)
}

/// A window whose left pane shows the files a search for 보고 found.
fn reports() -> AppState {
    let (mut state, request) = searching(|form| form.name = "보고".into());
    let rows = vec![a_file("1월/보고서.txt"), a_file("2월/보고서.txt")];
    state.loaded(found(&request, rows, Some(whole())));
    state
}

fn asked(state: &AppState) -> Option<&Asked> {
    state.panes()[LEFT].active_tab().deep().map(Deep::asked)
}

#[test]
fn the_text_of_the_filter_box_is_the_name_to_look_for() {
    let mut state = ready(vec![dir("1월"), file("x.txt")], vec![]);
    state.set_filter_by(FilterBy::Regex);
    state.filter_edited("^보고");
    assert_eq!(run(&mut state, Command::Search), []);
    let dialog = shown(&state);
    assert_eq!(dialog.folder, folder("a"));
    assert_eq!(dialog.initial.name, "^보고");
    assert_eq!(dialog.form.name_by, FilterBy::Regex);
    assert_eq!(dialog.errors, []);

    let request = the_load(&confirm(&mut state));
    assert_eq!(state.modal(), None);
    // The list is of what the search finds, not narrowed by the text once more.
    assert_eq!(state.filter_text(), "");
    assert_eq!(request.path, folder("a"));
    let deep = request.deep.as_ref().expect("a walk");
    let name = deep.query.name.as_ref().expect("a name");
    assert!(name.matches("보고서.txt".as_ref()) && !name.matches("3월 보고".as_ref()));
    let tab = state.panes()[LEFT].active_tab();
    assert_eq!(tab.deep().map(Deep::walk), Some(Walk::Going));
    assert_eq!(tab.view().columns[0].column, Column::Path);
}

#[test]
fn a_wrong_field_or_none_keeps_the_window_open() {
    let mut state = ready(vec![file("x.txt")], vec![]);
    run(&mut state, Command::Search);
    assert_eq!(shown(&state).errors, [SearchError::Nothing]);
    assert_eq!(confirm(&mut state), []);
    state.search_edited(SearchField::SizeMin, "크게");
    assert_eq!(
        shown(&state).errors,
        [SearchError::Size(SearchField::SizeMin)]
    );
    assert_eq!(confirm(&mut state), []);
    assert_eq!(asked(&state), None);
    // Put right, it searches.
    state.search_edited(SearchField::SizeMin, "10 MB");
    assert_eq!(shown(&state).errors, []);
    assert_eq!(confirm(&mut state).len(), 1);
    assert!(matches!(asked(&state), Some(Asked::Search(_))));
}

#[test]
fn esc_closes_the_window_and_searches_nothing() {
    let mut state = ready(vec![file("x.txt")], vec![]);
    run(&mut state, Command::Search);
    state.search_edited(SearchField::Name, "보고");
    state.dialog_cancelled();
    assert_eq!((state.modal(), asked(&state)), (None, None));
    // What was typed into it and never searched for is gone.
    run(&mut state, Command::Search);
    assert_eq!(shown(&state).form, SearchForm::default());
}

#[test]
fn the_next_window_starts_with_the_last_search_and_the_filter_goes_before_it() {
    let mut state = reports();
    state.deep_close(LEFT);
    let serial = {
        run(&mut state, Command::Search);
        assert_eq!(shown(&state).initial.name, "보고");
        shown(&state).serial
    };
    // 조건 지우기: the window takes empty fields.
    state.search_cleared();
    assert_eq!(shown(&state).initial, SearchForm::default());
    assert_eq!(shown(&state).form, SearchForm::default());
    assert_ne!(shown(&state).serial, serial);
    state.dialog_cancelled();

    // The name of the filter box, and the rest of the last search.
    let (mut state, _) = searching(|form| {
        form.name = "a".into();
        form.kind = SearchKind::Documents;
    });
    state.deep_close(LEFT);
    state.filter_edited("b");
    run(&mut state, Command::Search);
    let form = &shown(&state).form;
    assert_eq!(
        (form.name.as_str(), form.kind),
        ("b", SearchKind::Documents)
    );
}

#[test]
fn the_conditions_of_a_list_open_again_as_they_were() {
    let mut state = reports();
    // Another search meanwhile, in the other pane.
    state.activate(RIGHT);
    run(&mut state, Command::Search);
    state.search_edited(SearchField::Name, "x");
    confirm(&mut state);
    // The filter box of a search's list narrows it, and is no condition of it.
    state.activate(LEFT);
    state.filter_edited("1월");
    assert_eq!(state.deep_change(LEFT), []);
    assert_eq!(shown(&state).initial.name, "보고");
    state.search_edited(SearchField::Name, "보고서");
    let request = the_load(&confirm(&mut state));
    let Some(Asked::Search(search)) = asked(&state) else {
        panic!("a search");
    };
    assert_eq!(search.form.name, "보고서");
    assert_eq!(state.filter_text(), "");
    state.loaded(found(
        &request,
        vec![a_file("1월/보고서.txt")],
        Some(whole()),
    ));
    // The search before it is no place of its own: 뒤로 shows the folder.
    let back = the_load(&run(&mut state, Command::Back));
    assert_eq!((back.path, back.deep), (folder("a"), None));
    // The flat view has no conditions to change.
    let mut state = flat(three_files());
    assert_eq!(state.deep_change(LEFT), []);
    assert_eq!(state.modal(), None);
}

#[test]
fn back_shows_the_folder_and_forward_searches_again() {
    let mut state = reports();
    let before = asked(&state).cloned();
    assert!(before.is_some());
    let back = the_load(&run(&mut state, Command::Back));
    assert_eq!((back.path, back.deep), (folder("a"), None));
    let forward = the_load(&run(&mut state, Command::Forward));
    assert_eq!(forward.path, folder("a"));
    assert!(forward.deep.is_some_and(|deep| deep.query.name.is_some()));
    assert_eq!(asked(&state).cloned(), before);
}

#[test]
fn what_was_found_is_acted_on_at_its_own_address() {
    let mut state = reports();
    choose(&mut state, &["2월/보고서.txt"]);
    let request = the_load(&run(&mut state, Command::OpenLocation));
    assert_eq!(request.path, below_a("2월"));
    state.loaded(LoadEvent::Listed {
        generation: request.generation,
        entries: vec![file("가.txt"), file("보고서.txt")],
    });
    assert_eq!(selected(&state, LEFT), [1]);
    // Nothing new is made among what was found.
    let mut state = reports();
    let effects = run(&mut state, Command::NewFolder);
    assert_eq!(notices(&effects).len(), 1, "{effects:?}");
}

#[test]
fn hidden_items_show_when_they_are_what_is_looked_for() {
    let hidden = |name: &str| {
        let mut row = (*a_file(name)).clone();
        row.attributes |= Attributes::HIDDEN;
        Arc::new(row)
    };
    let (mut state, request) = searching(|form| form.hidden = true);
    let deep = request.deep.clone().expect("a walk");
    assert!(deep.scope.visibility.show_hidden);
    state.loaded(found(&request, vec![hidden("1월/.숨은 것")], Some(whole())));
    assert_eq!(rows(&state, LEFT).len(), 1);
    // Any other search leaves them out while the window does.
    let (_, request) = searching(|form| form.name = "숨은".into());
    let deep = request.deep.clone().expect("a walk");
    assert!(!deep.scope.visibility.show_hidden);
}

#[test]
fn the_flat_view_and_a_search_take_each_other_s_place() {
    let mut state = reports();
    let request = the_load(&run(&mut state, Command::FlatView));
    assert!(request.deep.is_some());
    assert_eq!(asked(&state), Some(&Asked::Flat(Flat::Files)));
    let (mut state, _) = walking();
    run(&mut state, Command::Search);
    state.search_edited(SearchField::Name, "보고");
    confirm(&mut state);
    assert!(matches!(asked(&state), Some(Asked::Search(_))));
    let back = the_load(&run(&mut state, Command::Back));
    assert_eq!((back.path, back.deep), (folder("a"), None));
}

#[test]
fn the_trash_is_not_searched() {
    let mut state = ready(vec![], vec![]);
    state.go_to(rf_vfs::ShellPlace::Trash.path());
    let effects = run(&mut state, Command::Search);
    assert_eq!(notices(&effects).len(), 1, "{effects:?}");
    assert_eq!(state.modal(), None);
}

#[test]
fn a_search_goes_to_the_tab_its_window_was_opened_for() {
    let mut state = ready(vec![file("x.txt")], vec![]);
    run(&mut state, Command::Search);
    state.search_edited(SearchField::Name, "보고");
    // Another start of the app opens a folder over it.
    let index = state.panes()[LEFT].active();
    state.panes[LEFT].add_tab(folder("c"));
    assert_ne!(state.panes()[LEFT].active(), index);
    let request = the_load(&confirm(&mut state));
    assert_eq!(request.path, folder("a"));
    assert!(state.panes()[LEFT].tabs()[index].deep().is_some());
    assert!(state.panes()[LEFT].active_tab().deep().is_none());
}

#[test]
fn the_strip_says_every_condition() {
    let title = |change: &dyn Fn(&mut SearchForm)| {
        let mut form = SearchForm::default();
        change(&mut form);
        let search = form
            .read(&crate::search::now(&jiff::tz::TimeZone::UTC))
            .expect("a search");
        let named = |label| (label == Label::Blue).then_some("급함");
        words::deep_title(&Asked::Search(Arc::new(search)), named)
    };
    assert_eq!(title(&|form| form.name = " 보고 ".into()), "찾기: 보고");
    assert_eq!(
        title(&|form| {
            form.name = "*.hwp".into();
            form.content = "회의".into();
            form.kind = SearchKind::Files;
            form.size_min = "1mb".into();
            form.size_max = "1.5 GB".into();
            form.from = "2026-12".into();
            form.until = "2026-12-22".into();
            form.readonly = true;
            form.depth = "2".into();
            form.excluded = "node_modules".into();
        }),
        "찾기: *.hwp, 내용 “회의”, 파일, 1 MB~1.5 GB, 수정한 날짜 2026-12-01~2026-12-22, 읽기 전용, \
         2단계 아래까지, node_modules 폴더 빼고"
    );
    assert_eq!(
        title(&|form| {
            form.by_created = true;
            form.from = "2026-12-01".into();
            form.size_min = "10 KB".into();
        }),
        "찾기: 10 KB 이상, 만든 날짜 2026-12-01부터"
    );
    assert_eq!(
        title(&|form| {
            form.until = "2025".into();
            form.size_max = "10 KB".into();
            form.depth = "0".into();
        }),
        "찾기: 10 KB 이하, 수정한 날짜 2025-12-31까지, 하위 폴더 빼고"
    );
    assert_eq!(
        title(&|form| {
            form.from = "2026-12-01".into();
            form.until = "2026-12-01".into();
        }),
        "찾기: 수정한 날짜 2026-12-01"
    );
    assert_eq!(
        title(&|form| {
            form.kind = SearchKind::Pictures;
            form.label = SearchLabel::Is(Label::Red);
            form.tags = " #여행,, 바다 ".into();
            form.size_min = "10 KB".into();
        }),
        "찾기: 사진, 라벨 빨강, 태그 여행, 태그 바다, 10 KB 이상"
    );
    assert_eq!(
        title(&|form| form.label = SearchLabel::Is(Label::Blue)),
        "찾기: 라벨 급함"
    );
    assert_eq!(
        title(&|form| form.label = SearchLabel::Some),
        "찾기: 라벨 있음"
    );
}

/// An item only the search shows, for it is hidden: the folder it is in opens, and a notice says
/// why it is not there.
#[test]
fn the_folder_of_a_hidden_item_opens_with_a_notice() {
    for system in [false, true] {
        let (mut state, request) = searching(|form| {
            form.hidden = true;
            form.system = system;
        });
        let mut row = Arc::unwrap_or_clone(a_file("1월/숨은.txt"));
        row.attributes = Attributes::HIDDEN;
        if system {
            row.attributes |= Attributes::SYSTEM;
        }
        state.loaded(found(&request, vec![Arc::new(row)], Some(whole())));
        choose(&mut state, &["1월/숨은.txt"]);
        let effects = run(&mut state, Command::OpenLocation);
        assert_eq!(the_load(&effects).path, below_a("1월"));
        let key = keys::shortcut(&Command::ToggleHidden, Os::CURRENT).expect("a key");
        let notice = words::location_hidden("숨은.txt", system, &key);
        assert_eq!(notices(&effects), [notice]);
        // Shown with the hidden items, it needs none.
        if !system {
            run(&mut state, Command::PrevTab);
            run(&mut state, Command::ToggleHidden);
            choose(&mut state, &["1월/숨은.txt"]);
            assert_eq!(
                notices(&run(&mut state, Command::OpenLocation)),
                [] as [&str; 0]
            );
        }
    }
}

/// The days of the window are the user's, by the zone a worker looked up.
#[test]
fn a_day_begins_in_the_time_zone_of_the_user() {
    let zone = jiff::tz::TimeZone::fixed(jiff::tz::offset(9));
    let mut state = ready(vec![file("x.txt")], vec![]);
    state.set_time_zone(zone);
    run(&mut state, Command::Search);
    state.search_edited(SearchField::From, "2026-12-22");
    let request = the_load(&confirm(&mut state));
    let query = &request.deep.as_ref().expect("a walk").query;
    let start: jiff::Timestamp = "2026-12-21T15:00:00Z".parse().expect("a time");
    assert_eq!(query.time.from, Some(start.into()));
}
