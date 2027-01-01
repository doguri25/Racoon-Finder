//! The window of 디스크 사용량 over a main window, with folders of a disk that are really counted.

use std::fs;

use i_slint_backend_testing::{AccessibleRole, ElementHandle, ElementQuery};
use rf_core::EntryKind;
use slint::platform::{Key, WindowEvent};
use tempfile::TempDir;

use super::super::testkit::Bench;
use super::*;
use crate::i18n::{Lang, speaking};
use crate::places::{self, Place, PlaceKind};
use crate::settings::WindowPlace;
use crate::state::LEFT;

/// A main window over the folders `left` and `right` of a temporary one; `files` are ways from that, each
/// with how many bytes it has.
fn bench(files: &[(&str, usize)]) -> (Bench, TempDir) {
    i_slint_backend_testing::init_no_event_loop();
    let dir = tempfile::tempdir().expect("a temporary folder");
    let sides = ["left", "right"].map(|name| dir.path().join(name));
    for side in &sides {
        fs::create_dir(side).expect("a folder");
    }
    for (way, bytes) in files {
        let path = dir.path().join(way);
        fs::create_dir_all(path.parent().expect("a folder")).expect("the folder");
        fs::write(path, vec![b'x'; *bytes]).expect("a file");
    }
    let bench = Bench::new(dir.path(), &sides[0], &sides[1], &[], (1280.0, 800.0));
    (bench, dir)
}

fn path(dir: &TempDir, way: &str) -> VPath {
    VPath::local(dir.path().join(way)).expect("a path")
}

/// The worker's next answer, which is the last of an errand.
fn heard(bench: &Bench) -> (Ticket, Option<Answer>) {
    let heard = &bench.controller().usage.heard;
    let told = heard.recv_timeout(Duration::from_secs(20));
    told.expect("the worker goes on")
}

fn hears(bench: &Bench) {
    let (ticket, answer) = heard(bench);
    bench.controller().usage_told(ticket, answer);
    slint::platform::update_timers_and_animations();
}

/// The window, opened for the folder of the left pane, which is counted.
fn opened(bench: &Bench) -> UsageWindow {
    bench.controller().command("folder-usage");
    slint::platform::update_timers_and_animations();
    let window = bench.controller().usage.window().expect("the window");
    assert!(window.get_counting() && window.get_busy());
    hears(bench);
    assert!(!window.get_counting() && !window.get_busy());
    window
}

fn press(window: &UsageWindow, key: impl Into<SharedString>) {
    let text = key.into();
    let window = window.window();
    window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    window.dispatch_event(WindowEvent::KeyReleased { text });
    slint::platform::update_timers_and_animations();
}

fn press_with(window: &UsageWindow, with: Key, key: impl Into<SharedString>) {
    let with: SharedString = with.into();
    let text = with.clone();
    window
        .window()
        .dispatch_event(WindowEvent::KeyPressed { text });
    press(window, key);
    window
        .window()
        .dispatch_event(WindowEvent::KeyReleased { text: with });
}

/// The key of the system that counts again, and it does. `Control` is ⌘ for Slint on macOS.
fn count_again(window: &UsageWindow) {
    if cfg!(target_os = "macos") {
        press_with(window, Key::Control, "r");
    } else {
        press(window, Key::F5);
    }
    assert!(window.get_counting());
}

fn names(window: &UsageWindow) -> Vec<String> {
    window
        .get_rows()
        .iter()
        .map(|row| row.name.into())
        .collect()
}

fn tiles(window: &UsageWindow) -> Vec<String> {
    let tiles = window.get_tiles();
    tiles.iter().map(|tile| tile.name.into()).collect()
}

fn way(window: &UsageWindow) -> Vec<String> {
    window.get_way().iter().map(Into::into).collect()
}

/// The name of the line that is chosen.
fn current(window: &UsageWindow) -> String {
    let line = usize::try_from(window.get_current()).expect("a line");
    window.get_rows().row_data(line).expect("a row").name.into()
}

