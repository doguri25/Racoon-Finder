//! 디스크 사용량: what its window counts, and an item of it in a pane.

use super::*;
use crate::places::Place;
use crate::usage::Subject;
use rf_vfs::ShellPlace;

fn subject(folder: VPath, drive: bool) -> Vec<Effect> {
    vec![Effect::ShowUsage(Subject { folder, drive })]
}

#[test]
fn a_drive_is_counted_as_one() {
    let mut state = ready(vec![], vec![]);
    let drive = Place {
        label: "USB".to_owned(),
        path: folder("usb"),
        kind: PlaceKind::Drive,
        space: None,
        ejects: None,
    };
    let kept = Place {
        label: "a".to_owned(),
        path: folder("kept"),
        kind: PlaceKind::Kept,
        ..drive.clone()
    };
    state.set_places(&[kept, drive]);
    let subject = |name: &str, drive| {
        let folder = folder(name);
        Some(Subject { folder, drive })
    };
    assert_eq!(state.usage_of(&folder("usb")), subject("usb", true));
    assert_eq!(state.usage_of(&folder("kept")), subject("kept", false));
    let here = state.tab(LEFT).location().clone();
    let usage = state.usage_here().expect("a folder of a disk");
    assert_eq!((usage.folder, usage.drive), (here, false));
}

#[test]
fn only_what_is_on_a_disk_is_counted() {
    let mut state = ready(vec![], vec![]);
    assert_eq!(state.usage_of(&ShellPlace::Computer.path()), None);
    let inside = VPath::archive(&folder("a.zip"));
    assert_eq!(state.usage_of(&inside), None);
    state.go_to(ShellPlace::Trash.path());
    assert_eq!(state.usage_here(), None);
}

#[test]
fn an_item_shows_in_the_active_pane() {
    let mut state = ready(vec![], vec![]);
    let there = folder("there");
    let effects = state.show_used(&there.join("a.iso").unwrap());
    assert_eq!(the_load(&effects).path, there);
    assert_eq!(state.tab(LEFT).location(), &there);
    // A drive is in no folder: it shows what is in it.
    let root = std::env::temp_dir();
    let root = root.ancestors().last().expect("a root");
    let root = VPath::local(root).expect("a path");
    let effects = state.show_used(&root);
    assert_eq!(the_load(&effects).path, root);
}

/// The menu of a folder's empty part means the folder that shows, whatever is chosen in it.
#[test]
fn the_menus_of_a_folder_ask_for_the_one_that_shows() {
    let mut state = ready(vec![dir("one")], vec![]);
    let here = state.tab(LEFT).location().clone();
    state.click_row(LEFT, 0, false, false);
    assert_eq!(state.folder_usage(), subject(here, false));
    state.go_to(ShellPlace::Trash.path());
    let notice = [Effect::Notice(words::usage_only_disks().to_owned())];
    assert_eq!(state.folder_usage(), notice);
}

/// What is read on a disk keeps it from going: nothing is begun there any more.
#[test]
fn nothing_is_counted_on_a_disk_that_is_being_ejected() {
    let mut state = ready(vec![], vec![]);
    let here = state.tab(LEFT).location().clone();
    let drive = Place {
        label: "USB".to_owned(),
        path: here.clone(),
        kind: PlaceKind::Drive,
        space: None,
        ejects: None,
    };
    state.set_places(&[drive]);
    let row = SideRow::Place(here.clone());
    let asks = |state: &mut AppState| {
        let of_the_row = state.side_row_command(LEFT, &row, USAGE_COMMAND);
        assert_eq!(state.folder_usage(), of_the_row);
        of_the_row
    };
    assert_eq!(asks(&mut state), subject(here.clone(), true));
    let ejects = state.shell.ejects.clone();
    let disk = ejects
        .begin(std::slice::from_ref(&here), "USB")
        .expect("it goes");
    let notice = [Effect::Notice(words::eject_under_way().to_owned())];
    assert_eq!(asks(&mut state), notice);
    // It stays after all.
    ejects.end(disk, Answer::Stays);
    assert_eq!(asks(&mut state), subject(here, true));
}

/// The drive of a row of the sidebar, and the one chosen in 내 PC.
#[test]
fn the_menus_of_a_drive_ask_for_that_drive() {
    let drive = |name: &str| Place {
        label: name.to_owned(),
        path: folder(name),
        kind: PlaceKind::Drive,
        space: None,
        ejects: None,
    };
    let mut state = ready(vec![], vec![]);
    let [computer, trash] = crate::places::shell_places();
    state.set_places(&[computer, drive("one"), drive("two"), trash]);
    let row = SideRow::Place(folder("two"));
    let asked = state.side_row_command(LEFT, &row, USAGE_COMMAND);
    assert_eq!(asked, subject(folder("two"), true));
    // A row that is gone by now asks for nothing.
    let gone = SideRow::Place(folder("gone"));
    assert_eq!(state.side_row_command(LEFT, &gone, USAGE_COMMAND), []);

    assert_eq!(state.chosen_usage(), [], "no drive shows");
    let request = the_load(&state.go_to(ShellPlace::Computer.path()));
    state.list_computer(request.generation);
    state.click_row(LEFT, 1, false, false);
    assert_eq!(state.chosen_usage(), subject(folder("two"), true));
}
