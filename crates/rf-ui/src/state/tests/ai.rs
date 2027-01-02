//! The settings of AI from the state's side: what its window shows of them, what each choice asks to be
//! done, and that an answer that nobody waits for any more says nothing.

use jiff::civil::date;
use jiff::tz::{TimeZone, offset};
use rf_ai::names::{self, File};
use rf_ai::{
    BadKeyText, Checked, Errand, Grade, Language, NoVeil, Page, Service, To, Trouble, prepare,
};

use super::*;
use crate::AiView;
use crate::ai::desk::{Given, Kept, NoAnswer};
use crate::dialogs::Modal;
use crate::jobs::Started;
use crate::search::SearchField;
use crate::settings::{AiSettings, NeverList};
use crate::state::ai::{AiTask, TroubleButton, TroubleLine, another_model, trouble_line};
use crate::ui_bridge::ai_view;
use crate::words::JobWork;
use rf_jobs::{DeleteMethod, DeleteSpec, ErrorPolicy, JobSpec};

const STORED: Given = Given {
    kept: Kept::Stored,
    old_stays: false,
};

/// The window of a state with `settings`, over a folder with one file.
fn open_with(settings: AiSettings) -> AppState {
    let mut state = ready(vec![file("a.txt")], vec![]);
    assert_eq!(state.set_ai_settings(settings), []);
    state.open_ai_settings();
    assert!(state.ai_draft().is_some());
    state
}

/// AI is on, with a key for each of `keyed`, and the first of them is the one that is asked.
fn on(keyed: &[Service]) -> AiSettings {
    AiSettings {
        on: true,
        service: keyed.first().copied().unwrap_or(Service::Claude),
        keyed: keyed.to_vec(),
        ..AiSettings::default()
    }
}

fn view(state: &AppState) -> AiView {
    ai_view(state, true).expect("the window shows")
}

fn tasks(effects: Vec<Effect>) -> Vec<AiTask> {
    let tasks = effects.into_iter().map(|effect| match effect {
        Effect::Ai(task) => task,
        other => panic!("nothing else is to be done: {other:?}"),
    });
    tasks.collect()
}

/// Presses 키 확인, and gives the number of the check.
fn check(state: &mut AppState) -> u64 {
    match tasks(state.ai_check(false)).as_slice() {
        [AiTask::Check { number, .. }] => *number,
        other => panic!("one check, not {other:?}"),
    }
}

/// The key of the chosen service was looked at, and this is what came of it.
fn checked(state: &mut AppState, found: Result<Checked, NoAnswer>) -> TroubleLine {
    let number = check(state);
    let service = state.ai_settings().service;
    state.ai_checked(number, service, found);
    state.ai_note().expect("something is said")
}

fn all_is_well() -> Checked {
    Checked {
        has: None,
        answers: Ok(()),
    }
}

/// What belongs to AI shows once it is on and there is a key for the service that is asked. Until then
/// nothing of it is seen but the way to its settings, and nothing is asked of a worker.
#[test]
fn nothing_of_ai_shows_until_it_is_ready() {
    let mut state = ready(vec![file("a.txt")], vec![]);
    assert!(!state.ai_ready());
    // The windows that are to have a part of it open as they did, and so do the settings.
    for key in [special(Key::F2), "f".to_owned()] {
        let mods = if key == "f" { CTRL_SHIFT } else { NONE };
        let effects = press(&mut state, &key, mods).expect("a window opens");
        assert!(!effects.iter().any(|effect| matches!(effect, Effect::Ai(_))));
        state.dialog_cancelled();
    }
    assert_eq!(state.open_ai_settings(), []);
    assert!(!view(&state).on);

    // On, and no key yet; or a key of another service alone; or the folders never sent are unknown.
    let mut other = on(&[Service::Gemini]);
    other.service = Service::Claude;
    let unread = AiSettings {
        never: NeverList::Unread(toml::Value::Integer(1)),
        ..on(&[Service::Claude])
    };
    for settings in [on(&[]), other, unread] {
        state.set_ai_settings(settings);
        assert!(!state.ai_ready());
    }
    state.set_ai_settings(on(&[Service::Claude]));
    assert!(state.ai_ready());
    // A key for this run does as well.
    let mut this_run = on(&[]);
    this_run.this_run = vec![Service::Claude];
    state.set_ai_settings(this_run);
    assert!(state.ai_ready());
    state.ai_switched();
    assert!(!state.ai_ready());
}

