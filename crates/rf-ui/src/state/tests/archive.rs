//! Archives in the panes, from the state's side: what opens as a folder, the way out of it, the
//! passwords and what cannot be done inside.

use rf_archive::NameEncoding;
use rf_jobs::{
    ItemFailure, JobEvent, JobId, JobReport, JobSpec, Outcome, PasswordAsk, Stage, TransferMode,
};
use rf_platform::dnd::{DragMods, DropEffect};
use rf_vfs::Password;

use super::deep::{notices, run};
use super::drag::the_submit;
use super::jobs::finish;
use super::*;
use crate::dialogs::{ConfirmPurpose, PasswordDialog, PasswordFor};
use crate::history::Way;
use crate::i18n::{Lang, Localizer};
use crate::jobs::{JobEffect, Started};
use crate::loader::LoadEvent;
use crate::pick::Validity;
use crate::resolver::{Asked, Question};
use crate::settings::ArchiveSettings;
use crate::state::archive::{encoding_menu, name_encoding_of};
use crate::state::drop_rule::DropChoice;
use crate::words::{Blocked, JobWork};

/// The file of the archive `name` in the left folder.
fn zip(name: &str) -> VPath {
    folder("a").join(name).expect("a name")
}

/// Its inside.
fn inside(name: &str) -> VPath {
    VPath::archive(&zip(name))
}

/// A window whose left pane at `a` shows a folder, the archive `사진.zip` and a text file.
fn window() -> AppState {
    ready(
        vec![dir("문서"), file("사진.zip"), file("메모.txt")],
        vec![dir("백업")],
    )
}

fn row_of(state: &AppState, side: usize, name: &str) -> usize {
    rows(state, side)
        .iter()
        .position(|row| *row == name)
        .unwrap_or_else(|| panic!("{name} is among {:?}", rows(state, side)))
}

fn open(state: &mut AppState, name: &str) -> LoadRequest {
    let row = row_of(state, LEFT, name);
    the_load(&state.open_row(LEFT, row))
}

fn listed(request: &LoadRequest, entries: Vec<Entry>) -> LoadEvent {
    LoadEvent::Listed {
        generation: request.generation,
        entries,
    }
}

fn failed(request: &LoadRequest, kind: ErrorKind) -> LoadEvent {
    LoadEvent::Failed {
        generation: request.generation,
        kind,
    }
}

fn locked(request: &LoadRequest) -> LoadEvent {
    LoadEvent::Locked {
        generation: request.generation,
        path: inside("사진.zip"),
    }
}

/// [`window`] with the inside of the archive in its left pane.
fn in_archive() -> AppState {
    let mut state = window();
    let request = open(&mut state, "사진.zip");
    let entries = vec![dir("여름"), file("a.jpg"), file("읽어.txt")];
    assert_eq!(state.loaded(listed(&request, entries)), []);
    state
}

fn dialog(state: &AppState) -> &PasswordDialog {
    match state.modal() {
        Some(Modal::Password(dialog)) => dialog,
        other => panic!("the window that asks for a password, got {other:?}"),
    }
}

/// [`window`] with the archive's list locked, and the window that asks for its password.
fn asking() -> AppState {
    let mut state = window();
    let request = open(&mut state, "사진.zip");
    assert_eq!(state.loaded(locked(&request)), []);
    state
}

#[test]
fn an_archive_opens_as_a_folder_and_other_files_in_their_app() {
    let mut state = window();
    let row = row_of(&state, LEFT, "메모.txt");
    assert_eq!(
        state.open_row(LEFT, row),
        [Effect::OpenFile(zip("메모.txt"))]
    );
    let request = open(&mut state, "사진.zip");
    assert_eq!(request.path, inside("사진.zip"));
    let location = state.panes()[LEFT].active_tab().location().clone();
    assert_eq!(location, inside("사진.zip"));
    // A folder in it opens as any folder does.
    state.loaded(listed(&request, vec![dir("여름")]));
    let sub = inside("사진.zip").join("여름").expect("a name");
    assert_eq!(open(&mut state, "여름").path, sub);
}

