//! A place another program asks the app to open (WINX-05): where 밖에서 연 폴더 opens it, the
//! items it selects there, the places it names, and the window coming to the front.

use std::ffi::OsString;
use std::path::PathBuf;

use rf_ipc::{OpenRequest, OpenTarget, Source};
use rf_vfs::ShellPlace;

use super::*;
use crate::dialogs::Modal;
use crate::loader::Looked;
use crate::settings::{Found, OpenIn, WinEOpens};
use crate::state::{StartPlace, asked_target, start_place};

fn local(path: &VPath) -> PathBuf {
    path.as_local().expect("a local path").to_path_buf()
}

fn asked(target: OpenTarget, select: Vec<PathBuf>) -> OpenRequest {
    OpenRequest {
        target,
        select,
        source: Source::Start,
    }
}

/// macOS hands a name on with its letters split, and the folder may have it either way.
#[test]
fn an_item_named_in_the_other_unicode_form_is_selected_on_macos() {
    const JOINED: &str = "사진.jpg";
    let split = "\u{1109}\u{1161}\u{110c}\u{1175}\u{11ab}.jpg";
    let here = folder("pictures");
    let named =
        |name: &str, os| crate::state::requests::names_in(&here, &[local(&here).join(name)], os);
    for (given, there) in [(split, JOINED), (JOINED, split), (split, split)] {
        let mut state = ready(vec![file("a.txt"), file(there)], Vec::new());
        state.panes[LEFT]
            .active_tab_mut()
            .select_names(&named(given, Os::MacOs));
        assert_eq!(selected(&state, LEFT), [1]);
    }
    assert_eq!(named(split, Os::Other), [OsString::from(split)]);
}

/// The left pane's tabs' folders, and the one that shows.
fn left_tabs(state: &AppState) -> (Vec<VPath>, usize) {
    let pane = &state.panes()[LEFT];
    let tabs = pane
        .tabs()
        .iter()
        .map(|tab| tab.location().clone())
        .collect();
    (tabs, pane.active())
}

/// The window asks for the listing of the one folder `effects` load, and it comes with
/// `names`, files all.
fn listed(state: &mut AppState, effects: &[Effect], names: &[&str]) -> Vec<Effect> {
    let request = the_load(effects);
    state.loaded(LoadEvent::Listed {
        generation: request.generation,
        entries: names.iter().map(|name| file(name)).collect(),
    })
}

/// A path asked for opens once the worker has looked at it, as `looked` says.
fn open_path(
    state: &mut AppState,
    path: &VPath,
    select: Vec<PathBuf>,
    looked: Looked,
) -> Vec<Effect> {
    let effects = state.open_asked(
        asked(OpenTarget::Path(local(path)), select.clone()),
        WinEOpens::Home,
    );
    assert_eq!(
        effects,
        [Effect::LookAtAsked {
            path: path.clone(),
            select: select.clone(),
            open_in: state.open_in(),
        }],
        "a path is looked at on a worker first"
    );
    state.asked_looked(path.clone(), select, looked, state.open_in())
}

