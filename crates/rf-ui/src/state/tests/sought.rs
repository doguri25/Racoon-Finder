//! A search for a label or for tags from the state's side: what the window asks for, and how the list of what
//! was found follows the labels and tags while it shows.

use rf_jobs::JobSpec;

use super::deep::{a_file, below_a, ended, found, rechecks, run, whole};
use super::search::{confirm, searching, shown};
use super::*;
use crate::loader::LoadEvent;
use crate::pane::{Recheck, Touched};
use crate::search::{SearchError, SearchField, SearchForm, SearchKind, SearchLabel, Sought};
use crate::stickers::tests::{add, give, items, moved_by_a_job, seen, tag};
use crate::stickers::{Change, Label, LabelChange, Stickers};
use crate::words::JobWork;

const OFF: Change = Change {
    label: LabelChange::TakeOff,
    add: Vec::new(),
    drop: Vec::new(),
};

/// The way of an item from the folder of the list.
fn way(parts: &str) -> OsString {
    parts.split('/').collect::<PathBuf>().into_os_string()
}

/// Red are two files in `1월` of the left folder and one in `2월`, and in `b`, which the right one shows.
fn labels() -> Stickers {
    let mut all = Stickers::default();
    all.change(&items("a/1월", &["가.txt", "나.txt"]), &give(Label::Red));
    all.change(&items("a/2월", &["다.txt"]), &give(Label::Red));
    all.change(&items("a/2월", &["라.txt"]), &give(Label::Blue));
    all.change(&items("b", &["마.txt"]), &give(Label::Red));
    all.change(&items("a/2월", &["다.txt", "라.txt"]), &add(&["여행"]));
    seen(all)
}

/// The labels are `all` now, and what every change ends with.
fn now(state: &mut AppState, all: &Stickers) -> Vec<Effect> {
    let mut effects = state.set_stickers(Arc::new(all.clone()));
    state.settle_views(&mut effects);
    effects
}

/// What a worker tells, and what every change ends with.
fn come(state: &mut AppState, event: LoadEvent) -> Vec<Effect> {
    let mut effects = state.loaded(event);
    state.settle_views(&mut effects);
    effects
}

/// A window whose left pane searches `a` for what is red, by `all`, and the request of that.
fn for_red(all: &Stickers) -> (AppState, LoadRequest) {
    let mut state = ready(vec![dir("1월"), dir("2월"), file("x.txt")], vec![]);
    now(&mut state, all);
    assert_eq!(run(&mut state, Command::Search), []);
    state.search_changed(|form| form.label = SearchLabel::Is(Label::Red));
    let request = the_load(&confirm(&mut state));
    (state, request)
}

/// It shows all that is red there.
fn red(all: &Stickers) -> AppState {
    let (mut state, request) = for_red(all);
    let rows = ["1월/가.txt", "1월/나.txt", "2월/다.txt"].map(a_file);
    come(&mut state, found(&request, rows.to_vec(), Some(whole())));
    state
}

fn names(state: &AppState) -> Vec<OsString> {
    let names = rows(state, LEFT).into_iter().map(OsString::from);
    let mut names: Vec<OsString> = names.collect();
    names.sort();
    names
}

fn ways(parts: &[&str]) -> Vec<OsString> {
    parts.iter().map(|parts| way(parts)).collect()
}

/// The one look that `effects` ask for.
fn the_look(effects: &[Effect]) -> Recheck {
    let [look] = rechecks(effects)[..] else {
        panic!("one look, got {effects:?}");
    };
    look.clone()
}

/// The items of `look`, each with what it was called.
fn touched(look: &Recheck) -> Vec<(OsString, Option<OsString>)> {
    let items = look.items.iter();
    items
        .map(|Touched { name, was }| (name.clone(), was.clone()))
        .collect()
}

fn answer(look: &Recheck, gone: &[&str], there: &[&str]) -> LoadEvent {
    let gone = gone.iter().map(|parts| rf_vfs::Change::Removed(way(parts)));
    let there = there
        .iter()
        .map(|parts| rf_vfs::Change::Upsert(Arc::unwrap_or_clone(a_file(parts))));
    LoadEvent::Rechecked {
        generation: look.generation,
        changes: gone.chain(there).collect(),
    }
}

