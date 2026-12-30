//! The window that finds duplicate files over a main window, with folders of a disk that are really
//! looked through. No file goes to the trash here: that is the system's.

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use rf_jobs::{JobId, JobSpec, Progress, Totals, UndoRecord};
use slint::SharedString;
use slint::platform::{Key, WindowEvent};
use tempfile::TempDir;

use super::super::testkit::Bench;
use super::*;
use crate::settings::WindowPlace;
use crate::state::LEFT;

/// A main window over the folders `left` and `right` of a temporary one; `files` are ways from that, each
/// with what is in the file.
fn bench(files: &[(&str, &str)]) -> (Bench, TempDir) {
    i_slint_backend_testing::init_no_event_loop();
    let dir = tempfile::tempdir().expect("a temporary folder");
    let sides = ["left", "right"].map(|name| dir.path().join(name));
    for side in &sides {
        fs::create_dir(side).expect("a folder");
    }
    for (way, text) in files {
        let path = dir.path().join(way);
        fs::create_dir_all(path.parent().expect("a folder")).expect("the folder");
        fs::write(path, text).expect("a file");
    }
    let bench = Bench::new(dir.path(), &sides[0], &sides[1], &[], (1280.0, 800.0));
    (bench, dir)
}

fn path(dir: &TempDir, way: &str) -> VPath {
    VPath::local(dir.path().join(Path::new(way))).expect("a path")
}

/// The worker's next answer is told.
fn hears(bench: &Bench) {
    let heard = &bench.controller().dups.heard;
    let told = heard.recv_timeout(Duration::from_secs(20));
    let (number, answer) = told.expect("the worker goes on");
    bench.controller().dups_told(number, answer);
    slint::platform::update_timers_and_animations();
}

/// The window, opened for the folder of the left pane.
fn opened(bench: &Bench) -> DupsWindow {
    bench.controller().command("find-dups");
    slint::platform::update_timers_and_animations();
    bench.controller().dups.window().expect("the window")
}

/// The search ends.
fn searched(bench: &Bench, window: &DupsWindow) {
    window.invoke_act(DupsAct::Find);
    assert!(window.get_finding() && window.get_busy() && window.get_can_stop());
    hears(bench);
    assert!(!window.get_finding() && !window.get_busy());
}

fn press(window: &DupsWindow, key: impl Into<SharedString>) {
    let text = key.into();
    let window = window.window();
    window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    window.dispatch_event(WindowEvent::KeyReleased { text });
    slint::platform::update_timers_and_animations();
}

/// The lines, `-` before what goes, with the last part of where each file is.
fn rows(window: &DupsWindow) -> Vec<String> {
    let line = |row: DupsRow| {
        if row.head {
            return row.name.to_string();
        }
        let goes = if row.going == 1 { "-" } else { "" };
        let place = row.place.to_string();
        let folder = place.rsplit(['/', '\\']).next().unwrap_or_default();
        format!("{goes}{folder}/{}", row.name)
    };
    window.get_rows().iter().map(line).collect()
}

fn titles(window: &DupsWindow) -> Vec<String> {
    let choices = window.get_choices();
    choices.iter().map(|choice| choice.title.into()).collect()
}

/// The menu `menu` opens and the line called `title` is chosen.
fn choose(window: &DupsWindow, menu: DupsMenu, title: &str) {
    window.invoke_menu_asked(menu, -1, 20.0, 20.0);
    let at = titles(window).iter().position(|one| one == title);
    let at = at.unwrap_or_else(|| panic!("no {title} in {:?}", titles(window)));
    window.invoke_choice_made(i32::try_from(at).expect("a line"));
}

/// The job that the window waits for.
fn running(bench: &Bench) -> JobId {
    let open = bench.controller().dups.open.borrow();
    let dups = open.as_ref().expect("the window").dups.borrow();
    match dups.now() {
        Now::Working { job: Some(id), .. } => *id,
        now => panic!("no job: {now:?}"),
    }
}