#[test]
fn an_outside_request_opens_where_the_setting_says() {
    let mut state = ready(vec![file("x.txt")], vec![]);
    assert_eq!(state.open_in(), OpenIn::Tab, "a new tab by default");
    let c = folder("c");

    // 새 탭: a new tab of the active pane, after the others, shows the folder; the window comes
    // to the front (from behind the tray icon too, and out of the Dock or the taskbar); the
    // items asked for are selected once the listing is in.
    let effects = open_path(
        &mut state,
        &c,
        vec![local(&c).join("y.txt")],
        Looked::Folder,
    );
    assert!(effects.contains(&Effect::FromTray), "{effects:?}");
    assert_eq!(left_tabs(&state), (vec![folder("a"), c.clone()], 1));
    listed(&mut state, &effects, &["w.txt", "y.txt", "z.txt"]);
    assert_eq!(rows(&state, LEFT), ["w.txt", "y.txt", "z.txt"]);
    assert_eq!(selected(&state, LEFT), [1]);
    assert_eq!(cursor(&state, LEFT), Some(1));

    // A file: its folder opens, with the file selected, and the other items asked for there;
    // an item of another folder is not.
    let effects = open_path(
        &mut state,
        &c.join("z.txt").expect("a name"),
        vec![local(&c).join("w.txt"), local(&folder("b")).join("x.txt")],
        Looked::Item,
    );
    assert_eq!(left_tabs(&state).0.len(), 3);
    assert_eq!(left_tabs(&state).1, 2);
    listed(&mut state, &effects, &["w.txt", "y.txt", "z.txt"]);
    assert_eq!(selected(&state, LEFT), [0, 2]);

    // Nothing there: a notice says so, the window comes to the front, and no tab opens.
    let gone = folder("gone");
    let effects = open_path(&mut state, &gone, Vec::new(), Looked::Gone);
    assert!(effects.contains(&Effect::FromTray), "{effects:?}");
    assert!(
        effects.contains(&Effect::Notice(words::start_folder_gone(&gone))),
        "{effects:?}"
    );
    assert_eq!(left_tabs(&state).0.len(), 3);

    // 활성 패널: the active pane's tab goes there, and no tab is added.
    state.set_open_in(OpenIn::Pane);
    let d = folder("d");
    let effects = open_path(
        &mut state,
        &d,
        vec![local(&d).join("y.txt")],
        Looked::Folder,
    );
    assert!(effects.contains(&Effect::FromTray), "{effects:?}");
    let (tabs, shown) = left_tabs(&state);
    assert_eq!((tabs.len(), shown, &tabs[shown]), (3, 2, &d));
    listed(&mut state, &effects, &["y.txt"]);
    assert_eq!(selected(&state, LEFT), [0]);
    // A pinned tab stays: a tab beside it goes there, as for any move of a pinned tab.
    state.toggle_pin(LEFT, 2);
    let effects = open_path(&mut state, &c, Vec::new(), Looked::Folder);
    let (tabs, shown) = left_tabs(&state);
    assert_eq!((tabs.len(), shown, &tabs[2], &tabs[3]), (4, 3, &d, &c));
    listed(&mut state, &effects, &[]);

    // 새 창: this window comes to the front, then the controller opens a window beside it, at
    // the folder, with the items to select; this window's tabs are left as they are.
    state.set_open_in(OpenIn::Window);
    let select = vec![local(&c).join("y.txt")];
    let effects = open_path(&mut state, &c, select.clone(), Looked::Folder);
    assert_eq!(
        effects,
        [
            Effect::FromTray,
            Effect::OpenWindow {
                folder: c.clone(),
                select
            }
        ]
    );
    assert_eq!(left_tabs(&state).0.len(), 4);

    // The places: 내 PC, 휴지통 and home open at once, and so does the folder the active pane
    // shows (the last one it opened), each in a new tab here.
    state.set_open_in(OpenIn::Tab);
    assert_eq!(state.panes()[LEFT].active_tab().location(), &c);
    for (target, place) in [
        (OpenTarget::Last, c.clone()),
        (OpenTarget::ThisPc, ShellPlace::Computer.path()),
        (OpenTarget::Trash, ShellPlace::Trash.path()),
        (OpenTarget::Home, folder("home")),
        (OpenTarget::Last, folder("home")),
    ] {
        let effects = state.open_asked(asked(target.clone(), Vec::new()), WinEOpens::Home);
        assert_eq!(the_load(&effects).path, place, "{target:?}");
        assert!(effects.contains(&Effect::FromTray), "{effects:?}");
        assert_eq!(state.panes()[LEFT].active_tab().location(), &place);
    }

    // The Win+E key's request opens what its setting says, whatever it names.
    let win_e = OpenRequest {
        target: OpenTarget::Path(local(&c)),
        select: Vec::new(),
        source: Source::WinE,
    };
    let effects = state.open_asked(win_e.clone(), WinEOpens::ThisPc);
    assert_eq!(the_load(&effects).path, ShellPlace::Computer.path());
    let effects = state.open_asked(win_e, WinEOpens::Home);
    assert_eq!(the_load(&effects).path, folder("home"));
}