#[test]
fn one_company_shows_at_a_time() {
    let mut state = open_with(on(&[Service::ChatGpt]));
    for (at, service) in Service::ALL.into_iter().enumerate() {
        state.ai_service_chosen(service);
        let view = view(&state);
        assert_eq!(usize::try_from(view.company), Ok(at));
        assert_eq!(view.keyed, service == Service::ChatGpt);
        assert_eq!(view.step_pay, words::ai_step_pay(service));
        assert_eq!(view.step_key_note.is_empty(), service != Service::Claude);
        assert_eq!(view.keeps, words::ai_keeps(service, false));
        assert_eq!(view.gemini, service == Service::Gemini);
        assert_eq!(
            slint::Model::row_data(&view.grades, 1).map(|grade| grade.note.to_string()),
            Some(words::ai_grade_price(service, Grade::Cheap))
        );
    }
    // The one that shows is the one that is asked.
    assert_eq!(state.ai_settings().service, Service::Gemini);
    // What became of a key is said of that service alone.
    state.ai_key_refused(BadKeyText::Admin);
    assert_eq!(view(&state).note, words::ai_key_admin());
    state.ai_service_chosen(Service::Claude);
    assert_eq!(view(&state).note, "");
}

/// A check of one company is of no use once another one is chosen, and neither is one that was stopped, or
/// whose window closed: its late answer is told nobody.
#[test]
fn another_service_makes_the_running_check_old() {
    let all = || on(&[Service::Claude, Service::ChatGpt]);
    let leave: [fn(&mut AppState) -> Vec<Effect>; 5] = [
        |state| state.ai_service_chosen(Service::ChatGpt),
        AppState::ai_check_stopped,
        AppState::ai_switched,
        AppState::ai_enters,
        AppState::dialog_cancelled,
    ];
    for leave in leave {
        let mut state = open_with(all());
        let number = check(&mut state);
        assert!(view(&state).checking);
        // One at a time.
        assert_eq!(state.ai_check(false), []);
        assert_eq!(tasks(leave(&mut state)).first(), Some(&AiTask::StopCheck));
        assert!(!state.ai_checking());
        state.ai_checked(number, Service::Claude, Ok(all_is_well()));
        assert_eq!(state.ai_note(), None);
    }
    // Another window chose the other company, or switched it off.
    for settings in [
        on(&[Service::ChatGpt, Service::Claude]),
        AiSettings::default(),
    ] {
        let mut state = open_with(all());
        check(&mut state);
        let effects = tasks(state.set_ai_settings(settings));
        assert_eq!(effects, [AiTask::StopCheck]);
    }
    // The second check is not answered by what came of the first.
    let mut state = open_with(all());
    let first = check(&mut state);
    state.ai_check_stopped();
    let second = check(&mut state);
    state.ai_checked(first, Service::Claude, Err(Trouble::BadKey.into()));
    assert!(state.ai_checking() && state.ai_note().is_none());
    state.ai_checked(second, Service::Claude, Ok(all_is_well()));
    assert_eq!(view(&state).note, words::ai_key_works());
    assert!(view(&state).good);
}