/// The job of the window ended, as the engine tells of it once it did.
fn job_ends(bench: &Bench) -> UndoRecord {
    let controller = bench.controller();
    let until = Instant::now() + Duration::from_secs(20);
    let record = loop {
        if let Some(record) = controller.jobs.engine().undo_history().last() {
            break record.clone();
        }
        assert!(Instant::now() < until, "the job goes on");
        std::thread::sleep(Duration::from_millis(5));
    };
    let id = running(bench);
    let spec = JobSpec::RestoreFromTrash { items: Vec::new() };
    let mut report = JobReport::new(id, &spec);
    report.outcome = rf_jobs::Outcome::Completed;
    report.undo = Some(record.clone());
    controller.job_event(JobEvent::Finished {
        id,
        report: Arc::new(report),
    });
    slint::platform::update_timers_and_animations();
    record
}

#[test]
fn files_alike_are_found_chosen_and_gathered_in_a_folder() {
    let (bench, dir) = bench(&[
        ("left/one.txt", "alike"),
        ("left/in/two.txt", "alike"),
        ("left/other.txt", "not it"),
        ("right/one.txt", "alike"),
    ]);
    let window = opened(&bench);
    assert!(window.window().is_visible() && window.get_can_find());
    assert_eq!(window.get_folders().row_count(), 1);
    assert_eq!(window.get_least(), "빈 파일 빼기");
    assert!(window.get_message().starts_with("찾기를 누르면"));
    searched(&bench, &window);
    assert_eq!(
        rows(&window),
        [
            "2개 · 하나에 5 바이트 · 5 바이트 줄일 수 있음",
            "in/two.txt",
            "left/one.txt"
        ]
    );
    let row = window.get_rows().row_data(2).expect("a row");
    assert_eq!(
        (row.icon.as_str(), row.size.as_str()),
        ("document", "5 바이트")
    );
    assert!(!row.time.is_empty() && row.spoken.contains("5 바이트"));
    assert_eq!(
        window.get_foot(),
        "묶음 1개, 파일 2개 · 5 바이트 줄일 수 있음"
    );
    assert!(window.get_can_pick() && !window.get_can_act());

    // One folder alone holds them all: it is no rule.
    window.invoke_menu_asked(DupsMenu::Pick, -1, 20.0, 20.0);
    assert_eq!(
        titles(&window),
        [
            "가장 오래된 것만 남기기",
            "가장 최근 것만 남기기",
            "경로가 가장 짧은 것만 남기기",
            "고른 것 모두 풀기"
        ]
    );
    choose(&window, DupsMenu::Pick, "경로가 가장 짧은 것만 남기기");
    assert_eq!(rows(&window)[1..], ["-in/two.txt", "left/one.txt"]);
    assert_eq!(window.get_note(), "1개를 골랐습니다");
    assert_eq!(window.get_foot(), "1개 고름 · 5 바이트");
    choose(&window, DupsMenu::Move, "right");
    assert!(window.get_asks() && !window.get_can_act());
    let question = window.get_question();
    // How much of its place there is room for is by how long that is.
    let title = question.title;
    assert!(title.starts_with("1개(5 바이트)를 ‘"), "{title}");
    assert!(title.ends_with("right’ 폴더로 옮길까요?"), "{title}");
    assert_eq!(question.ok_text, "옮기기");
    window.invoke_answered(true);
    assert_eq!(window.get_foot(), "할 일을 모으는 중…");
    hears(&bench);
    assert_eq!(window.get_foot(), "옮기는 중… 0%");
    let progress = Progress {
        done: Totals {
            files: 1,
            dirs: 0,
            bytes: 1,
        },
        total: Totals {
            files: 1,
            dirs: 0,
            bytes: 4,
        },
        ..Progress::default()
    };
    let id = running(&bench);
    bench
        .controller()
        .job_event(JobEvent::Progress { id, progress });
    assert_eq!(window.get_foot(), "옮기는 중… 25%");
    job_ends(&bench);
    assert!(dir.path().join("right/two.txt").exists());
    assert_eq!(window.get_note(), "모두 처리했습니다");
    assert_eq!(window.get_message(), "남은 중복 파일이 없습니다");
    assert_eq!(rows(&window), Vec::<String>::new());
}

