//! Two main windows on one job engine (LAY-07): what closing one does with its jobs and its job
//! window, which close asks before the app ends, the settings both windows share, which window a
//! second start shows, each window's own menu, and a drag of rows from one onto the other
//! (DND-01).

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use jiff::tz::TimeZone;
use rf_ai::{Service, Trouble};
use rf_archive::NameEncoding;
use rf_core::{Entry, EntryKind, VPath};
use rf_ipc::{Endpoint, OpenRequest, OpenTarget, Reply, Request, Source, serve};
use rf_jobs::{JobEvent, JobReport, JobSpec, TransferMode, TransferOptions, TransferSpec};
use rf_platform::dnd::{DragMods, DropEffect, DropHandler, DroppedItems, Effects};
use rf_platform::shell::{Owner, WindowPoint};
use slint::{ComponentHandle, Model as _};

use super::super::drops::WindowDrops;
use super::super::{Controller, Early, connect, testkit, window_focused};
use crate::ai::desk::NoAnswer;
use crate::config_file::Saver;
use crate::dialogs::{ConfirmPurpose, ConflictChoice, Modal};
use crate::instance::{self, InstanceLock, RequestStop};
use crate::jobs::{JobEffect, Jobs};
use crate::keys::{Command, Mods};
use crate::loader::{LoadEvent, Looked};
use crate::resolver::Question;
use crate::settings::{Density, DragDefault, OpenIn, Session, Settings, ThemeChoice};
use crate::state::{Answer, AppState, Column, DropSource, Effect, LEFT, Paging, RIGHT};
use crate::ui_bridge;
use crate::windows::{self, WindowId, with};
use crate::{DialogKind, DragPointer, DropPlace, MainWindow, words};

/// The longest a test waits for the engine.
const WAIT: Duration = Duration::from_secs(20);

/// Window A, the app's first, over the folders `left` (which holds `x.txt`) and `right`, and,
/// once [`Pair::open_b`] has run, window B, which A's 새 창 opened. The engine's events and
/// questions come to the test, which hands them to the windows as the event loop would
/// ([`super::super::job_event`], [`super::super::post_question`]).
struct Pair {
    dir: tempfile::TempDir,
    left: PathBuf,
    right: PathBuf,
    jobs: Jobs,
    events: Receiver<JobEvent>,
    questions: Receiver<Question>,
    a: MainWindow,
    a_id: WindowId,
    controller: Rc<Controller>,
    b: Option<(MainWindow, WindowId)>,
}

impl Pair {
    /// Window A alone, shown, with its listings.
    fn new() -> Pair {
        Pair::saving(true)
    }

    /// [`Pair::new`], with settings the app may write only where `writable`.
    fn saving(writable: bool) -> Pair {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a temporary folder");
        let root = dir.path().canonicalize().expect("the folder's real path");
        let (left, right) = (root.join("left"), root.join("right"));
        std::fs::create_dir(&left).expect("a folder");
        std::fs::create_dir(&right).expect("a folder");
        std::fs::write(left.join("x.txt"), b"x").expect("a file");
        let (sent, events) = mpsc::channel();
        let (asked, questions) = mpsc::channel();
        let asked = Mutex::new(asked);
        let jobs = Jobs::start(
            rf_vfs::Vfs::with_local_and_shell(),
            &root.join("journal"),
            move |event| {
                let _ = sent.send(event);
            },
            move |question| asked.lock().is_ok_and(|asked| asked.send(question).is_ok()),
        )
        .expect("the engine");
        let saver = Saver::new(root.join("config"), writable);
        windows::clear();
        let a = ui_bridge::new_main_window().expect("the window");
        a.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
        a.show().expect("it shows");
        let controller = Rc::new(Controller::new(
            &a,
            jobs.clone(),
            Settings::default(),
            saver,
        ));
        let a_id = controller.id();
        windows::insert(a_id, Some(&a), Rc::clone(&controller));
        connect(&a, a_id);
        testkit::leave_the_clipboard(&a);
        let local = |path: &Path| VPath::local(path).expect("a local path");
        let (mut state, effects) = AppState::new(local(&left), local(&right), None);
        for effect in effects {
            if let Effect::Load(request) = effect {
                let entries = if request.path == local(&left) {
                    vec![Entry::new("x.txt", EntryKind::File)]
                } else {
                    Vec::new()
                };
                state.loaded(LoadEvent::Listed {
                    generation: request.generation,
                    entries,
                });
            }
        }
        state.share_ejects(controller.ejects.clone());
        *controller.state.borrow_mut() = Some(state);
        controller.redraw();
        slint::platform::update_timers_and_animations();
        Pair {
            dir,
            left,
            right,
            jobs,
            events,
            questions,
            a,
            a_id,
            controller,
            b: None,
        }
    }

    /// Window B opens beside A, as A's 새 창 opens it, and its panes show the session it was
    /// given, as the worker that looks at its folders would hand them over.
    fn open_b(&mut self) {
        let session = self.show_b();
        self.b_finds_its_folders(session);
    }

    /// Window B opens beside A, as A's 새 창 opens it, while its folders are still being looked
    /// at: it has no state yet. Gives the session its panes are to show.
    fn show_b(&mut self) -> Session {
        let (b_id, session) = self.controller.show_beside().expect("the new window");
        let b = with(b_id, |c| c.window.upgrade())
            .flatten()
            .expect("B's window");
        testkit::leave_the_clipboard(&b);
        self.b = Some((b, b_id));
        session
    }

    /// The worker that looks at B's folders hands them over: B's panes show `session`.
    fn b_finds_its_folders(&self, session: Session) {
        let local = |path: &Path| VPath::local(path).expect("a local path");
        let (left, right) = (local(&self.left), local(&self.right));
        with(self.b_id(), |c| {
            c.open(left, right, session, &[], None, &TimeZone::UTC);
        })
        .expect("B is in the list");
        slint::platform::update_timers_and_animations();
    }

    fn b(&self) -> &MainWindow {
        &self.b.as_ref().expect("B is open").0
    }

    fn b_id(&self) -> WindowId {
        self.b.as_ref().expect("B is open").1
    }

    /// Calls `f` with the state of the window `id`.
    fn state_of<R>(id: WindowId, f: impl FnOnce(&AppState) -> R) -> R {
        with(id, |c| c.state.borrow().as_ref().map(f))
            .flatten()
            .expect("the window's state")
    }

    /// Hands the engine's events to every window open, as the event loop does, until the end of
    /// a job comes; gives its report.
    fn next_end(&self) -> std::sync::Arc<JobReport> {
        let deadline = Instant::now() + WAIT;
        loop {
            let left = deadline
                .checked_duration_since(Instant::now())
                .expect("the job ends in time");
            let event = self.events.recv_timeout(left).expect("the engine's news");
            let ended = match &event {
                JobEvent::Finished { report, .. } => Some(std::sync::Arc::clone(report)),
                _ => None,
            };
            windows::for_each(|c| c.job_event(event.clone()));
            slint::platform::update_timers_and_animations();
            if let Some(report) = ended {
                return report;
            }
        }
    }

    /// The next question of a job, which the engine asks as the job waits for its answer.
    fn next_question(&self) -> Question {
        self.questions.recv_timeout(WAIT).expect("the job asks")
    }

    /// A moves `x.txt` from the left pane's folder to the right one's, by a job of the engine.
    fn a_moves_x(&self) {
        let spec = JobSpec::Transfer(
            TransferSpec::into_dir(
                TransferMode::Move,
                &[VPath::local(self.left.join("x.txt")).expect("a local path")],
                &VPath::local(&self.right).expect("a local path"),
                TransferOptions::default(),
            )
            .expect("a transfer"),
        );
        self.controller.update(|_| {
            vec![Effect::Job(JobEffect::Submit {
                spec,
                origin: Some(LEFT),
            })]
        });
        slint::platform::update_timers_and_animations();
    }

    fn end(self) {
        let Pair {
            dir,
            jobs,
            controller,
            a,
            b,
            ..
        } = self;
        windows::clear();
        drop(controller);
        let _ = a.hide();
        drop(b);
        slint::platform::update_timers_and_animations();
        assert!(jobs.close_down_with_grace(WAIT, WAIT), "the engine ends");
        drop(dir);
    }
}