#[test]
fn the_line_about_keeping_follows_the_paid_box() {
    let mut state = open_with(on(&[Service::Gemini]));
    let (free, paid) = (
        words::ai_keeps(Service::Gemini, false),
        words::ai_keeps(Service::Gemini, true),
    );
    // Until it is known the worse one is said.
    assert_eq!(view(&state).keeps, free);
    let number = match tasks(state.ai_look()).as_slice() {
        [
            AiTask::Look {
                number, key: true, ..
            },
        ] => *number,
        other => panic!("the key is looked at: {other:?}"),
    };
    state.ai_paid_known(number - 1, true);
    assert_eq!(view(&state).keeps, free, "an older look says nothing");
    state.ai_paid_known(number, true);
    assert_eq!(view(&state).keeps, paid);
    assert!(view(&state).paid);

    assert_eq!(tasks(state.ai_paid_flipped()), [AiTask::Bill(false)]);
    assert_eq!(view(&state).keeps, free);
    assert!(view(&state).changing);
    // Nothing else is done with the key meanwhile, and what was read before does not count.
    assert!(state.ai_paid_flipped().is_empty() && state.ai_forget().is_empty());
    assert!(state.ai_check(false).is_empty() && state.ai_key_given().is_none());
    state.ai_paid_known(number, true);
    assert_eq!(view(&state).keeps, free);
    // It could not be noted: that is said, and what counts is looked at again.
    let looks = tasks(state.ai_billed(false));
    assert!(matches!(looks[..], [AiTask::Look { key: true, .. }]));
    assert_eq!(view(&state).note, words::ai_paid_not_noted());
    assert!(!view(&state).changing);

    // A new key is a free one again.
    tasks(state.ai_paid_flipped());
    state.ai_billed(true);
    assert_eq!(view(&state).keeps, paid);
    state.ai_enters();
    state.ai_key_given().expect("it is kept");
    state.ai_key_kept(Service::Gemini, STORED, None);
    assert_eq!(view(&state).keeps, free);
}

/// Everything else is off while AI is, but a key that stays can be deleted.
#[test]
fn switched_off_with_a_key_says_it_is_kept() {
    let mut state = open_with(on(&[Service::Claude]));
    assert_eq!(view(&state).switch_note, "");
    let off = tasks(state.ai_switched());
    assert_eq!(off, [AiTask::Close, AiTask::Share]);
    let shown = view(&state);
    assert!(!shown.on && shown.keyed);
    assert_eq!(shown.switch_note, words::ai_key_kept_off());
    assert!(state.ai_check(false).is_empty() && state.ai_folder_added().is_empty());
    assert_eq!(state.ai_service_chosen(Service::Gemini), []);
    assert_eq!(state.ai_grade_chosen(Grade::Cheap), []);
    assert_eq!(state.ai_browse(Page::Keys), []);

    let forget = tasks(state.ai_forget());
    assert_eq!(forget, [AiTask::Forget(Service::Claude)]);
    // The store did not let it go: the button stays.
    state.ai_forgotten(Service::Claude, false);
    assert_eq!(view(&state).note, words::ai_key_not_forgotten());
    assert!(view(&state).keyed);
    tasks(state.ai_forget());
    state.ai_forgotten(Service::Claude, true);
    let shown = view(&state);
    assert!(!shown.keyed && shown.note.is_empty() && shown.switch_note.is_empty());

    // The keys of this run go as it is switched off, and there is nothing to say of them.
    let mut this_run = on(&[]);
    this_run.this_run = vec![Service::Claude];
    let mut state = open_with(this_run);
    state.ai_switched();
    assert!(!view(&state).keyed && view(&state).switch_note.is_empty());
    assert_eq!(tasks(state.ai_switched()), [AiTask::Open, AiTask::Share]);
}

