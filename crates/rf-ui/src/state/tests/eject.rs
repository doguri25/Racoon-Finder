//! 꺼내기 (MACX-04): which drives it is for, what holds it back, and what the tabs and the preview do
//! while the drive goes and after it went.

use std::sync::Arc;
use std::time::Instant;

use rf_core::{Os, VPath};
use rf_jobs::{JobId, JobSpec, TransferMode, TransferOptions, TransferSpec, UndoRecord};
use rf_platform::DiskId;
use rf_platform::eject::{EjectError, Ejected};
use rf_vfs::{NameFolding, ShellPlace};

use super::deep::{a_file, found, run};
use super::drag::toasts;
use super::*;
use crate::jobs::{JobEffect, Started};
use crate::pane::{Pane, Walk};
use crate::places::{Place, PlaceKind, shell_places};
use crate::state::EJECT_COMMAND;
use crate::words::JobWork;

/// A drive of the sidebar at the temporary folder's `name`, on the disk `disk` when it can be taken
/// away.
fn drive(label: &str, name: &str, disk: Option<&str>) -> Place {
    Place {
        label: label.to_owned(),
        path: folder(name),
        kind: PlaceKind::Drive,
        space: None,
        ejects: disk.map(DiskId::new),
    }
}

/// The left pane shows 내 PC with the system's disk, a USB disk and a card, and the right one the
/// folder `b` of the temporary folder.
fn with_drives() -> AppState {
    let mut state = ready(vec![], vec![file("b.txt")]);
    let [computer, trash] = shell_places();
    state.set_places(&[
        computer,
        drive("시스템", "root", None),
        drive("USB", "usb", Some("disk 4")),
        drive("카드", "card", Some("disk 5")),
        trash,
    ]);
    let request = the_load(&state.go_to(ShellPlace::Computer.path()));
    state.list_computer(request.generation);
    state
}

/// The effect that ejects the drive `label` at the temporary folder's `name`.
fn ejects(label: &str, name: &str) -> Effect {
    Effect::Eject {
        roots: vec![folder(name)],
        name: label.to_owned(),
    }
}

/// A copy of a file into `folder`.
fn copy_into(folder: &VPath) -> JobSpec {
    let transfer = TransferSpec::into_dir(
        TransferMode::Copy,
        &[super::folder("b").join("b.txt").expect("a name")],
        folder,
        TransferOptions::default(),
    );
    JobSpec::Transfer(transfer.expect("a transfer"))
}

/// The row of the tree that shows `path`.
fn tree_row(state: &AppState, path: &VPath) -> usize {
    let tree = &state.trees[LEFT];
    let is_it = |row: &usize| {
        let node = tree.node_at(*row).and_then(|id| tree.node(id));
        node.is_some_and(|node| node.path == *path)
    };
    (0..tree.rows().len()).find(is_it).expect("a row")
}

fn show(state: &mut AppState, side: usize, path: &VPath, entries: Vec<Entry>) {
    state.activate(side);
    let request = the_load(&state.go_to(path.clone()));
    state.loaded(LoadEvent::Listed {
        generation: request.generation,
        entries,
    });
}

#[test]
fn a_drive_that_is_a_favorite_too_ejects_from_its_own_row() {
    let mut state = with_drives();
    let usb = tree_row(&state, &folder("usb"));
    state.favorite_add_tree_row(LEFT, usb);
    let rows: Vec<usize> = (0..state.trees[LEFT].rows().len())
        .filter(|row| {
            let tree = &state.trees[LEFT];
            let node = tree.node_at(*row).and_then(|id| tree.node(id));
            node.is_some_and(|node| node.path == folder("usb"))
        })
        .collect();
    assert_eq!(rows.len(), 2, "the favorite and the drive");
    let drive = *rows.last().expect("the drive's row");
    assert_eq!(state.eject_tree_row(LEFT, drive), [ejects("USB", "usb")]);
}

