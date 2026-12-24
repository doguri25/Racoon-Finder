//! 이름 바꾸기 for several items (REN), from the state's side: when its window opens, how its rules
//! change, that 적용 waits for the worker's answer and for nothing to be in the way, and the lists of
//! rules the user keeps.

use jiff::tz::TimeZone;
use rf_jobs::{JobSpec, NewName};
use rf_rename::{Act, Rule};
use rf_vfs::{CancelToken, Vfs};

use super::archive::in_archive;
use super::deep::{a_file, flat};
use super::drag::the_submit;
use super::*;
use crate::batch::{Batch, Field, Look, MAX_PRESETS, Planned, RuleKind, plan};
use crate::dialogs::{Modal, NameCheck};
use crate::facts::Known;
use crate::settings::{Preset, RenameSettings};
use crate::state::batch_menus::{kinds_menu, presets_menu, variables_menu};
use crate::state::menu::MenuItem;

/// The window over three files and a folder of `/a`, all of them selected.
fn window() -> AppState {
    let left = vec![dir("d"), file("a.txt"), file("b.txt"), file("c.txt")];
    let mut state = ready(left, vec![]);
    press(&mut state, "a", CTRL).expect("everything is selected");
    assert_eq!(press(&mut state, &special(Key::F2), NONE), Some(vec![]));
    assert_eq!(the_window(&state).chosen.rows.len(), 4);
    state
}

fn the_window(state: &AppState) -> &Batch {
    state.batch().expect("the window is open")
}

/// What the worker says of the rules as they are.
fn planned(state: &AppState) -> Planned {
    let window = the_window(state);
    let chosen = &window.chosen;
    let token = CancelToken::new();
    let look = Look::at(chosen, &Vfs::with_local(), &TimeZone::UTC, &token);
    let found = plan(&window.rules(), chosen, &look, &Known::default(), || false);
    Planned {
        id: window.id,
        number: window.number,
        found: found.expect("nobody stopped it"),
    }
}

/// The worker answers for the rules as they are.
fn answer(state: &mut AppState) -> Vec<Effect> {
    let planned = planned(state);
    state.batch_planned(planned)
}

/// Every name is `text` of the template from now on.
fn template(state: &mut AppState, text: &str) {
    state.change_batch(|window| {
        window.add(RuleKind::Name);
        window.type_text(Field::Text, text);
    });
}

/// The worker answers before the folders of the items are looked at.
fn answer_without_the_folders(state: &mut AppState) -> Vec<Effect> {
    let window = the_window(state);
    let look = Look::of(&window.chosen, &TimeZone::UTC);
    let known = Known::default();
    let found = plan(&window.rules(), &window.chosen, &look, &known, || false);
    let planned = Planned {
        id: window.id,
        number: window.number,
        found: found.expect("nobody stopped it"),
    };
    state.batch_planned(planned)
}

fn named(text: &str) -> Rule {
    Rule::new(Act::Name {
        text: text.to_owned(),
    })
}

fn new_name(old: &str, new: &str) -> NewName {
    NewName {
        path: folder("a").join(old).expect("a name"),
        name: new.to_owned(),
    }
}

#[test]
fn it_opens_for_several_items_with_names_of_their_own() {
    let left = vec![file("a.txt"), file("b.txt")];
    let mut state = ready(left.clone(), vec![]);
    press(&mut state, &special(Key::F2), NONE);
    assert!(state.batch().is_none(), "one item has a field of its own");
    state.dialog_cancelled();

    let state = window();
    assert!(matches!(state.modal(), Some(Modal::Batch(_))));
    let window = the_window(&state);
    assert_eq!(window.side, LEFT);
    assert_eq!(window.rules().len(), 1);
    assert_eq!(window.cursor, Some((Field::Find, 0)));

    // An archive gives names one at a time.
    let mut state = in_archive();
    press(&mut state, "a", CTRL);
    press(&mut state, &special(Key::F2), NONE);
    assert!(state.batch().is_none());
}