/// What was given becomes what the window says of it, and never what was typed.
#[test]
fn what_became_of_a_key_is_said() {
    let mut state = open_with(on(&[]));
    state.ai_key_refused(BadKeyText::Empty);
    assert_eq!(view(&state).note, "");
    for (why, says) in [
        (BadKeyText::Odd, words::ai_key_odd()),
        (BadKeyText::TooLong, words::ai_key_odd()),
        (BadKeyText::Admin, words::ai_key_admin()),
    ] {
        state.ai_key_refused(why);
        assert_eq!(view(&state).note, says);
    }
    assert_eq!(state.ai_key_given(), Some((Service::Claude, true)));
    assert_eq!(state.ai_key_given(), None, "one at a time");
    // It was given for the one that was chosen then.
    state.ai_service_chosen(Service::Gemini);
    state.ai_key_kept(Service::Claude, STORED, Some(Service::ChatGpt));
    assert!(!view(&state).keyed && view(&state).note.is_empty());
    state.ai_service_chosen(Service::Claude);
    assert!(view(&state).keyed);
    assert_eq!(view(&state).key_state, words::ai_key_saved());
    assert_eq!(view(&state).note, words::ai_key_other(Service::ChatGpt));

    // Not stored, and the one from before is there still.
    state.ai_enters();
    assert!(!view(&state).keyed);
    state.ai_stays_flipped();
    assert_eq!(view(&state).place, words::ai_key_this_run());
    assert_eq!(state.ai_key_given(), Some((Service::Claude, false)));
    let given = Given {
        kept: Kept::NotStored,
        old_stays: true,
    };
    state.ai_key_kept(Service::Claude, given, None);
    let both = [words::ai_key_not_stored(), words::ai_key_not_forgotten()].join("\n");
    assert_eq!(view(&state).note, both);
    assert_eq!(view(&state).key_state, words::ai_key_this_run());

    // AI was switched off in the meantime: the key is nowhere.
    tasks(state.ai_enters());
    state.ai_key_given().expect("it is kept");
    state.ai_switched();
    let given = Given {
        kept: Kept::Nowhere,
        old_stays: false,
    };
    state.ai_key_kept(Service::Claude, given, None);
    assert!(!view(&state).keyed && !view(&state).changing);
}

/// The window closes while the system asks about a key, and opens again: nothing else is done with one until
/// that is answered.
#[test]
fn what_is_being_done_to_a_key_outlives_the_window() {
    let mut state = open_with(on(&[]));
    state.ai_key_given().expect("it is kept");
    assert_eq!(state.dialog_cancelled(), []);
    state.open_ai_settings();
    assert!(view(&state).changing);
    assert_eq!(state.ai_key_given(), None);
    state.dialog_cancelled();
    let told = tasks(state.ai_key_kept(Service::Claude, STORED, None));
    assert_eq!(told, [AiTask::KeyIsOther(Service::Claude)]);
    assert!(state.ai_ready());
    state.open_ai_settings();
    assert!(view(&state).keyed && !view(&state).changing);
}

/// The close button is pressed while a job runs: the question covers what shows.
fn ask_to_end(state: &mut AppState) {
    let spec = JobSpec::Delete(DeleteSpec {
        paths: vec![folder("a").join("x").expect("a name")],
        method: DeleteMethod::Trash,
        errors: ErrorPolicy::Continue,
        retried: false,
    });
    state.track(Started {
        id: JobId(1),
        spec: Some(Arc::new(spec)),
        work: JobWork::Trash,
        origin: None,
        via_history: false,
    });
    assert_eq!(state.request_close(), []);
}

/// The number of the look that is asked for in `effects`.
fn look(effects: Vec<Effect>) -> u64 {
    match tasks(effects).as_slice() {
        [AiTask::Look { number, .. }] => *number,
        other => panic!("one look, not {other:?}"),
    }
}

type Step = fn(&mut AppState);
type Is = fn(&AppState) -> bool;

/// What was asked for in the settings, what comes, and what they say then.
fn news() -> [(Step, Step, Is); 6] {
    [
        (
            |state| {
                assert_eq!(check(state), 2);
            },
            |state| {
                state.ai_checked(2, Service::Gemini, Ok(all_is_well()));
            },
            |state| !state.ai_checking() && view(state).note == words::ai_key_works(),
        ),
        (
            |state| {
                state.ai_enters();
                state.ai_key_given().expect("it is kept");
            },
            |state| {
                let given = Given {
                    kept: Kept::NotStored,
                    old_stays: false,
                };
                state.ai_key_kept(Service::Gemini, given, None);
            },
            |state| view(state).keyed && view(state).note == words::ai_key_not_stored(),
        ),
        (
            |state| {
                state.ai_forget();
            },
            |state| {
                state.ai_forgotten(Service::Gemini, false);
            },
            |state| view(state).note == words::ai_key_not_forgotten(),
        ),
        (
            |state| {
                state.ai_paid_flipped();
            },
            |state| {
                state.ai_billed(false);
            },
            |state| !view(state).paid && view(state).note == words::ai_paid_not_noted(),
        ),
        // Another window noted that the key is paid for, and a folder is not there any more.
        (
            |_| {},
            |state| {
                let number = look(state.ai_look());
                state.ai_paid_known(number, true);
                state.ai_missing_known(number, vec![folder("gone")]);
            },
            |state| {
                let folders = view(state).folders;
                let gone = slint::Model::row_data(&folders, 0).expect("a folder");
                view(state).paid && gone.missing == words::ai_never_missing()
            },
        ),
        // Another window switched it off.
        (
            |state| {
                check(state);
            },
            |state| {
                let told = tasks(state.set_ai_settings(AiSettings::default()));
                assert_eq!(told, [AiTask::StopCheck]);
            },
            |state| !state.ai_checking() && !view(state).on,
        ),
    ]
}