/// [`window`] with `name` alone chosen in its left pane, and its item menu asked for.
fn chosen(state: &mut AppState, name: &str) -> ArchiveWays {
    let row = row_of(state, LEFT, name);
    state.row_menu(LEFT, row);
    state.item_menu().archive
}

const IN_APP: ArchiveWays = ArchiveWays {
    as_archive: false,
    in_app: true,
};
const AS_ARCHIVE: ArchiveWays = ArchiveWays {
    as_archive: true,
    in_app: false,
};

#[test]
fn a_double_click_opens_the_inside_or_the_app_as_the_setting_says() {
    let mut state = window();
    // The item menu offers what a double click does not do.
    assert_eq!(chosen(&mut state, "사진.zip"), IN_APP);
    assert_eq!(state.open_in_app(), [Effect::OpenFile(zip("사진.zip"))]);
    assert_eq!(chosen(&mut state, "메모.txt"), ArchiveWays::default());
    assert_eq!(chosen(&mut state, "문서"), ArchiveWays::default());

    let elsewhere = ArchiveSettings {
        open_here: false,
        ..ArchiveSettings::default()
    };
    assert_eq!(state.change_archive_settings(elsewhere), []);
    let row = row_of(&state, LEFT, "사진.zip");
    assert_eq!(
        state.open_row(LEFT, row),
        [Effect::OpenFile(zip("사진.zip"))]
    );
    assert_eq!(chosen(&mut state, "사진.zip"), AS_ARCHIVE);
    assert_eq!(the_load(&state.open_as_archive()).path, inside("사진.zip"));
}

#[test]
fn a_document_that_is_an_archive_opens_as_one_when_asked() {
    let mut state = ready(vec![file("보고서.docx"), file("b.txt")], vec![]);
    let row = row_of(&state, LEFT, "보고서.docx");
    assert_eq!(
        state.open_row(LEFT, row),
        [Effect::OpenFile(zip("보고서.docx"))]
    );
    assert_eq!(chosen(&mut state, "보고서.docx"), AS_ARCHIVE);
    let request = the_load(&state.open_as_archive());
    assert_eq!(request.path, inside("보고서.docx"));
    // It is none after all: the tab goes back, and nothing else opens in place of it.
    let effects = state.loaded(failed(&request, ErrorKind::Unsupported));
    assert_eq!(the_load(&effects).path, folder("a"));
    let said = words::archive_not_read("보고서.docx", false);
    assert_eq!(notices(&effects), [said]);
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::OpenFile(_)))
    );
}

#[test]
fn another_encoding_lists_the_names_again() {
    let mut state = in_archive();
    let archive = zip("사진.zip");
    assert_eq!(state.archive_of(LEFT), Some(archive.clone()));
    assert_eq!(state.archive_of(RIGHT), None);
    let chosen = |encoding| {
        Effect::Archive(ArchiveWork::SetNameEncoding {
            file: zip("사진.zip"),
            encoding,
        })
    };
    // The names are read anew only after the encoding is set.
    let effects = state.set_name_encoding(NameEncoding::Japanese);
    assert_eq!(effects[0], chosen(NameEncoding::Japanese));
    let request = the_load(&effects);
    assert_eq!(request.path, inside("사진.zip"));
    state.loaded(listed(&request, vec![dir("abc"), dir("여름")]));

    // A folder whose name reads the same in every encoding stays open, another one may be called
    // something else now.
    let request = open(&mut state, "abc");
    state.loaded(listed(&request, vec![file("a.jpg")]));
    let effects = state.set_name_encoding(NameEncoding::Korean);
    let sub = inside("사진.zip").join("abc").expect("a name");
    assert_eq!(the_load(&effects).path, sub);
    run(&mut state, Command::Up);
    let request = open_after_up(&mut state, "여름");
    state.loaded(listed(&request, vec![file("a.jpg")]));
    let effects = state.set_name_encoding(NameEncoding::Auto);
    assert_eq!(effects[0], chosen(NameEncoding::Auto));
    assert_eq!(the_load(&effects).path, inside("사진.zip"));

    // In a folder of the disk there is nothing to set.
    state.activate(RIGHT);
    assert_eq!(state.set_name_encoding(NameEncoding::Korean), []);
}

