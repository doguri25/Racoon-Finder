//! 꺼내기 (MACX-04): which drives it is for, what holds it back, and what the tabs and the preview do
//! while the drive goes and after it went.

use std::sync::Arc;
use std::time::Instant;

use rf_core::VPath;
use rf_jobs::{JobId, JobSpec, TransferMode, TransferOptions, TransferSpec};
use rf_platform::eject::EjectError;
use rf_vfs::ShellPlace;

use super::drag::toasts;
use super::*;
use crate::jobs::Started;
use crate::pane::Pane;
use crate::places::{Place, PlaceKind, shell_places};
use crate::state::EJECT_COMMAND;
use crate::words::JobWork;

/// A drive of the sidebar at the temporary folder's `name`.
fn drive(label: &str, name: &str, ejects: bool) -> Place {
    Place {
        label: label.to_owned(),
        path: folder(name),
        kind: PlaceKind::Drive,
        space: None,
        ejects,
    }
}

/// The left pane shows 내 PC with the system's disk, a USB disk and a card, and the right one the
/// folder `b` of the temporary folder.
fn with_drives() -> AppState {
    let mut state = ready(vec![], vec![file("b.txt")]);
    let [computer, trash] = shell_places();
    state.set_places(&[
        computer,
        drive("시스템", "root", false),
        drive("USB", "usb", true),
        drive("카드", "card", true),
        trash,
    ]);
    let request = the_load(&state.go_to(ShellPlace::Computer.path()));
    state.list_computer(request.generation);
    state
}

/// The effect that ejects the drive `label` at the temporary folder's `name`.
fn ejects(label: &str, name: &str) -> Effect {
    Effect::Eject {
        root: folder(name),
        name: label.to_owned(),
    }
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
    let transfer = TransferSpec::into_dir(
        TransferMode::Copy,
        &[folder("b").join("b.txt").expect("a name")],
        &inside,
        TransferOptions::default(),
    );
    let spec = JobSpec::Transfer(transfer.expect("a transfer"));
    state.track(Started {
        id: JobId(1),
        spec: Some(Arc::new(spec)),
        work: JobWork::Copy,
        origin: Some(RIGHT),
        via_history: false,
    });
    let row = tree_row(&state, &folder("usb"));
    let effects = state.eject_tree_row(LEFT, row);
    let said = "‘USB’의 파일을 쓰는 작업이 끝나야 꺼낼 수 있습니다";
    assert_eq!(effects, [Effect::Notice(said.to_owned())]);
    // The other drive is not the job's.
    let row = tree_row(&state, &folder("card"));
    assert_eq!(state.eject_tree_row(LEFT, row), [ejects("카드", "card")]);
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
    state.let_go_of(&usb);
    let row = tree_row(&state, &usb);
    assert_eq!(state.eject_tree_row(LEFT, row), [], "it is being ejected");
    assert_eq!(state.ejected(&usb, false), []);
    assert_eq!(places(&state), before);
    assert_eq!(state.eject_tree_row(LEFT, row), [ejects("USB", "usb")]);

    // The folder of the active tab goes before the answer comes: not to the folder above the drive.
    state.let_go_of(&usb);
    let gone = state.panes()[RIGHT].active_tab().generation();
    let above = usb.parent();
    let effects = state.found_existing(gone, &usb, above, Instant::now());
    assert_eq!(the_load(&effects).path, home);
    let effects = state.ejected(&usb, true);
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
    state.let_go_of(&usb);
    assert_eq!(state.follow_preview(), [Effect::StopPreview]);
    assert!(state.preview().is_none() && !state.quick_look_open());
    // It stays: quick look does not open again by itself, and does when it is asked to.
    state.ejected(&usb, false);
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
    let effects = state.eject_said("USB", Ok(()));
    let [(_, text, ..)] = toasts(&effects).try_into().expect("one toast");
    assert_eq!(text, "‘USB’을(를) 꺼냈습니다");
}