#[test]
fn the_keys_choose_and_the_active_pane_shows_the_file() {
    let (bench, dir) = bench(&[("left/a/x", "same"), ("left/b/x", "same")]);
    let window = opened(&bench);
    searched(&bench, &window);
    window.show().expect("the window shows");
    press(&window, Key::DownArrow);
    press(&window, Key::Space);
    assert_eq!(rows(&window)[1..], ["-a/x", "b/x"]);
    press(&window, Key::DownArrow);
    press(&window, Key::Space);
    assert_eq!(rows(&window)[1..], ["-a/x", "b/x"]);
    assert_eq!(window.get_note(), "묶음마다 하나는 남겨야 합니다");
    // The menu of the line says what it does now, and shows the keys.
    window.invoke_menu_asked(DupsMenu::Line, 1, 20.0, 20.0);
    assert_eq!(
        titles(&window),
        ["고르기 풀기", "묶음에서 이것만 남기기", "패널에서 보기"]
    );
    press(&window, Key::DownArrow);
    press(&window, Key::Return);
    assert_eq!(rows(&window)[1..], ["a/x", "-b/x"]);
    window.invoke_row_opened(2);
    let state = bench.controller().state.borrow();
    let shown = state.as_ref().map(|state| {
        let tab = state.panes()[LEFT].active_tab();
        tab.location().clone()
    });
    assert_eq!(shown, Some(path(&dir, "left/b")));
    drop(state);
    press(&window, Key::Escape);
    assert!(bench.controller().dups.window().is_none());
}

#[test]
fn an_open_window_takes_more_folders_and_other_terms() {
    let (bench, dir) = bench(&[("left/a", "one"), ("right/A", "two"), ("right/b", "one")]);
    let window = opened(&bench);
    searched(&bench, &window);
    assert_eq!(window.get_message(), "같은 파일이 없습니다");
    // The folder is among those the panes show; the one that is there is not offered again.
    choose(&window, DupsMenu::Add, "right");
    window.invoke_menu_asked(DupsMenu::Add, -1, 20.0, 20.0);
    assert!(!titles(&window).contains(&"left".to_owned()));
    let folders = vec![path(&dir, "left"), path(&dir, "right")];
    assert_eq!(bench.controller().dups.folders(), folders);
    assert!(window.get_outdated());
    searched(&bench, &window);
    assert!(!window.get_outdated());
    assert_eq!(rows(&window)[1..], ["left/a", "right/b"]);
    choose(&window, DupsMenu::Pick, "‘right’에 있는 것만 남기기");
    assert_eq!(rows(&window)[1..], ["-left/a", "right/b"]);
    window.invoke_by_chosen(2);
    choose(&window, DupsMenu::Least, "빈 파일도 찾기");
    window.invoke_act(DupsAct::Everything);
    assert_eq!((window.get_by(), window.get_everything()), (2, true));
    // Files are not compared then, and none becomes a hard link.
    searched(&bench, &window);
    assert_eq!(rows(&window), ["a · 2개", "left/a", "right/A"]);
    window.invoke_folder_removed(0);
    assert_eq!(bench.controller().dups.folders(), folders[1..]);
    // The command for a folder that is not looked in adds it to those of the window that is open.
    bench.controller().command("find-dups");
    assert_eq!(bench.controller().dups.folders().len(), 2);
}

/// An original and its backup are often called the same.
#[test]
fn the_rules_for_two_folders_of_one_name_differ() {
    let (bench, dir) = bench(&[
        ("left/Photos/a.jpg", "alike"),
        ("right/backup/Photos/a.jpg", "alike"),
    ]);
    let window = opened(&bench);
    let folders = ["left/Photos", "right/backup/Photos"].map(|way| path(&dir, way));
    bench.controller().change_dups_only(|dups| {
        dups.remove(0);
        dups.add(folders.to_vec());
    });
    searched(&bench, &window);
    window.invoke_menu_asked(DupsMenu::Pick, -1, 20.0, 20.0);
    let choices = window.get_choices();
    let said: Vec<_> = choices.iter().skip(3).take(2).collect();
    assert_eq!(said[0].title, said[1].title);
    let ends = ["left", "backup"];
    for (said, end) in said.iter().zip(ends) {
        assert!(said.keys.ends_with(end), "{said:?}");
    }
    window.invoke_choice_made(3);
    assert_eq!(rows(&window)[1..], ["Photos/a.jpg", "-Photos/a.jpg"]);
    // So does the question before a move.
    choose(&window, DupsMenu::Move, "left");
    let asks = window.get_question().title;
    let sep = std::path::MAIN_SEPARATOR;
    assert!(asks.contains(&format!("{sep}left’")), "{asks}");
}