/// What the active pane shows.
fn pane(bench: &Bench) -> VPath {
    let state = bench.controller().state.borrow();
    let state = state.as_ref().expect("a state");
    state.panes()[LEFT].active_tab().location().clone()
}

/// The line called `title` of the menu `menu` of the main window is chosen.
fn choose(bench: &Bench, menu: &str, title: &str) {
    assert!(bench.window.invoke_app_menu_wanted(menu.into()), "{menu}");
    let level = bench.window.get_app_menu_levels().row_data(0);
    let rows = level.expect("the menu").rows;
    let at = rows.iter().position(|row| row.title == title);
    let at = i32::try_from(at.unwrap_or_else(|| panic!("no {title}"))).expect("a line");
    bench.window.invoke_app_menu_clicked(0, at);
    slint::platform::update_timers_and_animations();
}

const SHOW: &str = "디스크 사용량 보기";

/// A drive of the sidebar called `name`, which is the folder `way`.
fn drive(dir: &TempDir, name: &str, way: &str) -> Place {
    Place {
        label: name.to_owned(),
        path: path(dir, way),
        kind: PlaceKind::Drive,
        space: None,
        ejects: None,
    }
}

fn subject(bench: &Bench) -> Subject {
    let open = bench.controller().usage.open.borrow();
    open.as_ref().expect("the window").usage.subject().clone()
}

#[test]
fn a_drive_opens_it_from_its_menu() {
    let (bench, dir) = bench(&[("right/a.mp4", 3000)]);
    let [computer, trash] = places::shell_places();
    let places = [
        computer,
        drive(&dir, "USB", "right"),
        drive(&dir, "SSD", "left"),
        trash,
    ];
    bench.controller().set_places(&places);
    let tree = bench.window.get_tree();
    let row = tree.iter().position(|row| row.is_drive).expect("a drive");
    let ask = |row: usize| {
        // What the row is, is asked of the window's own controller, which a bench does not have in the list.
        let row = i32::try_from(row).expect("a row");
        bench.controller().row_menu_opens(0, row);
        choose(&bench, &format!("add-folder:0:{row}"), SHOW);
    };
    ask(row);
    let window = bench.controller().usage.window().expect("the window");
    assert!(window.window().is_visible());
    let wanted = Subject {
        folder: path(&dir, "right"),
        drive: true,
    };
    assert_eq!(subject(&bench), wanted);
    hears(&bench);
    assert_eq!(names(&window), ["a.mp4"]);
    // What the system says of a drive is said with it, as far as it says it.
    assert!(!window.get_note().is_empty());

    // Called for another drive, the window that is open counts that one.
    ask(row + 1);
    assert_eq!(subject(&bench).folder, path(&dir, "left"));
    assert!(window.get_counting());
    hears(&bench);
    assert_eq!(names(&window), Vec::<String>::new());
    assert_eq!(window.get_message(), "빈 폴더입니다");
    bench.finish();
}

#[test]
fn the_folder_opens_it_from_the_empty_part() {
    let (bench, dir) = bench(&[
        ("left/영상/a.mp4", 9000),
        ("left/문서/b.txt", 800),
        ("left/c.zip", 200),
    ]);
    choose(&bench, "blank:0", SHOW);
    let window = bench.controller().usage.window().expect("the window");
    assert_eq!(subject(&bench).folder, path(&dir, "left"));
    assert_eq!(window.get_message(), "세는 중입니다");
    assert!(window.get_stage().starts_with("세는 중…"));
    hears(&bench);
    assert_eq!(window.get_message(), "");
    assert_eq!(way(&window), ["left"]);
    assert_eq!(names(&window), ["영상", "문서", "c.zip"]);
    assert_eq!(tiles(&window), ["영상", "문서", "c.zip"]);
    assert!(window.get_window_title().starts_with("디스크 사용량: left"));
    let row = window.get_rows().row_data(0).expect("a row");
    assert!(row.folder);
    assert_eq!(
        (
            row.share.as_str(),
            row.kind_name.as_str(),
            row.icon.as_str()
        ),
        ("90%", "동영상", "folder")
    );
    // What the colors say is said in words too.
    let legend: Vec<String> = window
        .get_legend()
        .iter()
        .map(|it| it.name.into())
        .collect();
    assert_eq!(legend, ["동영상", "문서", "압축 파일"]);
    bench.finish();
}

