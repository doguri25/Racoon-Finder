//! A drag of rows from one window of the app onto another (DND-01, 창↔창): the window it comes
//! over takes it, through the record of the drag in flight, as a drag of rows between panes, not
//! as another app's drag.

use std::path::PathBuf;

use rf_jobs::{JobId, JobSpec, TransferItem, TransferMode};
use rf_platform::dnd::{DragMods, DropEffect, DroppedItems, Effects};

use super::drag::{
    LEFT_LIST, RIGHT_LIST, ask_menu, in_a, in_b, run_move, submitted_mode, the_submit, toasts,
    two_panes,
};
use super::*;
use crate::jobs::JobEffect;
use crate::places::shell_places;
use crate::settings::DragDefault;
use crate::state::windows::{WindowId, WindowList};

/// The ids of two windows of the app, A and B.
fn two_windows() -> (WindowId, WindowId) {
    let mut list = WindowList::default();
    (list.open(), list.open())
}

/// `path` as the system's drag carries it.
fn path_of(path: &VPath) -> PathBuf {
    path.as_local().expect("a local path").to_path_buf()
}

/// The window `a` (A) readies a drag of its left pane's row `row` and carries it out as the
/// system's drag: the record it leaves for the other windows, and what the system's drag
/// carries over them (its paths and A's tag).
fn take_off(a: &mut AppState, window: WindowId, row: usize) -> (Flight, DroppedItems) {
    a.press_row(LEFT, row, false, false);
    let out = a.drag_leaves_window().expect("the drag goes out");
    let flight = a.flight(window).expect("A tells what its drag carries");
    let carried = DroppedItems {
        paths: out.paths,
        ours: Some(out.ours),
        ..DroppedItems::default()
    };
    (flight, carried)
}

/// `effects` with no pane named as the one that asked for their job.
fn without_origin(effects: Vec<Effect>) -> Vec<Effect> {
    effects
        .into_iter()
        .map(|effect| match effect {
            Effect::Job(JobEffect::Submit { spec, .. }) => {
                Effect::Job(JobEffect::Submit { spec, origin: None })
            }
            other => other,
        })
        .collect()
}

/// The origin of the one job `effects` submit, if they submit one.
fn origin_of(effects: &[Effect]) -> Option<usize> {
    effects.iter().find_map(|effect| match effect {
        Effect::Job(JobEffect::Submit { origin, .. }) => *origin,
        _ => None,
    })
}

/// Every set of the four modifier keys.
fn every_mods() -> Vec<DragMods> {
    (0..16_u8)
        .map(|bits| DragMods {
            ctrl: bits & 1 != 0,
            shift: bits & 2 != 0,
            alt: bits & 4 != 0,
            logo: bits & 8 != 0,
        })
        .collect()
}

