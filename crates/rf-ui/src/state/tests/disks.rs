//! Disks that come and go while the app runs (NAV-16): what is open stays open, what showed a disk that
//! was pulled out goes home, what was for one disk is never done to another, and the notice of a new one.

use std::sync::Arc;
use std::time::Instant;

use rf_core::VPath;
use rf_platform::DiskId;
use rf_vfs::ShellPlace;

use super::drag::toasts;
use super::nav::{drive, temp, the_tree_load};
use super::*;
use crate::collections::Collections;
use crate::keys::TreeKey;
use crate::places::{FoundPlaces, Place, PlaceKind, shell_places};
use crate::state::{Answer, EJECT_COMMAND, RecentAt, SideRow, ToastAction, USAGE_COMMAND};
use crate::unpack::{Planned, Unpack, UnpackWay};

/// The stick `name`, at the temporary folder's `name`.
fn stick(name: &str) -> Place {
    Place {
        ejects: Some(DiskId::new(name)),
        ..drive(name, &folder(name))
    }
}

/// The places with the disk of the system, which has the temporary folder, and `sticks`.
fn places(sticks: &[&str]) -> Vec<Place> {
    let [computer, trash] = shell_places();
    let mut all = vec![computer, drive("임시", &temp())];
    all.extend(sticks.iter().map(|name| stick(name)));
    all.push(trash);
    all
}

/// What a look finds: `sticks`, of which `came` are new and `pulled` are there no more.
fn found(sticks: &[&str], came: &[&str], pulled: &[&str]) -> FoundPlaces {
    let roots = |names: &[&str]| names.iter().map(|name| folder(name)).collect();
    FoundPlaces {
        all: places(sticks),
        came: roots(came),
        pulled: roots(pulled),
    }
}

/// A window that shows a and b of the disk of the system, whose row is open in the sidebar, with `sticks`
/// there from the start.
fn at_start(sticks: &[&str]) -> AppState {
    let mut state = ready(vec![], vec![]);
    let mut effects = state.places_found(&found(sticks, &[], &[]));
    effects.extend(state.follow_active());
    let request = the_tree_load(&effects);
    assert_eq!(request.path, temp());
    let _ = state.loaded(LoadEvent::Listed {
        generation: request.generation,
        entries: vec![dir("a"), dir("b"), dir("c")],
    });
    state
}

fn labels(state: &AppState) -> Vec<String> {
    let rows = state.tree().rows().into_iter();
    rows.map(|row| row.label).collect()
}

fn row_of(state: &AppState, label: &str) -> usize {
    let found = labels(state).iter().position(|one| one == label);
    found.unwrap_or_else(|| panic!("no row {label}: {:?}", labels(state)))
}

/// The keys are on the row `label` of the sidebar.
fn keys_on(state: &mut AppState, label: &str) {
    let row = row_of(state, label);
    state.tree_cursor = state.tree().node_at(row);
}

/// What the sidebar does in `effects`: lists a folder, or scrolls.
fn of_the_tree(effects: &[Effect]) -> Vec<&Effect> {
    let tree = |effect: &&Effect| {
        matches!(
            effect,
            Effect::LoadChildren(_) | Effect::ScrollTree { .. } | Effect::ScrollPickTree(_)
        )
    };
    effects.iter().filter(tree).collect()
}

fn notices(effects: &[Effect]) -> Vec<&str> {
    let text = |effect| match effect {
        &Effect::Notice(ref text) | &Effect::Toast { ref text, .. } => Some(text.as_str()),
        _ => None,
    };
    effects.iter().filter_map(text).collect()
}

/// The left pane goes to `path`, which lists `entries`.
fn show(state: &mut AppState, path: &VPath, entries: Vec<Entry>) {
    let request = the_load(&state.go_to(path.clone()));
    state.loaded(LoadEvent::Listed {
        generation: request.generation,
        entries,
    });
}

/// The drives that the left pane lists in 내 PC, by the names they show.
fn listed_drives(state: &AppState) -> Vec<String> {
    let rows = state.panes()[LEFT].active_tab().visible();
    let names = rows.iter().map(|entry| entry.shown_name());
    names
        .map(|name| name.to_string_lossy().into_owned())
        .collect()
}