#[test]
fn a_click_on_a_folder_enters_and_on_a_file_chooses() {
    let (bench, _dir) = bench(&[("left/in/deep/x", 500), ("left/in/y", 300), ("left/z", 100)]);
    let window = opened(&bench);
    assert_eq!(current(&window), "in");
    window.invoke_tile_pressed(1);
    assert_eq!((current(&window).as_str(), window.get_busy()), ("z", false));
    window.invoke_tile_pressed(0);
    assert!(window.get_busy() && window.get_can_up());
    assert_eq!(names(&window), ["in", "z"], "what shows stays meanwhile");
    hears(&bench);
    assert_eq!(way(&window), ["left", "in"]);
    assert_eq!(names(&window), ["deep", "y"]);
    // In the list a click chooses, and a double click enters.
    window.invoke_row_pressed(1);
    assert_eq!((current(&window).as_str(), window.get_busy()), ("y", false));
    window.invoke_row_opened(0);
    hears(&bench);
    assert_eq!(way(&window), ["left", "in", "deep"]);
    window.invoke_way_chosen(0);
    assert_eq!(way(&window), ["left"]);
    assert_eq!(current(&window), "in");
    assert!(!window.get_can_up());
    bench.finish();
}

#[test]
fn the_keys_go_through_the_list() {
    let (bench, _dir) = bench(&[("left/in/x", 500), ("left/y", 300), ("left/z", 100)]);
    let window = opened(&bench);
    press(&window, Key::DownArrow);
    press(&window, Key::DownArrow);
    press(&window, Key::DownArrow);
    assert_eq!(current(&window), "z");
    press(&window, Key::UpArrow);
    assert_eq!(current(&window), "y");
    press(&window, Key::Home);
    assert_eq!(current(&window), "in");
    press(&window, Key::End);
    assert_eq!(current(&window), "z");
    press(&window, Key::Home);
    let back = |window: &UsageWindow, key: &dyn Fn()| {
        press(window, Key::Return);
        assert!(window.get_busy());
        hears(&bench);
        assert_eq!(names(window), ["x"]);
        key();
        assert_eq!(names(window), ["in", "y", "z"]);
        assert_eq!(current(window), "in");
    };
    back(&window, &|| press(&window, Key::Backspace));
    // The key that goes up in the panes; `control` is ⌘ for Slint on macOS.
    let with = if cfg!(target_os = "macos") {
        Key::Control
    } else {
        Key::Alt
    };
    back(&window, &|| press_with(&window, with, Key::UpArrow));
    // Above what is counted there is nothing.
    press(&window, Key::Backspace);
    assert_eq!(way(&window), ["left"]);
    count_again(&window);
    hears(&bench);
    // Nothing is deleted from here.
    press(&window, Key::Delete);
    assert_eq!(names(&window), ["in", "y", "z"]);
    let done = bench.controller().jobs.engine().undo_history();
    assert!(done.last().is_none());
    press(&window, Key::Escape);
    assert!(bench.controller().usage.window().is_none());
    assert!(!window.window().is_visible());
    bench.finish();
}