#[test]
fn a_drop_from_another_window_of_the_app_moves() {
    let (a_id, b_id) = two_windows();
    let mut a = two_panes();
    let mut b = two_panes();
    // B's last press readied a drag of its own, which stays B's.
    b.press_row(RIGHT, 1, false, false);
    let own = b.drag_id();
    assert_ne!(own, 0);

    let (flight, carried) = take_off(&mut a, a_id, 2);
    let id = carried.ours.expect("the tag of A's drag");
    assert_eq!(
        (flight.window, flight.id, flight.request.sources.clone()),
        (a_id, id, vec![in_a("x.txt")])
    );
    assert_eq!(flight.request.from_dir, folder("a"));
    // Until B is told of the record, the system's drag is another app's to it.
    assert_eq!(b.drop_source(Some(id)), DropSource::Other);
    b.drag_in_flight(Some(&flight));
    assert_eq!(
        b.drop_source(Some(id)),
        DropSource::ThisApp { window: a_id }
    );
    assert_eq!(b.drop_source(None), DropSource::Other);
    assert_eq!(b.drop_source(Some(own)), DropSource::ThisWindow);
    assert_ne!(a_id, b_id);

    // Over B's right pane, a move without a key, as between panes.
    assert_eq!(
        b.outside_over(
            Some(RIGHT_LIST),
            &carried,
            DragMods::default(),
            Effects::ALL
        ),
        Some(DropEffect::Move)
    );
    let (done, effects) = b.outside_drop(
        Some(RIGHT_LIST),
        carried.clone(),
        DragMods::default(),
        Effects::ALL,
        false,
    );
    assert_eq!(done, Some(DropEffect::Move));
    let (spec, origin) = the_submit(&effects);
    // B asks for the job, in the pane the items landed in.
    assert_eq!(origin, Some(RIGHT));
    let JobSpec::Transfer(transfer) = spec else {
        panic!("a transfer: {spec:?}");
    };
    assert_eq!(
        (transfer.mode, transfer.items),
        (
            TransferMode::Move,
            vec![TransferItem {
                source: in_a("x.txt"),
                target: in_b("x.txt"),
            }]
        )
    );
    // B's own press is as it was; A's drag is over in B: nothing is left to drop.
    assert_eq!(b.drag_id(), own);
    assert_eq!(b.drop_source(Some(id)), DropSource::Other);

    // DND-07: B's job ends with B's toast, whose button undoes it.
    let ended = run_move(&mut b, &effects, JobId(1), |_| {});
    let shown = toasts(&ended);
    let [(token, text, action, _)] = shown.as_slice() else {
        panic!("one toast: {ended:?}");
    };
    assert_eq!(
        (text.as_str(), action.as_str()),
        ("항목 1개를 옮겼습니다", "되돌리기")
    );
    assert_eq!(b.toast_clicked(*token), [Effect::Job(JobEffect::Undo)]);

    // A hears the end of its system's drag and does nothing more: no second move, no undo.
    assert_eq!(a.drag_out_ended(id, Some(DropEffect::Move)), Vec::new());
    assert_eq!(a.drag(), None);
}

#[test]
fn the_keys_and_the_setting_choose_a_drop_from_another_window_as_between_panes() {
    for default in [
        DragDefault::Move,
        DragDefault::Copy,
        DragDefault::System,
        DragDefault::Ask,
    ] {
        for mods in every_mods() {
            let case = format!("{default:?} {mods:?}");
            // Between the panes of one window.
            let mut one = two_panes();
            one.set_drag_default(default);
            one.press_row(LEFT, 2, false, false);
            one.modifiers_changed(mods);
            let id = one.drag_id();
            let between_panes = one.drop_items(id, RIGHT_LIST);

            // From window A onto window B, with the same keys and setting.
            let (a_id, _) = two_windows();
            let mut a = two_panes();
            let mut b = two_panes();
            b.set_drag_default(default);
            let (flight, carried) = take_off(&mut a, a_id, 2);
            b.drag_in_flight(Some(&flight));
            let (done, between_windows) =
                b.outside_drop(Some(RIGHT_LIST), carried, mods, Effects::ALL, false);

            assert_eq!(done, dropped_effect(&between_windows), "{case}");
            assert_eq!(
                origin_of(&between_panes).map(|_| RIGHT),
                origin_of(&between_windows),
                "{case}"
            );
            assert_eq!(
                without_origin(between_panes),
                without_origin(between_windows),
                "{case}"
            );
        }
    }

    // 복사 copies; 묻기 shows its menu in B, which submits B's job.
    let (a_id, _) = two_windows();
    let mut a = two_panes();
    let mut b = two_panes();
    b.set_drag_default(DragDefault::Copy);
    let (flight, carried) = take_off(&mut a, a_id, 2);
    b.drag_in_flight(Some(&flight));
    let (_, effects) = b.outside_drop(
        Some(RIGHT_LIST),
        carried,
        DragMods::default(),
        Effects::ALL,
        false,
    );
    assert_eq!(submitted_mode(&effects), TransferMode::Copy);

    let mut a = two_panes();
    b.set_drag_default(DragDefault::Ask);
    let (flight, carried) = take_off(&mut a, a_id, 2);
    b.drag_in_flight(Some(&flight));
    assert_eq!(
        b.outside_drop(
            Some(RIGHT_LIST),
            carried,
            DragMods::default(),
            Effects::ALL,
            false
        ),
        (None, vec![ask_menu(true, true, true)])
    );
    let (spec, origin) = the_submit(&b.drop_menu_chosen(Some(TransferMode::Move)));
    assert_eq!(origin, Some(RIGHT));
    let JobSpec::Transfer(transfer) = spec else {
        panic!("a transfer: {spec:?}");
    };
    assert_eq!(
        (transfer.mode, transfer.items[0].source.clone()),
        (TransferMode::Move, in_a("x.txt"))
    );

    a_drive_of_the_sidebar_goes_by_the_drive_of_its_folder(a_id);
}