/// The left pane shows 내 PC.
fn show_computer(state: &mut AppState) {
    let request = the_load(&state.go_to(ShellPlace::Computer.path()));
    state.list_computer(request.generation);
}

fn location(state: &AppState, side: usize) -> VPath {
    state.panes()[side].active_tab().location().clone()
}

#[test]
fn a_disk_that_comes_or_goes_closes_nothing_in_the_sidebar() {
    let mut state = at_start(&[]);
    keys_on(&mut state, "b");
    let effects = state.places_found(&found(&["USB"], &["USB"], &[]));
    assert!(of_the_tree(&effects).is_empty(), "{effects:?}");
    let all = ["내 PC", "임시", "a", "b", "c", "USB", "휴지통"];
    assert_eq!(labels(&state), all);
    assert_eq!(state.tree_cursor_row(), Some(3));
    assert_eq!(state.tree().selected_row(), Some(2), "the pane's folder");

    // What is open on the one stays so when another comes before it.
    let row = row_of(&state, "USB");
    let request = the_tree_load(&state.toggle_tree_row(LEFT, row));
    let _ = state.loaded(LoadEvent::Listed {
        generation: request.generation,
        entries: vec![dir("photos")],
    });
    keys_on(&mut state, "photos");
    let effects = state.places_found(&found(&["CARD", "USB"], &["CARD"], &[]));
    assert!(of_the_tree(&effects).is_empty(), "{effects:?}");
    assert_eq!(labels(&state)[5..], ["CARD", "USB", "photos", "휴지통"]);
    assert_eq!(state.tree_cursor_row(), Some(row_of(&state, "photos")));

    let effects = state.places_found(&found(&["USB"], &[], &["CARD"]));
    assert!(of_the_tree(&effects).is_empty(), "{effects:?}");
    assert_eq!(labels(&state)[5..], ["USB", "photos", "휴지통"]);
    assert_eq!(state.tree_cursor_row(), Some(row_of(&state, "photos")));
    assert_eq!(state.tree().selected_row(), Some(2));
}

/// The keys are on a row of the stick as it goes: they are on the row that is in its place then.
#[test]
fn the_keys_stay_where_a_row_went() {
    let mut state = at_start(&["USB"]);
    keys_on(&mut state, "USB");
    state.places_found(&found(&[], &[], &["USB"]));
    assert_eq!(state.tree_cursor_row(), Some(row_of(&state, "휴지통")));
    state.tree_key(TreeKey::Up);
    assert_eq!(state.tree_cursor_row(), Some(row_of(&state, "c")));

    // In the group of recent folders they stay on their folder.
    state.set_recent_folders(vec![folder("a"), folder("b")]);
    state.kept.cursor = Some(RecentAt::Item(1));
    state.places_found(&found(&["USB"], &["USB"], &[]));
    assert_eq!(state.kept.cursor, Some(RecentAt::Item(1)));
}

/// As after 꺼내기: home, in both panes and in the tabs behind, and nothing is said or asked.
#[test]
fn what_showed_a_disk_that_was_pulled_out_goes_home() {
    let mut state = at_start(&["USB"]);
    let photos = folder("USB").join("photos").expect("a name");
    show(&mut state, &folder("USB"), vec![dir("photos")]);
    state.add_tab(LEFT);
    show(&mut state, &folder("a"), vec![]);
    state.activate(RIGHT);
    show(&mut state, &photos, vec![file("1.jpg")]);
    let _ = state.follow_active();

    let effects = state.places_found(&found(&[], &[], &["USB"]));
    assert!(notices(&effects).is_empty(), "{effects:?}");
    assert!(state.modal().is_none());
    let home = folder("home");
    let asked: Vec<&VPath> = loads(&effects).iter().map(|load| &load.path).collect();
    assert_eq!(asked, [&home, &home]);
    let left: Vec<&VPath> = state.panes()[LEFT]
        .tabs()
        .iter()
        .map(Tab::location)
        .collect();
    assert_eq!(left, [&home, &folder("a")]);
    assert_eq!(location(&state, RIGHT), home);
    // The sidebar does not open the way to where the stick was.
    assert!(of_the_tree(&effects).is_empty(), "{effects:?}");
}