#[test]
fn only_the_drives_the_user_takes_away_eject() {
    let mut state = with_drives();
    let menu_of = |state: &mut AppState, row: usize| {
        state.row_menu(LEFT, row);
        state.item_menu().can_eject
    };
    assert!(menu_of(&mut state, 1));
    assert_eq!(state.eject_chosen(), [ejects("USB", "usb")]);
    assert!(!menu_of(&mut state, 0));
    assert_eq!(state.eject_chosen(), []);
    // Both of those that can, and none when one of the chosen cannot.
    state.click_row(LEFT, 1, false, false);
    state.click_row(LEFT, 2, true, false);
    let both = [ejects("USB", "usb"), ejects("카드", "card")];
    assert_eq!(state.eject_chosen(), both);
    state.click_row(LEFT, 0, true, false);
    assert!(!state.can_eject(LEFT));
    // In a folder there is none.
    assert!(!state.can_eject(RIGHT));

    let row = tree_row(&state, &folder("usb"));
    assert_eq!(state.eject_tree_row(LEFT, row), [ejects("USB", "usb")]);
    let row = tree_row(&state, &folder("root"));
    assert_eq!(state.eject_tree_row(LEFT, row), []);
    assert_eq!(state.eject_tree_row(LEFT, 1000), []);
    assert_eq!(EJECT_COMMAND, "eject");
}

#[test]
fn a_job_that_uses_the_drive_holds_it_back() {
    let mut state = with_drives();
    let inside = folder("usb").join("사진").expect("a name");
    state.track(Started {
        id: JobId(1),
        spec: Some(Arc::new(copy_into(&inside))),
        work: JobWork::Copy,
        origin: Some(RIGHT),
        via_history: false,
    });
    let row = tree_row(&state, &folder("usb"));
    let mut effects = state.eject_tree_row(LEFT, row);
    let said = "‘USB’의 파일을 쓰는 작업이 끝나야 꺼낼 수 있습니다";
    assert_eq!(effects, [Effect::Notice(said.to_owned())]);
    // So is one that began after it was asked for.
    assert_eq!(state.eject_waits(&[folder("usb")], "USB"), effects.pop());
    assert_eq!(state.eject_waits(&[folder("card")], "카드"), None);
    // The other drive is not the job's.
    let row = tree_row(&state, &folder("card"));
    assert_eq!(state.eject_tree_row(LEFT, row), [ejects("카드", "card")]);
}

#[test]
fn the_volumes_of_one_disk_go_together() {
    let mut state = with_drives();
    let [computer, trash] = shell_places();
    state.set_places(&[
        computer,
        drive("시스템", "root", None),
        drive("작업", "work", Some("disk 4")),
        drive("보관", "store", Some("disk 4")),
        drive("카드", "card", Some("disk 5")),
        trash,
    ]);
    let request = the_load(&state.go_to(ShellPlace::Computer.path()));
    state.list_computer(request.generation);
    let both = [folder("work"), folder("store")];
    let whole = Effect::Eject {
        roots: both.to_vec(),
        name: "작업, 보관".to_owned(),
    };
    let row = tree_row(&state, &folder("store"));
    assert_eq!(
        state.eject_tree_row(LEFT, row),
        std::slice::from_ref(&whole)
    );
    // Both chosen ask for their disk once.
    state.click_row(LEFT, 1, false, false);
    state.click_row(LEFT, 3, false, true);
    assert_eq!(state.eject_chosen(), [whole, ejects("카드", "card")]);

    // A job on the one keeps the other too.
    state.track(Started {
        id: JobId(1),
        spec: Some(Arc::new(copy_into(&folder("store")))),
        work: JobWork::Copy,
        origin: Some(RIGHT),
        via_history: false,
    });
    let row = tree_row(&state, &folder("work"));
    let effects = state.eject_tree_row(LEFT, row);
    let said = "‘작업, 보관’의 파일을 쓰는 작업이 끝나야 꺼낼 수 있습니다";
    assert_eq!(effects, [Effect::Notice(said.to_owned())]);

    // One of them went, the other is in use: only what showed the first goes home.
    show(&mut state, LEFT, &folder("work"), vec![]);
    show(&mut state, RIGHT, &folder("store"), vec![]);
    state.let_go_of(&both);
    let effects = state.ejected(&both, &both[..1]);
    assert_eq!(the_load(&effects).path, folder("home"));
    let right = state.panes()[RIGHT].active_tab().location();
    assert_eq!(*right, folder("store"));
    assert!(!state.is_being_ejected(right));
}