#[test]
fn show_in_pane_selects_it_there() {
    let (bench, dir) = bench(&[("left/in/x", 500), ("left/in/y", 300)]);
    let window = opened(&bench);
    press(&window, Key::Return);
    hears(&bench);
    // From the menu of a line, which has that alone.
    window.invoke_menu_asked(1, 300.0, 200.0);
    assert_eq!(current(&window), "y");
    assert_eq!(window.get_show_title(), "패널에서 보기");
    press(&window, Key::Return);
    assert_eq!(pane(&bench), path(&dir, "left/in"));
    let generation = {
        let state = bench.controller().state.borrow();
        let state = state.as_ref().expect("a state");
        state.panes()[LEFT].active_tab().generation()
    };
    let entry = |name| rf_core::Entry::new(name, EntryKind::File);
    bench.controller().update(|state| {
        state.loaded(crate::loader::LoadEvent::Listed {
            generation,
            entries: vec![entry("x"), entry("y")],
        })
    });
    let rows = bench.window.get_left_pane().rows;
    let chosen: Vec<String> = rows
        .iter()
        .filter(|row| row.selected)
        .map(|row| row.name.into())
        .collect();
    assert_eq!(chosen, ["y"]);
    assert!(bench.controller().usage.window().is_some(), "it stays open");
    // The button, and Enter on a file.
    bench
        .controller()
        .update(|state| state.go_to(path(&dir, "right")));
    window.invoke_act(UsageAct::Show);
    assert_eq!(pane(&bench), path(&dir, "left/in"));
    bench
        .controller()
        .update(|state| state.go_to(path(&dir, "right")));
    press(&window, Key::Return);
    assert_eq!(pane(&bench), path(&dir, "left/in"));
    bench.finish();
}

#[test]
fn an_eject_closes_it() {
    let (bench, dir) = bench(&[("left/a", 10)]);
    let window = opened(&bench);
    bench.controller().let_go_of(&[path(&dir, "right")]);
    assert!(bench.controller().usage.window().is_some());
    count_again(&window);
    bench.controller().let_go_of(&[path(&dir, "left")]);
    assert!(bench.controller().usage.window().is_none());
    assert!(!window.window().is_visible());
    bench.finish();
}

/// The disk goes only once the worker reads nothing there any more.
#[test]
fn what_the_worker_reads_is_known_to_an_eject() {
    let (bench, dir) = bench(&[("left/a", 10)]);
    let roots = [path(&dir, "left")];
    let on = |roots: &[VPath]| all_reads().iter().any(|reads| reads.is_on(roots));
    assert!(!on(&roots));
    let reads = &bench.controller().usage.workers.reads;
    let reading = reads.begin((1, 1), vec![path(&dir, "left/in")]);
    assert!(on(&roots));
    assert!(!on(&[path(&dir, "right")]));
    drop(reading);
    assert!(!on(&roots));
    bench.finish();
}

/// The folder may be there by way of a link, which only the worker finds out.
#[test]
fn an_eject_closes_it_by_what_a_link_leads_to() {
    let (bench, dir) = bench(&[("left/a", 10)]);
    let window = opened(&bench);
    count_again(&window);
    let real = || Some(Answer::At(path(&dir, "stick/photos")));
    bench.controller().usage_told((1, 2), real());
    bench.controller().let_go_of(&[path(&dir, "card")]);
    assert!(bench.controller().usage.window().is_some());
    bench.controller().let_go_of(&[path(&dir, "stick")]);
    assert!(bench.controller().usage.window().is_none());
    assert!(!window.window().is_visible());
    bench.finish();
}

/// The disk may be on its way out by then, and every window have let go of it.
#[test]
fn it_does_not_stay_for_a_link_to_a_disk_that_goes() {
    let (bench, dir) = bench(&[("left/a", 10)]);
    let going = bench
        .controller()
        .ejects
        .begin(&[path(&dir, "stick")], "USB");
    assert!(going.is_some());
    bench.controller().command("folder-usage");
    let tell = |way: &str| {
        let real = Some(Answer::At(path(&dir, way)));
        bench.controller().usage_told((1, 1), real);
    };
    tell("card/photos");
    assert!(bench.controller().usage.window().is_some());
    tell("stick/photos");
    assert!(bench.controller().usage.window().is_none());
    slint::platform::update_timers_and_animations();
    let said = words::eject_under_way();
    let notice = ElementHandle::find_by_accessible_label(&bench.window, said).next();
    assert!(notice.is_some(), "it says why");
    bench.finish();
}