/// The end of the watch may come before the look at the drives.
#[test]
fn a_folder_that_went_with_its_disk_is_left_for_home_without_a_word() {
    let mut state = at_start(&["USB"]);
    let photos = folder("USB").join("photos").expect("a name");
    show(&mut state, &photos, vec![]);
    let generation = state.panes()[LEFT].active_tab().generation();
    // What is left is the folder that the disk was mounted in.
    let effects = state.found_existing(generation, &photos, Some(temp()), Instant::now());
    assert_eq!(the_load(&effects).path, folder("home"));
    assert!(notices(&effects).is_empty(), "{effects:?}");

    // A folder that was deleted is another matter: its disk is there.
    show(&mut state, &photos, vec![]);
    let generation = state.panes()[LEFT].active_tab().generation();
    let effects = state.found_existing(generation, &photos, Some(folder("USB")), Instant::now());
    assert_eq!(the_load(&effects).path, folder("USB"));
    assert_eq!(notices(&effects).len(), 1);
}

/// Nobody took a server away: the pane that shows the home folder in its place says why.
#[test]
fn a_server_that_drops_is_told() {
    let root = folder("NAS");
    let films = root.join("films").expect("a name");
    // macOS lets the user let go of a share too.
    for ejects in [None, root.as_local().map(DiskId::alone)] {
        let mut state = at_start(&[]);
        let mut with_it = found(&["NAS"], &[], &[]);
        with_it.all[2].ejects = ejects;
        state.places_found(&with_it);
        show(&mut state, &films, vec![]);
        let generation = state.panes()[LEFT].active_tab().generation();
        // Nothing on the way to it can be reached.
        let effects = state.found_existing(generation, &films, None, Instant::now());
        assert_eq!(the_load(&effects).path, folder("home"));
        assert_eq!(notices(&effects), [words::folder_vanished("films", false)]);
    }
}

#[test]
fn a_disk_that_is_back_shows_its_files_again() {
    let mut state = at_start(&[]);
    // A tab that was opened there before the stick came.
    show(&mut state, &folder("USB"), vec![]);
    let effects = state.places_found(&found(&["USB"], &["USB"], &[]));
    let asked: Vec<&VPath> = loads(&effects).iter().map(|load| &load.path).collect();
    assert_eq!(asked, [&folder("USB")], "and no other tab");
    // Once: the same disk found again has nothing new.
    let effects = state.places_found(&found(&["USB"], &[], &[]));
    assert!(loads(&effects).is_empty(), "{effects:?}");
}

/// A command of a menu is for the disk that the menu opened for, or for none.
#[test]
fn a_menu_of_the_sidebar_is_never_for_the_disk_that_came_in_its_place() {
    let mut state = at_start(&["USB"]);
    let row = state.side_row(LEFT, row_of(&state, "USB")).expect("a row");
    let was = state.disk_of_row(&row).expect("its disk");
    // The same disk found again, and another beside it.
    state.places_found(&found(&["CARD", "USB"], &["CARD"], &[]));
    assert_eq!(state.disk_of_row(&row), Some(was.clone()));
    assert!(!state.is_replaced(&was));
    // It went, and the folder is the system's then.
    state.places_found(&found(&["CARD"], &[], &["USB"]));
    assert!(!state.is_replaced(&was));
    for command in [EJECT_COMMAND, USAGE_COMMAND] {
        assert_eq!(state.side_row_command(LEFT, &row, command), []);
    }
    // Another is there under its path, at once or later.
    state.places_found(&found(&["CARD", "USB"], &["USB"], &[]));
    let other = state.disk_of_row(&row).expect("its disk");
    assert!(state.is_replaced(&was) && !state.is_replaced(&other));
    state.places_found(&found(&["CARD", "USB"], &["USB"], &["USB"]));
    assert!(state.is_replaced(&was) && state.is_replaced(&other));
    // A favorite is its folder, whatever disk that is on.
    let favorite = SideRow::Favorite {
        index: 0,
        folder: folder("USB"),
    };
    assert_eq!(state.disk_of_row(&favorite), None);
}