/// A list of what is below a folder has the folders in the names of its rows.
#[test]
fn the_items_of_a_list_of_many_folders_keep_their_folders() {
    let mut state = flat(vec![a_file("x/one.txt"), a_file("y/one.txt")]);
    press(&mut state, "a", CTRL);
    press(&mut state, &special(Key::F2), NONE);
    template(&mut state, "{parent}");
    answer(&mut state);
    let (spec, _) = the_submit(&state.batch_confirmed());
    let JobSpec::RenameMany { items, .. } = spec else {
        panic!("another job: {spec:?}");
    };
    let top = state.panes()[LEFT].active_tab().location().clone();
    let at = |folder: &str| {
        let inside = top.join(folder).expect("a folder");
        NewName {
            path: inside.join("one.txt").expect("a name"),
            name: format!("{folder}.txt"),
        }
    };
    assert_eq!(items, [at("x"), at("y")]);
}

#[test]
fn applying_gives_the_names_in_one_job() {
    let mut state = window();
    template(&mut state, "{n:01} 여행");
    assert_eq!(answer(&mut state), []);
    let (spec, origin) = the_submit(&state.batch_confirmed());
    let items = vec![
        new_name("d", "01 여행"),
        new_name("a.txt", "02 여행.txt"),
        new_name("b.txt", "03 여행.txt"),
        new_name("c.txt", "04 여행.txt"),
    ];
    let expected = JobSpec::RenameMany {
        items,
        before: None,
    };
    assert_eq!(spec, expected);
    assert_eq!(origin, Some(LEFT));
    assert!(state.modal().is_none(), "the window closed");
    assert_eq!(state.rename_settings().last, [named("{n:01} 여행")]);
}

/// Enter right after the last letter: the names are those of what was typed, not of what the worker
/// said before.
#[test]
fn applying_before_the_answer_waits_for_it() {
    let mut state = window();
    template(&mut state, "{n} a");
    let old = planned(&state);
    state.change_batch(|window| window.type_text(Field::Text, "{n} b"));
    assert!(the_window(&state).takes_apply());
    assert_eq!(state.batch_confirmed(), []);
    assert!(the_window(&state).confirming);
    assert_eq!(state.batch_planned(old), [], "it is of other rules");
    let (spec, _) = the_submit(&answer(&mut state));
    let JobSpec::RenameMany { items, .. } = spec else {
        panic!("another job: {spec:?}");
    };
    assert_eq!(items[1], new_name("a.txt", "2 b.txt"));

    // Another letter in between, and the wait is over; so it is when no worker can answer.
    for ends in [
        |state: &mut AppState| state.change_batch(|window| window.type_text(Field::Text, "{n} c")),
        |state: &mut AppState| {
            let (id, number) = (the_window(state).id, the_window(state).number);
            state.batch_failed(id, number);
        },
    ] {
        let mut state = window();
        template(&mut state, "{n} b");
        state.batch_confirmed();
        ends(&mut state);
        assert!(!the_window(&state).confirming);
        assert_eq!(answer(&mut state), []);
        assert!(the_window(&state).can_apply());
    }
}

/// A folder on a server takes long to say what is in it: the names show, and 적용 waits for it.
#[test]
fn applying_waits_for_the_look_at_the_folders() {
    let mut state = window();
    template(&mut state, "{n} a");
    assert_eq!(answer_without_the_folders(&mut state), []);
    let window = the_window(&state);
    assert!(!window.can_apply() && window.takes_apply());
    let counts = window.preview.as_ref().expect("an answer").counts;
    assert_eq!(
        words::batch_summary(&counts),
        "폴더에 같은 이름이 있는지 살펴보는 중입니다"
    );
    assert_eq!(state.batch_confirmed(), []);
    assert!(the_window(&state).confirming && !the_window(&state).takes_apply());
    // Another answer that knows no more changes nothing.
    assert_eq!(answer_without_the_folders(&mut state), []);
    assert!(the_window(&state).confirming);
    let (spec, _) = the_submit(&answer(&mut state));
    let JobSpec::RenameMany { items, .. } = spec else {
        panic!("another job: {spec:?}");
    };
    assert_eq!(items.len(), 4);

    // With nothing to do there is nothing to wait for.
    let mut state = self::window();
    template(&mut state, "{name}");
    answer_without_the_folders(&mut state);
    assert!(!the_window(&state).takes_apply());
}