/// The settings can be covered by a question, or kept aside while the installer of a newer version starts,
/// and come back from there as they were. What a worker or another window brings meanwhile is for them all
/// the same: they would wait for it for good.
#[test]
fn what_comes_while_the_settings_are_covered_is_not_lost() {
    let covers: [(Step, Step); 2] = [
        (ask_to_end, |state| {
            state.dialog_cancelled();
        }),
        (
            |state| {
                state.install_elsewhere();
            },
            |state| {
                state.install_released();
            },
        ),
    ];
    let mut lost = Vec::new();
    for (by, (cover, uncover)) in covers.into_iter().enumerate() {
        for (at, (ask, comes, is_told)) in news().into_iter().enumerate() {
            let mut state = open_with(AiSettings {
                never: NeverList::Known(vec![folder("gone").to_uri()]),
                ..on(&[Service::Gemini])
            });
            ask(&mut state);
            cover(&mut state);
            assert!(state.ai_draft().is_none(), "{at}: they are covered");
            comes(&mut state);
            uncover(&mut state);
            assert!(state.ai_draft().is_some(), "{at}: they are back");
            assert!(!state.ai_changing(), "{at}");
            if !is_told(&state) {
                lost.push((by, at));
            }
        }
    }
    assert_eq!(lost, []);
}

/// The last window of a resident app hides, and what showed over it is gone for good: nobody waits for the
/// check any more.
#[test]
fn a_check_ends_as_the_last_window_hides() {
    for is_covered in [false, true] {
        let mut state = open_with(on(&[Service::Claude]));
        state.set_tray(true);
        state.set_resident(true);
        check(&mut state);
        if is_covered {
            let shown = state.modal.replace(Modal::Properties);
            state.later.extend(shown);
        }
        let hides = [Effect::Ai(AiTask::StopCheck), Effect::ToTray];
        assert_eq!(state.request_close(), hides, "{is_covered}");
    }
}

/// What was said of a key is of that key alone: another window took it, or switched AI off.
#[test]
fn what_was_said_of_a_key_goes_with_it() {
    let off = AiSettings {
        on: false,
        ..on(&[Service::Claude])
    };
    for settings in [on(&[]), off] {
        let mut state = open_with(on(&[Service::Claude]));
        let line = checked(&mut state, Ok(all_is_well()));
        assert_eq!(line.text, words::ai_key_works());
        state.set_ai_settings(settings);
        assert_eq!(view(&state).note, "");
        assert!(!view(&state).good);
    }
    // Another window changes what has nothing to do with the key.
    let mut state = open_with(on(&[Service::Claude]));
    checked(&mut state, Ok(all_is_well()));
    state.set_ai_settings(AiSettings {
        grade: Grade::Cheap,
        ..on(&[Service::Claude])
    });
    assert_eq!(view(&state).note, words::ai_key_works());
}