#[test]
fn a_menu_of_a_pane_is_never_for_another_disk() {
    // Of a drive's row in 내 PC.
    let mut state = at_start(&["CARD", "USB"]);
    show_computer(&mut state);
    let opens = |state: &mut AppState, name: &str| {
        let row = listed_drives(state).iter().position(|row| row == name);
        state.row_menu(LEFT, row.expect("a row"));
        state.pane_menu_opens(LEFT);
    };
    opens(&mut state, "USB");
    assert!(state.pane_menu_holds(LEFT));
    opens(&mut state, "USB");
    state.places_found(&found(&["USB"], &[], &["CARD"]));
    assert!(state.pane_menu_holds(LEFT), "its disk is there");
    opens(&mut state, "USB");
    state.places_found(&found(&["USB"], &["USB"], &["USB"]));
    assert!(!state.pane_menu_holds(LEFT));
    // The one without a menu is for what is chosen now: a button's command.
    assert!(state.pane_menu_holds(LEFT));

    // Of a file, or of the folder, on the stick: the pane shows the home folder by then.
    show(&mut state, &folder("USB"), vec![file("report.txt")]);
    state.pane_menu_opens(LEFT);
    assert!(state.pane_menu_holds(LEFT));
    state.pane_menu_opens(LEFT);
    state.places_found(&found(&[], &[], &["USB"]));
    assert_eq!(location(&state, LEFT), folder("home"));
    assert!(!state.pane_menu_holds(LEFT));

    // The watch told first.
    let mut state = at_start(&["USB"]);
    show(&mut state, &folder("USB"), vec![file("report.txt")]);
    state.pane_menu_opens(LEFT);
    let generation = state.panes()[LEFT].active_tab().generation();
    state.found_existing(generation, &folder("USB"), Some(temp()), Instant::now());
    assert!(!state.pane_menu_holds(LEFT));
}

#[test]
fn the_rows_of_the_computer_keep_what_is_chosen() {
    let mut state = at_start(&["USB"]);
    show_computer(&mut state);
    let usb = listed_drives(&state).iter().position(|row| row == "USB");
    state.click_row(LEFT, usb.expect("a row"), false, false);
    let effects = state.places_found(&found(&["CARD", "USB"], &["CARD"], &[]));
    state.list_computer(the_load(&effects).generation);
    assert_eq!(listed_drives(&state), ["임시", "CARD", "USB"]);
    assert_eq!(selected(&state, LEFT), [2]);
    assert_eq!(cursor(&state, LEFT), Some(2));
    // It goes, and nothing is chosen in its place.
    let effects = state.places_found(&found(&["CARD"], &[], &["USB"]));
    state.list_computer(the_load(&effects).generation);
    assert_eq!(listed_drives(&state), ["임시", "CARD"]);
    assert_eq!(selected(&state, LEFT), [] as [usize; 0]);
    assert_eq!(state.eject_chosen(), []);
}

#[test]
fn the_picker_stays_open_and_forgets_a_target_that_went() {
    let mut state = at_start(&["USB"]);
    show(&mut state, &folder("a"), vec![file("report.txt")]);
    state.click_row(LEFT, 0, false, false);
    press(&mut state, &special(Key::F7), NONE).expect("used");
    let row_of = |state: &AppState, label: &str| {
        let rows = state.pick_tree().rows();
        rows.iter().position(|row| row.label == label)
    };
    let usb = row_of(&state, "USB").expect("the stick");
    let request = the_tree_load(&state.pick_tree_toggled(usb));
    state.loaded(LoadEvent::Listed {
        generation: request.generation,
        entries: vec![dir("photos")],
    });
    let photos = row_of(&state, "photos").expect("its folder");
    state.pick_tree_clicked(photos);
    let target = |state: &AppState| state.shown_picker().expect("the picker").target.clone();
    let chosen = folder("USB").join("photos").expect("a name");
    assert_eq!(target(&state), Some(chosen.clone()));

    // One that comes is there to be chosen, and closes nothing.
    let effects = state.places_found(&found(&["CARD", "USB"], &["CARD"], &[]));
    assert!(of_the_tree(&effects).is_empty(), "{effects:?}");
    assert!(row_of(&state, "CARD").is_some());
    assert!(row_of(&state, "photos").is_some());
    assert_eq!(target(&state), Some(chosen));
    // Nothing is copied to where the stick was: that may be a folder of the system's disk.
    state.places_found(&found(&["CARD"], &[], &["USB"]));
    assert_eq!(target(&state), None);
    assert!(!state.shown_picker().expect("the picker").can_confirm());
    assert!(row_of(&state, "USB").is_none());
}