/// The names could not be worked out: the window says so, and 적용 asks once more.
#[test]
fn a_worker_that_failed_is_asked_again() {
    let mut state = window();
    template(&mut state, "{n} b");
    state.batch_confirmed();
    let (id, number) = (the_window(&state).id, the_window(&state).number);
    state.batch_failed(id, number - 1);
    assert_eq!(words::batch_problem(the_window(&state)), None);
    // Also while the name of a list of rules is asked for.
    state.batch_keep();
    assert!(matches!(state.modal(), Some(Modal::Name(_))));
    state.batch_failed(id, number);
    state.dialog_cancelled();
    let window = the_window(&state);
    assert!(!window.confirming && window.takes_apply());
    let says = words::batch_problem(window).expect("why");
    assert!(says.starts_with("새 이름을 계산하지 못했습니다"), "{says}");

    assert_eq!(state.batch_confirmed(), []);
    let window = the_window(&state);
    assert_eq!(window.number, number + 1, "the worker is asked again");
    assert_eq!(words::batch_problem(window), None);
    let (spec, _) = the_submit(&answer(&mut state));
    assert!(matches!(spec, JobSpec::RenameMany { .. }), "{spec:?}");
}

#[test]
fn something_in_the_way_stops_every_name() {
    let mut state = window();
    template(&mut state, "하나");
    // An answer that came while 적용 waited says so instead.
    state.batch_confirmed();
    assert_eq!(answer(&mut state), []);
    assert!(!the_window(&state).takes_apply());
    assert_eq!(state.batch_confirmed(), []);
    assert!(!the_window(&state).confirming);

    // 다음 문제 goes from one to the next and round: the folder and the first file fit.
    let mut seen = Vec::new();
    for _ in 0..4 {
        state.change_batch(Batch::go_to_trouble);
        seen.push(the_window(&state).row);
    }
    assert_eq!(seen, [1, 2, 3, 1]);
    // Rules that change nothing, and one that cannot be read, give no names either.
    for text in ["{name}", "{nothing}"] {
        state.change_batch(|window| window.type_text(Field::Text, text));
        answer(&mut state);
        assert!(!the_window(&state).can_apply(), "{text}");
        assert_eq!(state.batch_confirmed(), []);
    }
    assert_eq!(the_window(&state).problems.len(), 1);
    // A number field that holds none keeps the names from being given with the number before it.
    state.change_batch(|window| {
        window.remove();
        window.add(RuleKind::Number);
        window.type_text(Field::Digits, "x");
    });
    assert_eq!(the_window(&state).odd(), Some((0, Field::Digits, 1, 20)));
    answer(&mut state);
    assert!(!the_window(&state).takes_apply());
    state.change_batch(|window| window.flip(0));
    assert_eq!(the_window(&state).odd(), None, "the rule is off");
    assert_eq!(state.dialog_cancelled(), []);
    assert!(state.batch().is_none());
    assert_eq!(state.rename_settings().last, []);
}