/// A folder may be chosen by a link as well as with the one it is in: its files are found once, by one of
/// the ways, and a rule goes by that.
#[cfg(unix)]
#[test]
fn a_rule_holds_for_a_folder_that_was_chosen_by_a_link() {
    let (bench, dir) = bench(&[("left/a", "alike"), ("left/in/a", "alike")]);
    let link = dir.path().join("right/link");
    std::os::unix::fs::symlink(dir.path().join("left/in"), link).expect("a link");
    let window = opened(&bench);
    bench
        .controller()
        .change_dups_only(|dups| dups.add(vec![path(&dir, "right/link")]));
    searched(&bench, &window);
    assert_eq!(rows(&window)[1..].len(), 2);
    choose(&window, DupsMenu::Pick, "‘link’에 있는 것만 남기기");
    let going: Vec<_> = rows(&window)
        .into_iter()
        .filter(|row| row.starts_with('-'))
        .collect();
    assert_eq!(going, ["-left/a"]);
}

/// Once the table is there the keys are for it: Space chooses, and does not search once more.
#[test]
fn the_table_gets_the_keys_when_the_search_ends() {
    let (bench, _dir) = bench(&[("left/a", "x"), ("left/b", "x")]);
    let window = opened(&bench);
    window.show().expect("the window shows");
    searched(&bench, &window);
    press(&window, Key::Space);
    assert!(!window.get_finding());
    assert_eq!(rows(&window)[1..], ["left/a", "-left/b"]);
}

/// A disk with a folder of the window can be ejected, and so the window reads nothing of it.
#[test]
fn the_window_closes_when_the_disk_of_a_folder_is_ejected() {
    let (bench, dir) = bench(&[("left/a", "x")]);
    let window = opened(&bench);
    bench.controller().let_go_of(&[path(&dir, "right")]);
    assert!(bench.controller().dups.window().is_some());
    bench.controller().let_go_of(&[path(&dir, "left")]);
    assert!(bench.controller().dups.window().is_none());
    assert!(!window.window().is_visible());
}

/// After a job the line of the keys may be far from where it was, and still shows.
#[test]
fn the_line_of_the_keys_shows_after_a_job() {
    let files: Vec<(String, String)> = (0..120)
        .flat_map(|n| ["left/a", "left/b"].map(|at| (format!("{at}/{n:03}"), format!("{n:03}"))))
        .collect();
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(way, text)| (way.as_str(), text.as_str()))
        .collect();
    let (bench, dir) = bench(&files);
    let window = opened(&bench);
    window.show().expect("the window shows");
    searched(&bench, &window);
    // Its line goes up by as many as went before it.
    window.invoke_row_pressed(200, false);
    window.invoke_show_line(200);
    let shows = |window: &DupsWindow| {
        let row = window
            .get_rows()
            .row_data(usize::try_from(window.get_current()).expect("a line"));
        let name = row.expect("a row").name;
        ElementHandle::find_by_accessible_label(window, &name).any(|row| {
            let (y, height) = (row.absolute_position().y, row.size().height);
            let is_row = row.accessible_role() == Some(AccessibleRole::ListItem);
            is_row && row.size().width > 1.0 && y > 100.0 && y + height < 700.0
        })
    };
    assert!(shows(&window));
    let items = (0..50).map(|n| path(&dir, &format!("left/a/{n:03}")));
    let items = items.map(|original| rf_jobs::TrashedItem {
        original,
        location: None,
        stamp: None,
    });
    let spec = JobSpec::RestoreFromTrash { items: Vec::new() };
    let mut report = JobReport::new(JobId(77), &spec);
    report.undo = Some(UndoRecord::Trashed {
        items: items.collect(),
    });
    bench.controller().dups_job_ended(&report);
    slint::platform::update_timers_and_animations();
    assert_eq!(window.get_current(), 50);
    assert!(shows(&window));
}