/// The folders under a favorite of a disk that is gone are there no more.
#[test]
fn a_favorite_on_the_disk_closes() {
    let mut state = at_start(&["USB"]);
    state.favorite_add(&folder("USB"));
    assert_eq!(labels(&state)[0], "USB");
    let request = the_tree_load(&state.toggle_tree_row(LEFT, 0));
    state.loaded(LoadEvent::Listed {
        generation: request.generation,
        entries: vec![dir("photos")],
    });
    keys_on(&mut state, "photos");
    state.places_found(&found(&[], &[], &["USB"]));
    assert_eq!(labels(&state)[..2], ["USB", "내 PC"]);
    assert!(state.tree_cursor_row().is_some());
    assert!(!state.tree().rows()[0].expanded);
}

/// A disk may be open below the folder it is mounted in too, where its folders are as gone.
#[test]
fn a_disk_that_was_open_below_another_closes_there() {
    let mut state = at_start(&["USB"]);
    let _ = state.trees[LEFT].sync_folder(&temp(), &crate::pane::shared([dir("a"), dir("USB")]));
    let row = row_of(&state, "USB");
    let request = the_tree_load(&state.toggle_tree_row(LEFT, row));
    let _ = state.loaded(LoadEvent::Listed {
        generation: request.generation,
        entries: vec![dir("photos")],
    });
    assert_eq!(labels(&state)[row..][..3], ["USB", "photos", "USB"]);
    state.places_found(&found(&["USB"], &["USB"], &["USB"]));
    assert_eq!(labels(&state)[row..][..3], ["USB", "USB", "휴지통"]);
    // It lists what is there now.
    let request = the_tree_load(&state.toggle_tree_row(LEFT, row));
    assert_eq!(request.path, folder("USB"));
}

#[test]
fn a_new_disk_is_told_with_a_button_that_opens_it() {
    let mut state = at_start(&[]);
    state.places_found(&found(&["USB"], &["USB"], &[]));
    let effects = state.disks_came(&[folder("USB")]);
    let [(token, text, action, None)] = &toasts(&effects)[..] else {
        panic!("one notice: {effects:?}");
    };
    assert_eq!(
        (text.as_str(), action.as_str()),
        ("‘USB’을(를) 연결했습니다", "열기")
    );
    assert_eq!(effects.len(), 1, "it takes no keys: {effects:?}");
    assert!(state.toast_button_live());
    // In the pane that is active as it is pressed.
    state.activate(RIGHT);
    let effects = state.toast_clicked(*token);
    assert_eq!(the_load(&effects).path, folder("USB"));
    assert_eq!(location(&state, RIGHT), folder("USB"));
    assert_eq!(location(&state, LEFT), folder("a"));
}

#[test]
fn disks_that_come_together_are_told_once() {
    let mut state = at_start(&[]);
    state.places_found(&found(&["CARD", "USB"], &["CARD", "USB"], &[]));
    let effects = state.disks_came(&[folder("USB"), folder("CARD")]);
    let said = |effects: &[Effect]| {
        let [(token, text, action, _)] = &toasts(effects)[..] else {
            panic!("one notice: {effects:?}");
        };
        (*token, text.clone(), action.clone())
    };
    let (_, text, action) = said(&effects);
    assert_eq!(text, "‘CARD, USB’을(를) 연결했습니다");
    assert_eq!(action, "내 PC 열기");
    // One more while the notice shows: the notice is of all of them.
    state.places_found(&found(&["CARD", "DISC", "USB"], &["DISC"], &[]));
    let (token, text, _) = said(&state.disks_came(&[folder("DISC")]));
    assert_eq!(text, "‘CARD, DISC, USB’을(를) 연결했습니다");
    let effects = state.toast_clicked(token);
    assert_eq!(the_load(&effects).path, ShellPlace::Computer.path());
}