/// How many texts of `window` read `label`.
fn texts(window: &MainWindow, label: &str) -> usize {
    ElementHandle::find_by_accessible_label(window, label)
        .filter(|found| found.accessible_role() == Some(AccessibleRole::Text))
        .count()
}

#[test]
fn closing_a_window_keeps_its_jobs() {
    let mut p = Pair::new();
    p.open_b();
    assert_eq!(windows::count(), 2);
    // A starts a job: B's panel shows its row too.
    p.a_moves_x();
    assert_eq!(Pair::state_of(p.a_id, AppState::active_jobs), 1);
    assert_eq!(Pair::state_of(p.b_id(), AppState::active_jobs), 1);

    // A's close button, while the job is under way: A goes, and nothing asks.
    p.a.window()
        .dispatch_event(slint::platform::WindowEvent::CloseRequested);
    slint::platform::update_timers_and_animations();
    assert!(!p.a.window().is_visible());
    assert_eq!(windows::count(), 1);
    assert_eq!(windows::active(), Some(p.b_id()));
    assert!(p.b().window().is_visible());
    assert_eq!(Pair::state_of(p.b_id(), |s| s.modal().cloned()), None);
    assert!(!p.jobs.is_closed());

    // The job goes on and ends; B tells of it, as A would have, and its 최근 완료 shows it.
    assert_eq!(texts(p.b(), "항목 1개를 이동했습니다"), 0);
    let moved = p.next_end();
    assert_eq!(moved.outcome, rf_jobs::Outcome::Completed);
    assert!(!p.left.join("x.txt").exists());
    assert!(p.right.join("x.txt").exists());
    assert_eq!(Pair::state_of(p.b_id(), AppState::active_jobs), 0);
    let recent = Pair::state_of(p.b_id(), AppState::recent_rows);
    assert_eq!(recent.len(), 1);
    assert!(recent[0].ok);
    assert!(texts(p.b(), "항목 1개를 이동했습니다") > 0, "B's toast");

    // B undoes it: the file is back, and nothing asked anything.
    assert!(Pair::state_of(p.b_id(), AppState::can_undo));
    p.b().invoke_command("undo".into());
    let undone = p.next_end();
    assert_eq!(undone.outcome, rf_jobs::Outcome::Completed);
    assert!(p.left.join("x.txt").exists());
    assert!(!p.right.join("x.txt").exists());
    assert_eq!(Pair::state_of(p.b_id(), |s| s.modal().cloned()), None);
    p.end();
}

/// A's move of `x.txt` meets the `x.txt` of the right folder: the job waits for the answer, and
/// A shows the question.
fn a_asks_about_x(p: &Pair) {
    std::fs::write(p.right.join("x.txt"), b"old").expect("a file");
    p.a_moves_x();
    let question = p.next_question();
    with(p.a_id, |c| c.question(question));
    assert!(Pair::state_of(p.a_id, |s| matches!(
        s.modal(),
        Some(Modal::Conflict(_))
    )));
}

/// The window `id` shows a job's question about a name taken.
fn asks_about_a_name(id: WindowId) -> bool {
    with(id, |c| {
        c.state
            .borrow()
            .as_ref()
            .is_some_and(|s| matches!(s.modal(), Some(Modal::Conflict(_))))
    })
    .unwrap_or(false)
}

#[test]
fn a_window_that_closes_before_the_other_has_its_folders_leaves_it_the_question_and_the_job() {
    let mut p = Pair::new();
    a_asks_about_x(&p);
    // 새 창: B opens, and its folders are still being looked at.
    let session = p.show_b();
    let b_id = p.b_id();
    assert_eq!(with(b_id, |c| c.state.borrow().is_none()), Some(true));

    // A's close button: B, the only window left, has no state to take the question into yet.
    p.a.window()
        .dispatch_event(slint::platform::WindowEvent::CloseRequested);
    slint::platform::update_timers_and_animations();
    assert_eq!(windows::count(), 1);
    assert!(!p.jobs.is_closed());

    // B's folders come: the question shows there, and its answer ends the job, which B tells of.
    p.b_finds_its_folders(session);
    assert!(asks_about_a_name(b_id), "the question waited for B");
    with(b_id, |c| {
        c.update(|s| s.conflict_answered(ConflictChoice::Overwrite, false));
    });
    let moved = p.next_end();
    assert_eq!(moved.outcome, rf_jobs::Outcome::Completed);
    assert!(!p.left.join("x.txt").exists());
    assert_eq!(
        std::fs::read(p.right.join("x.txt")).expect("the moved file"),
        b"x"
    );
    let recent = Pair::state_of(b_id, AppState::recent_rows);
    assert_eq!(recent.len(), 1);
    assert!(recent[0].ok);
    assert!(texts(p.b(), "항목 1개를 이동했습니다") > 0, "B's toast");
    p.end();
}