/// Another window kept another key of the same company, of which the settings say nothing: a check of the one
/// before is of no use, and the new one is a free one.
#[test]
fn another_key_of_the_same_company_is_told() {
    let settings = on(&[Service::Gemini, Service::Claude]);
    let mut state = open_with(settings.clone());
    let number = look(state.ai_look());
    state.ai_paid_known(number, true);
    check(&mut state);
    assert!(view(&state).paid);
    let told = tasks(state.ai_key_is_other(Service::Gemini, settings.clone()));
    assert!(matches!(
        told[..],
        [AiTask::StopCheck, AiTask::Look { key: true, .. }]
    ));
    assert!(!view(&state).paid && !state.ai_checking());
    assert_eq!(view(&state).keeps, words::ai_keeps(Service::Gemini, false));

    // That of a company that does not show: what was said of it is not there when it is chosen again.
    let line = checked(&mut state, Ok(all_is_well()));
    assert_eq!(line.text, words::ai_key_works());
    state.ai_key_is_other(Service::Claude, settings.clone());
    assert_eq!(view(&state).note, words::ai_key_works());
    state.ai_service_chosen(Service::Claude);
    state.ai_key_is_other(Service::Gemini, state.ai_settings().clone());
    state.ai_service_chosen(Service::Gemini);
    assert_eq!(view(&state).note, "");
}

#[test]
fn a_key_without_credit_offers_the_page() {
    let mut state = open_with(on(&[Service::Claude]));
    let found = Checked {
        has: Some(vec![Grade::Good, Grade::Cheap]),
        answers: Err(Trouble::NoCredit),
    };
    let line = checked(&mut state, Ok(found));
    assert_eq!(line.text, words::ai_key_no_credit());
    assert_eq!(line.buttons, [TroubleButton::Page(Page::Billing)]);
    assert!(!view(&state).good);
    let page = tasks(state.ai_note_pressed(0));
    assert_eq!(page, [AiTask::Browse(Service::Claude, Page::Billing)]);
    assert_eq!(state.ai_note_pressed(1), []);

    // The model of the chosen quality is not there, or the one that rules are made with.
    for (has, lacking) in [(Grade::Cheap, Grade::Good), (Grade::Good, Grade::Cheap)] {
        let found = Checked {
            has: Some(vec![has]),
            answers: Ok(()),
        };
        let line = checked(&mut state, Ok(found));
        assert_eq!(line.text, words::ai_key_lacks(lacking));
        assert!(!view(&state).good);
    }
    // The store has none after all: the window asks for one again.
    let line = checked(&mut state, Err(NoAnswer::NoKey));
    assert_eq!(
        (line.text.as_str(), line.buttons.len()),
        (words::ai_no_key(), 0)
    );
    assert!(!view(&state).keyed && !state.ai_ready());
}

/// The system is to ask about the key only once the person has agreed to it.
#[test]
fn the_system_asks_about_the_key_after_going_on() {
    let mut state = open_with(on(&[Service::Claude]));
    let line = checked(&mut state, Err(NoAnswer::MustAsk));
    assert_eq!(line.text, words::ai_key_asks());
    assert_eq!(line.buttons, [TroubleButton::GoOn]);
    let asks = tasks(state.ai_note_pressed(0));
    assert!(matches!(asks[..], [AiTask::Check { may_ask: true, .. }]));
}

#[test]
fn a_missing_folder_is_told() {
    let (here, gone) = (folder("here"), folder("gone"));
    let settings = AiSettings {
        never: NeverList::Known(vec![here.to_uri(), gone.to_uri()]),
        ..on(&[])
    };
    let mut state = ready(vec![], vec![]);
    state.set_ai_settings(settings);
    let number = match tasks(state.open_ai_settings()).as_slice() {
        [
            AiTask::Look {
                number,
                key: false,
                folders,
            },
        ] => {
            assert_eq!(*folders, [here.to_uri(), gone.to_uri()]);
            *number
        }
        other => panic!("the folders are looked for: {other:?}"),
    };
    let missing = |state: &AppState| -> Vec<String> {
        slint::Model::iter(&view(state).folders)
            .map(|folder| folder.missing.to_string())
            .collect()
    };
    assert_eq!(missing(&state), ["", ""]);
    state.ai_missing_known(number, vec![gone]);
    assert_eq!(missing(&state), ["", words::ai_never_missing()]);

    // The folder of the active pane is added once, and taken out again.
    let shown = state.tab(state.active()).location().clone();
    assert_eq!(state.ai_folder_to_add(), Some(shown.clone()));
    let added = tasks(state.ai_folder_added());
    assert!(matches!(added[..], [AiTask::Share, AiTask::Look { .. }]));
    assert_eq!(state.ai_folder_to_add(), None);
    assert_eq!(state.ai_folder_added(), []);
    let NeverList::Known(folders) = &state.ai_settings().never else {
        panic!("the list is known");
    };
    assert_eq!(folders.last(), Some(&shown.to_uri()));
    state.ai_folder_removed(0);
    state.ai_folder_removed(7);
    assert_eq!(missing(&state).len(), 2);
}