#[test]
fn the_rules_move_and_the_fields_follow_the_chosen_one() {
    let mut state = window();
    let kinds = |state: &AppState| -> Vec<RuleKind> {
        let drafts = the_window(state).drafts.iter();
        drafts.map(crate::batch::Draft::kind).collect()
    };
    // The one it opens with gives its place to the first that is chosen.
    state.change_batch(|window| window.add(RuleKind::Number));
    assert_eq!(kinds(&state), [RuleKind::Number]);
    state.change_batch(|window| window.add(RuleKind::Case));
    state.change_batch(|window| {
        window.choose(0);
        window.add(RuleKind::Tidy);
    });
    let three = [RuleKind::Number, RuleKind::Tidy, RuleKind::Case];
    assert_eq!(kinds(&state), three);
    assert_eq!(the_window(&state).at, 1);
    assert_eq!(the_window(&state).cursor, Some((Field::Spaces, usize::MAX)));

    let (serial, number) = (the_window(&state).serial, the_window(&state).number);
    state.change_batch(|window| window.shift(true));
    state.change_batch(|window| window.shift(true));
    let moved = [RuleKind::Tidy, RuleKind::Number, RuleKind::Case];
    assert_eq!(kinds(&state), moved);
    let window = the_window(&state);
    assert_eq!((window.at, window.serial), (0, serial), "its fields stay");
    assert_eq!(window.number, number + 1, "the second changed nothing");

    state.change_batch(Batch::remove);
    assert_eq!(kinds(&state), [RuleKind::Number, RuleKind::Case]);
    assert_ne!(the_window(&state).serial, serial);
    // Choosing a part that needs another field shows it.
    let serial = the_window(&state).serial;
    state.change_batch(|window| window.choose_of(Field::Place, 0));
    assert_eq!(the_window(&state).serial, serial);
    state.change_batch(|window| window.choose_of(Field::Place, 2));
    assert_ne!(the_window(&state).serial, serial);
    for _ in 0..3 {
        state.change_batch(Batch::remove);
    }
    assert_eq!(kinds(&state), []);
    answer(&mut state);
    assert!(!the_window(&state).can_apply());
}

#[test]
fn a_variable_goes_where_the_cursor_is() {
    use rf_rename::Variable;
    let mut state = window();
    template(&mut state, "가나");
    // In the middle of a letter it goes before it.
    for (offset, text, cursor) in [
        (3, "가{ext}나", 8),
        (1, "{ext}가{ext}나", 5),
        (999, "{ext}가{ext}나{ext}", 21),
    ] {
        state.change_batch(|window| window.insert(Variable::Extension, offset));
        let window = the_window(&state);
        let draft = window.draft().expect("a rule");
        assert_eq!(draft.text(Field::Text), text);
        assert_eq!(window.cursor, Some((Field::Text, cursor)));
    }
    // A date and a number come with the way they are written.
    state.change_batch(|window| {
        window.type_text(Field::Text, "");
        window.insert(Variable::Taken, 0);
        window.insert(Variable::Number, 0);
    });
    let draft = the_window(&state).draft().expect("a rule");
    assert_eq!(draft.text(Field::Text), "{n:001}{taken:yyyy-MM-dd}");
}

fn preset(name: &str, text: &str) -> Preset {
    Preset {
        name: name.to_owned(),
        rules: vec![named(text)],
    }
}

#[test]
fn the_rules_are_kept_under_a_name_and_taken_again() {
    let mut state = window();
    let kept = vec![preset("여행", "여행 {n}")];
    state.set_rename_settings(RenameSettings::new(vec![named("{n}")], kept));
    state.batch_taken(None);
    assert_eq!(the_window(&state).rules(), [named("{n}")]);
    assert!(state.batch_can_keep());
    state.batch_keep();
    let Some(Modal::Name(dialog)) = state.modal() else {
        panic!("no window for the name: {:?}", state.modal());
    };
    assert_eq!(dialog.text, "");
    assert!(state.batch().is_some(), "it waits under it");
    // The name of another list is refused, and the answer of the worker comes all the same.
    assert_eq!(state.name_confirmed("여행"), []);
    let Some(Modal::Name(dialog)) = state.modal() else {
        panic!("the window for the name closed");
    };
    assert!(matches!(dialog.check(), NameCheck::Invalid(_)));
    answer(&mut state);
    assert!(the_window(&state).is_current());
    assert_eq!(state.name_confirmed(" 번호만 "), []);
    assert!(matches!(state.modal(), Some(Modal::Batch(_))));
    let kept = [preset("여행", "여행 {n}"), preset("번호만", "{n}")];
    assert_eq!(state.rename_settings().presets, kept);

    // Taken from a list and changed, they go back to it under the same name.
    state.batch_taken(Some(0));
    assert_eq!(the_window(&state).preset.as_deref(), Some("여행"));
    state.change_batch(|window| window.type_text(Field::Text, "제주 {n}"));
    state.batch_keep();
    let Some(Modal::Name(dialog)) = state.modal() else {
        panic!("no window for the name");
    };
    assert_eq!(dialog.text, "여행");
    state.name_confirmed("여행");
    let kept = [preset("여행", "제주 {n}"), preset("번호만", "{n}")];
    assert_eq!(state.rename_settings().presets, kept);

    // Kept no more, the rules of the window stay.
    state.preset_removed(0);
    assert_eq!(state.rename_settings().presets, kept[1..]);
    assert_eq!(the_window(&state).preset, None);
    assert_eq!(the_window(&state).rules(), [named("제주 {n}")]);
    // Esc in the window for the name goes back to this one.
    state.batch_keep();
    state.dialog_cancelled();
    assert!(matches!(state.modal(), Some(Modal::Batch(_))));
}