#[test]
fn no_job_begins_on_a_drive_that_is_going() {
    let mut state = with_drives();
    let usb = folder("usb");
    let submit = |folder: &VPath| JobEffect::Submit {
        spec: copy_into(folder),
        origin: None,
    };
    let made = |folder: &VPath| UndoRecord::Renamed {
        from: folder.join("a").expect("a name"),
        to: folder.join("b").expect("a name"),
    };
    let none = |_| None;
    assert!(state.may_run(&submit(&usb), none));
    state.let_go_of(std::slice::from_ref(&usb));
    assert!(!state.may_run(&submit(&usb.join("사진").expect("a name")), none));
    assert!(state.may_run(&submit(&folder("card")), none));
    // What an undo and a redo would do is known to the history.
    let (there, elsewhere) = (made(&usb), made(&folder("card")));
    let history = |redone: bool| {
        let next = if redone { &elsewhere } else { &there };
        Some(next.clone())
    };
    assert!(!state.may_run(&JobEffect::Undo, history));
    assert!(state.may_run(&JobEffect::Redo, history));
    assert!(state.may_run(&JobEffect::Undo, none));
    assert!(state.may_run(&JobEffect::Cancel(JobId(1)), history));
    state.ejected(std::slice::from_ref(&usb), &[]);
    assert!(state.may_run(&submit(&usb), none));
}

#[test]
fn walks_and_counts_that_come_to_the_drive_stop() {
    let mut state = with_drives();
    let usb = folder("usb");
    // The left list walks the drive, and a tab behind it the folder that the drives are in.
    let above = usb.parent().expect("a folder");
    let walks = |state: &mut AppState, path: &VPath| {
        show(state, LEFT, path, vec![dir("사진")]);
        let request = the_load(&run(state, Command::FlatView));
        state.loaded(found(&request, vec![a_file("사진/a.jpg")], None));
    };
    walks(&mut state, &above);
    state.add_tab(LEFT);
    walks(&mut state, &usb);
    // And another one somewhere else.
    show(&mut state, RIGHT, &folder("b"), vec![dir("c")]);
    let elsewhere = the_load(&run(&mut state, Command::FlatView));
    let walk_of = |state: &AppState, side: usize, tab: usize| {
        let tab = &state.panes()[side].tabs()[tab];
        tab.deep().expect("a walk").walk()
    };
    assert_ne!(walk_of(&state, LEFT, 0), Walk::Stopped);
    state.let_go_of(std::slice::from_ref(&usb));
    assert_eq!(walk_of(&state, LEFT, 0), Walk::Stopped);
    assert_eq!(walk_of(&state, LEFT, 1), Walk::Stopped);
    assert_ne!(walk_of(&state, RIGHT, 0), Walk::Stopped);
    let right = state.panes()[RIGHT].active_tab().generation();
    assert_eq!(right, elsewhere.generation);
    state.ejected(std::slice::from_ref(&usb), &[]);

    // The window that counts what is in the drive's folder.
    show(&mut state, LEFT, &usb, vec![file("a.txt")]);
    let counts = state.folder_properties();
    assert!(matches!(counts.as_slice(), [Effect::Measure(_)]));
    assert_eq!(state.let_go_of(&[folder("card")]), []);
    let effects = state.let_go_of(std::slice::from_ref(&usb));
    assert_eq!(effects, [Effect::StopMeasure]);
}

/// The system takes both spellings for one folder, so that a tab may be at either.
#[test]
fn a_folder_of_the_drive_is_known_by_another_spelling() {
    let same = NameFolding::of(Os::CURRENT).ignores_case();
    let mut state = with_drives();
    state.let_go_of(&[folder("usb")]);
    assert!(state.is_being_ejected(&folder("usb")));
    assert_eq!(state.is_being_ejected(&folder("USB")), same);
    assert!(!state.is_being_ejected(&folder("usb 2")));
}