/// A drive that is pulled out without a word is gone too.
#[test]
fn it_closes_when_its_drive_is_there_no_more() {
    let (bench, dir) = bench(&[("left/a", 10)]);
    let (one, other) = (drive(&dir, "USB", "left"), drive(&dir, "SSD", "right"));
    bench.controller().set_places(&[one, other.clone()]);
    opened(&bench);
    bench.controller().set_places(&[other]);
    assert!(bench.controller().usage.window().is_none());
    bench.finish();
}

#[test]
fn it_closes_with_the_main_window() {
    let (bench, _dir) = bench(&[("left/a", 10)]);
    let window = opened(&bench);
    count_again(&window);
    bench.controller().hide_window();
    assert!(bench.controller().usage.window().is_none());
    assert!(!window.window().is_visible());
    // What the worker tells then is told to nobody.
    bench.controller().usage_told((1, 2), None);
    bench.finish();
}

#[test]
fn what_an_older_window_counted_is_not_shown_in_the_next() {
    let (bench, _dir) = bench(&[("left/a", 10)]);
    bench.controller().command("folder-usage");
    let (ticket, answer) = heard(&bench);
    bench.controller().close_usage();
    bench.controller().command("folder-usage");
    let window = bench.controller().usage.window().expect("the window");
    bench.controller().usage_told(ticket, answer);
    assert!(window.get_counting(), "its own count goes on");
    assert_eq!(names(&window), Vec::<String>::new());
    hears(&bench);
    assert_eq!(names(&window), ["a"]);
    bench.finish();
}

#[test]
fn its_place_is_kept() {
    let (bench, _dir) = bench(&[("left/a", 10)]);
    let window = opened(&bench);
    let controller = bench.controller();
    window.window().set_size(slint::PhysicalSize::new(900, 640));
    controller.viewer_moved(window.window(), &controller.usage.kept, (30, 40));
    controller.viewer_resized(
        window.window(),
        &controller.usage.kept,
        slint::LogicalSize::new(900.0, 640.0),
    );
    let kept = controller.snapshot().expect("the settings").0;
    let wanted = WindowPlace::new(Some((30, 40)), (900, 640));
    assert_eq!(kept.usage_window, Some(wanted));
    // It opens there again.
    controller.close_usage();
    let window = opened(&bench);
    let size = window.window().size();
    let scale = window.window().scale_factor();
    let size = size.to_logical(scale);
    assert_eq!((size.width.round(), size.height.round()), (900.0, 640.0));
    bench.finish();
}

#[test]
fn it_speaks_the_new_language_at_once() {
    let (bench, _dir) = bench(&[("left/in/a.mp4", 900), ("left/b.txt", 10)]);
    let window = opened(&bench);
    press(&window, Key::DownArrow);
    let before = window.get_rows().row_data(0).expect("a row");
    assert_eq!(before.kind_name, "동영상");
    speaking(Lang::En, || says_it_in_english(&bench, &window));
    assert_eq!(current(&window), "b.txt");
    bench.finish();
}

fn says_it_in_english(bench: &Bench, window: &UsageWindow) {
    bench.controller().reword();
    assert_eq!(window.get_show_title(), "Show in Pane");
    assert!(window.get_window_title().starts_with("Disk Usage: left"));
    assert!(window.get_sum().starts_with("910 bytes"));
    let kinds: Vec<String> = window
        .get_rows()
        .iter()
        .map(|it| it.kind_name.into())
        .collect();
    assert_eq!(kinds, ["Videos", "Documents"]);
    let legend: Vec<String> = window
        .get_legend()
        .iter()
        .map(|it| it.name.into())
        .collect();
    assert_eq!(legend, kinds);
    assert!(
        window
            .get_tiles()
            .iter()
            .all(|tile| kinds.contains(&tile.kind_name.into()))
    );
    assert_eq!(
        window.global::<crate::Tr<'_>>().get_usage_again(),
        "Count Again"
    );
}