#[test]
fn the_button_does_nothing_to_another_disk() {
    let mut state = at_start(&[]);
    state.places_found(&found(&["USB"], &["USB"], &[]));
    let effects = state.disks_came(&[folder("USB")]);
    let token = toasts(&effects)[0].0;
    state.places_found(&found(&[], &[], &["USB"]));
    assert!(!state.toast_button_live(), "the window hides it");
    // A click that came first is told why.
    state.places_found(&found(&["USB"], &["USB"], &[]));
    assert!(!state.toast_button_live(), "another disk is there");
    let effects = state.toast_clicked(token);
    assert_eq!(effects, [Effect::Notice(words::drive_gone().to_owned())]);
    assert_eq!(location(&state, LEFT), folder("a"));
}

#[test]
fn the_notice_of_a_new_disk_takes_no_other_s_place() {
    let mut state = at_start(&[]);
    let usb = [folder("USB")];
    state.places_found(&found(&["USB"], &["USB"], &[]));
    // A notice that offers an undo, or what went wrong.
    for action in [ToastAction::Step(3), ToastAction::Stickers(4)] {
        let _ = state.toast("옮겼습니다".to_owned(), Some(action.clone()));
        assert_eq!(state.disks_came(&usb), []);
        assert_eq!(state.toast.as_ref().map(|(_, shown)| shown), Some(&action));
        state.toast = None;
    }
    // A dialog.
    press(&mut state, "n", CTRL_SHIFT).expect("used");
    assert!(state.modal().is_some());
    assert_eq!(state.disks_came(&usb), []);
    state.close();
    // What says that archives are looked into.
    let asked = Unpack {
        archives: Vec::new(),
        way: UnpackWay::Auto,
        origin: LEFT,
    };
    let note = match state.look_into(asked.clone()).first() {
        Some(Effect::Busy { token, .. }) => *token,
        other => panic!("a notice that stays, got {other:?}"),
    };
    assert_eq!(state.disks_came(&usb), []);
    state.unpack_planned(asked, note, Planned::Copies(Vec::new()));
    // A disk that is gone again by now, and one that nobody knows.
    assert_eq!(state.disks_came(&[folder("gone")]), []);
    assert_eq!(toasts(&state.disks_came(&usb)).len(), 1);
}

/// A disk of two volumes, of which one is in use, loses the other for a moment.
#[test]
fn a_disk_that_could_not_be_ejected_is_no_new_one() {
    let mut state = at_start(&["USB"]);
    let usb = [folder("USB")];
    let goes = state.shell.ejects.begin(&usb, "USB").expect("it goes");
    state.places_found(&found(&[], &[], &["USB"]));
    state.places_found(&found(&["USB"], &["USB"], &[]));
    assert_eq!(state.disks_came(&usb), []);
    state.shell.ejects.end(goes, Answer::Stays);
    state.places_found(&found(&["USB"], &[], &[]));
    // Nor when it comes back with the answer.
    let goes = state.shell.ejects.begin(&usb, "USB").expect("it goes");
    state.places_found(&found(&[], &[], &["USB"]));
    state.shell.ejects.end(goes, Answer::Stays);
    state.places_found(&found(&["USB"], &["USB"], &[]));
    assert_eq!(state.disks_came(&usb), []);
    // One that went, and is plugged in again, is.
    let goes = state.shell.ejects.begin(&usb, "USB").expect("it goes");
    state.places_found(&found(&[], &[], &["USB"]));
    state.shell.ejects.end(goes, Answer::Went);
    state.places_found(&found(&[], &[], &[]));
    state.places_found(&found(&["USB"], &["USB"], &[]));
    assert_eq!(toasts(&state.disks_came(&usb)).len(), 1);
}

#[test]
fn a_window_behind_the_tray_icon_says_nothing() {
    let mut state = at_start(&[]);
    state.places_found(&found(&["USB"], &["USB"], &[]));
    state.background = true;
    assert_eq!(state.disks_came(&[folder("USB")]), []);
}