/// Opens `name` once the tab, which went up, shows it.
fn open_after_up(state: &mut AppState, name: &str) -> LoadRequest {
    let generation = state.panes()[LEFT].active_tab().generation();
    state.loaded(LoadEvent::Listed {
        generation,
        entries: vec![dir("abc"), dir(name)],
    });
    open(state, name)
}

#[test]
fn what_shows_of_archives_changes_at_once_in_their_tabs_alone() {
    let mut state = in_archive();
    let settings = ArchiveSettings {
        hide_mac_files: false,
        ..state.archive_settings()
    };
    let effects = state.change_archive_settings(settings);
    assert_eq!(effects.len(), 2, "{effects:?}");
    assert_eq!(
        effects[0],
        Effect::Archive(ArchiveWork::SetOptions(settings.options()))
    );
    assert_eq!(the_load(&effects).path, inside("사진.zip"));
    assert_eq!(state.change_archive_settings(settings), []);
}

#[test]
fn every_encoding_has_a_command_of_its_own() {
    let ko = Localizer::new(Lang::Ko);
    let word = |key: &str| ko.text(key, &[]);
    let menu = encoding_menu(NameEncoding::Korean, &word, &str::to_owned);
    assert_eq!(menu.title, "이름 인코딩");
    let items = menu.children().expect("the encodings");
    let encodings: Vec<_> = items
        .iter()
        .filter_map(|item| name_encoding_of(item.id.as_str()))
        .collect();
    assert_eq!(encodings.len(), 7);
    let chosen: Vec<&str> = items
        .iter()
        .filter(|item| item.checked == Some(true))
        .map(|item| item.title.as_str())
        .collect();
    assert_eq!(chosen, ["한국어 (CP949)"]);
}

#[test]
fn an_archive_reads_as_one_path_with_its_folders() {
    let mut state = in_archive();
    let request = open(&mut state, "여름");
    let text = crate::format::location_text(&request.path);
    let expected = std::env::temp_dir().join("a").join("사진.zip").join("여름");
    assert_eq!(text, expected.to_string_lossy());
    let names: Vec<String> = ancestors(&request.path)
        .iter()
        .map(crate::format::folder_label)
        .collect();
    assert_eq!(names[names.len() - 3..], ["a", "사진.zip", "여름"]);
}

#[test]
fn up_from_an_archive_goes_to_its_folder_and_selects_it() {
    let mut state = in_archive();
    let request = the_load(&run(&mut state, Command::Up));
    assert_eq!(request.path, folder("a"));
    let rows = vec![dir("문서"), file("메모.txt"), file("사진.zip")];
    state.loaded(listed(&request, rows));
    let row = row_of(&state, LEFT, "사진.zip");
    assert_eq!(selected(&state, LEFT), [row]);
    assert_eq!(cursor(&state, LEFT), Some(row));
}

#[test]
fn a_file_that_is_no_archive_opens_in_its_app_and_the_tab_goes_back() {
    let mut state = window();
    let request = open(&mut state, "사진.zip");
    let effects = state.loaded(failed(&request, ErrorKind::Unsupported));
    assert_eq!(the_load(&effects).path, folder("a"));
    assert!(effects.contains(&Effect::OpenFile(zip("사진.zip"))));
    assert_eq!(
        notices(&effects),
        [words::archive_not_read("사진.zip", true)]
    );
    assert_eq!(
        state.panes()[LEFT].active_tab().location(),
        &folder("a"),
        "the tab shows its folder again"
    );
    let again = vec![file("사진.zip")];
    state.loaded(listed(&the_load(&effects), again));
    // A damaged archive is one: its message stays, and no app opens.
    let request = open(&mut state, "사진.zip");
    let effects = state.loaded(failed(&request, ErrorKind::Damaged));
    assert_eq!(effects, []);
    let tab = state.panes()[LEFT].active_tab();
    assert_eq!(tab.status(), LoadStatus::Failed(ErrorKind::Damaged));
}