/// The settings that `file` reads once a save on a worker thread has written what `done` looks
/// for.
fn written(file: &Path, done: impl Fn(&Settings) -> bool) -> Settings {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Ok(text) = std::fs::read_to_string(file)
            && let Ok(settings) = toml::from_str::<Settings>(&text)
            && done(&settings)
        {
            return settings;
        }
        assert!(Instant::now() < deadline, "the save is written in time");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A window closes while the windows left still look at their folders, so that no change of a
/// window that shows its folders saves the settings: they are saved without it all the same,
/// with what the windows share as it showed them, whether a save was planned as it closed or
/// not (LAY-07).
#[test]
fn a_window_that_closes_before_the_others_have_their_folders_is_left_out_of_the_settings() {
    let mut p = Pair::new();
    let file = p.dir.path().join("config").join("settings.toml");
    let _session = p.show_b();
    let b_id = p.b_id();
    let (c_id, _) = p.controller.show_beside().expect("a third window");
    with(b_id, |c| c.window_moved((400, 300)));
    with(c_id, |c| c.window_moved((700, 500)));
    // A changes what the windows share, which plans a save, and closes before it is due.
    p.controller.update(|state| {
        state.set_drag_default(DragDefault::Copy);
        Vec::new()
    });
    p.a.window()
        .dispatch_event(slint::platform::WindowEvent::CloseRequested);
    slint::platform::update_timers_and_animations();
    assert_eq!(windows::count(), 2);
    let unshown = |id| with(id, |c| c.state.borrow().is_none());
    assert_eq!((unshown(b_id), unshown(c_id)), (Some(true), Some(true)));
    i_slint_backend_testing::mock_elapsed_time(super::super::SAVE_DELAY);
    let settings = written(&file, |settings| settings.windows.len() == 2);
    let places: Vec<_> = settings.windows.iter().map(|w| w.window_at).collect();
    assert_eq!(places, [Some((400, 300)), Some((700, 500))]);
    assert_eq!(settings.drag_default, DragDefault::Copy);
    // B closes with no save planned: its close plans one.
    p.b()
        .window()
        .dispatch_event(slint::platform::WindowEvent::CloseRequested);
    slint::platform::update_timers_and_animations();
    assert_eq!(windows::count(), 1);
    i_slint_backend_testing::mock_elapsed_time(super::super::SAVE_DELAY);
    let settings = written(&file, |settings| settings.windows.len() == 1);
    assert_eq!(settings.windows[0].window_at, Some((700, 500)));
    assert_eq!(settings.drag_default, DragDefault::Copy);
    p.end();
}

/// The same close, and the app ends before the save it planned is due: the end writes the
/// settings without the closed window all the same, as the save would have.
#[test]
fn an_end_before_the_save_is_due_still_leaves_the_closed_window_out_of_the_settings() {
    let mut p = Pair::new();
    let file = p.dir.path().join("config").join("settings.toml");
    let _session = p.show_b();
    let b_id = p.b_id();
    with(b_id, |c| c.window_moved((400, 300)));
    p.controller.update(|state| {
        state.set_drag_default(DragDefault::Copy);
        Vec::new()
    });
    p.a.window()
        .dispatch_event(slint::platform::WindowEvent::CloseRequested);
    slint::platform::update_timers_and_animations();
    assert_eq!(windows::count(), 1);
    // 끝내기 in B, still looking at its folders, within the save's delay.
    with(b_id, Controller::quit);
    let end = with(b_id, |c| c.quitting.borrow_mut().take())
        .flatten()
        .expect("the end's worker");
    end.join().expect("the end's work");
    let text = std::fs::read_to_string(&file).expect("the settings written at the end");
    let settings = read(&text);
    let places: Vec<_> = settings.windows.iter().map(|w| w.window_at).collect();
    assert_eq!(places, [Some((400, 300))], "{text}");
    assert_eq!(settings.drag_default, DragDefault::Copy, "{text}");
    p.end();
}

#[test]
fn a_window_that_closes_leaves_its_question_to_a_window_that_shows_its_folders() {
    let mut p = Pair::new();
    p.open_b();
    let b_id = p.b_id();
    a_asks_about_x(&p);
    // A's 새 창 again: C, still looking at its folders, is the window active last.
    let (c_id, _) = p.controller.show_beside().expect("the new window");
    assert_eq!(windows::active(), Some(c_id));

    // A closes: B, which shows its folders, asks at once; C does not.
    p.a.window()
        .dispatch_event(slint::platform::WindowEvent::CloseRequested);
    slint::platform::update_timers_and_animations();
    assert_eq!(windows::count(), 2);
    assert!(asks_about_a_name(b_id), "B asks");
    with(b_id, |c| {
        c.update(|s| s.conflict_answered(ConflictChoice::Skip, false));
    });
    assert_eq!(p.next_end().outcome, rf_jobs::Outcome::Completed);
    assert!(p.left.join("x.txt").exists(), "skipped");
    assert_eq!(Pair::state_of(b_id, |s| s.modal().cloned()), None);
    p.end();
}

#[test]
fn a_job_s_question_goes_to_a_window_that_shows_its_folders() {
    let mut p = Pair::new();
    std::fs::write(p.right.join("x.txt"), b"old").expect("a file");
    p.a_moves_x();
    let question = p.next_question();
    // 새 창: B, still looking at its folders, is the window active last.
    let session = p.show_b();
    let b_id = p.b_id();
    assert_eq!(windows::active(), Some(b_id));

    // The question, as the event loop hands it on: A, which shows its folders, asks at once.
    super::super::ask_question(question);
    assert!(asks_about_a_name(p.a_id), "A asks");
    // B's folders come: it does not ask too.
    p.b_finds_its_folders(session);
    assert!(!asks_about_a_name(b_id));
    with(p.a_id, |c| {
        c.update(|s| s.conflict_answered(ConflictChoice::Skip, false));
    });
    assert_eq!(p.next_end().outcome, rf_jobs::Outcome::Completed);
    assert!(p.left.join("x.txt").exists(), "skipped");
    p.end();
}

#[test]
fn only_the_last_window_s_close_asks_about_the_jobs() {
    let mut p = Pair::new();
    p.open_b();
    p.a_moves_x();
    // 창 닫기 of B, from its 보기 menu's command: B goes, and A asks nothing.
    p.b().invoke_command("close-window".into());
    slint::platform::update_timers_and_animations();
    assert!(!p.b().window().is_visible());
    assert_eq!(windows::count(), 1);
    assert_eq!(Pair::state_of(p.a_id, |s| s.modal().cloned()), None);

    // The last window's close button asks first while the job runs, as it always has.
    p.a.window()
        .dispatch_event(slint::platform::WindowEvent::CloseRequested);
    slint::platform::update_timers_and_animations();
    assert!(p.a.window().is_visible());
    assert!(
        Pair::state_of(p.a_id, |s| matches!(
            s.modal(),
            Some(Modal::Confirm(confirm)) if confirm.purpose == ConfirmPurpose::Quit
        )),
        "the question before the end"
    );
    // 취소: the app goes on, and the job ends.
    p.controller.update(AppState::dialog_cancelled);
    p.next_end();
    p.end();
}

#[test]
fn closing_a_window_by_its_key_leaves_no_job_window_behind() {
    let mut p = Pair::new();
    p.open_b();
    let b_id = p.b_id();
    // 보기 ▸ 작업 패널 ▸ 별도 창 in A, after B opened: B's panel stays under its panes.
    p.a.invoke_command("toggle-jobs-window".into());
    assert!(p.controller.shows_job_window());
    let b_layout = Pair::state_of(b_id, AppState::layout);
    assert!(!b_layout.jobs_window);

    // 창 닫기 in A, from its command, as its key and its menu item give it: A goes, and so does
    // its job window, which no window wants now.
    p.a.invoke_command("close-window".into());
    slint::platform::update_timers_and_animations();
    assert!(!p.a.window().is_visible());
    assert_eq!(windows::count(), 1);
    assert!(
        !p.controller.shows_job_window(),
        "A's job window went with A"
    );
    assert_eq!(with(b_id, Controller::shows_job_window), Some(false));
    assert_eq!(Pair::state_of(b_id, AppState::layout), b_layout);
    assert_eq!(Pair::state_of(b_id, |s| s.modal().cloned()), None);
    p.end();
}

#[test]
fn a_window_that_closes_while_others_stay_lets_go_of_its_controller() {
    let mut p = Pair::new();
    p.open_b();
    let b = windows::weak(p.b_id()).expect("B's controller");
    // 창 닫기 in B: it closes on the next turn, and its controller goes on the turn after, with
    // its listings, watches and workers; nothing else holds it.
    p.b().invoke_command("close-window".into());
    slint::platform::update_timers_and_animations();
    assert_eq!(windows::count(), 1);
    slint::platform::update_timers_and_animations();
    assert!(b.upgrade().is_none(), "B's controller is gone");
    p.end();
}

#[test]
fn what_the_windows_share_shows_at_once_in_the_other_and_no_save_undoes_it() {
    let mut p = Pair::new();
    p.open_b();
    let b_id = p.b_id();
    // The theme chosen in A shows in B at once.
    p.controller.choose_theme(ThemeChoice::Dark);
    slint::platform::update_timers_and_animations();
    assert!(p.b().global::<crate::Theme<'_>>().get_dark());
    // The density chosen in B shows in A.
    with(b_id, |c| c.choose_density(Density::Roomy));
    slint::platform::update_timers_and_animations();
    assert_eq!(p.a.get_density(), 2);
    // 놓을 때 chosen in A is B's too.
    p.a.invoke_drag_default_chosen(1);
    assert_eq!(
        Pair::state_of(b_id, AppState::drag_default),
        Pair::state_of(p.a_id, AppState::drag_default)
    );
    assert_ne!(
        Pair::state_of(b_id, AppState::drag_default),
        DragDefault::default()
    );
    // Whichever window saves, it saves every change, not its old copy of the other's: the
    // window active last saves (B), and A would save the same.
    let a_text = p.controller.settings_text().expect("A's settings");
    let b_text = with(b_id, Controller::settings_text)
        .flatten()
        .expect("B's settings");
    for text in [&a_text, &b_text] {
        assert!(text.contains("theme = \"dark\""), "{text}");
        assert!(text.contains("density = \"roomy\""), "{text}");
        assert!(text.contains("drag_default"), "{text}");
    }
    let saved = windows::with_active(Controller::final_settings)
        .flatten()
        .expect("the last save");
    assert_eq!(saved, b_text);
    p.end();
}

/// The encoding of an archive's names and what shows of archives are one for every window: a tab of
/// another one in the archive reads it again too.
#[test]
fn what_is_chosen_for_archives_reaches_the_other_window() {
    let mut p = Pair::new();
    p.open_b();
    let b_id = p.b_id();
    let file = VPath::local(p.left.join("옛 것.zip")).expect("a local path");
    let top = VPath::archive(&file);
    let generation = |id| Pair::state_of(id, |s| s.panes()[LEFT].active_tab().generation());
    for id in [p.a_id, b_id] {
        let there = top.clone();
        with(id, |c| {
            c.update(|s| s.go_to(there));
        });
    }
    let command = |name: &str| p.controller.archive_command(name);

    let before = generation(b_id);
    assert_eq!(p.controller.name_encoding(LEFT), Some(NameEncoding::Auto));
    assert!(command("encoding-korean"));
    assert_eq!(p.controller.name_encoding(LEFT), Some(NameEncoding::Korean));
    assert_eq!(
        with(b_id, |c| c.name_encoding(LEFT)).flatten(),
        Some(NameEncoding::Korean)
    );
    assert_eq!(p.controller.name_encoding(RIGHT), None);
    assert_ne!(generation(b_id), before, "B lists the archive again");

    let before = generation(b_id);
    let shows_mac_files = || !p.controller.files.archives().options().hide_mac_files;
    assert!(!shows_mac_files());
    assert!(command("toggle-archives-mac-files"));
    assert!(shows_mac_files());
    assert_ne!(generation(b_id), before);
    let settings = Pair::state_of(b_id, AppState::archive_settings);
    assert!(!settings.hide_mac_files && settings.open_here);
    let text = p.controller.settings_text().expect("A's settings");
    assert!(text.contains("hide_mac_files = false"), "{text}");
    assert!(!command("refresh"));
    p.end();
}

/// How many heads of `window`'s lists read `label`.
fn heads(window: &MainWindow, label: &str) -> usize {
    ElementHandle::find_by_accessible_label(window, label)
        .filter(|found| found.accessible_role() == Some(AccessibleRole::Button))
        .count()
}

/// The names of the rows of the left pane of the window `id`, in order.
fn left_rows(id: WindowId) -> Vec<String> {
    Pair::state_of(id, |s| {
        s.panes()[LEFT]
            .active_tab()
            .visible()
            .iter()
            .map(|entry| entry.name.to_string_lossy().into_owned())
            .collect()
    })
}

#[test]
fn a_folder_s_view_changed_in_one_window_shows_at_once_in_the_other_on_that_folder() {
    let mut p = Pair::new();
    p.open_b();
    let b_id = p.b_id();
    // B's left pane shows A's left folder, listed.
    let generation = Pair::state_of(b_id, |s| s.panes()[LEFT].active_tab().generation());
    with(b_id, |c| {
        c.loaded(LoadEvent::Listed {
            generation,
            entries: ["a.txt", "b.txt", "c.txt"]
                .map(|name| Entry::new(name, EntryKind::File))
                .to_vec(),
        });
    });
    slint::platform::update_timers_and_animations();
    assert_eq!(left_rows(b_id), ["a.txt", "b.txt", "c.txt"]);
    // 크기 is a head of each of B's panes.
    assert_eq!(heads(p.b(), "크기"), 2);

    // A hides 크기 and sorts its rows by name the other way round.
    p.controller.update(|s| {
        let mut effects = s.toggle_column(LEFT, Column::Size);
        effects.extend(s.sort_by(LEFT, rf_vfs::SortKey::Name, false));
        effects
    });
    slint::platform::update_timers_and_animations();

    // B shows the same at once, without leaving the folder.
    let view = |id| Pair::state_of(id, |s| s.panes()[LEFT].active_tab().view().clone());
    assert_eq!(view(b_id), view(p.a_id));
    assert!(
        !view(b_id)
            .columns
            .iter()
            .any(|shown| shown.column == Column::Size)
    );
    assert_eq!(left_rows(b_id), ["c.txt", "b.txt", "a.txt"]);
    assert_eq!(
        heads(p.b(), "크기"),
        1,
        "the left pane's header has no 크기"
    );
    p.end();
}

#[test]
fn the_job_window_moves_to_the_window_left_when_its_window_closes() {
    let mut p = Pair::new();
    // 보기 ▸ 작업 패널 ▸ 별도 창 in A, before B opens: B's layout has it too, but the app has one
    // job window, and it stays A's.
    p.a.invoke_command("toggle-jobs-window".into());
    assert!(p.controller.shows_job_window());
    p.open_b();
    let b_id = p.b_id();
    assert!(Pair::state_of(b_id, |s| s.layout().jobs_window));
    assert_eq!(with(b_id, Controller::shows_job_window), Some(false));
    assert!(p.controller.shows_job_window());

    // A closes: B shows the job window now, where it was.
    p.a.window()
        .dispatch_event(slint::platform::WindowEvent::CloseRequested);
    slint::platform::update_timers_and_animations();
    assert_eq!(with(b_id, Controller::shows_job_window), Some(true));
    p.end();
}

#[test]
fn a_second_start_shows_the_window_active_last() {
    let mut p = Pair::new();
    p.open_b();
    let b_id = p.b_id();
    p.controller.hide_window();
    with(b_id, Controller::hide_window);
    // A came to the front last: a second start's request, as the thread that looks for such
    // requests posts it, shows A, and B stays hidden.
    window_focused(b_id);
    window_focused(p.a_id);
    super::super::show_requested();
    assert!(
        !p.a.window().is_visible(),
        "nothing before the event loop turns"
    );
    windows::run_posted();
    slint::platform::update_timers_and_animations();
    assert!(p.a.window().is_visible());
    assert!(!p.b().window().is_visible());
    // The window active as the loop takes the request shows, not the one active as it came: B
    // comes to the front in between.
    super::super::show_requested();
    window_focused(b_id);
    windows::run_posted();
    assert!(p.b().window().is_visible());
    p.end();
}

/// A request from outside, as a second start of the app sends it, for the folder the active
/// pane shows ([`OpenTarget::Last`]): the one place a window opens at once, with no worker.
fn asked_last() -> OpenRequest {
    OpenRequest {
        target: OpenTarget::Last,
        select: Vec::new(),
        source: Source::Start,
    }
}

/// The folders of the tabs of the window `id`'s left pane.
fn left_tabs(id: WindowId) -> Vec<VPath> {
    Pair::state_of(id, |s| {
        s.panes()[LEFT]
            .tabs()
            .iter()
            .map(|tab| tab.location().clone())
            .collect()
    })
}

#[test]
fn an_outside_request_for_a_new_window_opens_one_at_the_folder_with_its_items_selected() {
    let mut p = Pair::new();
    let local = |path: &Path| VPath::local(path).expect("a local path");
    // 밖에서 연 폴더 says 새 창, and the worker found a folder where the request said.
    p.controller.update(|s| {
        s.set_open_in(OpenIn::Window);
        s.asked_looked(
            local(&p.right),
            vec![p.right.join("y.txt")],
            Looked::Folder,
            s.open_in(),
        )
    });
    // A window opens beside A, as 새 창 opens one, with its left pane at the folder; A is left
    // as it is.
    let others = windows::others(p.a_id);
    assert_eq!(others.len(), 1, "a new window");
    let b_id = others[0];
    let b = with(b_id, |c| c.window.upgrade())
        .flatten()
        .expect("B's window");
    testkit::leave_the_clipboard(&b);
    assert!(b.window().is_visible());
    p.b = Some((b, b_id));
    assert_eq!(left_tabs(p.a_id), [local(&p.left)]);
    let session = with(b_id, |c| c.own_part.borrow().session()).expect("B is in the list");
    assert_eq!(session.panes[LEFT].tabs, [local(&p.right)]);

    // Its folders come, as the worker that looks at them hands them over, then the listing:
    // the item asked for is selected.
    p.b_finds_its_folders(session);
    assert_eq!(left_tabs(b_id), [local(&p.right)]);
    let generation = Pair::state_of(b_id, |s| s.panes()[LEFT].active_tab().generation());
    with(b_id, |c| {
        c.loaded(LoadEvent::Listed {
            generation,
            entries: ["x.txt", "y.txt"]
                .map(|name| Entry::new(name, EntryKind::File))
                .to_vec(),
        });
    });
    let selected = Pair::state_of(b_id, |s| {
        let tab = s.panes()[LEFT].active_tab();
        tab.selection().indices(tab.visible())
    });
    assert_eq!(selected, [1]);
    p.end();
}

#[test]
fn a_request_before_a_window_shows_its_folders_waits_for_them() {
    // 새 창: B opens, its folders still being looked at, and a request comes to it: it waits.
    let mut p = Pair::new();
    let session = p.show_b();
    let b_id = p.b_id();
    with(b_id, |c| c.open_request(asked_last()));
    assert_eq!(with(b_id, |c| c.state.borrow().is_none()), Some(true));
    // Its folders come: a new tab of its left pane, the active one, shows the folder that pane
    // shows.
    p.b_finds_its_folders(session);
    let shown = Pair::state_of(b_id, |s| s.panes()[LEFT].active_tab().location().clone());
    assert_eq!(left_tabs(b_id), [shown.clone(), shown]);
    p.end();
}

#[test]
fn a_request_to_a_window_that_closes_before_its_folders_show_goes_to_the_window_left() {
    let local = |path: &Path| VPath::local(path).expect("a local path");
    let mut p = Pair::new();
    p.show_b();
    let b_id = p.b_id();
    with(b_id, |c| c.open_request(asked_last()));
    // B closes before its folders come: A, the window left, opens the request.
    p.b()
        .window()
        .dispatch_event(slint::platform::WindowEvent::CloseRequested);
    slint::platform::update_timers_and_animations();
    assert_eq!(windows::count(), 1);
    assert_eq!(left_tabs(p.a_id), [local(&p.left), local(&p.left)]);
    p.end();
}

#[test]
fn a_look_at_a_requested_path_whose_window_closed_goes_to_the_window_left() {
    let local = |path: &Path| VPath::local(path).expect("a local path");
    let mut p = Pair::new();
    let session = p.show_b();
    let b_id = p.b_id();
    p.b_finds_its_folders(session);
    // B asked for a path, and closes while the worker looks at it (a slow drive).
    p.b()
        .window()
        .dispatch_event(slint::platform::WindowEvent::CloseRequested);
    slint::platform::update_timers_and_animations();
    assert_eq!(windows::count(), 1);
    // What the worker found goes to A, the window left, which opens it in a new tab.
    let right = local(&p.right);
    windows::post_or_active(b_id, move |c| {
        c.update(|s| s.asked_looked(right, Vec::new(), Looked::Folder, s.open_in()));
    });
    windows::run_posted();
    assert_eq!(left_tabs(p.a_id), [local(&p.left), local(&p.right)]);
    // Still open, the window that asked takes it.
    let left = local(&p.left);
    windows::post_or_active(p.a_id, move |c| {
        c.update(|s| s.asked_looked(left, Vec::new(), Looked::Folder, s.open_in()));
    });
    windows::run_posted();
    assert_eq!(
        left_tabs(p.a_id),
        [local(&p.left), local(&p.right), local(&p.left)]
    );
    p.end();
}

#[test]
fn a_request_to_a_starting_or_ending_app_is_never_lost() {
    let p = Pair::new();
    let local = |path: &Path| VPath::local(path).expect("a local path");
    // A dialog is open in A, and 밖에서 연 폴더 says 활성 패널.
    p.controller.update(|s| {
        s.set_open_in(OpenIn::Pane);
        s.key(
            Command::NewFolder,
            Mods::default(),
            Paging::rows(1),
            Instant::now(),
        )
        .unwrap_or_default()
    });
    let dialog = |s: &AppState| matches!(s.modal(), Some(Modal::Name(_)));
    assert!(Pair::state_of(p.a_id, dialog));
    // The app holds its lock, and its server of requests is not up yet: it is starting. The
    // server is the app's, but the event loop it posts to is this test's thread.
    let dir = p.dir.path().join("instance");
    let lock = InstanceLock::acquire(&dir).expect("the app's lock");
    let endpoint = Endpoint::named(&format!("t{}-never-lost", std::process::id()));
    let stop = RequestStop::new();
    let (posted, taken) = mpsc::channel::<Request>();
    let (answered, answers) = mpsc::channel::<Reply>();
    let late = std::thread::spawn({
        let (endpoint, stop) = (endpoint.clone(), stop.clone());
        move || {
            std::thread::sleep(Duration::from_millis(400));
            serve(&endpoint, move |request| {
                let posted = &posted;
                let reply = instance::answer(&stop, move || posted.send(request).is_ok());
                let _ = answered.send(reply.clone());
                reply
            })
            .expect("the server")
        }
    });

    // A second start with a place: it tries again until the server is up, and hands it over.
    let request = Request::Open(OpenRequest {
        target: OpenTarget::Last,
        select: Vec::new(),
        source: Source::Start,
    });
    let start = instance::take_or_hand_over(
        &dir,
        |wait| rf_ipc::send(&endpoint, &request, wait),
        |_| panic!("the place was handed over"),
        WAIT,
    );
    assert!(matches!(start, Ok(instance::Start::Shown)), "{start:?}");
    let server = late.join().expect("the server's thread");
    assert_eq!(answers.recv_timeout(WAIT), Ok(Reply::Ok));
    // The event loop takes it: the window active last, A, opens the place. The dialog stays,
    // and the place opens in a new tab, not in the tab under the dialog.
    let Ok(Request::Open(asked)) = taken.recv_timeout(WAIT) else {
        panic!("the request was posted");
    };
    windows::with_active(|c| c.open_request(asked));
    assert_eq!(left_tabs(p.a_id), [local(&p.left), local(&p.left)]);
    assert!(Pair::state_of(p.a_id, dialog));

    // The app's end begins: the server says so, and a second start waits for the app's lock,
    // which it lets go at the end of its end, to open the place itself.
    stop.stop();
    let quit = std::thread::spawn(move || {
        assert_eq!(answers.recv_timeout(WAIT), Ok(Reply::Ending));
        drop(lock);
    });
    let start = instance::take_or_hand_over(
        &dir,
        |wait| rf_ipc::send(&endpoint, &request, wait),
        |_| panic!("an app that is ending is not asked to show"),
        WAIT,
    );
    quit.join().expect("the app's end");
    assert!(matches!(start, Ok(instance::Start::Lock(_))), "{start:?}");
    assert!(taken.try_recv().is_err(), "nothing more was posted");
    drop(server);
    p.end();
}

#[test]
fn each_window_has_its_own_app_menu() {
    let mut p = Pair::new();
    p.open_b();
    p.a.invoke_show_view_menu();
    slint::platform::update_timers_and_animations();
    assert!(p.a.get_app_menu_shows());
    assert!(!p.b().get_app_menu_shows());
    // B's menu opens beside A's, which stays open, and closes alone.
    p.b().invoke_show_view_menu();
    slint::platform::update_timers_and_animations();
    assert!(p.b().get_app_menu_shows());
    assert!(p.a.get_app_menu_shows());
    p.b().invoke_close_app_menu();
    slint::platform::update_timers_and_animations();
    assert!(!p.b().get_app_menu_shows());
    assert!(p.a.get_app_menu_shows());
    p.a.invoke_close_app_menu();
    p.end();
}

#[test]
fn a_new_window_opens_a_step_down_and_right_of_its_opener_with_its_folders_and_layout() {
    let mut p = Pair::new();
    // A's right pane is the active one, and its layout has one pane.
    p.controller.update(|state| {
        let mut effects = Vec::new();
        for command in [Command::SwitchPane, Command::ToggleDualPane] {
            effects.extend(
                state
                    .key(command, Mods::default(), Paging::rows(1), Instant::now())
                    .unwrap_or_default(),
            );
        }
        effects
    });
    p.controller.window_moved((100, 80));
    p.open_b();
    let b_id = p.b_id();
    let local = |path: &Path| VPath::local(path).expect("a local path");
    // Its left pane at A's active pane's folder, its right at the other's; A's layout.
    assert_eq!(
        Pair::state_of(b_id, |s| s.window_session().panes.map(|pane| pane.tabs)),
        [vec![local(&p.right)], vec![local(&p.left)]]
    );
    assert_eq!(
        Pair::state_of(b_id, AppState::layout),
        Pair::state_of(p.a_id, AppState::layout)
    );
    // A step down and right of A (no screens are known here to keep it on).
    let b_at = with(b_id, |c| c.window_kept.borrow().position()).flatten();
    assert_eq!(b_at, Some((132, 112)));
    p.end();
}

/// What the window `id`'s state does for `command`, as its key would ask.
fn press(id: WindowId, command: Command) {
    with(id, |c| {
        c.update(|state| {
            state
                .key(command, Mods::default(), Paging::rows(1), Instant::now())
                .unwrap_or_default()
        });
    });
    slint::platform::update_timers_and_animations();
}

/// The settings `text` says.
fn read(text: &str) -> Settings {
    toml::from_str(text).expect("the settings")
}

#[test]
fn the_settings_keep_every_open_window_and_which_was_active_last() {
    let mut p = Pair::new();
    p.controller.window_moved((100, 80));
    press(p.a_id, Command::ToggleHidden);
    let session = p.show_b();
    let b_id = p.b_id();
    // Before B's folders are known, the settings keep what it opened with; B opened last.
    let settings = read(&p.controller.settings_text().expect("the settings"));
    assert_eq!(settings.windows.len(), 2);
    assert_eq!(settings.active_window, 1);
    assert_eq!(settings.windows[0].window_at, Some((100, 80)));
    assert_eq!(settings.windows[1].window_at, Some((132, 112)));
    assert_eq!(settings.windows[1].session().panes, session.panes);
    p.b_finds_its_folders(session);
    // B has one pane, and moves; A comes to the front again.
    press(b_id, Command::ToggleDualPane);
    with(b_id, |c| c.window_moved((400, 300)));
    window_focused(p.a_id);
    // Each window as it is, in the order they opened, A the active one (not written).
    for text in [
        p.controller.settings_text(),
        with(b_id, Controller::settings_text).flatten(),
    ] {
        let text = text.expect("the settings");
        assert!(!text.contains("active_window"), "{text}");
        let settings = read(&text);
        let [a, b] = settings.windows.as_slice() else {
            panic!("two windows: {text}");
        };
        assert_eq!(settings.active_window, 0);
        assert_eq!(
            (a.window_at, b.window_at),
            (Some((100, 80)), Some((400, 300)))
        );
        assert!(
            a.show_hidden && b.show_hidden,
            "B opened with A's hidden items"
        );
        assert!(a.session().layout.dual && !b.session().layout.dual);
    }
    // B closes: the settings keep A alone, as the app's end writes them.
    p.b().invoke_command("close-window".into());
    slint::platform::update_timers_and_animations();
    assert_eq!(windows::count(), 1);
    let last = super::super::final_settings().expect("the last save");
    let settings = read(&last);
    assert_eq!(settings.windows.len(), 1, "{last}");
    assert_eq!(settings.windows[0].window_at, Some((100, 80)));
    p.end();
}

#[test]
fn a_tab_change_in_one_window_sends_nothing_to_the_other() {
    let mut p = Pair::new();
    p.open_b();
    let b_id = p.b_id();
    let sent_to_b = || with(b_id, |c| c.shared_sent.borrow().clone()).flatten();
    let tabs = |id| Pair::state_of(id, |s| s.session().panes.map(|pane| pane.tabs.len()));
    let (before, b_tabs) = (sent_to_b(), tabs(b_id));
    // A opens a tab, hides its hidden items and moves: all of it A's own.
    let a_tabs = tabs(p.a_id);
    press(p.a_id, Command::NewTab);
    press(p.a_id, Command::ToggleHidden);
    p.controller.window_moved((40, 30));
    slint::platform::update_timers_and_animations();
    assert_eq!(tabs(p.a_id)[LEFT], a_tabs[LEFT] + 1);
    assert_eq!(sent_to_b(), before, "nothing went to B");
    assert_eq!(tabs(b_id), b_tabs);
    assert!(!Pair::state_of(b_id, AppState::show_hidden));
    // A shared change goes, as ever.
    p.controller.choose_theme(ThemeChoice::Dark);
    assert_ne!(sent_to_b(), before);
    p.end();
}

/// 끝내기 (Ctrl+Q, 보기 ▸ 배치 ▸ 끝내기; LAY-07) with no job running: the app ends at once, on
/// the event loop's next turn, and the settings its end writes keep both windows, in the order
/// they opened, with the one that asked the active one.
#[test]
fn the_app_s_end_keeps_every_window_open() {
    let mut p = Pair::new();
    p.controller.window_moved((100, 80));
    p.open_b();
    let b_id = p.b_id();
    with(b_id, |c| c.window_moved((400, 300)));
    let under_way = || with(b_id, |c| c.quitting.borrow().is_some()).expect("B is in the list");
    p.b().invoke_command("quit".into());
    assert!(!under_way(), "nothing before the event loop turns");
    slint::platform::update_timers_and_animations();
    assert!(under_way(), "the end under way");
    let end = with(b_id, |c| c.quitting.borrow_mut().take())
        .flatten()
        .expect("the end's worker");
    end.join().expect("the end's work");
    let file = p.dir.path().join("config").join("settings.toml");
    let text = std::fs::read_to_string(&file).expect("the settings written at the end");
    let settings = read(&text);
    let places: Vec<_> = settings.windows.iter().map(|w| w.window_at).collect();
    assert_eq!(places, [Some((100, 80)), Some((400, 300))], "{text}");
    assert_eq!(settings.active_window, 1, "{text}");
    p.end();
}

/// The app has one desk of AI: a key given in one window is there in the other, and stays when a window
/// closes. `ends` ends the app in the window that is left, and then the key is gone from the memory, and
/// what is asked stops.
fn the_windows_share_the_keys_of_ai(ends: impl FnOnce(&Pair)) {
    let mut p = Pair::new();
    p.open_b();
    let desk = std::sync::Arc::clone(&p.controller.ai);
    let is_the_same = with(p.b_id(), |c| std::sync::Arc::ptr_eq(&desk, &c.ai));
    assert_eq!(is_the_same, Some(true));
    desk.open();
    let key = rf_core::Secret::new("sk-1".to_owned());
    desk.keep(Service::Claude, key, false);
    p.b().invoke_command("close-window".into());
    slint::platform::update_timers_and_animations();
    assert_eq!(windows::count(), 1, "B is gone");
    assert!(desk.unlock(Service::Claude, false).is_ok());

    ends(&p);

    let unlocked = desk.unlock(Service::Claude, false);
    let is_stopped = matches!(unlocked, Err(NoAnswer::Trouble(Trouble::Stopped)));
    assert!(is_stopped, "a key is left in memory, or can come back");
    p.end();
}

#[test]
fn the_end_forgets_the_keys_of_ai() {
    the_windows_share_the_keys_of_ai(|p| {
        p.a.invoke_command("quit".into());
        slint::platform::update_timers_and_animations();
        let end = p.controller.quitting.borrow_mut().take();
        end.expect("the end's worker").join().expect("it ends");
    });
}

/// The loop can end without 끝내기 before it.
#[test]
fn an_end_without_a_worker_forgets_the_keys_of_ai() {
    the_windows_share_the_keys_of_ai(|_| super::super::end());
}

/// 끝내기 from another window while the app ends: nothing starts again (no second end, no second
/// worker), and every window shows the closing note, not only the one that asked: a window that
/// shows its folders at once, and one whose folders arrive while the app ends as they arrive.
#[test]
fn a_second_quit_from_another_window_while_the_app_ends_does_nothing() {
    let mut p = Pair::new();
    // B is still looking at its folders; C, A's second 새 창, shows its own.
    let session = p.show_b();
    let b_id = p.b_id();
    let (c_id, c_session) = p.controller.show_beside().expect("a third window");
    let local = |path: &Path| VPath::local(path).expect("a local path");
    with(c_id, |c| {
        c.open(
            local(&p.left),
            local(&p.right),
            c_session,
            &[],
            None,
            &TimeZone::UTC,
        );
    })
    .expect("C is in the list");
    let c = with(c_id, |c| c.window.upgrade())
        .flatten()
        .expect("C's window");
    p.a.invoke_command("quit".into());
    slint::platform::update_timers_and_animations();
    let worker = || {
        p.controller
            .quitting
            .borrow()
            .as_ref()
            .map(|end| end.thread().id())
    };
    let first = worker().expect("the end under way");
    assert_eq!(with(b_id, |c| c.state.borrow().is_none()), Some(true));
    // B's folders arrive while the app ends: B closes for the end as it shows them.
    p.b_finds_its_folders(session);
    for (id, window) in [(p.a_id, &p.a), (b_id, p.b()), (c_id, &c)] {
        assert!(Pair::state_of(id, AppState::quitting), "{id:?} ends");
        assert_eq!(window.get_dialog(), DialogKind::Closing, "{id:?}");
        assert_eq!(window.get_closing_text(), words::closing(), "{id:?}");
    }
    // 끝내기 in B, by its key or straight to the end: the end under way is the only one.
    p.b().invoke_command("quit".into());
    slint::platform::update_timers_and_animations();
    assert_eq!(worker(), Some(first), "one end");
    with(b_id, Controller::quit);
    assert_eq!(worker(), Some(first), "one end");
    drop(c);
    let end = p
        .controller
        .quitting
        .borrow_mut()
        .take()
        .expect("the end's worker");
    end.join().expect("the end's work");
    p.end();
}

/// A window whose folders arrive while the app ends shows no notice over its closing note, as a
/// window that showed its folders before shows none that comes during the end: not the journal's
/// error the engine told it before its state came, nor the settings the app may not write, which
/// C, open before the end, told of then. It ends with the end under way.
#[test]
fn a_window_whose_folders_arrive_while_the_app_ends_tells_nothing_over_the_closing_note() {
    let mut p = Pair::saving(false);
    // B is still looking at its folders; C, A's second 새 창, shows its own and tells of the
    // settings.
    let session = p.show_b();
    let b_id = p.b_id();
    let (c_id, c_session) = p.controller.show_beside().expect("a third window");
    let local = |path: &Path| VPath::local(path).expect("a local path");
    with(c_id, |c| {
        c.open(
            local(&p.left),
            local(&p.right),
            c_session,
            &[],
            None,
            &TimeZone::UTC,
        );
    })
    .expect("C is in the list");
    slint::platform::update_timers_and_animations();
    let c = with(c_id, |c| c.window.upgrade())
        .flatten()
        .expect("C's window");
    assert!(texts(&c, words::settings_unreadable()) > 0, "C tells of it");
    p.a.invoke_command("quit".into());
    slint::platform::update_timers_and_animations();
    let worker = || {
        p.controller
            .quitting
            .borrow()
            .as_ref()
            .map(|end| end.thread().id())
    };
    let first = worker().expect("the end under way");
    // The engine tells B of the journal's error while the app ends, before B's state comes.
    with(b_id, |c| {
        c.job_event(JobEvent::JournalError {
            message: "the journal".to_owned(),
        });
    })
    .expect("B is in the list");
    let kept = with(b_id, |c| {
        matches!(
            c.early.borrow().last(),
            Some(Early::Event(JobEvent::JournalError { .. }))
        )
    });
    assert_eq!(kept, Some(true), "B keeps it");
    p.b_finds_its_folders(session);
    assert!(Pair::state_of(b_id, AppState::quitting), "B ends");
    assert_eq!(p.b().get_dialog(), DialogKind::Closing);
    assert_eq!(p.b().get_closing_text(), words::closing());
    assert_eq!(
        texts(p.b(), words::journal_error()),
        0,
        "no news over the note"
    );
    assert_eq!(
        texts(p.b(), words::settings_unreadable()),
        0,
        "no notice either"
    );
    // 끝내기 in B: the end under way is the only one.
    p.b().invoke_command("quit".into());
    slint::platform::update_timers_and_animations();
    assert_eq!(worker(), Some(first), "one end");
    drop(c);
    let end = p
        .controller
        .quitting
        .borrow_mut()
        .take()
        .expect("the end's worker");
    end.join().expect("the end's work");
    p.end();
}

/// 끝내기 while a job runs: the window active last asks once, as the last window's close
/// button does, and the other asks nothing; 취소 keeps both windows open and the job going.
#[test]
fn the_app_s_end_asks_once_while_a_job_runs_and_cancel_keeps_every_window() {
    let mut p = Pair::new();
    p.open_b();
    let b_id = p.b_id();
    p.a_moves_x();
    window_focused(p.a_id);
    p.a.invoke_command("quit".into());
    slint::platform::update_timers_and_animations();
    let quit_asked = |id| {
        Pair::state_of(id, |s| match s.modal() {
            Some(Modal::Confirm(confirm)) => Some((confirm.purpose.clone(), confirm.alt.clone())),
            _ => None,
        })
    };
    // Two windows: no tray offered, which only the last window hides behind.
    assert_eq!(
        quit_asked(p.a_id),
        Some((ConfirmPurpose::Quit, String::new()))
    );
    assert_eq!(quit_asked(b_id), None);
    assert!(p.controller.quitting.borrow().is_none());
    // 취소: both windows stay, and nothing ends.
    p.controller.update(AppState::dialog_cancelled);
    slint::platform::update_timers_and_animations();
    assert_eq!(windows::count(), 2);
    assert!(p.a.window().is_visible() && p.b().window().is_visible());
    assert_eq!(quit_asked(p.a_id), None);
    assert!(!Pair::state_of(p.a_id, AppState::quitting));
    assert!(p.controller.quitting.borrow().is_none());
    p.next_end();
    p.end();
}

thread_local! {
    /// Where the stand-in of the system's drag takes the drag of window A's rows: over window B,
    /// at a point of B's.
    static ONTO: Cell<Option<(WindowId, WindowId, WindowPoint)>> = const { Cell::new(None) };
    /// What the stand-in heard.
    static HEARD: RefCell<Option<Heard>> = const { RefCell::new(None) };
}

/// What the stand-in of the system's drag heard: B's answers to the drag's step over it and to
/// its drop, whether the record of the drag in flight named A's drag while it ran, and whose drag
/// B took it for over its list.
type Heard = (
    Option<DropEffect>,
    Option<DropEffect>,
    bool,
    Option<DropSource>,
);

/// The system's drag of window A's rows as Windows runs it, inside A's call: it passes over
/// window B and drops there with no key, then tells A its end (a move answers no effect on
/// Windows). A's state is held all the while, as the stack of A is inside the call: B can borrow
/// nothing of A's, and calling into A would fail.
#[expect(
    clippy::unnecessary_wraps,
    reason = "it stands in for the system's call, which can fail"
)]
fn drag_onto_b(
    _owner: Owner,
    paths: &[PathBuf],
    allowed: Effects,
    ours: u64,
    done: Box<dyn FnOnce(Option<DropEffect>)>,
) -> std::io::Result<()> {
    let (a_id, b_id, at) = ONTO.get().expect("where the drag goes");
    let items = DroppedItems {
        paths: paths.to_vec(),
        ours: Some(ours),
        skipped: 0,
    };
    let heard = with(a_id, |a| {
        let _held = a.state.borrow_mut();
        let in_flight =
            windows::flight().is_some_and(|flight| flight.window == a_id && flight.id == ours);
        let b = WindowDrops(b_id);
        let over = b.over(at, DragMods::default(), allowed, &items);
        let source = with(b_id, |b| {
            b.state
                .borrow()
                .as_ref()
                .map(|state| state.drop_source(Some(ours)))
        })
        .flatten();
        let dropped = b.drop(at, DragMods::default(), allowed, items, false);
        (over, dropped, in_flight, source)
    })
    .expect("A is open");
    HEARD.set(Some(heard));
    done(None);
    Ok(())
}

