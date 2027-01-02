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
use crate::batch::{
    Batch, Chosen, Field, Given, Look, MAX_PRESETS, Planned, RowPlan, RuleKind, Trouble, plan,
    plan_given,
};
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

/// What the worker says of the rules, or of the names that came whole, as they are.
fn planned(state: &AppState) -> Planned {
    let window = the_window(state);
    let chosen = &window.chosen;
    let token = CancelToken::new();
    let look = Look::at(chosen, &Vfs::with_local(), &TimeZone::UTC, &token);
    let found = match window.given() {
        Some(given) => plan_given(given, chosen, &look, || false).map(Ok),
        None => plan(&window.rules(), chosen, &look, &Known::default(), || false),
    };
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

fn given(names: &[Option<&str>]) -> Given {
    Given {
        names: names.iter().map(|name| name.map(str::to_owned)).collect(),
    }
}

/// The window over `d`, `a.txt`, `b.txt` and `c.txt`, for which `names` came whole.
fn window_with(names: &[Option<&str>]) -> AppState {
    let mut state = window();
    let id = the_window(&state).id;
    assert!(state.batch_given(id, given(names)));
    state
}

/// The names that the job of `effects` gives.
fn names_of(effects: &[Effect]) -> Vec<NewName> {
    let (spec, _) = the_submit(effects);
    let JobSpec::RenameMany { items, .. } = spec else {
        panic!("another job: {spec:?}");
    };
    items
}

/// Opens the field of row `at`, and types `text` in the place of what it holds.
fn write_in(state: &mut AppState, at: usize, text: &str) {
    state.change_batch(|window| {
        window.edit(at);
        assert_eq!(window.editing.as_ref().map(|field| field.row), Some(at));
        window.type_name(text);
    });
}

fn row(state: &AppState, at: usize) -> RowPlan {
    let preview = the_window(state).preview.as_ref().expect("an answer");
    preview.rows[at].clone()
}

#[test]
fn names_that_came_whole_are_given_in_one_job() {
    let mut state = window_with(&[None, Some("가.txt"), Some("나.txt"), None]);
    assert!(the_window(&state).takes_apply(), "it waits for the worker");
    assert_eq!(answer(&mut state), []);
    let expected = [new_name("a.txt", "가.txt"), new_name("b.txt", "나.txt")];
    assert_eq!(names_of(&state.batch_confirmed()), expected);
    assert!(state.modal().is_none(), "the window closed");
}

/// The user changes a name by hand: what is in its way is looked for once more, and an answer for the
/// names before that says nothing of it.
#[test]
fn an_edited_row_is_looked_at_again() {
    let mut state = window_with(&[None, Some("가.txt"), Some("가.txt"), None]);
    answer(&mut state);
    assert_eq!(row(&state, 1).trouble, Some(Trouble::Twice));
    assert!(!the_window(&state).takes_apply());

    // What came for the names as they were is no answer for these.
    let old = planned(&state);
    let number = the_window(&state).number;
    write_in(&mut state, 2, "나.txt");
    assert_eq!(the_window(&state).number, number, "not before it is done");
    state.change_batch(Batch::finish_edit);
    let window = the_window(&state);
    assert_eq!(window.number, number + 1);
    assert!(window.editing.is_none() && !window.is_current());
    assert_eq!(state.batch_planned(old), []);
    assert!(!the_window(&state).is_current());
    answer(&mut state);
    assert_eq!(row(&state, 1).trouble, None);
    let expected = [new_name("a.txt", "가.txt"), new_name("b.txt", "나.txt")];
    assert_eq!(names_of(&state.batch_confirmed()), expected);
}

/// The answer for the names before comes while a row is written: what is typed stays, and so does the
/// field.
#[test]
fn an_answer_leaves_the_row_that_is_written_alone() {
    let mut state = window_with(&[None, Some("가.txt"), None, None]);
    write_in(&mut state, 1, "여행.tx");
    let opened = the_window(&state).opened;
    answer(&mut state);
    let window = the_window(&state);
    let field = window.editing.as_ref().expect("the field");
    assert_eq!((field.row, field.text.as_str()), (1, "여행.tx"));
    assert_eq!(window.opened, opened, "it does not open anew");
    state.change_batch(Batch::finish_edit);
    answer(&mut state);
    let expected = [new_name("a.txt", "여행.tx")];
    assert_eq!(names_of(&state.batch_confirmed()), expected);
}

/// The field opens with the name the item is to get, or with its own; what is not changed in it changes
/// nothing, and Esc takes back what was typed.
#[test]
fn an_edit_that_is_taken_back_changes_nothing() {
    let mut state = window_with(&[None, Some("가.b.txt"), None, None]);
    answer(&mut state);
    let number = the_window(&state).number;
    for (at, text, end) in [(0, "d", 1), (1, "가.b.txt", 5), (2, "b.txt", 1)] {
        state.change_batch(|window| window.edit(at));
        let field = the_window(&state).editing.clone().expect("the field");
        assert_eq!((field.text.as_str(), field.end), (text, end));
        // Enter right away, letters that are taken out again, and Esc.
        state.change_batch(Batch::finish_edit);
        write_in(&mut state, at, "다른 것");
        state.change_batch(|window| window.type_name(text));
        state.change_batch(Batch::finish_edit);
        write_in(&mut state, at, "다른 것");
        state.change_batch(Batch::drop_edit);
        assert!(the_window(&state).editing.is_none());
    }
    let window = the_window(&state);
    assert_eq!(window.number, number, "nobody asks the worker");
    let names = &window.given().expect("the names").names;
    assert_eq!(*names, given(&[None, Some("가.b.txt"), None, None]).names);
    // A name that is given back to the item is no new one.
    write_in(&mut state, 1, "a.txt");
    state.change_batch(Batch::finish_edit);
    answer(&mut state);
    assert_eq!(the_window(&state).number, number + 1);
    assert_eq!(
        the_window(&state)
            .preview
            .as_ref()
            .map(|found| found.counts.changes),
        Some(0)
    );
}

/// Another row, 다음 문제 and 적용 take what is typed with them, as Enter does.
#[test]
fn what_is_typed_is_taken_wherever_the_user_goes() {
    let goes: [fn(&mut AppState); 4] = [
        |state| state.change_batch(|window| window.go_to_row(3)),
        |state| state.change_batch(|window| window.edit(3)),
        |state| state.change_batch(Batch::go_to_trouble),
        |state| assert_eq!(state.batch_confirmed(), []),
    ];
    for (at, go) in goes.into_iter().enumerate() {
        let mut state = window_with(&[None, Some("가.txt"), None, None]);
        answer(&mut state);
        write_in(&mut state, 1, "나.txt");
        go(&mut state);
        let names = &the_window(&state).given().expect("the names").names;
        assert_eq!(names[1].as_deref(), Some("나.txt"), "{at}");
    }

    // 적용 waits for the worker to look at what was typed, also when nothing was to do before.
    let mut state = window_with(&[None; 4]);
    answer(&mut state);
    assert!(!the_window(&state).takes_apply());
    write_in(&mut state, 1, "나.txt");
    assert!(the_window(&state).takes_apply());
    assert_eq!(state.batch_confirmed(), []);
    assert!(the_window(&state).confirming);
    // Another row is written meanwhile: nothing is given before the user says so once more.
    write_in(&mut state, 2, "다");
    assert_eq!(answer(&mut state), []);
    assert!(the_window(&state).editing.is_some(), "the window stays");
    state.change_batch(Batch::drop_edit);
    assert_eq!(
        names_of(&state.batch_confirmed()),
        [new_name("a.txt", "나.txt")]
    );
}

#[test]
fn a_name_that_rules_make_is_not_written_by_hand() {
    let mut state = window();
    answer(&mut state);
    let before = the_window(&state).clone();
    state.change_batch(|window| {
        window.edit(1);
        window.type_name("x");
        window.finish_edit();
        window.name_edited(1, "x");
        window.take_back();
    });
    assert_eq!(*the_window(&state), before);
}

/// The names are no rules: neither the rules that were used last nor a kept list learn anything of them.
#[test]
fn given_names_do_not_become_the_last_rules() {
    let mut state = window();
    let (last, kept) = (vec![named("{n}")], vec![preset("여행", "여행 {n}")]);
    let settings = RenameSettings::new(last.clone(), kept.clone());
    state.set_rename_settings(settings);
    state.batch_taken(Some(0));
    let id = the_window(&state).id;
    let names = given(&[None, Some("가.txt"), None, None]);
    assert!(state.batch_given(id, names));
    assert!(!state.batch_can_keep());
    state.batch_keep();
    assert!(matches!(state.modal(), Some(Modal::Batch(_))));
    answer(&mut state);
    assert_eq!(names_of(&state.batch_confirmed()).len(), 1);
    assert_eq!(state.rename_settings().last, last);
    assert_eq!(state.rename_settings().presets, kept);
}

/// The rules rest while the names are there: nothing that is done to them takes the names away, and only
/// 제안 버리기 does, which brings the rules back as they were.
#[test]
fn a_rule_changed_takes_the_proposal_away_only_after_asking() {
    let mut state = window();
    state.set_rename_settings(RenameSettings::new(vec![named("{n}")], Vec::new()));
    template(&mut state, "{n}");
    state.change_batch(|window| window.add(RuleKind::Case));
    answer(&mut state);
    let (rules, at) = (the_window(&state).rules(), the_window(&state).at);
    let id = the_window(&state).id;
    assert!(state.batch_given(id, given(&[None, Some("가.txt"), None, None])));
    answer(&mut state);
    let before = the_window(&state).clone();
    let changes: [fn(&mut Batch); 10] = [
        |window| window.add(RuleKind::Tidy),
        Batch::remove,
        |window| window.shift(true),
        |window| window.flip(0),
        |window| window.choose(0),
        |window| window.choose_of(Field::Letters, 2),
        |window| window.type_text(Field::Text, "x"),
        |window| window.flip_box(Field::Spaces),
        |window| window.insert(rf_rename::Variable::Name, 0),
        |window| window.take(&[named("x")], None),
    ];
    for (at, change) in changes.into_iter().enumerate() {
        state.change_batch(change);
        assert_eq!(*the_window(&state), before, "{at}");
    }
    state.batch_taken(None);
    assert_eq!(*the_window(&state), before);

    write_in(&mut state, 2, "쓰다 만 것");
    state.change_batch(Batch::take_back);
    let window = the_window(&state);
    assert!(window.given().is_none() && window.editing.is_none());
    assert_eq!((window.rules(), window.at), (rules, at));
    assert_ne!(window.serial, before.serial, "the fields of the rule show");
    answer(&mut state);
    let items = names_of(&state.batch_confirmed());
    assert_eq!(items[1], new_name("a.txt", "2.txt"));
}

/// Rules that cannot be followed, or a number field that holds none, are in the way of no name that came
/// whole; once the rules are back they say so again.
#[test]
fn rules_that_are_wrong_rest_too() {
    let mut state = window();
    template(&mut state, "{nothing}");
    state.change_batch(|window| {
        window.add(RuleKind::Number);
        window.type_text(Field::Digits, "x");
    });
    answer(&mut state);
    assert!(words::batch_problem(the_window(&state)).is_some());
    let id = the_window(&state).id;
    assert!(state.batch_given(id, given(&[None, Some("가.txt"), None, None])));
    answer(&mut state);
    let window = the_window(&state);
    assert_eq!(words::batch_problem(window), None);
    assert!(window.can_apply());
    // That no worker answers is said all the same.
    write_in(&mut state, 1, "나.txt");
    state.change_batch(Batch::finish_edit);
    let (id, number) = (the_window(&state).id, the_window(&state).number);
    state.batch_failed(id, number);
    assert!(words::batch_problem(the_window(&state)).is_some());
    state.change_batch(Batch::take_back);
    answer(&mut state);
    assert!(words::batch_problem(the_window(&state)).is_some());
    assert!(!the_window(&state).takes_apply());
}

/// A proposal that took its time goes to the window it was made for, and to no other that is open by
/// then, however many items that has; nor one with more or fewer names than there are items.
#[test]
fn a_proposal_goes_to_its_own_window_alone() {
    let names = [None, Some("가.txt"), None, None];
    let mut state = window();
    let id = the_window(&state).id;
    assert!(!state.batch_given(id, given(&names[..3])));
    assert!(the_window(&state).given().is_none());
    state.dialog_cancelled();
    assert!(!state.batch_given(id, given(&names)), "it is closed");
    press(&mut state, &special(Key::F2), NONE);
    assert_eq!(the_window(&state).chosen.rows.len(), 4);
    assert!(!state.batch_given(id, given(&names)));
    assert!(the_window(&state).given().is_none());
    // Also while the name of a list of rules is asked for over it.
    let id = the_window(&state).id;
    state.batch_keep();
    assert!(matches!(state.modal(), Some(Modal::Name(_))));
    assert!(state.batch_given(id, given(&names)));
    state.name_confirmed("내 규칙");
    assert_eq!(state.rename_settings().presets.len(), 1);
    assert!(the_window(&state).given().is_some());
}

/// What is selected, how the list is sorted and what it shows change behind the window: the names stay
/// with the files that they were made for.
#[test]
fn the_names_stay_with_their_files_whatever_the_pane_shows() {
    let mut state = window_with(&[None, Some("가.txt"), None, Some("다.txt")]);
    write_in(&mut state, 2, "나.txt");
    state.click_row(LEFT, 0, false, false);
    assert_eq!(selected(&state, LEFT), [0]);
    // Another program changed much in the folder: it is read anew, and sorted another way.
    let generation = state.panes()[LEFT].active_tab().generation();
    let request = the_load(&state.loaded(LoadEvent::Rescan { generation }));
    state.loaded(LoadEvent::Listed {
        generation: request.generation,
        entries: vec![file("b.txt"), file("z.txt")],
    });
    state.sort(LEFT, SortKey::Size);
    assert_eq!(rows(&state, LEFT), ["b.txt", "z.txt"]);
    state.change_batch(Batch::finish_edit);
    answer(&mut state);
    let expected = [
        new_name("a.txt", "가.txt"),
        new_name("b.txt", "나.txt"),
        new_name("c.txt", "다.txt"),
    ];
    assert_eq!(names_of(&state.batch_confirmed()), expected);
}

/// One file alone has the window when it is asked for so: F2 gives it a field of its own.
#[test]
fn one_file_opens_with_least_one() {
    let mut state = ready(vec![file("a.txt"), file("b.txt")], vec![]);
    assert!(!state.open_batch_for(LEFT, 1, None), "nothing is selected");
    state.click_row(LEFT, 0, false, false);
    assert!(!state.open_batch_for(LEFT, 2, None));
    assert!(state.batch().is_none());
    assert!(state.open_batch_for(LEFT, 1, None));
    assert_eq!(the_window(&state).chosen.rows.len(), 1);
    assert!(the_window(&state).given().is_none());
    state.dialog_cancelled();
    // With names, as many as there are items.
    assert!(!state.open_batch_for(LEFT, 1, Some(given(&[None, None]))));
    assert!(state.batch().is_none());
    assert!(state.open_batch_for(LEFT, 1, Some(given(&[Some("가.txt")]))));
    answer(&mut state);
    assert_eq!(
        names_of(&state.batch_confirmed()),
        [new_name("a.txt", "가.txt")]
    );

    // An archive gives names one at a time.
    let mut state = in_archive();
    press(&mut state, "a", CTRL);
    assert!(!state.open_batch_for(LEFT, 1, None));
}

/// Files of several folders come with the folder that they are below; the pane may show another.
#[test]
fn files_of_several_folders_open_as_they_are() {
    let of_many = flat(vec![
        a_file("x/one.txt"),
        a_file("y/one.txt"),
        a_file("z.txt"),
    ]);
    let tab = of_many.panes()[LEFT].active_tab();
    let top = tab.location().clone();
    let chosen = || Chosen {
        rows: tab.visible().to_vec(),
        paths: tab.paths(),
    };
    let ways: Vec<String> = chosen()
        .rows
        .iter()
        .map(|row| row.name.to_string_lossy().replace('\\', "/"))
        .collect();
    let new = |way: &str| (way != "z.txt").then_some("둘.txt");
    let names: Vec<Option<&str>> = ways.iter().map(|way| new(way)).collect();

    let mut state = ready(vec![file("a.txt")], vec![]);
    assert!(!state.open_batch_on(chosen(), given(&names[..2])));
    let none = Chosen {
        rows: Vec::new(),
        ..chosen()
    };
    assert!(!state.open_batch_on(none, given(&[])));
    assert!(state.batch().is_none());
    assert!(state.open_batch_on(chosen(), given(&names)));
    assert_eq!(answer(&mut state), []);
    // One name in two folders is in nobody's way.
    let counts = the_window(&state)
        .preview
        .as_ref()
        .expect("an answer")
        .counts;
    assert_eq!((counts.changes, counts.same, counts.troubles), (2, 1, 0));
    let items = names_of(&state.batch_confirmed());
    let at = |folder: &str| NewName {
        path: top
            .join(folder)
            .and_then(|inside| inside.join("one.txt"))
            .expect("a name"),
        name: "둘.txt".to_owned(),
    };
    assert_eq!(items, [at("x"), at("y")]);
}

/// The names of the user's files are not written for a developer.
#[test]
fn what_is_proposed_and_typed_stays_out_of_the_log() {
    let mut state = window_with(&[None, Some("비밀.txt"), None, None]);
    write_in(&mut state, 1, "더 비밀.txt");
    let shown = format!("{:?}", the_window(&state));
    assert!(
        shown.contains("Given") && !shown.contains("비밀"),
        "{shown}"
    );
}