#[test]
fn beside_a_pinned_tab_a_file_that_is_no_archive_leaves_no_tab() {
    let mut state = window();
    state.toggle_pin(LEFT, 0);
    let request = open(&mut state, "사진.zip");
    assert_eq!(state.panes()[LEFT].tabs().len(), 2);
    let effects = state.loaded(failed(&request, ErrorKind::Unsupported));
    assert!(effects.contains(&Effect::OpenFile(zip("사진.zip"))));
    let pane = &state.panes()[LEFT];
    assert_eq!((pane.tabs().len(), pane.active()), (1, 0));
    assert_eq!(pane.active_tab().location(), &folder("a"));
}

#[test]
fn a_locked_archive_asks_and_asks_again() {
    let mut state = asking();
    let first = dialog(&state).clone();
    assert_eq!(first.archive, zip("사진.zip"));
    assert_eq!(first.asks, PasswordFor::List(inside("사진.zip")));
    assert!(first.keep && !first.wrong && !first.trying);
    // Nothing without a password.
    assert_eq!(state.password_given("", true), []);

    let unlock = |text: &str| {
        [Effect::Archive(ArchiveWork::Unlock {
            path: inside("사진.zip"),
            password: Password::new(text),
        })]
    };
    assert_eq!(state.password_given("x", false), unlock("x"));
    assert!(dialog(&state).trying);
    assert_eq!(state.password_given("y", false), [], "one at a time");
    let wrong = Err(ErrorKind::PasswordWrong);
    assert_eq!(state.unlocked(&inside("사진.zip"), wrong), []);
    let again = dialog(&state).clone();
    assert!(again.wrong && !again.trying && !again.keep);
    assert_ne!(again.serial, first.serial, "the field is empty again");

    assert_eq!(state.password_given("y", false), unlock("y"));
    let effects = state.unlocked(&inside("사진.zip"), Ok(()));
    let request = the_load(&effects);
    assert_eq!(request.path, inside("사진.zip"));
    assert_eq!(state.modal(), None);
    state.loaded(listed(&request, vec![file("a.jpg")]));

    // 기억 was off: it is forgotten once no tab shows the archive.
    assert_eq!(state.forget_passwords(&[]), []);
    run(&mut state, Command::Up);
    let forget = [Effect::Archive(ArchiveWork::ForgetPassword(zip(
        "사진.zip",
    )))];
    assert_eq!(state.forget_passwords(&[]), forget);
    assert_eq!(state.forget_passwords(&[]), []);
}

#[test]
fn a_password_that_is_kept_is_not_forgotten() {
    let mut state = asking();
    state.password_given("y", true);
    state.unlocked(&inside("사진.zip"), Ok(()));
    run(&mut state, Command::Up);
    assert_eq!(state.forget_passwords(&[]), []);
}

#[test]
fn cancelling_the_password_goes_back() {
    let mut state = asking();
    let effects = state.dialog_cancelled();
    assert_eq!(the_load(&effects).path, folder("a"));
    assert_eq!(state.modal(), None);
    let tab = state.panes()[LEFT].active_tab();
    assert_eq!(tab.location(), &folder("a"));
    let forward = tab.history().list(Way::Forward).next();
    assert_eq!(
        forward.map(|place| &place.folder),
        Some(&inside("사진.zip"))
    );
    state.loaded(listed(
        &the_load(&effects),
        vec![file("메모.txt"), file("사진.zip")],
    ));
    assert_eq!(selected(&state, LEFT), [row_of(&state, LEFT, "사진.zip")]);

    // One that was right after all is not kept by a window that is gone.
    let mut state = asking();
    state.password_given("y", true);
    state.dialog_cancelled();
    assert_eq!(
        state.unlocked(&inside("사진.zip"), Ok(())),
        [Effect::Archive(ArchiveWork::ForgetPassword(zip(
            "사진.zip"
        )))]
    );
}

#[test]
fn a_locked_list_out_of_sight_asks_when_it_is_tried_again() {
    let mut state = window();
    let request = open(&mut state, "사진.zip");
    // The user is in another tab by then.
    run(&mut state, Command::NewTab);
    state.loaded(locked(&request));
    assert_eq!(state.modal(), None);
    state.panes[LEFT].select_tab(0);
    let tab = state.panes()[LEFT].active_tab();
    assert_eq!(tab.status(), LoadStatus::Failed(ErrorKind::PasswordNeeded));
    let request = the_load(&run(&mut state, Command::Refresh));
    state.loaded(locked(&request));
    assert_eq!(dialog(&state).archive, zip("사진.zip"));
}