/// A list that cannot be read keeps AI off until the person has made it anew.
#[test]
fn a_broken_list_of_folders_is_made_anew_first() {
    let mut state = open_with(AiSettings {
        on: false,
        never: NeverList::Unread(toml::Value::Integer(1)),
        ..on(&[Service::Claude])
    });
    let shown = view(&state);
    assert!(!shown.can_switch);
    assert_eq!(shown.switch_note, words::ai_never_broken());
    assert!(state.ai_switched().is_empty() && !state.ai_settings().on);
    assert!(!shown.add.is_empty());
    state.ai_folder_added();
    assert!(view(&state).can_switch && state.ai_settings().never.is_known());
    state.ai_switched();
    assert!(state.ai_settings().on && state.ai_ready());
}

#[test]
fn every_trouble_has_its_line() {
    use TroubleButton::{GoOn, Page as Opens, Settings};
    let now = date(2027, 1, 2)
        .at(21, 10, 0, 0)
        .to_zoned(TimeZone::fixed(offset(9)))
        .expect("a time");
    let line = |trouble: NoAnswer| trouble_line(&trouble, Service::Gemini, &now);
    let plain = [
        Trouble::NoCurl,
        Trouble::Offline,
        Trouble::Blocked,
        Trouble::Slow,
        Trouble::NoPermission,
        Trouble::TooFast { after: None },
        Trouble::DayQuota,
        Trouble::Busy { again: false },
        Trouble::TooLong,
        Trouble::TooLarge,
        Trouble::Refused,
        Trouble::Personal,
        Trouble::CutOff,
        Trouble::Empty,
        Trouble::Unusable,
        Trouble::BadRequest,
        Trouble::Broken,
    ];
    let buttons = [
        (Trouble::BadKey, Settings),
        (Trouble::KeyScope, Settings),
        (Trouble::Retention, Settings),
        (Trouble::NoModel, Settings),
        (Trouble::NoCredit, Opens(Page::Billing)),
        (Trouble::NoBilling, Opens(Page::Billing)),
        (Trouble::SpendLimit, Opens(Page::Limits)),
    ];
    for trouble in plain {
        let line = line(trouble.into());
        assert!(
            !line.text.is_empty() && line.buttons.is_empty(),
            "{trouble:?}"
        );
    }
    for (trouble, button) in buttons {
        let line = line(trouble.into());
        assert!(!line.text.is_empty(), "{trouble:?}");
        assert_eq!(line.buttons, [button], "{trouble:?}");
    }
    assert_eq!(line(NoAnswer::NoKey).buttons, [Settings]);
    assert_eq!(line(NoAnswer::KeyKept).buttons, [Settings]);
    assert_eq!(line(NoAnswer::MustAsk).buttons, [GoOn, Settings]);
    assert_eq!(line(Trouble::Stopped.into()).text, "");
    // No two of them say the same.
    let mut texts: Vec<String> = plain
        .into_iter()
        // Three pairs are one thing for the person.
        .filter(|trouble| {
            !matches!(
                trouble,
                Trouble::TooLarge | Trouble::Empty | Trouble::BadRequest
            )
        })
        .chain(buttons.map(|(trouble, _)| trouble))
        .map(|trouble| line(trouble.into()).text)
        .collect();
    let count = texts.len();
    texts.sort();
    texts.dedup();
    assert_eq!(texts.len(), count);

    let wish = names::Wish {
        how: "x".to_owned(),
        files: vec![File {
            id: 1,
            stem: "a".to_owned(),
            extension: "txt".to_owned(),
            changed: None,
            text: String::new(),
            is_cut: false,
        }],
        language: Language::Korean,
    };
    let to = To {
        service: Service::Gemini,
        grade: Grade::Good,
        spare: false,
        is_free: true,
    };
    let out = prepare(&Errand::Names(wish), to, &mut NoVeil).expect("not too much");
    let changed = line(NoAnswer::Changed(Box::new(out)));
    assert_eq!(changed.text, words::ai_changed());
}

