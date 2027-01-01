//! 디스크 사용량: what its window counts, and an item of it in a pane.

use super::*;
use crate::places::Place;
use crate::usage::Subject;
use rf_vfs::ShellPlace;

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