#[test]
fn a_job_gets_its_password_or_goes_on_without() {
    let mut state = window();
    let question = Question {
        id: 5,
        job: JobId(3),
        asked: Asked::Password(PasswordAsk {
            archive: zip("사진.zip"),
            wrong: true,
        }),
    };
    state.question(question.clone());
    let shown = dialog(&state);
    assert!(shown.wrong);
    assert_eq!(shown.asks, PasswordFor::Job(5));
    let answer = |answer| [Effect::Job(JobEffect::AnswerPassword(5, answer))];
    let given = answer(Some(Password::new("y")));
    assert_eq!(state.password_given("y", false), given);
    assert_eq!(state.modal(), None);
    // 기억 was off, and no tab shows the archive.
    let forget = Effect::Archive(ArchiveWork::ForgetPassword(zip("사진.zip")));
    assert_eq!(state.forget_passwords(&[]), [forget]);
    state.question(question.clone());
    assert_eq!(state.password_given("y", true), given);
    assert_eq!(state.forget_passwords(&[]), []);
    state.question(question);
    assert_eq!(state.dialog_cancelled(), answer(None));
}

#[test]
fn an_archive_tab_that_is_gone_goes_to_its_folder() {
    let mut state = in_archive();
    let sub = open(&mut state, "여름");
    state.loaded(listed(&sub, vec![file("b.jpg")]));
    let request = the_load(&run(&mut state, Command::Refresh));
    let effects = state.loaded(failed(&request, ErrorKind::NotFound));
    let [Effect::FindExisting { generation, path }] = effects.as_slice() else {
        panic!("a look for the folder that is left, got {effects:?}");
    };
    assert_eq!(path, &sub.path);
    // The archive is gone, its folder is there.
    let found = Some(folder("a"));
    let effects = state.found_existing(*generation, path, found, Instant::now());
    assert_eq!(the_load(&effects).path, folder("a"));
    assert_eq!(notices(&effects), [words::folder_vanished("여름", true)]);

    // One that was never listed says that it is not there.
    let mut state = window();
    let request = open(&mut state, "사진.zip");
    assert_eq!(state.loaded(failed(&request, ErrorKind::NotFound)), []);
}

#[test]
fn a_typed_path_into_an_archive_stays_one_tab() {
    let mut state = window();
    let typed = zip("사진.zip").join("여름").expect("a name");
    let request = the_load(&state.enter_path(LEFT, &typed.to_string()));
    assert_eq!(request.path, typed);
    let there = inside("사진.zip").join("여름").expect("a name");
    state.loaded(LoadEvent::Inside {
        generation: request.generation,
        path: there.clone(),
    });
    state.loaded(listed(&request, vec![file("b.jpg")]));
    let tab = state.panes()[LEFT].active_tab();
    assert_eq!(tab.location(), &there);
    assert_eq!(rows(&state, LEFT), ["b.jpg"]);
}

#[test]
fn what_is_copied_in_an_archive_is_pasted_as_a_copy() {
    let mut state = in_archive();
    let jpg = inside("사진.zip").join("a.jpg").expect("a name");
    state.click_row(LEFT, row_of(&state, LEFT, "a.jpg"), false, false);
    let effects = run(&mut state, Command::Copy);
    let [Effect::Clipboard(ClipboardWork::PutFiles { token, paths, cut })] = effects.as_slice()
    else {
        panic!("a put, got {effects:?}");
    };
    assert_eq!((paths.as_slice(), *cut), (&[jpg.clone()][..], false));
    assert_eq!(state.clipboard_put(*token, Ok(7)), []);

    // In a folder it is copied out, also when a move was asked for.
    for command in [Command::Paste, Command::PasteMove] {
        state.activate(RIGHT);
        let effects = run(&mut state, command);
        let [Effect::Clipboard(ClipboardWork::ReadFiles { token })] = effects.as_slice() else {
            panic!("a read, got {effects:?}");
        };
        let effects = state.inside_read(*token, vec![jpg.clone()], 7);
        let (spec, origin) = the_submit(&effects);
        let JobSpec::Transfer(transfer) = spec else {
            panic!("a copy, got {spec:?}");
        };
        assert_eq!((transfer.mode, origin), (TransferMode::Copy, Some(RIGHT)));
        assert_eq!(transfer.items[0].source, jpg);
        assert_eq!(transfer.items[0].target.parent(), Some(folder("b")));
        // One answer for one paste.
        assert_eq!(state.inside_read(*token, vec![jpg.clone()], 7), []);
    }

    // Its path goes as text.
    state.activate(LEFT);
    let effects = run(&mut state, Command::CopyPath);
    let [Effect::Clipboard(ClipboardWork::PutPaths { paths, .. })] = effects.as_slice() else {
        panic!("a text, got {effects:?}");
    };
    assert_eq!(paths.as_slice(), [jpg]);
}