#[test]
fn a_label_or_a_tag_alone_is_a_search() {
    let (_, request) = searching(|form| form.label = SearchLabel::Some);
    let deep = request.deep.expect("a walk");
    let sought = |label, tags: &[&str]| {
        let tags = tags.iter().map(|text| tag(text)).collect();
        Some(Arc::new(Sought { label, tags }))
    };
    assert_eq!(deep.sought, sought(SearchLabel::Some, &[]));
    assert_eq!(deep.query.places, None, "the worker knows them");
    let (_, request) = searching(|form| form.tags = "여행, 업무".into());
    let deep = request.deep.expect("a walk");
    assert_eq!(deep.sought, sought(SearchLabel::Any, &["여행", "업무"]));
    // Any other search walks the folders.
    let (_, request) = searching(|form| form.name = "보고".into());
    assert_eq!(request.deep.expect("a walk").sought, None);
}

#[test]
fn a_label_taken_off_leaves_the_results() {
    let mut all = labels();
    let mut state = red(&all);
    all.change(&items("a/1월", &["나.txt"]), &OFF);
    // Nor are these any other for the list.
    all.change(&items("a/2월", &["다.txt"]), &add(&["업무"]));
    all.change(&items("b", &["마.txt"]), &OFF);
    let look = the_look(&now(&mut state, &all));
    assert_eq!(touched(&look), [(way("1월/나.txt"), None)]);
    assert_eq!(look.rows.len(), 3);
    assert_eq!(names(&state).len(), 3, "the disk is asked first");
    let after = come(&mut state, answer(&look, &["1월/나.txt"], &[]));
    assert!(rechecks(&after).is_empty(), "{after:?}");
    assert_eq!(names(&state), ways(&["1월/가.txt", "2월/다.txt"]));
    // Back on, and one more that gets it: the order is kept.
    all.change(&items("a/1월", &["나.txt"]), &give(Label::Red));
    let look = the_look(&now(&mut state, &all));
    all.change(&items("a/2월", &["라.txt"]), &give(Label::Red));
    let next = now(&mut state, &all);
    assert!(rechecks(&next).is_empty(), "one look after another");
    let next = come(&mut state, answer(&look, &[], &["1월/나.txt"]));
    let look = the_look(&next);
    assert_eq!(touched(&look), [(way("2월/라.txt"), None)]);
    come(&mut state, answer(&look, &[], &["2월/라.txt"]));
    assert_eq!(
        names(&state),
        ways(&["1월/가.txt", "1월/나.txt", "2월/다.txt", "2월/라.txt"])
    );
    assert_eq!(now(&mut state, &all), [], "nothing is another");
}

/// The list knows what was renamed from the job, and from the labels that follow it, whichever comes first.
#[test]
fn a_renamed_result_stays() {
    for job_first in [true, false] {
        let mut all = labels();
        let mut state = red(&all);
        let (from, to) = (below_a("1월/가.txt"), below_a("1월/새 이름.txt"));
        let follow = |state: &mut AppState, all: &mut Stickers| {
            moved_by_a_job(all, &[("a/1월/가.txt", "a/1월/새 이름.txt")]);
            now(state, all)
        };
        let end = |state: &mut AppState| {
            let spec = JobSpec::Rename {
                from: from.clone(),
                to: to.clone(),
            };
            let mut effects = ended(state, &spec, JobWork::Rename, |report| {
                report.outputs = vec![to.clone()];
            });
            state.settle_views(&mut effects);
            effects
        };
        let (first, second) = if job_first {
            let first = end(&mut state);
            (first, follow(&mut state, &mut all))
        } else {
            let first = follow(&mut state, &mut all);
            (first, end(&mut state))
        };
        let look = the_look(&first);
        let renamed = (way("1월/새 이름.txt"), Some(way("1월/가.txt")));
        assert!(touched(&look).contains(&renamed), "{look:?}");
        assert!(rechecks(&second).is_empty(), "{second:?}");
        let said = answer(&look, &["1월/가.txt"], &["1월/새 이름.txt"]);
        let next = come(&mut state, said);
        // What the other one has told is looked at too, and says the same.
        let look = the_look(&next);
        assert!(touched(&look).contains(&renamed), "{look:?}");
        come(
            &mut state,
            answer(&look, &["1월/가.txt"], &["1월/새 이름.txt"]),
        );
        assert_eq!(
            names(&state),
            ways(&["1월/나.txt", "1월/새 이름.txt", "2월/다.txt"]),
            "the job first: {job_first}"
        );
    }
}

