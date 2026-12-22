//! Unpacking archives, from the state's side: what the commands are about, the look before the job,
//! the password of a locked list and what is selected at the end.

use rf_jobs::{JobSpec, Outcome, TransferItem, TransferMode, TransferOptions, TransferSpec};
use rf_vfs::Password;

use super::deep::{choose, notices, run};
use super::drag::the_submit;
use super::jobs::finish;
use super::pick::folder_facts;
use super::*;
use crate::dialogs::PasswordFor;
use crate::loader::LoadEvent;
use crate::pick::PickPurpose;
use crate::unpack::{Planned, Unpack, UnpackWay};
use crate::words::JobWork;

/// The file `name` in the left folder.
fn at(name: &str) -> VPath {
    folder("a").join(name).expect("a name")
}

fn inside(name: &str) -> VPath {
    VPath::archive(&at(name))
}

/// A window whose left pane shows a folder, two archives and a text file.
fn window() -> AppState {
    ready(
        vec![
            dir("문서"),
            file("사진.zip"),
            file("자료.tar.gz"),
            file("메모.txt"),
        ],
        vec![dir("백업")],
    )
}

/// [`window`] with the inside of `사진.zip` in its left pane.
pub(super) fn in_archive() -> AppState {
    let mut state = window();
    let row = rows(&state, LEFT)
        .iter()
        .position(|name| *name == "사진.zip");
    let request = the_load(&state.open_row(LEFT, row.expect("the archive")));
    let entries = vec![dir("여름"), file("a.jpg"), file("b.jpg")];
    state.loaded(LoadEvent::Listed {
        generation: request.generation,
        entries,
    });
    state
}

/// The look into archives that `effects` ask a worker for, with the token of its notice.
fn the_look(effects: &[Effect]) -> (Unpack, u64) {
    match effects {
        [
            Effect::Busy { .. },
            Effect::Archive(ArchiveWork::Plan { asked, note }),
        ] => (asked.clone(), *note),
        other => panic!("a look into archives, got {other:?}"),
    }
}

fn copy(source: VPath, target: VPath) -> TransferItem {
    TransferItem { source, target }
}

#[test]
fn the_commands_show_only_for_archives() {
    let mut state = window();
    // Nothing is chosen yet, then what is no archive, alone and among some.
    for names in [&[][..], &["문서"], &["메모.txt"], &["사진.zip", "메모.txt"]] {
        choose(&mut state, names);
        assert_eq!(state.unpack_title(LEFT), None, "{names:?}");
        let effects = run(&mut state, Command::Unpack);
        assert_eq!(notices(&effects), [words::no_archive_chosen()], "{names:?}");
        assert_eq!(state.unpack_to(), effects, "{names:?}");
    }
    choose(&mut state, &["자료.tar.gz"]);
    let title = state.unpack_title(LEFT);
    assert_eq!(title.as_deref(), Some("‘자료’ 폴더에 풀기"));
    choose(&mut state, &["사진.zip", "자료.tar.gz"]);
    let title = state.unpack_title(LEFT);
    assert_eq!(title.as_deref(), Some("압축 파일마다 새 폴더에 풀기"));
    // The other pane has none.
    assert_eq!(state.unpack_title(RIGHT), None);
}

#[test]
fn many_archives_are_looked_into_and_then_unpack_in_one_job() {
    let mut state = window();
    choose(&mut state, &["사진.zip", "자료.tar.gz"]);
    let (asked, note) = the_look(&run(&mut state, Command::Unpack));
    let expected = Unpack {
        archives: vec![
            (inside("사진.zip"), folder("a")),
            (inside("자료.tar.gz"), folder("a")),
        ],
        way: UnpackWay::Auto,
        origin: LEFT,
    };
    assert_eq!(asked, expected);
    for way in [UnpackWay::Here, UnpackWay::Named] {
        let (asked, _) = the_look(&state.unpack_by(way));
        assert_eq!(
            asked,
            Unpack {
                way,
                ..expected.clone()
            }
        );
    }

    let copies = vec![
        copy(inside("사진.zip"), at("사진")),
        copy(inside("자료.tar.gz"), at("자료")),
    ];
    let effects = state.unpack_planned(asked, note, Planned::Copies(copies.clone()));
    assert_eq!(effects[0], Effect::NotBusy(note));
    let (spec, origin) = the_submit(&effects);
    assert_eq!(origin, Some(LEFT));
    assert_eq!(JobWork::of(&spec), JobWork::Unpack);
    let JobSpec::Transfer(transfer) = spec else {
        panic!("a copy: {spec:?}");
    };
    assert_eq!(
        (transfer.mode, transfer.to_open),
        (TransferMode::Copy, false)
    );
    assert_eq!(transfer.items, copies);
}