#[test]
fn an_item_of_an_archive_has_no_properties_window_of_the_system() {
    let mut state = in_archive();
    state.click_row(LEFT, row_of(&state, LEFT, "a.jpg"), false, false);
    run(&mut state, Command::Properties);
    let window = state.properties().expect("the properties window");
    assert!(window.single().is_some() && window.for_system().is_none());
    assert_eq!(state.system_properties_of_window(), []);
    assert!(state.modal().is_some());
}

#[test]
fn items_of_an_archive_dragged_out_say_once_that_they_stay() {
    let mut state = in_archive();
    let row = row_of(&state, LEFT, "a.jpg");
    state.press_row(LEFT, row, false, false);
    assert_eq!(state.drag_leaves_window(), None);
    let effects = state.drag_stays();
    assert_eq!(notices(&effects), [words::archive_items_stay()]);
    assert_eq!(state.drag_stays(), []);
    // The next drag says it again.
    state.press_row(LEFT, row, false, false);
    assert_eq!(state.drag_stays().len(), 1);

    // One of a folder's items goes out, and says nothing.
    let mut state = window();
    state.press_row(LEFT, 0, false, false);
    assert_eq!(state.drag_stays(), []);
}

#[test]
fn what_an_archive_cannot_do_says_so() {
    let mut state = in_archive();
    state.click_row(LEFT, row_of(&state, LEFT, "a.jpg"), false, false);
    for (command, what) in [
        (Command::NewFolder, Blocked::NewFolder),
        (Command::Rename, Blocked::Rename),
        (Command::Trash, Blocked::Delete),
        (Command::DeletePermanently, Blocked::Delete),
        (Command::Paste, Blocked::Paste),
        (Command::Cut, Blocked::Cut),
        (Command::OpenWith, Blocked::OpenWith),
        (Command::OpenTerminal, Blocked::Terminal),
    ] {
        let effects = run(&mut state, command);
        assert_eq!(notices(&effects), [words::archive_blocked(what)]);
        assert_eq!(effects.len(), 1, "{what:?} does nothing else");
    }
    // Nothing of it is a favorite or a recent folder.
    state.note_visits();
    assert!(
        state
            .recent_folders()
            .iter()
            .all(|at| at.holder().is_none())
    );
}

/// `a.jpg` of the archive, the folder it is copied into, and the job that does it, which
/// [`super::jobs::finish`] ends.
fn copied_to_open(state: &mut AppState) -> (VPath, VPath, JobSpec) {
    let jpg = inside("사진.zip").join("a.jpg").expect("a name");
    let effects = state.open_row(LEFT, row_of(state, LEFT, "a.jpg"));
    let asked = ArchiveWork::FolderForCopy(jpg.clone());
    assert_eq!(effects, [Effect::Archive(asked)]);
    let place = folder("copies");
    let (spec, origin) = the_submit(&state.copy_to_open(&jpg, Ok(place.clone())));
    assert_eq!(origin, None);
    (jpg, place.join("a.jpg").expect("a name"), spec)
}