/// A program of the system renamed it: only the look at its folder finds that out, for the labels.
#[test]
fn what_another_program_moved_is_looked_at_at_both_places() {
    let mut all = labels();
    let mut state = red(&all);
    moved_by_a_job(
        &mut all,
        &[
            ("a/1월/가.txt", "a/2월/가.txt"),
            ("a/1월/나.txt", "b/나.txt"),
        ],
    );
    let look = the_look(&now(&mut state, &all));
    assert_eq!(
        touched(&look),
        [
            (way("1월/가.txt"), None),
            (way("1월/나.txt"), None),
            (way("2월/가.txt"), None),
        ]
    );
}

/// The file of the labels is read while the first search is on its way, or has found nothing.
#[test]
fn labels_that_are_read_after_the_search_began_show_their_items() {
    for done in [false, true] {
        let (mut state, request) = for_red(&Stickers::default());
        if done {
            come(&mut state, found(&request, Vec::new(), Some(whole())));
        }
        let look = the_look(&now(&mut state, &labels()));
        let all = ways(&["1월/가.txt", "1월/나.txt", "2월/다.txt"]);
        let asked: Vec<OsString> = look.items.iter().map(|item| item.name.clone()).collect();
        assert_eq!(asked, all);
        let said = answer(&look, &[], &["1월/가.txt", "1월/나.txt", "2월/다.txt"]);
        come(&mut state, said);
        if !done {
            // The walk knew none of them, and its end takes the rows away. They are looked at again.
            let effects = come(&mut state, found(&request, Vec::new(), Some(whole())));
            let look = the_look(&effects);
            come(
                &mut state,
                answer(&look, &[], &["1월/가.txt", "1월/나.txt", "2월/다.txt"]),
            );
        }
        assert_eq!(names(&state), all, "the search was done: {done}");
    }
}