/// 시스템 방식, with a dragged folder that is itself a drive of the sidebar (`docs`, mounted in
/// `a`), from `a`, on the drive that holds both panes' folders, dragged from the window `a_id`:
/// the drive is judged by the items' folder, as between panes, so a move. Another app's drag of
/// the same folder is judged by the folder's own drive, another one: a copy.
fn a_drive_of_the_sidebar_goes_by_the_drive_of_its_folder(a_id: WindowId) {
    let root = VPath::local(std::env::temp_dir()).expect("a local path");
    let drives = [
        nav::drive("디스크", &root),
        nav::drive("docs", &in_a("docs")),
    ];
    let mut one = two_panes();
    let _ = one.set_places(&drives);
    one.set_drag_default(DragDefault::System);
    one.press_row(LEFT, 0, false, false);
    let id = one.drag_id();
    let between_panes = one.drop_items(id, RIGHT_LIST);
    assert_eq!(submitted_mode(&between_panes), TransferMode::Move);

    let mut a = two_panes();
    let mut b = two_panes();
    let _ = b.set_places(&drives);
    b.set_drag_default(DragDefault::System);
    let (flight, carried) = take_off(&mut a, a_id, 0);
    assert_eq!(flight.request.sources, [in_a("docs")]);
    b.drag_in_flight(Some(&flight));
    let (done, between_windows) = b.outside_drop(
        Some(RIGHT_LIST),
        carried.clone(),
        DragMods::default(),
        Effects::ALL,
        false,
    );
    assert_eq!(done, Some(DropEffect::Move));
    assert_eq!(
        without_origin(between_panes),
        without_origin(between_windows)
    );
    b.drag_in_flight(None);
    let (_, from_another_app) = b.outside_drop(
        Some(RIGHT_LIST),
        carried,
        DragMods::default(),
        Effects::ALL,
        false,
    );
    assert_eq!(submitted_mode(&from_another_app), TransferMode::Copy);
}

#[test]
fn a_drag_from_another_window_goes_by_the_rules_of_rows_not_of_another_app() {
    let (a_id, _) = two_windows();

    // The items' own folder, which B's left pane shows too, takes nothing (DND-09).
    let mut a = two_panes();
    let mut b = two_panes();
    let (flight, carried) = take_off(&mut a, a_id, 2);
    b.drag_in_flight(Some(&flight));
    assert_eq!(
        b.outside_over(Some(LEFT_LIST), &carried, DragMods::default(), Effects::ALL),
        None
    );
    assert_eq!(
        b.outside_drop(
            Some(LEFT_LIST),
            carried,
            DragMods::default(),
            Effects::ALL,
            false
        ),
        (None, Vec::new())
    );

    // The items of the press go, whatever paths the system's drag names.
    let mut a = two_panes();
    let (flight, mut carried) = take_off(&mut a, a_id, 2);
    carried.paths = vec![path_of(&folder("c").join("z.txt").expect("a plain name"))];
    b.drag_in_flight(Some(&flight));
    let (_, effects) = b.outside_drop(
        Some(RIGHT_LIST),
        carried.clone(),
        DragMods::default(),
        Effects::ALL,
        false,
    );
    let (JobSpec::Transfer(transfer), _) = the_submit(&effects) else {
        panic!("a transfer: {effects:?}");
    };
    assert_eq!(transfer.items[0].source, in_a("x.txt"));
    // Once the drag is over (no record), the same tag is another app's drag: its paths go.
    b.drag_in_flight(None);
    let (_, effects) = b.outside_drop(
        Some(RIGHT_LIST),
        carried,
        DragMods::default(),
        Effects::ALL,
        false,
    );
    let (JobSpec::Transfer(transfer), _) = the_submit(&effects) else {
        panic!("a transfer: {effects:?}");
    };
    assert_eq!(
        transfer.items[0].source,
        folder("c").join("z.txt").expect("a plain name")
    );
}