/// With as many lists as there can be, a name for one more is refused for that; and one that another
/// window forgot is no list to go back to.
#[test]
fn there_is_an_end_to_the_lists_that_are_kept() {
    let mut state = window();
    let all: Vec<Preset> = (0..MAX_PRESETS)
        .map(|at| preset(&format!("목록 {at}"), "{n}"))
        .collect();
    state.set_rename_settings(RenameSettings::new(Vec::new(), all.clone()));
    assert!(!state.batch_can_keep(), "no room for another");
    state.batch_taken(Some(3));
    assert!(state.batch_can_keep(), "that list takes them back");
    state.batch_keep();
    let refused = |state: &mut AppState, name: &str| {
        assert_eq!(state.name_confirmed(name), []);
        let Some(Modal::Name(dialog)) = state.modal() else {
            panic!("the window for the name closed");
        };
        let NameCheck::Invalid(why) = dialog.check() else {
            panic!("{name} is not refused");
        };
        why
    };
    assert_eq!(
        refused(&mut state, "새 목록"),
        "프리셋은 50개까지 저장할 수 있습니다"
    );
    assert_eq!(
        refused(&mut state, "목록 4"),
        "같은 이름의 프리셋이 이미 있습니다"
    );
    state.dialog_cancelled();

    state.set_rename_settings(RenameSettings::new(Vec::new(), all[..10].to_vec()));
    assert_eq!(the_window(&state).preset.as_deref(), Some("목록 3"));
    state.set_rename_settings(RenameSettings::new(Vec::new(), all[4..].to_vec()));
    assert_eq!(the_window(&state).preset, None);
}

#[test]
fn the_menus_offer_the_rules_the_variables_and_the_lists() {
    let title = |item: &MenuItem| item.title.clone();
    let kinds = kinds_menu();
    assert_eq!(kinds.len(), RuleKind::ALL.len());
    assert_eq!(title(&kinds[0]), "찾아 바꾸기");
    let variables = variables_menu();
    assert_eq!(variables[6].shortcut, "{taken}");

    let none = RenameSettings::default();
    let menu = presets_menu(&none, false);
    let shown: Vec<(String, bool)> = menu
        .iter()
        .filter(|item| !item.title.is_empty())
        .map(|item| (title(item), item.enabled))
        .collect();
    let off = |title: &str| (title.to_owned(), false);
    assert_eq!(
        shown,
        [off("지난번에 쓴 규칙"), off("지금 규칙을 프리셋으로 저장…")]
    );
    let kept = vec![preset("여행", "a"), preset("영화", "b")];
    let some = RenameSettings::new(vec![named("a")], kept);
    let menu = presets_menu(&some, true);
    let ids: Vec<&str> = menu.iter().map(|item| item.id.as_str()).collect();
    let last = menu.last().expect("items");
    let below: Vec<&str> = last
        .children()
        .expect("a sub-menu")
        .iter()
        .map(|item| item.id.as_str())
        .collect();
    assert!(
        ids.contains(&"preset:1") && ids.contains(&"keep"),
        "{ids:?}"
    );
    assert_eq!(below, ["forget:0", "forget:1"]);
}