#[test]
fn the_tabs_go_home_once_the_drive_went() {
    let mut state = with_drives();
    let home = folder("home");
    let usb = folder("usb");
    let photos = usb.join("사진").expect("a name");
    show(&mut state, LEFT, &photos, vec![file("a.jpg")]);
    state.add_tab(LEFT);
    show(&mut state, LEFT, &folder("usb 2"), vec![]);
    let zip = VPath::archive(&usb.join("a.zip").expect("a name"));
    show(&mut state, RIGHT, &zip, vec![file("in.txt")]);
    let places = |state: &AppState| -> Vec<VPath> {
        let tabs = state.panes().iter().flat_map(Pane::tabs);
        tabs.map(|tab| tab.location().clone()).collect()
    };
    let before = places(&state);

    // It did not go: everything is where it was, and it can be asked for again.
    let it = std::slice::from_ref(&usb);
    state.let_go_of(it);
    assert_eq!(state.ejected(it, &[]), []);
    let row = tree_row(&state, &usb);
    assert_eq!(places(&state), before);
    assert_eq!(state.eject_tree_row(LEFT, row), [ejects("USB", "usb")]);

    // The folder of the active tab goes before the answer comes: not to the folder above the drive.
    state.let_go_of(it);
    let gone = state.panes()[RIGHT].active_tab().generation();
    let above = usb.parent();
    let effects = state.found_existing(gone, &usb, above, Instant::now());
    assert_eq!(the_load(&effects).path, home);
    let effects = state.ejected(it, it);
    let asked: Vec<VPath> = loads(&effects).iter().map(|it| it.path.clone()).collect();
    assert_eq!(asked, std::slice::from_ref(&home));
    assert_eq!(places(&state), [home.clone(), folder("usb 2"), home]);
}

#[test]
fn nothing_of_the_drive_is_previewed_while_it_goes() {
    let mut state = with_drives();
    let usb = folder("usb");
    show(&mut state, LEFT, &usb, vec![file("a.txt")]);
    state.click_row(LEFT, 0, false, false);
    state.toggle_quick_look(LEFT);
    state.follow_preview();
    assert!(state.preview().is_some() && state.quick_look_open());
    let it = std::slice::from_ref(&usb);
    state.let_go_of(it);
    assert_eq!(state.follow_preview(), [Effect::StopPreview]);
    assert!(state.preview().is_none() && !state.quick_look_open());
    // It stays: quick look does not open again by itself, and does when it is asked to.
    state.ejected(it, &[]);
    state.toggle_quick_look(LEFT);
    state.follow_preview();
    assert!(state.preview().is_some() && state.quick_look_open());
}

#[test]
fn the_answer_says_which_program_holds_the_drive() {
    let mut state = with_drives();
    let said = |state: &mut AppState, error: EjectError| {
        let effects = state.eject_said("USB", Err(error));
        let [Effect::Notice(said)] = effects.as_slice() else {
            panic!("a notice: {effects:?}");
        };
        said.clone()
    };
    let by = |name: Option<&str>| EjectError::InUse {
        by: name.map(str::to_owned),
    };
    assert_eq!(
        said(&mut state, by(Some("사진"))),
        "‘USB’을(를) 꺼내지 못했습니다: 사진에서 쓰고 있습니다"
    );
    assert_eq!(
        said(&mut state, by(None)),
        "‘USB’을(를) 꺼내지 못했습니다: 다른 프로그램에서 쓰고 있습니다"
    );
    let late = EjectError::Other(std::io::ErrorKind::TimedOut.into());
    assert!(said(&mut state, late).starts_with("‘USB’을(를) 꺼내지 못했습니다: "));
    assert_eq!(
        said(&mut state, EjectError::Stays),
        "‘USB’을(를) 꺼내지 못했습니다: 드라이브가 디스크를 내놓지 않았습니다"
    );
    for (ejected, says) in [
        (Ejected::Free, "‘USB’을(를) 꺼냈으니 이제 빼도 됩니다"),
        // An image, or a share: nothing that could be unplugged.
        (Ejected::Unmounted, "‘USB’을(를) 꺼냈습니다"),
    ] {
        let effects = state.eject_said("USB", Ok(ejected));
        let [(_, text, ..)] = toasts(&effects).try_into().expect("one toast");
        assert_eq!(text, says);
    }
}