/// A screen reader reads the list, and no tile beside it.
#[test]
fn every_tile_has_a_name_for_the_screen_reader() {
    let (bench, _dir) = bench(&[("left/in/a.mp4", 900), ("left/b.txt", 300)]);
    let window = opened(&bench);
    window.show().expect("the window shows");
    let spoken: Vec<String> = window
        .get_rows()
        .iter()
        .map(|it| it.spoken.into())
        .collect();
    assert!(
        spoken[0].starts_with("in 폴더, 900 바이트, 75%"),
        "{spoken:?}"
    );
    for (tile, said) in window.get_tiles().iter().zip(&spoken) {
        assert_eq!(tile.tip, said.as_str(), "the pointer says the same");
    }
    for said in &spoken {
        let places = ElementHandle::find_by_accessible_label(&window, said);
        let lines: Vec<_> = places.collect();
        let is_line = |it: &ElementHandle| it.accessible_role() == Some(AccessibleRole::ListItem);
        assert!(!lines.is_empty() && lines.iter().all(is_line), "{said}");
    }
    let reads = ElementQuery::from_root(&window).match_inherits("TileView");
    assert_eq!(reads.find_all().len(), 2);
    assert!(
        reads
            .find_all()
            .iter()
            .all(|tile| tile.accessible_role() == Some(AccessibleRole::None))
    );
    bench.finish();
}

/// A name may have a line break, or characters that no one sees: it is one line, and another file stays
/// another one.
#[cfg(unix)]
#[test]
fn a_name_in_two_lines_shows_in_one() {
    let (bench, _dir) = bench(&[("left/a\nb\u{7}c", 900), ("left/שלום עולם.txt", 300)]);
    let window = opened(&bench);
    assert_eq!(names(&window), ["a b c", "שלום עולם.txt"]);
    assert_eq!(tiles(&window)[0], "a b c");
    let row = window.get_rows().row_data(0).expect("a row");
    assert!(!row.spoken.contains(char::is_control));
    bench.finish();
}

/// What changed in a pane is said, whatever is above it or beside it.
#[test]
fn what_has_changed_is_said() {
    let (bench, dir) = bench(&[("left/in/x", 500), ("left/y", 300)]);
    let window = opened(&bench);
    let tell = |ways: &[&str]| {
        let items: Vec<VPath> = ways.iter().map(|way| path(&dir, way)).collect();
        bench.controller().sums_touched(items);
    };
    tell(&["right/a", "leftover"]);
    assert!(!window.get_changed_since());
    tell(&["left/in/x"]);
    assert!(window.get_changed_since());
    assert!(window.get_note().contains("내용이 바뀌었습니다"));
    fs::remove_dir_all(dir.path().join("left/in")).expect("removed");
    window.invoke_act(UsageAct::Again);
    hears(&bench);
    assert!(!window.get_changed_since());
    assert_eq!(names(&window), ["y"]);
    // The folder itself goes with the one it is in.
    tell(&[""]);
    assert!(window.get_changed_since());
    bench.finish();
}

/// A folder may be gone by the time it is entered.
#[test]
fn a_folder_that_vanished_says_so() {
    let (bench, dir) = bench(&[("left/in/x", 500), ("left/y", 300)]);
    let window = opened(&bench);
    fs::remove_dir_all(dir.path().join("left/in")).expect("removed");
    window.invoke_tile_pressed(0);
    hears(&bench);
    assert_eq!(way(&window), ["left", "in"]);
    let says = window.get_message();
    assert!(says.starts_with("이 폴더를 읽지 못했습니다"), "{says}");
    assert_eq!((window.get_current(), tiles(&window).len()), (-1, 0));
    press(&window, Key::Backspace);
    assert_eq!(names(&window), ["in", "y"]);
    bench.finish();
}