#[test]
fn a_file_inside_opens_from_a_read_only_copy() {
    let mut state = in_archive();
    let (jpg, copy, spec) = copied_to_open(&mut state);
    let JobSpec::Transfer(transfer) = &spec else {
        panic!("a copy: {spec:?}");
    };
    assert!(transfer.to_open && transfer.mode == TransferMode::Copy);
    assert_eq!(transfer.items[0].source, jpg);
    assert_eq!(transfer.items[0].target, copy);

    // It opens, and nothing is told of the copy.
    let effects = finish(&mut state, 5, &spec, JobWork::Open, |report| {
        report.outcome = Outcome::Completed;
        report.outputs = vec![copy.clone()];
    });
    assert_eq!(effects, [Effect::Archive(ArchiveWork::OpenCopy(copy))]);
    assert_eq!(state.recent_rows(), []);
    assert_eq!(state.job_rows(), []);

    // Another window that hears of it does nothing.
    let mut other = window();
    other.track_other(Started {
        id: JobId(6),
        spec: Some(Arc::new(spec.clone())),
        work: JobWork::Open,
        origin: None,
        via_history: false,
    });
    let mut report = JobReport::new(JobId(6), &spec);
    report.outcome = Outcome::Completed;
    let report = Arc::new(report);
    let id = JobId(6);
    assert_eq!(other.job_event(JobEvent::Finished { id, report }), []);
}

#[test]
fn a_file_inside_that_does_not_open_says_why() {
    let mut state = in_archive();
    let (jpg, _, spec) = copied_to_open(&mut state);
    let ends = |state: &mut AppState, kind: ErrorKind| {
        finish(state, 5, &spec, JobWork::Open, |report| {
            report.outcome = Outcome::CompletedWithErrors;
            report.failures.push(ItemFailure {
                source: Some(jpg.clone()),
                target: None,
                stage: Stage::Read,
                kind,
                message: String::new(),
                reason: None,
            });
        })
    };
    let effects = ends(&mut state, ErrorKind::Damaged);
    let why = words::cannot_open(ErrorKind::Damaged);
    assert_eq!(effects, [Effect::Notice(why)]);
    // The user gave no password, or stopped it.
    assert_eq!(ends(&mut state, ErrorKind::PasswordNeeded), []);
    let effects = finish(&mut state, 5, &spec, JobWork::Open, |report| {
        report.outcome = Outcome::Cancelled;
    });
    assert_eq!(effects, []);
    // No folder could be made for it.
    let full = words::cannot_open(ErrorKind::StorageFull);
    let effects = state.copy_to_open(&jpg, Err(ErrorKind::StorageFull));
    assert_eq!(effects, [Effect::Notice(full)]);
}

#[test]
fn a_program_inside_asks_first() {
    let open_setup = || {
        let mut state = window();
        let request = open(&mut state, "사진.zip");
        state.loaded(listed(&request, vec![file("Setup.EXE")]));
        assert_eq!(state.open_row(LEFT, 0), []);
        state
    };
    let setup = inside("사진.zip").join("Setup.EXE").expect("a name");
    let mut state = open_setup();
    let Some(Modal::Confirm(confirm)) = state.modal() else {
        panic!("a question, got {:?}", state.modal());
    };
    assert_eq!(confirm.purpose, ConfirmPurpose::OpenProgram(setup.clone()));
    assert!(confirm.danger && confirm.message.contains("Setup.EXE"));
    let asked = ArchiveWork::FolderForCopy(setup);
    assert_eq!(state.confirm_accepted(), [Effect::Archive(asked)]);
    assert_eq!(state.modal(), None);

    let mut state = open_setup();
    assert_eq!(state.dialog_cancelled(), []);
    assert_eq!(state.modal(), None);

    // One on the disk opens as ever.
    let mut state = ready(vec![file("Setup.EXE")], vec![]);
    let there = folder("a").join("Setup.EXE").expect("a name");
    assert_eq!(state.open_row(LEFT, 0), [Effect::OpenFile(there)]);
}