/// The one note that stays among `effects`: its token and what it says.
fn note(effects: &[Effect]) -> (u64, String) {
    let [Effect::Busy { token, text }] = effects else {
        panic!("a note that stays: {effects:?}");
    };
    (*token, text.clone())
}

#[test]
fn a_drive_that_takes_long_says_that_it_is_going() {
    const GOING: &str = "‘USB’을(를) 꺼내는 중이니 아직 빼지 마세요";
    let mut state = with_drives();
    let usb = [folder("usb")];
    let row = tree_row(&state, &usb[0]);
    // It went before the note was due.
    assert_eq!(state.eject_goes_on(&usb, "USB"), []);
    assert_eq!(state.ejecting(), []);

    state.let_go_of(&usb);
    assert_eq!(state.ejecting(), usb);
    let (token, text) = note(&state.eject_goes_on(&usb, "USB"));
    assert_eq!(text, GOING);
    // It says itself again in another language, and goes with the answer.
    let again = Effect::Busy {
        token,
        text: GOING.to_owned(),
    };
    assert!(state.reword().contains(&again));
    assert_eq!(state.ejected(&[folder("card")], &[]), []);
    assert_eq!(state.ejected(&usb, &[]), [Effect::NotBusy(token)]);
    assert_eq!(state.ejected(&usb, &[]), []);

    // Whoever asks a second time is told, by the button or the menu, also when the note was closed.
    state.let_go_of(&usb);
    let (first, _) = note(&state.eject_goes_on(&usb, "USB"));
    state.toast_closed(first);
    assert!(
        !state
            .reword()
            .iter()
            .any(|effect| matches!(effect, Effect::Busy { .. }))
    );
    let (second, text) = note(&state.eject_tree_row(LEFT, row));
    assert_eq!(text, GOING);
    assert_ne!(first, second);
    state.row_menu(LEFT, 1);
    let (third, text) = note(&state.eject_chosen());
    assert_eq!(text, GOING);
    assert_eq!(state.ejected(&usb, &usb), [Effect::NotBusy(third)]);
}

/// The system does not say that it has written all: that stays until the user closes it.
#[test]
fn a_drive_that_may_still_be_written_to_is_not_to_be_unplugged() {
    let mut state = with_drives();
    let usb = [folder("usb")];
    state.let_go_of(&usb);
    let (going, _) = note(&state.eject_goes_on(&usb, "USB"));
    assert_eq!(state.ejected(&usb, &usb), [Effect::NotBusy(going)]);
    let (token, text) = note(&state.eject_said("USB", Err(EjectError::Unfinished)));
    let says = "‘USB’에 파일을 다 썼는지 확인하지 못했으니 아직 빼지 마세요";
    assert_eq!(text, says);
    let again = Effect::Busy { token, text };
    assert!(state.reword().contains(&again));
    // The next answer takes its place, and another language does not bring it back.
    state.eject_said("USB", Ok(Ejected::Free));
    assert!(!state.reword().contains(&again));
}

#[test]
fn a_volume_that_the_list_does_not_know_is_named_too() {
    let state = with_drives();
    assert_eq!(state.eject_name("USB", &[]), "USB");
    let more = [folder("card"), folder("새 볼륨")];
    assert_eq!(state.eject_name("USB", &more), "USB, 카드, 새 볼륨");
}

#[test]
fn the_drive_that_the_app_runs_from_stays() {
    let program = std::env::current_exe().expect("the test's own program");
    let folder_of = VPath::local(program.parent().expect("a folder")).expect("a local path");
    let mut state = with_drives();
    let [computer, _] = shell_places();
    state.set_places(&[
        computer,
        Place {
            path: folder_of.clone(),
            ..drive("앱", "app", Some("disk 6"))
        },
    ]);
    let row = tree_row(&state, &folder_of);
    let said = "이 앱이 ‘앱’에서 실행되고 있어 꺼낼 수 없습니다";
    assert_eq!(
        state.eject_tree_row(LEFT, row),
        [Effect::Notice(said.to_owned())]
    );
    assert_eq!(state.eject_waits(&[folder("usb")], "USB"), None);
}