#[test]
fn a_request_to_a_window_with_a_dialog_open_leaves_the_dialog_as_it_is() {
    let mut state = ready(vec![file("x.txt")], vec![]);
    state.set_open_in(OpenIn::Pane);
    state.key(Command::NewFolder, NONE, Paging::rows(1), Instant::now());
    assert!(matches!(state.modal(), Some(Modal::Name(_))));
    // 활성 패널 would take the tab under the dialog: the folder opens in a new tab instead, and
    // the dialog stays, over the window that comes to the front.
    let c = folder("c");
    let effects = open_path(&mut state, &c, Vec::new(), Looked::Folder);
    assert!(effects.contains(&Effect::FromTray), "{effects:?}");
    assert_eq!(left_tabs(&state), (vec![folder("a"), c.clone()], 1));
    assert!(matches!(state.modal(), Some(Modal::Name(_))));
    // So does 새 탭.
    state.set_open_in(OpenIn::Tab);
    open_path(&mut state, &folder("d"), Vec::new(), Looked::Folder);
    assert_eq!(left_tabs(&state).0.len(), 3);
    assert!(matches!(state.modal(), Some(Modal::Name(_))));
}

/// Several places at once would go one after another to the one tab that shows, or bury the screen
/// under windows: each opens in a tab of its own, and what is left out is told.
#[test]
fn places_asked_for_together_open_in_tabs_whatever_the_setting_says() {
    for open_in in [OpenIn::Tab, OpenIn::Window, OpenIn::Pane] {
        let mut state = ready(vec![file("x.txt")], vec![]);
        state.set_open_in(open_in);
        for name in ["c", "d"] {
            let path = folder(name);
            let effects = state.open_asked_among(
                asked(OpenTarget::Path(local(&path)), Vec::new()),
                WinEOpens::Home,
            );
            assert_eq!(
                effects,
                [Effect::LookAtAsked {
                    path: path.clone(),
                    select: Vec::new(),
                    open_in: OpenIn::Tab,
                }]
            );
            state.asked_looked(path, Vec::new(), Looked::Folder, OpenIn::Tab);
        }
        let (tabs, active) = left_tabs(&state);
        assert_eq!(tabs, [folder("a"), folder("c"), folder("d")], "{open_in:?}");
        assert_eq!(active, 2);
    }

    let mut state = ready(vec![], vec![]);
    assert_eq!(
        state.asked_too_many(20, 1_234),
        [Effect::Notice(
            "한 번에 20곳까지만 열어서 나머지 1,234곳은 열지 않았습니다".to_owned()
        )]
    );
    assert!(state.app_ends());
    assert_eq!(state.asked_too_many(20, 1), []);
}

#[test]
fn an_app_that_is_ending_opens_no_request() {
    let mut state = ready(vec![], vec![]);
    assert!(state.app_ends());
    let c = folder("c");
    assert_eq!(
        state.open_asked(
            asked(OpenTarget::Path(local(&c)), Vec::new()),
            WinEOpens::Home
        ),
        []
    );
    assert_eq!(
        state.open_asked(asked(OpenTarget::Home, Vec::new()), WinEOpens::Home),
        []
    );
    assert_eq!(
        state.asked_looked(c, Vec::new(), Looked::Folder, OpenIn::Tab),
        []
    );
    assert_eq!(left_tabs(&state).0.len(), 1);
}

#[test]
fn the_items_to_select_are_those_right_in_the_folder() {
    let c = folder("c");
    let select = vec![
        local(&c).join("y.txt"),
        local(&c).join("sub").join("z.txt"),
        local(&folder("d")).join("w.txt"),
        local(&c).join("x y.txt"),
    ];
    assert_eq!(
        crate::state::requests::names_in(&c, &select, Os::Windows),
        [OsString::from("y.txt"), OsString::from("x y.txt")]
    );
    assert_eq!(
        place_of(&OpenTarget::Path(PathBuf::from("relative")), None, None),
        None
    );
    assert_eq!(
        crate::state::requests::win_e_target(WinEOpens::Last),
        OpenTarget::Last
    );
    // The Win+E key's request, to an app that runs or as it starts (`--wine`), opens what the
    // setting says; any other opens its own place.
    let key = OpenRequest {
        target: OpenTarget::Home,
        select: Vec::new(),
        source: Source::WinE,
    };
    assert_eq!(asked_target(&key, WinEOpens::ThisPc), OpenTarget::ThisPc);
    assert_eq!(asked_target(&key, WinEOpens::Last), OpenTarget::Last);
    let start = asked(OpenTarget::Trash, Vec::new());
    assert_eq!(asked_target(&start, WinEOpens::ThisPc), OpenTarget::Trash);
}