#[test]
fn the_pieces_of_an_archive_are_one() {
    let names = [
        "a.7z.001",
        "a.7z.002",
        "b.part1.rar",
        "b.part2.rar",
        "c.z01",
        "c.zip",
    ];
    let mut state = ready(names.map(file).to_vec(), vec![]);
    choose(&mut state, &names);
    let (asked, _) = the_look(&run(&mut state, Command::Unpack));
    let archives: Vec<VPath> = asked
        .archives
        .into_iter()
        .map(|(archive, _)| archive)
        .collect();
    assert_eq!(archives, ["a.7z.001", "b.part1.rar", "c.z01"].map(inside));
    choose(&mut state, &names[..2]);
    let title = state.unpack_title(LEFT);
    assert_eq!(title.as_deref(), Some("‘a’ 폴더에 풀기"));
    // Without the first of them it may be anything.
    choose(&mut state, &names[1..3]);
    assert_eq!(state.unpack_title(LEFT), None);
}

#[test]
fn an_empty_archive_says_so_and_starts_no_job() {
    let mut state = window();
    choose(&mut state, &["사진.zip"]);
    let (asked, note) = the_look(&state.unpack_by(UnpackWay::Here));
    let effects = state.unpack_planned(asked, note, Planned::Copies(Vec::new()));
    let nothing = Effect::Notice(words::nothing_to_unpack().to_owned());
    assert_eq!(effects, [Effect::NotBusy(note), nothing]);
}

#[test]
fn inside_an_archive_the_chosen_items_unpack() {
    let mut state = in_archive();
    // Nothing is chosen: all of it.
    assert_eq!(
        state.unpack_title(LEFT).as_deref(),
        Some("‘사진’ 폴더에 풀기")
    );
    let (asked, _) = the_look(&run(&mut state, Command::Unpack));
    assert_eq!(asked.archives, [(inside("사진.zip"), folder("a"))]);

    choose(&mut state, &["여름", "b.jpg"]);
    let effects = run(&mut state, Command::Unpack);
    let (spec, origin) = the_submit(&effects);
    assert_eq!(origin, Some(LEFT));
    assert_eq!(JobWork::of(&spec), JobWork::Unpack);
    let JobSpec::Transfer(transfer) = spec else {
        panic!("a copy: {spec:?}");
    };
    let one = |name: &str| copy(inside("사진.zip").join(name).expect("a name"), at(name));
    assert_eq!(transfer.items, [one("여름"), one("b.jpg")]);
    // The other ways are of the whole archive, whatever is chosen.
    let (asked, _) = the_look(&state.unpack_by(UnpackWay::Here));
    assert_eq!(asked.archives, [(inside("사진.zip"), folder("a"))]);
}

#[test]
fn a_locked_list_asks_before_the_job() {
    let mut state = window();
    choose(&mut state, &["사진.zip"]);
    let (asked, note) = the_look(&run(&mut state, Command::Unpack));
    let locked = Planned::Locked(inside("사진.zip"));
    let effects = state.unpack_planned(asked.clone(), note, locked.clone());
    assert_eq!(effects, [Effect::NotBusy(note)]);
    let Some(Modal::Password(dialog)) = state.modal() else {
        panic!("the window that asks for a password: {:?}", state.modal());
    };
    assert_eq!(dialog.archive, at("사진.zip"));
    let path = inside("사진.zip");
    assert_eq!(
        dialog.asks,
        PasswordFor::Unpack {
            path,
            asked: asked.clone()
        }
    );

    let unlock = Effect::Archive(ArchiveWork::Unlock {
        path: inside("사진.zip"),
        password: Password::new("y"),
    });
    assert_eq!(state.password_given("y", false), [unlock]);
    let wrong = Err(ErrorKind::PasswordWrong);
    assert_eq!(state.unlocked(&inside("사진.zip"), wrong), []);
    assert!(matches!(state.modal(), Some(Modal::Password(again)) if again.wrong));
    state.password_given("y", false);
    let effects = state.unlocked(&inside("사진.zip"), Ok(()));
    let (again, note) = the_look(&effects);
    assert_eq!(again, asked);
    assert_eq!(state.modal(), None);

    // 기억 was off: the password stays for the look and for the job after it.
    assert_eq!(state.forget_passwords(&effects), []);
    let planned = Planned::Copies(vec![copy(inside("사진.zip"), at("사진"))]);
    let effects = state.unpack_planned(asked.clone(), note, planned);
    assert_eq!(state.forget_passwords(&effects), []);
    let (spec, _) = the_submit(&effects);
    finish(&mut state, 5, &spec, JobWork::Unpack, |report| {
        report.outcome = Outcome::Completed;
    });
    let forget = Effect::Archive(ArchiveWork::ForgetPassword(at("사진.zip")));
    assert_eq!(state.forget_passwords(&[]), [forget]);

    // Cancelled, nothing is unpacked.
    let (asked, note) = the_look(&run(&mut state, Command::Unpack));
    state.unpack_planned(asked, note, locked);
    assert_eq!(state.dialog_cancelled(), []);
    assert_eq!(state.modal(), None);
}