/// A point of `window` over the list of its right pane, where a drop goes into that pane's
/// folder.
fn over_right_list(window: &MainWindow) -> WindowPoint {
    let steps = |count: u16| (0..count).map(|step| f32::from(step) * 16.0);
    for y in steps(80) {
        for x in steps(160) {
            let found = window.invoke_spot_at(x, y);
            if found.found && found.place == DropPlace::List && found.side == 1 && found.index < 0 {
                return WindowPoint { x, y };
            }
        }
    }
    panic!("the right pane's list is in the window");
}

#[test]
fn a_drag_of_rows_onto_another_window_moves_and_that_window_undoes_it() {
    let mut p = Pair::new();
    p.open_b();
    let b_id = p.b_id();
    ONTO.set(Some((p.a_id, b_id, over_right_list(p.b()))));
    HEARD.set(None);
    p.controller.system_drag.set(drag_onto_b);

    // A's row of x.txt is pressed and dragged past A's edges, the left button down.
    p.controller
        .update(|state| state.press_row(LEFT, 0, false, false));
    p.a.global::<DragPointer<'_>>().set_rows(true);
    p.controller.left_down.set(true);
    p.controller.drag_leaves();

    // B took it as a drag of rows: a move without a key, from the record of the drag in flight
    // that A left before the system's drag began.
    assert_eq!(
        HEARD.take(),
        Some((
            Some(DropEffect::Move),
            Some(DropEffect::Move),
            true,
            Some(DropSource::ThisApp { window: p.a_id })
        ))
    );
    // The system told the end: no record is left, and A's drag is over.
    assert!(windows::flight().is_none());
    slint::platform::update_timers_and_animations();
    assert_eq!(Pair::state_of(p.a_id, |s| s.drag().cloned()), None);

    // B's job moves the file into B's right folder; B tells of it and offers its undo
    // (DND-07), A asks nothing and follows the job.
    let moved = p.next_end();
    assert_eq!(moved.outcome, rf_jobs::Outcome::Completed);
    assert!(!p.left.join("x.txt").exists());
    assert!(p.right.join("x.txt").exists());
    assert!(texts(p.b(), "항목 1개를 옮겼습니다") > 0, "B's toast");
    assert_eq!(texts(&p.a, "항목 1개를 옮겼습니다"), 0, "no toast in A");
    assert_eq!(Pair::state_of(p.a_id, |s| s.modal().cloned()), None);
    assert_eq!(Pair::state_of(p.a_id, AppState::active_jobs), 0);
    // A took the end of B's job as another window's: it shows in A's 최근 완료. A's list drops
    // the moved file through its watch, which this bench has not (tests/loader_fs.rs,
    // `watch_reports_new_and_removed_files`).
    let recent = Pair::state_of(p.a_id, AppState::recent_rows);
    assert_eq!(recent.len(), 1);
    assert!(recent[0].ok);

    // One undo in B brings it back.
    assert!(Pair::state_of(b_id, AppState::can_undo));
    p.b().invoke_command("undo".into());
    let undone = p.next_end();
    assert_eq!(undone.outcome, rf_jobs::Outcome::Completed);
    assert!(p.left.join("x.txt").exists());
    assert!(!p.right.join("x.txt").exists());
    assert_eq!(Pair::state_of(b_id, |s| s.modal().cloned()), None);
    ONTO.set(None);
    p.end();
}