/// The day of the services ends at midnight in the west of America, in summer an hour earlier here.
#[test]
fn the_end_of_the_day_is_told_in_the_time_here() {
    let seoul = TimeZone::fixed(offset(9));
    for (month, hour) in [(1, 17), (7, 16)] {
        let now = date(2027, month, 2).at(21, 10, 0, 0);
        let now = now.to_zoned(seoul.clone()).expect("a time");
        let line = trouble_line(&Trouble::DayQuota.into(), Service::Gemini, &now);
        let again = crate::format::style().time(date(2027, month, 3).at(hour, 0, 0, 0));
        assert_eq!(
            line.text,
            words::ai_trouble(Trouble::DayQuota, Service::Gemini, &again)
        );
    }
}

#[test]
fn another_model_is_offered_once() {
    let to = |grade, spare| To {
        service: Service::Claude,
        grade,
        spare,
        is_free: false,
    };
    let offer = |grade, spare| another_model(to(grade, spare), |_| None).map(|line| line.buttons);
    let use_it = |grade, spare| Some(vec![TroubleButton::UseModel { grade, spare }]);
    assert_eq!(offer(Grade::Cheap, false), use_it(Grade::Good, false));
    assert_eq!(offer(Grade::Good, false), use_it(Grade::Good, true));
    assert_eq!(offer(Grade::Good, true), None);
}

/// 설정 열기 over a window: that one comes back as it was.
#[test]
fn settings_over_a_dialog_give_it_back() {
    // 찾기, with something typed into it.
    let mut state = ready(vec![file("a.txt")], vec![]);
    press(&mut state, "f", CTRL_SHIFT).expect("the search opens");
    state.search_edited(SearchField::Name, "보고서");
    let form = |state: &AppState| match state.modal() {
        Some(Modal::Search(search)) => search.form.clone(),
        other => panic!("the search shows, not {other:?}"),
    };
    let typed = form(&state);
    state.open_ai_settings();
    assert!(state.ai_draft().is_some());
    // Once: a second press does not put it over itself.
    assert_eq!(state.open_ai_settings(), []);
    state.dialog_cancelled();
    assert_eq!(form(&state), typed);
    // The fields are made anew, and take what was typed.
    match state.modal() {
        Some(Modal::Search(search)) => assert_eq!(search.initial, typed),
        other => panic!("the search shows, not {other:?}"),
    }
    state.dialog_cancelled();
    assert_eq!(state.modal(), None);

    // 이름 바꾸기, and what waits behind it stays behind it.
    let mut state = ready(vec![file("a.txt"), file("b.txt")], vec![]);
    press(&mut state, "a", CTRL).expect("everything is selected");
    press(&mut state, &special(Key::F2), NONE).expect("the window opens");
    let before = state.modal().cloned();
    assert!(matches!(before, Some(Modal::Batch(_))));
    state.later.push_back(Modal::Properties);
    state.open_ai_settings();
    state.dialog_cancelled();
    assert_eq!(state.modal(), before.as_ref());
    assert_eq!(state.later, [Modal::Properties]);
}

/// A window of its own opens them over the main window, unless something is asked there already.
#[test]
fn settings_from_a_window_say_what_is_in_the_way() {
    let mut state = ready(vec![file("a.txt")], vec![]);
    assert!(state.ask_ai_settings());
    assert!(state.ai_draft().is_some());
    assert!(!state.ask_ai_settings(), "they are open");
    state.dialog_cancelled();
    press(&mut state, "f", CTRL_SHIFT).expect("the search opens");
    let before = state.modal().cloned();
    assert!(!state.ask_ai_settings());
    assert_eq!(state.modal(), before.as_ref());
}