#[test]
fn the_trash_and_the_favorites_of_another_window_take_its_rows_as_their_own_window_s() {
    let (a_id, _) = two_windows();
    // B's 휴지통 in the sidebar takes A's rows, by the rules of Delete, where another app's
    // drag is refused.
    let [my_pc, bin] = shell_places();
    let trash_row = DropSpot::Tree { tree: 0, row: 2 };
    let mut b = two_panes();
    let _ = b.set_places(&[my_pc, nav::drive("디스크", &folder("root")), bin]);
    let mut a = two_panes();
    let (flight, carried) = take_off(&mut a, a_id, 2);
    b.drag_in_flight(Some(&flight));
    assert_eq!(
        b.outside_drop(
            Some(trash_row),
            carried.clone(),
            DragMods::default(),
            Effects::ALL,
            false
        ),
        (
            None,
            vec![Effect::CheckTrash {
                folder: folder("a"),
                paths: vec![in_a("x.txt")],
            }]
        )
    );
    b.drag_in_flight(None);
    assert_eq!(
        b.outside_hover(Some(trash_row), &carried, DragMods::default(), Effects::ALL),
        Hover::Refused(crate::pick::Validity::ForeignToTrash)
    );
    b.outside_leave();

    // B's list of favorites keeps A's folder at once, as it keeps its own rows' folders: no
    // worker looks at the paths.
    let mut a = two_panes();
    let (flight, carried) = take_off(&mut a, a_id, 0);
    b.drag_in_flight(Some(&flight));
    let (done, effects) = b.outside_drop(
        Some(DropSpot::Favorites { index: None }),
        carried,
        DragMods::default(),
        Effects::ALL,
        false,
    );
    assert_eq!(done, None);
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::KeepDropped { .. })),
        "{effects:?}"
    );
    assert!(
        b.favorites()
            .iter()
            .any(|favorite| favorite.folder() == Some(in_a("docs"))),
        "{:?}",
        b.favorites()
    );
}

#[test]
fn a_drag_back_over_its_own_window_and_one_that_left_stay_as_they_were() {
    let (a_id, _) = two_windows();
    // Back over A, the window it came from: A's own drag of rows (the controller tells A of no
    // record, since the record is A's), and the pane the items are in takes nothing.
    let mut a = two_panes();
    let (_, carried) = take_off(&mut a, a_id, 2);
    let id = carried.ours.expect("the tag of A's drag");
    a.drag_in_flight(None);
    assert_eq!(a.drop_source(Some(id)), DropSource::ThisWindow);
    assert_eq!(
        a.outside_drop(
            Some(LEFT_LIST),
            carried.clone(),
            DragMods::default(),
            Effects::ALL,
            false
        ),
        (None, Vec::new())
    );

    // The drag left B without a drop: B forgets it, and a hover told again finds it anew.
    let mut a = two_panes();
    let mut b = two_panes();
    let (flight, carried) = take_off(&mut a, a_id, 2);
    let id = carried.ours.expect("the tag of A's drag");
    b.drag_in_flight(Some(&flight));
    let _ = b.outside_over(
        Some(RIGHT_LIST),
        &carried,
        DragMods::default(),
        Effects::ALL,
    );
    b.outside_leave();
    assert_eq!(b.drop_source(Some(id)), DropSource::Other);
    b.drag_in_flight(Some(&flight));
    assert_eq!(
        b.drop_source(Some(id)),
        DropSource::ThisApp { window: a_id }
    );
    // A press in B ends it there too.
    b.press_row(RIGHT, 1, false, false);
    assert_eq!(b.drop_source(Some(id)), DropSource::Other);
    // Told of a later drag (an id no drag of this test has), B takes that one instead.
    b.drag_in_flight(Some(&flight));
    let later = Flight {
        id: u64::MAX,
        ..flight
    };
    b.drag_in_flight(Some(&later));
    assert_eq!(b.drop_source(Some(id)), DropSource::Other);
    assert_eq!(
        b.drop_source(Some(u64::MAX)),
        DropSource::ThisApp { window: a_id }
    );
}