#[test]
fn what_is_in_an_archive_comes_out_as_a_copy() {
    // By a drag, whatever the keys.
    let mut state = in_archive();
    let row = row_of(&state, LEFT, "a.jpg");
    state.press_row(LEFT, row, false, false);
    let id = state.drag_id();
    let there = DropSpot::Pane {
        side: RIGHT,
        row: None,
    };
    state.modifiers_changed(DragMods {
        shift: true,
        logo: true,
        ..DragMods::default()
    });
    let Hover::Takes(offer) = state.drop_hover(id, there) else {
        panic!("the other pane takes it");
    };
    assert_eq!(offer.choice, DropChoice::Do(DropEffect::Copy));
    let effects = state.drop_items(id, there);
    let (JobSpec::Transfer(spec), _) = the_submit(&effects) else {
        panic!("a transfer, got {effects:?}");
    };
    assert_eq!(spec.mode, TransferMode::Copy);
    assert_eq!(
        spec.items[0].source,
        inside("사진.zip").join("a.jpg").expect("a name")
    );

    // By the picker of 이동….
    run(&mut state, Command::MoveTo);
    let picker = state.shown_picker().expect("the picker");
    assert_eq!(picker.request.mode, TransferMode::Copy);
    assert!(!picker.offers_move());
    state.pick_mode(TransferMode::Move);
    let picker = state.shown_picker().expect("the picker");
    assert_eq!(picker.request.mode, TransferMode::Copy);
}

#[test]
fn nothing_drops_into_an_archive() {
    let mut state = in_archive();
    state.press_row(RIGHT, 0, false, false);
    let id = state.drag_id();
    let there = DropSpot::Pane {
        side: LEFT,
        row: None,
    };
    let refused = Hover::Refused(Validity::InArchive);
    assert_eq!(state.drop_hover(id, there), refused);
    let effects = state.drop_items(id, there);
    assert_eq!(
        notices(&effects),
        [words::drop_refused(Validity::InArchive)]
    );
    // Nor is it among the targets of the picker.
    run(&mut state, Command::CopyTo);
    let picker = state.shown_picker().expect("the picker");
    let target = picker
        .targets()
        .find(|item| item.path == inside("사진.zip"));
    assert!(target.is_some_and(|item| !item.validity.can_choose()));
}

#[test]
fn the_tree_shows_the_folder_an_archive_is_in() {
    let mut state = window();
    state.set_places(&[nav::drive(
        "임시",
        &VPath::local(std::env::temp_dir()).expect("local"),
    )]);
    state.follow_active();
    let request = open(&mut state, "사진.zip");
    state.loaded(listed(&request, Vec::new()));
    state.follow_active();
    assert_eq!(state.trees()[LEFT].target(), Some(&folder("a")));
}

/// The system's own menu knows nothing of what is in an archive, asked for with Shift or set to come
/// first: the app's shows.
#[test]
fn the_apps_menu_shows_in_an_archive() {
    for (shift, first) in [(true, false), (false, true)] {
        let mut state = in_archive();
        state.offer_system_menu(true);
        state.set_system_menu_first(first);
        state.modifiers_changed(rf_platform::dnd::DragMods {
            shift,
            ..Default::default()
        });
        for row in [Some(1), None] {
            assert_eq!(state.right_click(LEFT, row), None, "{shift} {row:?}");
        }
        state.click_row(LEFT, 1, false, false);
        for command in [Command::ContextMenu, Command::SystemMenu] {
            let effects = run(&mut state, command.clone());
            let shows = |effect: &Effect| matches!(effect, Effect::ShowMenu(_));
            assert!(effects.iter().any(shows), "{command:?}: {effects:?}");
        }
    }
}

/// Another window's password with 기억 off goes on to the window that shows the archive too.
#[test]
fn a_password_waits_for_the_other_window() {
    let mut state = window();
    let archive = zip("사진.zip");
    assert!(!state.takes_lent(&archive), "nothing here shows it");
    assert_eq!(state.forget_passwords(&[]), []);
    let mut state = in_archive();
    let (archive, other) = (state.archive_of(LEFT).expect("in it"), zip("다른.zip"));
    assert!(state.takes_lent(&archive));
    assert_eq!(state.forget_passwords(&[]), []);
    // What a window that closed left goes at once when nothing here shows it.
    state.inherit_lent(vec![other.clone()]);
    let forget = |archive| [Effect::Archive(ArchiveWork::ForgetPassword(archive))];
    assert_eq!(state.forget_passwords(&[]), forget(other));
    run(&mut state, Command::Up);
    assert_eq!(state.forget_passwords(&[]), forget(archive));
}