/// F5 is the second way to a disk that nobody told of.
#[test]
fn f5_in_a_folder_looks_for_the_drives_too() {
    let mut state = at_start(&["USB"]);
    keys_on(&mut state, "b");
    let before = labels(&state);
    let effects = press(&mut state, &special(Key::F5), NONE).expect("used");
    let asks = |effects: &[Effect]| {
        let find = effects
            .iter()
            .filter(|effect| **effect == Effect::FindPlaces);
        find.count()
    };
    assert_eq!(asks(&effects), 1);
    assert_eq!(the_load(&effects).path, folder("a"));
    let effects = state.places_found(&found(&["USB"], &[], &[]));
    assert_eq!(effects, [], "the same places again");
    assert_eq!(labels(&state), before);
    assert_eq!(state.tree_cursor_row(), Some(3));
    // Once in 내 PC too.
    show_computer(&mut state);
    let effects = press(&mut state, &special(Key::F5), NONE).expect("used");
    assert_eq!(asks(&effects), 1);
}

/// The lists of many places follow the drives, and a change that is none does not read them again.
#[test]
fn the_lists_of_many_places_are_read_again_for_other_drives_alone() {
    let mut state = at_start(&["USB"]);
    let mut kept = Collections::default();
    kept.create("여행").expect("a new name");
    state.set_collections(Arc::new(kept), None);
    let list = state
        .places()
        .iter()
        .find(|place| place.kind == PlaceKind::Collection);
    let list = list.expect("the collection").path.clone();
    show(&mut state, &list, vec![]);
    let asks = |effects: &[Effect]| {
        let of_it = |load: &&&LoadRequest| load.path == list;
        loads(effects).iter().filter(of_it).count()
    };
    let effects = state.places_found(&found(&["USB"], &[], &[]));
    assert_eq!(asks(&effects), 0);
    // Only the free space is another.
    let mut fuller = found(&["USB"], &[], &[]);
    fuller.all[2].space = Some(rf_platform::DiskSpace {
        total: 9,
        free: 1,
        available: 1,
    });
    assert_eq!(asks(&state.places_found(&fuller)), 0);
    assert_eq!(state.places()[3].space.expect("its space").available, 1);
    assert_eq!(asks(&state.places_found(&found(&[], &[], &["USB"]))), 1);

    // While a disk is being ejected nothing of it is asked: the lists are read after that.
    let goes = state
        .shell
        .ejects
        .begin(&[folder("CARD")], "CARD")
        .expect("it goes");
    assert_eq!(
        asks(&state.places_found(&found(&["USB"], &["USB"], &[]))),
        0
    );
    state.shell.ejects.end(goes, Answer::Went);
    assert_eq!(asks(&state.places_found(&found(&["USB"], &[], &[]))), 1);
    assert_eq!(asks(&state.places_found(&found(&["USB"], &[], &[]))), 0);
}

/// A recent folder or a favorite of the disk is looked for when the drives are others, and not on a disk
/// that is being ejected.
#[test]
fn the_folders_of_the_sidebar_are_looked_at_with_the_drives() {
    let mut state = at_start(&["USB"]);
    state.set_recent_folders(vec![folder("USB"), folder("CARD")]);
    state.folders_checked(&[(folder("USB"), true), (folder("CARD"), false)]);
    let checks = |effects: &[Effect]| {
        let asked = effects.iter().find_map(|effect| match effect {
            Effect::CheckFolders(folders) => Some(folders.clone()),
            _ => None,
        });
        asked.unwrap_or_default()
    };
    assert_eq!(checks(&state.places_found(&found(&["USB"], &[], &[]))), []);
    let both = [folder("USB"), folder("CARD")];
    let effects = state.places_found(&found(&["CARD", "USB"], &["CARD"], &[]));
    assert_eq!(checks(&effects), both);
    state.folders_checked(&both.clone().map(|folder| (folder, true)));
    state
        .shell
        .ejects
        .begin(&[folder("USB")], "USB")
        .expect("it goes");
    let effects = state.places_found(&found(&["USB"], &[], &["CARD"]));
    assert_eq!(checks(&effects), [folder("CARD")]);
}