/// The titles of the menu that shows in `window`.
fn menu_titles(window: &MainWindow) -> Vec<String> {
    let level = window.get_app_menu_levels().row_data(0).expect("the menu");
    let titles = level.rows.iter().map(|row| row.title.to_string());
    titles.filter(|title| !title.is_empty()).collect()
}

/// The left pane of the window `id` shows `top`, an archive with three pictures in it.
fn enter_archive(id: WindowId, top: &VPath) {
    with(id, |c| {
        c.update(|s| s.go_to(top.clone()));
        let state = c.state.borrow();
        let generation = state.as_ref().expect("a state").panes()[LEFT]
            .active_tab()
            .generation();
        drop(state);
        let picture = |name| Entry::new(name, EntryKind::File);
        c.update(|s| {
            s.loaded(LoadEvent::Listed {
                generation,
                entries: ["a.jpg", "b.jpg", "c.jpg"].map(picture).to_vec(),
            })
        });
    });
    slint::platform::update_timers_and_animations();
}

/// The menu of a window is of what that window shows, whichever window was active last.
#[test]
fn the_menu_of_a_window_that_is_not_active_is_its_own() {
    let mut p = Pair::new();
    p.open_b();
    let file = VPath::local(p.left.join("사진.zip")).expect("a local path");
    enter_archive(p.a_id, &VPath::archive(&file));
    windows::activate(p.a_id);
    assert!(p.b().invoke_app_menu_wanted("row:0".into()));
    let of_folder = menu_titles(p.b());
    p.b().invoke_app_menu_closed();
    windows::activate(p.b_id());
    assert!(p.a.invoke_app_menu_wanted("row:0".into()));
    let of_archive = menu_titles(&p.a);
    p.end();
    let has = |titles: &[String], title: &str| titles.iter().any(|name| name == title);
    assert!(has(&of_folder, "휴지통으로 보내기"), "{of_folder:?}");
    assert!(!has(&of_folder, "압축 파일 옆에 풀기"), "{of_folder:?}");
    assert!(has(&of_archive, "압축 파일 옆에 풀기"), "{of_archive:?}");
    assert!(!has(&of_archive, "휴지통으로 보내기"), "{of_archive:?}");
}