/// The first of two searches may end after the second began.
#[test]
fn what_an_older_search_found_is_not_taken_for_the_next() {
    let (bench, _dir) = bench(&[("left/a", "x"), ("left/b", "x")]);
    let window = opened(&bench);
    window.invoke_act(DupsAct::Find);
    let first = bench.controller().dups.errand.get();
    window.invoke_act(DupsAct::Stop);
    window.invoke_act(DupsAct::Find);
    let empty = Table::new(
        rf_sync::dups::Dups {
            groups: Vec::new(),
            folders: Vec::new(),
            missed: rf_sync::dups::Missed::default(),
            files: 0,
        },
        By::Content,
        &|_| true,
    );
    let late = Answer::Table(Box::new(Ok(empty)));
    bench.controller().dups_told(first, Some(late));
    assert!(window.get_finding(), "the second one goes on");
    // Closed, it takes nothing either.
    let second = bench.controller().dups.errand.get();
    bench.controller().close_dups();
    assert_ne!(bench.controller().dups.errand.get(), second);
}

#[test]
fn the_preview_shows_the_file_the_keys_are_on() {
    let (bench, _dir) = bench(&[("left/a.txt", "some text"), ("left/b.txt", "some text")]);
    let window = opened(&bench);
    searched(&bench, &window);
    assert!(window.get_roomy());
    let made = &bench.controller().dups.made;
    let made = made
        .recv_timeout(Duration::from_secs(20))
        .expect("a preview");
    bench.controller().dup_previewed(made);
    let view = window.get_preview();
    assert_eq!((view.name.as_str(), view.lines.row_count()), ("a.txt", 1));
}

#[test]
fn a_search_is_stopped_and_what_comes_late_is_not_shown() {
    let (bench, _dir) = bench(&[("left/a", "x"), ("left/b", "x")]);
    let window = opened(&bench);
    window.invoke_act(DupsAct::Find);
    window.invoke_act(DupsAct::Stop);
    assert_eq!(window.get_message(), "찾기를 중지했습니다");
    let number = bench.controller().dups.errand.get();
    bench.controller().dups_told(number, None);
    assert_eq!(rows(&window), Vec::<String>::new());
    // How far an older one is does not count for the next.
    window.invoke_act(DupsAct::Find);
    let late = Stage::Reading { items: 77 };
    bench.controller().dups_go_on(number, late);
    assert!(!window.get_stage().contains("77"));
    bench.controller().dups_go_on(number + 1, late);
    assert!(window.get_stage().contains("77"));
}

#[test]
fn the_window_goes_with_the_disk_of_its_folders_and_with_the_main_window() {
    let (bench, dir) = bench(&[("left/a", "x")]);
    let controller = bench.controller();
    let window = opened(&bench);
    // Its place and its size are kept.
    window.window().set_size(slint::PhysicalSize::new(900, 640));
    controller.viewer_moved(window.window(), &controller.dups.kept, (30, 40));
    controller.viewer_resized(
        window.window(),
        &controller.dups.kept,
        slint::LogicalSize::new(900.0, 640.0),
    );
    let kept = controller.snapshot().expect("the settings").0;
    let wanted = WindowPlace::new(Some((30, 40)), (900, 640));
    assert_eq!(kept.dups_window, Some(wanted));
    window.invoke_act(DupsAct::Find);
    let number = controller.dups.errand.get();
    controller.hide_window();
    assert!(controller.dups.window().is_none());
    assert!(!window.window().is_visible());
    // What the worker tells then is told to nobody.
    controller.dups_told(number, None);
    assert_eq!(controller.dups.folders(), []);
    drop(dir);
}

#[test]
fn a_folder_that_is_not_there_is_said() {
    let (bench, dir) = bench(&[]);
    let window = opened(&bench);
    fs::remove_dir(dir.path().join("left")).expect("removed");
    searched(&bench, &window);
    let says = window.get_message();
    assert!(
        says.ends_with("폴더를 읽지 못했습니다: 찾을 수 없습니다"),
        "{says}"
    );
    assert!(window.get_can_find() && !window.get_can_pick());
}