#[test]
fn the_picker_finds_where_archives_go() {
    let mut state = window();
    choose(&mut state, &["사진.zip", "자료.tar.gz"]);
    state.unpack_to();
    let Some(Modal::Pick(picker)) = state.modal() else {
        panic!("the picker: {:?}", state.modal());
    };
    assert_eq!(picker.purpose, PickPurpose::Unpack);
    assert!(picker.without_options());
    // The folder they are in is one to choose too.
    let typed = state.pick_path_entered(&folder("a").to_string());
    let [Effect::InspectTarget { generation, .. }] = typed.as_slice() else {
        panic!("a look at the folder, got {typed:?}");
    };
    state.target_inspected(*generation, &folder("a"), folder_facts());
    let effects = state.pick_confirmed();
    let (asked, _) = the_look(&effects);
    let archives = [inside("사진.zip"), inside("자료.tar.gz")];
    assert_eq!(
        asked.archives,
        archives.map(|archive| (archive, folder("a")))
    );
    assert_eq!((asked.way, asked.origin), (UnpackWay::Auto, LEFT));
    assert_eq!(state.modal(), None);
}

#[test]
fn the_new_items_are_selected_at_the_end() {
    let mut state = window();
    choose(&mut state, &["사진.zip"]);
    let copies = vec![copy(inside("사진.zip"), at("사진"))];
    let spec = JobSpec::Transfer(TransferSpec::copies(copies, TransferOptions::default()));
    let effects = finish(&mut state, 5, &spec, JobWork::Unpack, |report| {
        report.outcome = Outcome::CompletedWithErrors;
        report.outputs = vec![at("사진")];
    });
    // The folder lists again, and has the new one selected once it is there.
    let request = effects.iter().find_map(|effect| match effect {
        Effect::Load(request) => Some(request.clone()),
        _ => None,
    });
    let generation = match request {
        Some(request) => request.generation,
        None => the_load(&run(&mut state, Command::Refresh)).generation,
    };
    let mut entries = vec![dir("문서"), dir("사진"), file("사진.zip")];
    entries.push(file("메모.txt"));
    state.loaded(LoadEvent::Listed {
        generation,
        entries,
    });
    let chosen: Vec<&str> = selected(&state, LEFT)
        .into_iter()
        .map(|row| rows(&state, LEFT)[row])
        .collect();
    assert_eq!(chosen, ["사진"]);
}

/// Two locked lists: the password of the first stays while the window asks for the second one's.
#[test]
fn each_locked_archive_asks_once() {
    let mut state = ready(vec![file("하나.7z"), file("둘.7z")], vec![]);
    choose(&mut state, &["하나.7z", "둘.7z"]);
    let mut effects = run(&mut state, Command::Unpack);
    for name in ["하나.7z", "둘.7z"] {
        let (asked, note) = the_look(&effects);
        let effects_now = state.unpack_planned(asked, note, Planned::Locked(inside(name)));
        assert_eq!(state.forget_passwords(&effects_now), [], "{name}");
        state.password_given("y", false);
        assert_eq!(state.forget_passwords(&[]), [], "{name}");
        effects = state.unlocked(&inside(name), Ok(()));
        assert_eq!(state.forget_passwords(&effects), [], "{name}");
    }
    // Nothing to unpack after all: both go.
    let (asked, note) = the_look(&effects);
    let effects = state.unpack_planned(asked, note, Planned::Copies(Vec::new()));
    assert_eq!(state.forget_passwords(&effects).len(), 2);
}

#[test]
fn without_a_password_the_other_archives_are_unpacked() {
    let mut state = ready(vec![file("보통.zip"), file("잠김.7z")], vec![]);
    choose(&mut state, &["보통.zip", "잠김.7z"]);
    let (asked, note) = the_look(&run(&mut state, Command::Unpack));
    state.unpack_planned(asked, note, Planned::Locked(inside("잠김.7z")));
    let (again, _) = the_look(&state.dialog_cancelled());
    assert_eq!(again.archives, [(inside("보통.zip"), folder("a"))]);
    assert_eq!(state.modal(), None);
}

/// Where a disk has both.
#[test]
fn names_that_differ_in_case_are_two_archives() {
    let names = ["A.zip", "a.zip", "b.7z.001", "b.7z.002"];
    let mut state = ready(names.map(file).to_vec(), vec![]);
    choose(&mut state, &names);
    let (asked, _) = the_look(&run(&mut state, Command::Unpack));
    let archives: Vec<VPath> = asked.archives.into_iter().map(|(at, _)| at).collect();
    assert_eq!(archives, ["A.zip", "a.zip", "b.7z.001"].map(inside));
}