/// 알아서 풀기 of the part of an archive's list without rows is of the whole archive, whatever is
/// chosen in it.
#[test]
fn the_empty_part_of_an_archive_unpacks_all_of_it() {
    let p = Pair::new();
    let file = VPath::local(p.left.join("사진.zip")).expect("a local path");
    enter_archive(p.a_id, &VPath::archive(&file));
    p.controller.update(|s| s.click_row(LEFT, 1, false, false));
    assert!(p.a.invoke_app_menu_wanted("blank:0".into()));
    assert_eq!(menu_titles(&p.a)[0], "알아서 풀기");
    p.a.invoke_app_menu_clicked(0, 0);
    // The look into the archive comes first. Only the items chosen go at once.
    let next = || p.events.recv_timeout(Duration::from_millis(300)).ok();
    let mut events = std::iter::from_fn(next);
    let job = events.find(|event| !matches!(event, JobEvent::Recovered { .. }));
    p.end();
    assert!(job.is_none(), "{job:?}");
}

/// A password given with 기억 off goes when its window leaves the archive or closes, unless the
/// other window shows the archive.
#[test]
fn a_password_goes_with_the_last_window_that_shows_the_archive() {
    use rf_vfs::{CancelToken, Password, Provider as _};
    const HIDDEN: &str = "/../rf-archive/tests/data/7z/hidden.7z";
    let mut p = Pair::new();
    p.open_b();
    let b_id = p.b_id();
    let disk = p.left.join("hidden.7z");
    let from = format!("{}{HIDDEN}", env!("CARGO_MANIFEST_DIR"));
    std::fs::copy(from, &disk).expect("copied");
    let top = VPath::archive(&VPath::local(&disk).expect("a local path"));
    let archives = std::sync::Arc::clone(p.controller.files.archives());
    let opens = || {
        let listed = archives.list(&top, &CancelToken::new(), &mut |_| {});
        listed.is_ok()
    };
    assert!(!opens(), "it is locked");
    let enter = |id| {
        with(id, |c| {
            c.update(|s| s.go_to(top.clone()));
            let generation = Pair::state_of(id, |s| s.panes()[LEFT].active_tab().generation());
            let path = top.clone();
            c.update(|s| s.loaded(LoadEvent::Locked { generation, path }));
            // The worker's part comes here at once.
            c.update(|s| {
                s.password_given("secret", false);
                Vec::new()
            });
            let result = archives.unlock(&top, &Password::new("secret"));
            c.update(|s| s.unlocked(&top, result.map_err(|error| error.kind())));
        });
    };
    let leave = |id| {
        let other = VPath::local(&p.right).expect("a local path");
        with(id, |c| c.update(|s| s.go_to(other)));
    };
    enter(b_id);
    assert!(opens());
    leave(b_id);
    assert!(!opens(), "B left it");

    enter(b_id);
    enter_archive(p.a_id, &top);
    leave(b_id);
    assert!(opens(), "A shows it still");
    leave(p.a_id);
    assert!(!opens(), "A left it too");

    enter(b_id);
    with(b_id, Controller::close_requested);
    slint::platform::update_timers_and_animations();
    assert_eq!(windows::count(), 1);
    assert!(!opens(), "B is gone");
    p.end();
}