/// In and out faster than the worker answers.
#[test]
fn what_comes_late_is_not_entered() {
    let (bench, _dir) = bench(&[("left/in/x", 500), ("left/y", 300)]);
    let window = opened(&bench);
    press(&window, Key::Return);
    press(&window, Key::Backspace);
    assert!(!window.get_busy());
    press(&window, Key::Return);
    assert!(window.get_busy());
    // The first may be done all the same: it is not the one that is waited for.
    while window.get_busy() {
        hears(&bench);
    }
    assert_eq!(way(&window), ["left", "in"]);
    bench.finish();
}

/// Stopped, the button counts again, and what was stopped is said.
#[test]
fn a_count_is_stopped() {
    let (bench, _dir) = bench(&[("left/a", 10)]);
    bench.controller().command("folder-usage");
    let window = bench.controller().usage.window().expect("the window");
    window.invoke_act(UsageAct::Stop);
    assert!(!window.get_busy());
    assert_eq!(window.get_message(), "세기를 중지했습니다");
    assert_eq!(window.get_ended(), "", "it is said once");
    window.invoke_act(UsageAct::Again);
    while window.get_busy() {
        hears(&bench);
    }
    assert_eq!(names(&window), ["a"]);
    bench.finish();
}

/// The list may become shorter and longer, and its last line be one of its own.
#[test]
fn the_lines_are_as_they_were_shown() {
    let (bench, _dir) = bench(&[("left/a", 3), ("left/b", 2)]);
    opened(&bench);
    let rows = {
        let open = bench.controller().usage.open.borrow();
        open.as_ref().expect("the window").usage.rows().to_vec()
    };
    bench.finish();
    let lines = Lines::default();
    let rest = |items| Rest { items, bytes: 7 };
    lines.show(&rows, rest(0));
    assert_eq!(lines.row_count(), 2);
    assert!(lines.are(&rows, rest(0)) && !lines.are(&rows[..1], rest(0)));
    lines.show(&rows[..1], rest(4));
    assert_eq!(lines.row_count(), 2);
    let last = lines.row_data(1).expect("the last line");
    assert!(last.rest && last.name == "그 밖 4개" && last.size == "7 바이트");
    assert!(lines.row_data(2).is_none());
    lines.show(&[], rest(0));
    assert_eq!(lines.row_count(), 0);
}

/// Out of the tile that was entered, and back into it.
#[test]
fn the_picture_comes_from_the_tile_that_was_entered() {
    let (bench, _dir) = bench(&[("left/in/x", 500), ("left/y", 500)]);
    let window = opened(&bench);
    let tile = window.get_tiles().row_data(0).expect("a tile");
    let before = {
        let mut open = bench.controller().usage.open.borrow_mut();
        open.as_mut().and_then(|open| open.drawn.take())
    };
    let before = before.expect("a picture");
    let first = before.tiles[0];
    assert!((first.x - tile.x).abs() < 1.0);
    window.invoke_tile_pressed(0);
    hears(&bench);
    let mut open = bench.controller().usage.open.borrow_mut();
    let open = open.as_mut().expect("the window");
    let (width, height) = (before.width, before.height);
    let tiles = open.usage.tiles(width, height);
    let from = comes_from(&before, &tiles, &open.usage, width, height).expect("it was entered");
    assert!(is_same(from[2], first.width) && is_same(from[3], first.height));
    // Back: the folder that was left is as large as the window, in the middle of it.
    let inside = open.drawn.take().expect("a picture");
    open.usage.act(Do::Up);
    let tiles = open.usage.tiles(width, height);
    let from = comes_from(&inside, &tiles, &open.usage, width, height).expect("it was left");
    assert!(from[2] > width || from[3] > height);
    assert!(from[2] <= width * MOST_LARGER && from[3] <= height * MOST_LARGER);
    // Counted again, the folder that shows is the same one: it comes from nowhere.
    let here = Drawn {
        folder: open.usage.folder().clone(),
        levels: open.usage.way().len(),
        ..before
    };
    assert!(comes_from(&here, &tiles, &open.usage, width, height).is_none());
}