#[test]
fn very_many_that_are_another_are_searched_again() {
    let mut all = labels();
    let mut state = red(&all);
    let many: Vec<String> = (0..1_001).map(|number| format!("{number}.txt")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    all.change(&items("a/3월", &many), &give(Label::Red));
    let effects = now(&mut state, &all);
    assert!(rechecks(&effects).is_empty(), "{effects:?}");
    let request = the_load(&effects);
    assert!(request.deep.is_some_and(|deep| deep.sought.is_some()));
    assert_eq!(
        names(&state).len(),
        3,
        "the rows stay until it has found them"
    );
    assert_eq!(now(&mut state, &all), [], "once");
    // In another folder they are none of the list's, however many they are.
    all.change(&items("b", &many), &give(Label::Red));
    assert_eq!(now(&mut state, &all), []);
    // What comes after that is followed again.
    all.change(&items("a/1월", &["나.txt"]), &OFF);
    let look = the_look(&now(&mut state, &all));
    assert_eq!(touched(&look), [(way("1월/나.txt"), None)]);
}

/// Behind the icon in the tray no disk is asked: what is another meanwhile is looked at when the window shows
/// again.
#[test]
fn nothing_is_looked_at_while_the_window_rests() {
    let mut all = labels();
    let mut state = red(&all);
    state.set_tray(true);
    state.set_resident(true);
    state.start_hidden();
    assert!(state.folders_rest());
    all.change(&items("a/1월", &["나.txt"]), &OFF);
    let effects = now(&mut state, &all);
    assert!(rechecks(&effects).is_empty(), "{effects:?}");
    assert!(loads(&effects).is_empty(), "{effects:?}");
    let look = the_look(&state.come_back());
    assert_eq!(touched(&look), [(way("1월/나.txt"), None)]);
}

#[test]
fn any_other_list_follows_no_labels() {
    let mut all = labels();
    let (mut state, request) = searching(|form| form.name = "가".into());
    now(&mut state, &all);
    come(
        &mut state,
        found(&request, vec![a_file("1월/가.txt")], Some(whole())),
    );
    all.change(&items("a/1월", &["가.txt"]), &OFF);
    let effects = now(&mut state, &all);
    assert!(rechecks(&effects).is_empty(), "{effects:?}");
    assert_eq!(names(&state), ways(&["1월/가.txt"]));
}

#[test]
fn clearing_the_form_clears_them() {
    let mut state = ready(vec![file("x.txt")], vec![]);
    run(&mut state, Command::Search);
    state.search_changed(|form| {
        form.label = SearchLabel::Is(Label::Red);
        form.kind = SearchKind::Files;
    });
    state.search_edited(SearchField::Tags, "여행");
    assert_eq!(shown(&state).errors, []);
    let serial = shown(&state).serial;
    state.search_cleared();
    let dialog = shown(&state);
    assert_eq!(
        (&dialog.initial, &dialog.form),
        (&SearchForm::default(), &SearchForm::default())
    );
    assert_ne!(dialog.serial, serial, "the window takes the empty fields");
    assert_eq!(dialog.errors, [SearchError::Nothing]);
}

/// The window opens with the conditions of the last search, or of the one that the pane shows.
#[test]
fn the_window_opens_again_with_the_label_and_the_tags() {
    let all = labels();
    let (mut state, _) = for_red(&all);
    assert_eq!(state.deep_change(LEFT), []);
    assert_eq!(shown(&state).form.label, SearchLabel::Is(Label::Red));
    state.search_edited(SearchField::Tags, "여행");
    let request = the_load(&confirm(&mut state));
    let deep = request.deep.expect("a walk");
    let sought = deep.sought.as_deref().expect("something to wear");
    assert_eq!(
        (sought.label, sought.tags.len()),
        (SearchLabel::Is(Label::Red), 1)
    );
    state.deep_close(LEFT);
    run(&mut state, Command::Search);
    let initial = &shown(&state).initial;
    assert_eq!(
        (initial.label, initial.tags.as_str()),
        (SearchLabel::Is(Label::Red), "여행")
    );
    // The label has the name that the user gave it.
    let label = SearchLabel::Is(Label::Red);
    assert_eq!(state.search_label_name(label), "빨강");
    let mut named = all;
    named.name_labels([(); 7].map(|()| Some("급함".to_owned())));
    now(&mut state, &named);
    assert_eq!(state.search_label_name(label), "급함");
    let menu = state.search_labels();
    assert_eq!(menu.len(), 10, "nine and a line");
    assert_eq!(
        (menu[3].title.as_str(), menu[3].checked),
        ("급함", Some(true))
    );
    assert_eq!(
        menu.iter()
            .filter(|item| item.checked == Some(true))
            .count(),
        1
    );
    state.dialog_cancelled();
    assert_eq!(state.search_labels(), []);
}

#[test]
fn the_tags_in_use_are_offered_and_taken() {
    let mut state = ready(vec![file("x.txt")], vec![]);
    let mut all = labels();
    all.change(&items("a", &["x.txt"]), &add(&["여름"]));
    run(&mut state, Command::Search);
    // Their file is read once the window shows.
    now(&mut state, &all);
    let offers = |state: &AppState| {
        let offers = shown(state).words.offers.iter();
        offers.map(|tag| tag.text().to_owned()).collect::<Vec<_>>()
    };
    assert_eq!(offers(&state), [""; 0]);
    state.search_edited(SearchField::Tags, "여");
    assert_eq!(
        offers(&state),
        ["여행", "여름"],
        "the one in use most first"
    );
    state.search_offer(OfferKey::Down);
    assert_eq!(shown(&state).words.at, Some(0));
    let before = shown(&state).takes;
    state.search_offer(OfferKey::Take(0));
    let dialog = shown(&state);
    assert_eq!(
        (dialog.form.tags.as_str(), dialog.errors.len()),
        ("여행", 0)
    );
    assert_ne!(dialog.takes, before, "the field takes it");
    assert_eq!(offers(&state), [""; 0]);
    // Another condition is none of theirs.
    state.search_edited(SearchField::Tags, "여행, 여");
    assert_eq!(offers(&state), ["여름"]);
    state.search_changed(|form| form.hidden = true);
    assert_eq!(offers(&state), [""; 0]);
    state.search_offer(OfferKey::Down);
    assert_eq!(offers(&state), ["여름"]);
    state.search_offer(OfferKey::Close);
    assert_eq!(offers(&state), [""; 0]);
    assert_eq!(shown(&state).form.tags, "여행, 여");
}