#[test]
fn a_first_start_opens_the_place_of_its_command_line_in_a_new_tab() {
    let c = folder("c");
    let home = folder("home");
    let target = OpenTarget::Path(local(&c));
    let never = |_: &VPath| -> Looked { panic!("a place is not looked at") };
    // A folder, looked at with the tabs' folders.
    assert_eq!(
        start_place(&target, &c, Some(&home), |_| Looked::Folder),
        Some(StartPlace {
            folder: c.clone(),
            item: None,
            looked_at: true,
        })
    );
    // A file: its folder, with the file to select.
    let file = c.join("a.txt").expect("a name");
    assert_eq!(
        start_place(&OpenTarget::Path(local(&file)), &file, Some(&home), |_| {
            Looked::Item
        }),
        Some(StartPlace {
            folder: c.clone(),
            item: Some(local(&file)),
            looked_at: true,
        })
    );
    // Nothing there: the path, which the look with the tabs' folders finds gone (a notice).
    assert_eq!(
        start_place(&target, &c, Some(&home), |_| Looked::Gone).map(|start| start.folder),
        Some(c.clone())
    );
    // Places: always there, not looked at.
    for (target, folder) in [
        (OpenTarget::Home, home.clone()),
        (OpenTarget::ThisPc, ShellPlace::Computer.path()),
        (OpenTarget::Trash, ShellPlace::Trash.path()),
    ] {
        assert_eq!(
            start_place(&target, &home, Some(&home), never),
            Some(StartPlace {
                folder,
                item: None,
                looked_at: false,
            })
        );
    }
    // The active pane's last folder is the one the session shows; no home, no place.
    assert_eq!(
        start_place(&OpenTarget::Last, &home, Some(&home), never),
        None
    );
    assert_eq!(start_place(&OpenTarget::Home, &home, None, never), None);
}

/// The start looks at the path of its command line once, with the tabs' folders and within
/// their wait: what it found then tells where the left pane opens, and a path that did not
/// answer in time (a sleeping drive, a share that is off) opens as a folder all the same, as
/// before, rather than keep the window waiting.
#[test]
fn a_first_start_s_path_not_looked_at_in_time_opens_as_a_folder() {
    let c = folder("c");
    let home = folder("home");
    let file = c.join("a.txt").expect("a name");
    let at = |path: &VPath, looked: Option<Looked>| {
        let start = start_place(&OpenTarget::Path(local(path)), path, Some(&home), |_| {
            looked.unwrap_or(Looked::Folder)
        })
        .expect("a path opens");
        let found = start.found(looked);
        (start.folder, start.item, found)
    };
    // Not known in time: the folder, which the left pane shows (a tab is added for it).
    assert_eq!(at(&c, None), (c.clone(), None, None));
    // Known in time: a folder; one gone, which adds no tab and tells so; one whose drive is
    // not there, which the pane tells of.
    assert_eq!(
        at(&c, Some(Looked::Folder)),
        (c.clone(), None, Some(Found::Folder))
    );
    assert_eq!(
        at(&c, Some(Looked::Gone)),
        (c.clone(), None, Some(Found::Gone))
    );
    assert_eq!(
        at(&c, Some(Looked::Offline)),
        (c.clone(), None, Some(Found::Offline))
    );
    // A file: its folder, which is there, with the file to select.
    assert_eq!(
        at(&file, Some(Looked::Item)),
        (c.clone(), Some(local(&file)), Some(Found::Folder))
    );
    // A place is always there.
    let place = start_place(&OpenTarget::ThisPc, &home, Some(&home), |_| {
        panic!("a place is not looked at")
    })
    .expect("a place");
    assert_eq!(place.found(None), Some(Found::Folder));
    // What a look that tells no item apart means for a tab's folder.
    for found in [Found::Folder, Found::Gone, Found::Offline] {
        assert_eq!(Looked::from(found).found(), found);
    }
    assert_eq!(Looked::Item.found(), Found::Gone);
}