/// A disk goes from every window, one that opens meanwhile too, and one that was still looking for its
/// folders as it was asked for, or answered: no job begins there, and it is not asked for again.
#[test]
fn a_window_that_opens_while_disks_go_knows_them() {
    let mut p = Pair::new();
    // They are not there, so that the workers find nothing to take out.
    let disk = |name: &str| VPath::local(p.dir.path().join(name)).expect("a local path");
    let [usb, card, old] = ["usb", "card", "old"].map(disk);
    let eject = |id: WindowId, disk: &VPath, name: &str| {
        with(id, |c| c.eject(vec![disk.clone()], name.to_owned())).expect("the window");
        windows::run_posted();
    };
    eject(p.a_id, &old, "OLD");
    eject(p.a_id, &usb, "USB");
    let session = p.show_b();
    eject(p.a_id, &card, "카드");
    // The first disk has gone.
    p.controller.ejects.end(1, Answer::Went);
    p.b_finds_its_folders(session);
    let both = [p.a_id, p.b_id()];
    for id in both {
        let ejecting = Pair::state_of(id, AppState::ejecting);
        assert_eq!(ejecting, [usb.clone(), card.clone()]);
    }
    let copy = TransferSpec::into_dir(
        TransferMode::Copy,
        &[VPath::local(p.left.join("x.txt")).expect("a local path")],
        &usb,
        TransferOptions::default(),
    );
    let begins = JobEffect::Submit {
        spec: JobSpec::Transfer(copy.expect("a transfer")),
        origin: None,
    };
    assert!(
        with(p.b_id(), |c| c.held_by_eject(&begins))
            .flatten()
            .is_some()
    );

    // The new window asks for one of them again, and is told that it is on its way: the answer to
    // that would free the disk before its own.
    eject(p.b_id(), &usb, "USB");
    slint::platform::update_timers_and_animations();
    assert_eq!(p.controller.ejects.roots().len(), 2);
    let going = words::eject_going("USB");
    for window in [&p.a, p.b()] {
        assert!(texts(window, &going) > 0);
    }
    assert_eq!(p.controller.ejects.notes(), [(2, going)]);
    p.controller.ejects.end(2, Answer::Went);
    for id in both {
        assert_eq!(
            Pair::state_of(id, AppState::ejecting),
            std::slice::from_ref(&card)
        );
    }
    p.end();
}
