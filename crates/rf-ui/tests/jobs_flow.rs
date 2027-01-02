//! The window's file operations against a real job engine on temporary folders: the state asks,
//! the engine does it, and the files show what happened. The engine's journal is in a temporary
//! folder too, never in the user's data folder.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime};

use rf_core::{Entry, EntryKind, ErrorKind, Os, VPath};
use rf_jobs::{
    Conflict, ConflictAction, ConflictAnswer, ConflictPolicy, DeleteMethod, DeleteSpec,
    EngineConfig, ErrorPolicy, JobEngine, JobEvent, JobId, JobSpec, Outcome, Resolver,
    TransferMode, TransferOptions, TransferSpec, UndoRecord,
};
use rf_platform::dnd::{DragMods, DropEffect, DroppedItems, Effects};
use rf_ui::batch::{Given, Look, Planned, plan_given};
use rf_ui::dialogs::{ConfirmPurpose, ConflictChoice, ErrorChoice, Modal, NameCheck};
use rf_ui::jobs::{JobEffect, Jobs};
use rf_ui::loader::{LoadEvent, LoadTicket, Loader};
use rf_ui::pane::LoadStatus;
use rf_ui::resolver::{Asked, Question, UiResolver};
use rf_ui::settings::OnError;
use rf_ui::state::{AppState, DropSpot, Effect, LEFT, MOVE_TOAST_TIME, Paging, RIGHT};
use rf_vfs::Vfs;
use slint::platform::Key;
use tempfile::TempDir;

/// The longest any test waits for the engine or the loader.
const WAIT: Duration = Duration::from_secs(20);

fn local(path: &Path) -> VPath {
    VPath::local(path).expect("a temporary folder is a local path")
}

fn write(path: &Path, text: &str) {
    std::fs::write(path, text).expect("a test file");
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).expect("the file is there")
}

/// A copy of `source` into the folder `dest` that asks about conflicts.
fn copy(source: &Path, dest: &Path) -> JobSpec {
    JobSpec::Transfer(
        TransferSpec::into_dir(
            TransferMode::Copy,
            &[local(source)],
            &local(dest),
            TransferOptions::default(),
        )
        .expect("a transfer"),
    )
}

/// Waits for the `Finished` event of `id` among `events` and gives its outcome.
fn outcome_of(events: &Receiver<JobEvent>, id: JobId) -> Outcome {
    let deadline = Instant::now() + WAIT;
    loop {
        let left = deadline
            .checked_duration_since(Instant::now())
            .expect("the job ends in time");
        match events.recv_timeout(left) {
            Ok(JobEvent::Finished { id: ended, report }) if ended == id => {
                return report.outcome;
            }
            Ok(_) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => panic!("the engine is gone"),
        }
    }
}

/// An engine without a journal whose questions go to `resolver`.
fn engine(resolver: Arc<UiResolver>) -> (JobEngine, Receiver<JobEvent>) {
    JobEngine::start(EngineConfig::new(
        Vfs::with_local(),
        resolver as Arc<dyn Resolver>,
    ))
}

#[test]
fn conflict_question_round_trips() {
    let dir = TempDir::new().expect("a temporary folder");
    let (src, dst) = (dir.path().join("src"), dir.path().join("dst"));
    std::fs::create_dir_all(&src).expect("src");
    std::fs::create_dir_all(&dst).expect("dst");
    write(&src.join("a.txt"), "new");
    write(&dst.join("a.txt"), "old");

    // The window that answers at once, keeping both: the question goes there through `post`
    // and the answer comes back through the resolver.
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&asked);
    let resolver = Arc::new_cyclic(|me: &Weak<UiResolver>| {
        let me = me.clone();
        UiResolver::new(move |question: Question| {
            let id = question.id;
            seen.lock().expect("the list").push(question);
            me.upgrade().is_some_and(|resolver| {
                resolver.answer_conflict(id, ConflictAnswer::once(ConflictAction::Rename))
            })
        })
    });
    let (engine, events) = engine(Arc::clone(&resolver));
    let id = engine.submit(copy(&src.join("a.txt"), &dst));
    assert_eq!(outcome_of(&events, id), Outcome::Completed);

    let asked = asked.lock().expect("the list");
    let [question] = asked.as_slice() else {
        panic!("one question: {asked:?}");
    };
    assert_eq!(question.job, id);
    let Asked::Conflict(conflict) = &question.asked else {
        panic!("a conflict: {question:?}");
    };
    assert_eq!(conflict.target, local(&dst.join("a.txt")));
    assert_eq!(conflict.incoming.kind, EntryKind::File);
    // Both are kept: the one that was there as it was, the new one under a numbered name.
    assert_eq!(read(&dst.join("a.txt")), "old");
    let numbered = if cfg!(target_os = "macos") {
        "a 2.txt"
    } else {
        "a (2).txt"
    };
    assert_eq!(read(&dst.join(numbered)), "new");
    assert_eq!(resolver.open_questions(), 0);
    assert!(engine.shutdown(WAIT));
}

#[test]
fn release_answers_cancel() {
    let dir = TempDir::new().expect("a temporary folder");
    let (src, dst) = (dir.path().join("src"), dir.path().join("dst"));
    std::fs::create_dir_all(&src).expect("src");
    std::fs::create_dir_all(&dst).expect("dst");
    write(&src.join("a.txt"), "new");
    write(&dst.join("a.txt"), "old");

    // A window that never answers.
    let (asked, questions) = mpsc::channel();
    let asked = Mutex::new(asked);
    let resolver = Arc::new(UiResolver::new(move |question| {
        asked.lock().expect("the sender").send(question).is_ok()
    }));
    let (engine, events) = engine(Arc::clone(&resolver));
    let id = engine.submit(copy(&src.join("a.txt"), &dst));
    let question = questions.recv_timeout(WAIT).expect("the job asks");
    assert_eq!(question.job, id);
    assert_eq!(resolver.open_questions(), 1);

    resolver.release_all();
    assert!(resolver.is_closing());
    assert_eq!(outcome_of(&events, id), Outcome::Cancelled);
    // Nothing was written over or beside the file that was there.
    assert_eq!(read(&dst.join("a.txt")), "old");
    assert_eq!(std::fs::read_dir(&dst).expect("dst").count(), 1);

    // A question after the release is cancelled at once, without reaching the window.
    let conflict = Conflict {
        source: local(&src.join("a.txt")),
        target: local(&dst.join("a.txt")),
        incoming: Entry::new("a.txt", EntryKind::File),
        existing: Entry::new("a.txt", EntryKind::File),
    };
    assert_eq!(
        resolver.conflict(JobId(1), &conflict),
        ConflictAnswer::once(ConflictAction::Cancel)
    );
    assert!(questions.try_recv().is_err());
    assert!(engine.shutdown(WAIT));
}

/// The engine of the app on the journal folder `journal`, with its events and questions in
/// channels, as the window gets them.
fn jobs(journal: &Path) -> (Jobs, Receiver<JobEvent>, Receiver<Question>) {
    jobs_with(Vfs::with_local_and_shell(), journal)
}

/// [`jobs`] with the engine reaching the files through `vfs`.
fn jobs_with(vfs: Vfs, journal: &Path) -> (Jobs, Receiver<JobEvent>, Receiver<Question>) {
    let (event_tx, events) = mpsc::channel();
    let (question_tx, questions) = mpsc::channel();
    let question_tx = Mutex::new(question_tx);
    let jobs = Jobs::start(
        vfs,
        journal,
        move |event| {
            let _ = event_tx.send(event);
        },
        move |question| {
            question_tx
                .lock()
                .expect("the sender")
                .send(question)
                .is_ok()
        },
    )
    .expect("the engine starts");
    (jobs, events, questions)
}

#[test]
fn quit_with_a_question_open_leaves_the_job_for_recovery() {
    let dir = TempDir::new().expect("a temporary folder");
    let journal = dir.path().join("journal");
    let (src, dst) = (dir.path().join("src"), dir.path().join("dst"));
    std::fs::create_dir_all(&src).expect("src");
    std::fs::create_dir_all(&dst).expect("dst");
    write(&src.join("a.txt"), "new");
    write(&dst.join("a.txt"), "old");

    let (app, events, questions) = jobs(&journal);
    let started = app
        .carry_out(JobEffect::Submit {
            spec: copy(&src.join("a.txt"), &dst),
            origin: None,
        })
        .expect("a job");
    let question = questions.recv_timeout(WAIT).expect("the job asks");
    assert_eq!(question.job, started.id);

    // The window closes with the question open: the engine shuts down first, then the question
    // is released. The job waits for its answer and cannot stop before, so the shutdown waits
    // a little only, not its whole time.
    let closing = Instant::now();
    assert!(!app.close_down(rf_ui::jobs::QUIT_TIMEOUT));
    assert!(
        closing.elapsed() < rf_ui::jobs::QUIT_TIMEOUT,
        "{:?}",
        closing.elapsed()
    );
    assert!(app.is_closed());
    assert_eq!(outcome_of(&events, started.id), Outcome::Cancelled);
    assert_eq!(read(&dst.join("a.txt")), "old");
    drop(app);

    // The next start offers it again: it was cut off, not cancelled by the user.
    let (next, events, _questions) = jobs(&journal);
    let deadline = Instant::now() + WAIT;
    let recovered = loop {
        let left = deadline
            .checked_duration_since(Instant::now())
            .expect("the journal is read in time");
        if let Ok(JobEvent::Recovered { jobs, .. }) = events.recv_timeout(left) {
            break jobs;
        }
    };
    assert_eq!(
        recovered.iter().map(|job| job.id).collect::<Vec<_>>(),
        [started.id]
    );
    assert!(next.close_down_with_grace(WAIT, WAIT));
}

#[test]
fn quit_with_an_error_question_open_leaves_the_job_for_recovery() {
    let dir = TempDir::new().expect("a temporary folder");
    let journal = dir.path().join("journal");
    let (src, dst) = (dir.path().join("src"), dir.path().join("dst"));
    std::fs::create_dir_all(&src).expect("src");
    std::fs::create_dir_all(&dst).expect("dst");
    write(&src.join("b.txt"), "b");

    // A copy that asks about a failed item (파일마다 묻기): its first source is not there.
    let spec = JobSpec::Transfer(
        TransferSpec::into_dir(
            TransferMode::Copy,
            &[local(&src.join("a.txt")), local(&src.join("b.txt"))],
            &local(&dst),
            TransferOptions {
                errors: ErrorPolicy::Ask,
                ..TransferOptions::default()
            },
        )
        .expect("a transfer"),
    );
    let (app, events, questions) = jobs(&journal);
    let started = app
        .carry_out(JobEffect::Submit { spec, origin: None })
        .expect("a job");
    let question = questions.recv_timeout(WAIT).expect("the job asks");
    assert_eq!(question.job, started.id);
    assert!(matches!(question.asked, Asked::Error(_)), "{question:?}");

    // The window closes with the question open: the engine shuts down first, then the question
    // is released, with the skip of its item. The job, which the shutdown stopped, ends there
    // as cut off: it neither goes on to copy the rest nor counts as ended for good.
    assert!(!app.close_down(rf_ui::jobs::QUIT_TIMEOUT));
    assert_eq!(app.resolver().open_questions(), 0);
    assert_eq!(outcome_of(&events, started.id), Outcome::Cancelled);
    assert!(!dst.join("b.txt").exists());
    drop(app);

    // The next start offers it again.
    let (next, events, _questions) = jobs(&journal);
    let deadline = Instant::now() + WAIT;
    let recovered = loop {
        let left = deadline
            .checked_duration_since(Instant::now())
            .expect("the journal is read in time");
        if let Ok(JobEvent::Recovered { jobs, .. }) = events.recv_timeout(left) {
            break jobs;
        }
    };
    assert_eq!(
        recovered.iter().map(|job| job.id).collect::<Vec<_>>(),
        [started.id]
    );
    assert!(next.close_down_with_grace(WAIT, WAIT));
}

/// The window's state with a real engine and loader under it.
struct Harness {
    jobs: Jobs,
    events: Receiver<JobEvent>,
    questions: Receiver<Question>,
    loader: Loader,
    loads: (Sender<LoadEvent>, Receiver<LoadEvent>),
    tickets: Vec<LoadTicket>,
    /// Whether the jobs' questions go to the state; while not, they wait in their channel.
    feed_questions: bool,
    journal: TempDir,
}

impl Harness {
    fn new() -> Harness {
        Harness::with_vfs(Vfs::with_local())
    }

    /// The harness whose engine and loader reach the files through `vfs`.
    fn with_vfs(vfs: Vfs) -> Harness {
        let journal = TempDir::new().expect("a journal folder");
        let (jobs, events, questions) = jobs_with(vfs.clone(), journal.path());
        Harness {
            jobs,
            events,
            questions,
            loader: Loader::new(vfs),
            loads: mpsc::channel(),
            tickets: Vec::new(),
            feed_questions: true,
            journal,
        }
    }

    /// The state with the left pane at `left` and the right one at `right`, both listed.
    fn open(&mut self, left: &Path, right: &Path) -> AppState {
        let (mut state, effects) = AppState::new(local(left), local(right), None);
        self.carry_out(&mut state, effects);
        self.until(&mut state, "both listings", |state| {
            state
                .panes()
                .iter()
                .all(|pane| pane.active_tab().status() == LoadStatus::Ready)
        });
        state
    }

    /// Does the job effects and the loads of `effects` as the controller would, and gives the
    /// others.
    fn carry_out(&mut self, state: &mut AppState, effects: Vec<Effect>) -> Vec<Effect> {
        let mut rest = Vec::new();
        for effect in effects {
            match effect {
                Effect::Job(effect) => {
                    if let Some(started) = self.jobs.carry_out(effect) {
                        state.track(started);
                    }
                    state.set_history(self.jobs.history());
                }
                Effect::Load(request) => {
                    let tx = self.loads.0.clone();
                    let ticket = self.loader.request(request, move |event| {
                        let _ = tx.send(event);
                    });
                    self.tickets.push(ticket);
                }
                other => rest.push(other),
            }
        }
        rest
    }

    /// Hands the engine's events and questions and the loader's events to the state, doing
    /// what it asks, until `done` holds; gives every other effect it asked for meanwhile.
    fn until(
        &mut self,
        state: &mut AppState,
        what: &str,
        done: impl Fn(&AppState) -> bool,
    ) -> Vec<Effect> {
        let deadline = Instant::now() + WAIT;
        let mut seen = Vec::new();
        while !done(state) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            let effects = if let Ok(event) = self.events.try_recv() {
                if matches!(event, JobEvent::Finished { .. }) {
                    state.set_history(self.jobs.history());
                }
                state.job_event(event)
            } else if let Some(question) = self
                .feed_questions
                .then(|| self.questions.try_recv().ok())
                .flatten()
            {
                state.question(question)
            } else if let Ok(event) = self.loads.1.try_recv() {
                state.loaded(event)
            } else {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            };
            let rest = self.carry_out(state, effects);
            seen.extend(rest);
        }
        seen
    }

    /// Does `effects` and waits until no job is under way.
    fn run(&mut self, state: &mut AppState, effects: Vec<Effect>) -> Vec<Effect> {
        let mut seen = self.carry_out(state, effects);
        seen.extend(self.until(state, "the jobs to end", |state| state.active_jobs() == 0));
        seen
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.tickets.clear();
        self.jobs.close_down(WAIT);
    }
}

fn key(state: &mut AppState, key: Key, shift: bool) -> Vec<Effect> {
    let mods = rf_ui::keys::Mods {
        shift,
        ..rf_ui::keys::Mods::default()
    };
    let command = rf_ui::keys::command_for(&char::from(key).to_string(), mods, Os::Windows)
        .expect("a shortcut");
    state
        .key(command, mods, Paging::rows(10), Instant::now())
        .expect("the window takes it")
}

/// The toolbar's 새 폴더 (Ctrl+Shift+N).
fn new_folder(state: &mut AppState) -> Vec<Effect> {
    state
        .key(
            rf_ui::keys::Command::NewFolder,
            rf_ui::keys::Mods::NONE,
            Paging::rows(10),
            Instant::now(),
        )
        .expect("the window takes it")
}

/// Clicks the row called `name` in pane `side`.
fn click(state: &mut AppState, side: usize, name: &str) {
    let row = state.panes()[side]
        .active_tab()
        .visible()
        .iter()
        .position(|entry| entry.name == name)
        .unwrap_or_else(|| panic!("{name} is listed"));
    state.click_row(side, row, false, false);
}

fn selected_names(state: &AppState, side: usize) -> Vec<String> {
    let tab = state.panes()[side].active_tab();
    tab.selection()
        .indices(tab.visible())
        .into_iter()
        .map(|row| tab.visible()[row].name.to_string_lossy().into_owned())
        .collect()
}

/// Two folders, `left` and `right`, in a temporary folder.
fn folders() -> (TempDir, PathBuf, PathBuf) {
    let dir = TempDir::new().expect("a temporary folder");
    let (left, right) = (dir.path().join("left"), dir.path().join("right"));
    std::fs::create_dir_all(&left).expect("left");
    std::fs::create_dir_all(&right).expect("right");
    (dir, left, right)
}

#[test]
fn create_folder_selects_output() {
    let (_dir, left, right) = folders();
    write(&left.join("x.txt"), "x");
    let mut harness = Harness::new();
    let mut state = harness.open(&left, &right);

    assert_eq!(new_folder(&mut state), []);
    let effects = state.name_confirmed("자료");
    harness.run(&mut state, effects);
    assert!(left.join("자료").is_dir());
    // The listing (or the watch) brings the new folder, and it is the selection.
    harness.until(&mut state, "the new folder to show", |state| {
        selected_names(state, LEFT) == ["자료"]
    });
    let tab = state.panes()[LEFT].active_tab();
    assert_eq!(tab.selection().cursor(), Some(0));

    // A second one with the same name gets a numbered name, which is selected in turn.
    new_folder(&mut state);
    let effects = state.name_confirmed("자료");
    harness.run(&mut state, effects);
    let numbered = if cfg!(target_os = "macos") {
        "자료 2"
    } else {
        "자료 (2)"
    };
    assert!(left.join(numbered).is_dir());
    harness.until(&mut state, "the numbered folder to show", |state| {
        selected_names(state, LEFT) == [numbered]
    });
}

#[test]
fn rename_onto_existing_name_reports_and_keeps_both() {
    let (_dir, left, right) = folders();
    write(&left.join("a.txt"), "A");
    write(&left.join("b.txt"), "B");
    let mut harness = Harness::new();
    let mut state = harness.open(&left, &right);

    click(&mut state, LEFT, "a.txt");
    assert_eq!(key(&mut state, Key::F2, false), []);
    // A name the listing has: refused before any job, the name typed kept, with why.
    assert_eq!(state.name_confirmed("b.txt"), []);
    let refused = |state: &AppState, typed: &str| match state.modal() {
        Some(Modal::Name(dialog)) => {
            assert_eq!(dialog.text, typed);
            assert_eq!(
                dialog.refused.as_ref().map(|(_, why)| *why),
                Some(rf_ui::dialogs::Refused::Item(ErrorKind::AlreadyExists))
            );
            assert_eq!(
                dialog.check(),
                NameCheck::Invalid("같은 이름의 항목이 이미 있습니다".to_owned())
            );
        }
        other => panic!("the rename window: {other:?}"),
    };
    refused(&state, "b.txt");
    state.dialog_cancelled();
    // A name the listing does not know yet (another program made it since): the engine finds
    // it taken and keeps both, and the rename asks again with the name typed, which tells of it
    // in place of the notice.
    write(&left.join("c.txt"), "C");
    assert_eq!(key(&mut state, Key::F2, false), []);
    let effects = state.name_confirmed("c.txt");
    let seen = harness.run(&mut state, effects);
    assert!(
        !seen
            .iter()
            .any(|effect| matches!(effect, Effect::Notice(_))),
        "{seen:?}"
    );
    refused(&state, "c.txt");
    // Nothing was written over: the files are as they were.
    assert_eq!(read(&left.join("a.txt")), "A");
    assert_eq!(read(&left.join("b.txt")), "B");
    assert_eq!(read(&left.join("c.txt")), "C");
    assert_eq!(std::fs::read_dir(&left).expect("left").count(), 3);
}

#[test]
fn trash_refused_asks_before_permanent_delete() {
    let (_dir, left, right) = folders();
    write(&left.join("a.txt"), "A");
    let mut harness = Harness::new();
    let mut state = harness.open(&left, &right);

    click(&mut state, LEFT, "a.txt");
    let effects = key(&mut state, Key::Delete, false);
    let [Effect::CheckTrash { paths }] = effects.as_slice() else {
        panic!("the trash is looked for first: {effects:?}");
    };
    assert_eq!(*paths, [local(&left.join("a.txt"))]);
    // Linux has no trash; elsewhere this test plays the folder without one, so that no file
    // of a test goes to the user's trash.
    if cfg!(target_os = "linux") {
        assert!(!rf_platform::trash_supported(&local(&left)));
    }
    let effects = state.trash_checked(Vec::new(), paths.clone());
    assert_eq!(harness.carry_out(&mut state, effects), []);
    let Some(Modal::Confirm(confirm)) = state.modal() else {
        panic!("the user is asked: {:?}", state.modal());
    };
    assert_eq!(
        confirm.message,
        "휴지통을 쓸 수 없는 위치입니다.\n항목 1개를 영구 삭제할까요? 되돌릴 수 없습니다."
    );
    assert_eq!(state.active_jobs(), 0);
    assert!(
        left.join("a.txt").exists(),
        "nothing is deleted before a yes"
    );
    // No keeps it.
    assert_eq!(state.dialog_cancelled(), []);
    assert!(left.join("a.txt").exists());

    // On Linux the engine's own trash refuses too, and the same question follows.
    if cfg!(target_os = "linux") {
        let trash = JobSpec::Delete(DeleteSpec {
            paths: vec![local(&left.join("a.txt"))],
            method: DeleteMethod::Trash,
            errors: ErrorPolicy::Continue,
            retried: false,
        });
        let effect = Effect::Job(JobEffect::Submit {
            spec: trash,
            origin: Some(LEFT),
        });
        harness.run(&mut state, vec![effect]);
        let Some(Modal::Confirm(confirm)) = state.modal() else {
            panic!("the refused item is offered for a permanent delete");
        };
        assert_eq!(
            confirm.purpose,
            ConfirmPurpose::DeletePermanently(vec![local(&left.join("a.txt"))])
        );
        assert!(left.join("a.txt").exists());
        assert_eq!(state.dialog_cancelled(), []);
        assert!(left.join("a.txt").exists());
    }

    // Yes deletes it for good.
    state.trash_checked(Vec::new(), paths.clone());
    let effects = state.confirm_accepted();
    harness.run(&mut state, effects);
    assert!(!left.join("a.txt").exists());
}

#[test]
fn move_then_undo_restores() {
    let (_dir, left, right) = folders();
    write(&left.join("m.txt"), "M");
    let mut harness = Harness::new();
    let mut state = harness.open(&left, &right);

    click(&mut state, LEFT, "m.txt");
    let dest = local(&right);
    let effects = state.transfer(LEFT, TransferMode::Move, &dest, TransferOptions::default());
    let seen = harness.run(&mut state, effects);
    assert!(!left.join("m.txt").exists());
    assert_eq!(read(&right.join("m.txt")), "M");
    let Some(Effect::Toast {
        token,
        text,
        action,
        time,
    }) = seen
        .iter()
        .find(|effect| matches!(effect, Effect::Toast { .. }))
    else {
        panic!("a toast: {seen:?}");
    };
    assert_eq!(
        (text.as_str(), action.as_str(), *time),
        ("항목 1개를 이동했습니다", "되돌리기", None)
    );
    assert!(state.can_undo());

    // Its button undoes the move.
    let effects = state.toast_clicked(*token);
    assert_eq!(effects, [Effect::Job(JobEffect::Undo)]);
    let seen = harness.run(&mut state, effects);
    assert_eq!(read(&left.join("m.txt")), "M");
    assert!(!right.join("m.txt").exists());
    assert!(
        seen.iter().any(|effect| matches!(
            effect,
            Effect::Toast { text, .. } if text == "이동을 되돌렸습니다"
        )),
        "{seen:?}"
    );
    assert!(!state.can_undo());
    assert!(state.can_redo());
}

/// Names that came whole for the selected files are given by one job, and one undo gives the files back
/// the names they had: also two that change names with each other.
#[test]
fn undo_puts_given_names_back() {
    let (_dir, left, right) = folders();
    for name in ["a.txt", "b.txt", "c.txt", "d.txt"] {
        write(&left.join(name), name);
    }
    let mut harness = Harness::new();
    let mut state = harness.open(&left, &right);
    select_all(&mut state, LEFT);
    let names = [Some("b.txt"), Some("a.txt"), None, Some("여행.txt")];
    let names = names.into_iter().map(|name| name.map(str::to_owned));
    let given = Given {
        names: names.collect(),
    };
    assert!(state.open_batch_for(LEFT, 2, Some(given)));
    let window = state.batch().expect("the window is open");
    let (vfs, token) = (Vfs::with_local(), rf_vfs::CancelToken::new());
    let look = Look::at(&window.chosen, &vfs, &jiff::tz::TimeZone::UTC, &token);
    let given = window.given().expect("the names");
    let found = plan_given(given, &window.chosen, &look, || false);
    let planned = Planned {
        id: window.id,
        number: window.number,
        found: Ok(found.expect("nobody stopped it")),
    };
    assert_eq!(state.batch_planned(planned), []);
    let effects = state.batch_confirmed();
    assert_eq!(effects.len(), 1, "one job");
    harness.run(&mut state, effects);
    for (name, held) in [
        ("a.txt", "b.txt"),
        ("b.txt", "a.txt"),
        ("c.txt", "c.txt"),
        ("여행.txt", "d.txt"),
    ] {
        assert_eq!(read(&left.join(name)), held);
    }
    assert!(state.can_undo());
    let undo = rf_ui::keys::Command::Undo;
    let effects = state
        .key(
            undo,
            rf_ui::keys::Mods::NONE,
            Paging::rows(10),
            Instant::now(),
        )
        .expect("the window takes it");
    harness.run(&mut state, effects);
    for name in ["a.txt", "b.txt", "c.txt", "d.txt"] {
        assert_eq!(read(&left.join(name)), name);
    }
    assert!(!left.join("여행.txt").exists());
}

#[test]
fn the_history_rows_follow_the_engine_and_their_buttons_undo_and_redo() {
    let (dir, left, right) = folders();
    write(&left.join("m.txt"), "M");
    // The panes show other folders, so nothing on screen judges the rows (that is for the
    // state's own tests: a listing here would wait for a watch this harness has not got).
    let (view_a, view_b) = (dir.path().join("view-a"), dir.path().join("view-b"));
    std::fs::create_dir_all(&view_a).expect("view-a");
    std::fs::create_dir_all(&view_b).expect("view-b");
    let mut harness = Harness::new();
    let mut state = harness.open(&view_a, &view_b);
    let rows = |state: &AppState| state.history_view(&jiff::tz::TimeZone::UTC, SystemTime::now());

    let spec = JobSpec::Transfer(
        TransferSpec::into_dir(
            TransferMode::Move,
            &[local(&left.join("m.txt"))],
            &local(&right),
            TransferOptions::default(),
        )
        .expect("a transfer"),
    );
    let effects = vec![Effect::Job(JobEffect::Submit { spec, origin: None })];
    harness.run(&mut state, effects);
    // The move is the one record: the next to undo, and nothing to do again. The record the
    // engine kept says what the row says.
    let view = rows(&state);
    let said = "이동: m.txt → right";
    assert_eq!(view.undo.len(), 1, "{view:?}");
    assert_eq!(view.undo[0].text, said);
    assert!(view.undo[0].next && view.undo[0].runnable);
    assert_eq!(view.redo, []);
    // A record the engine noted just now has a time, not the epoch's blank (`14:32`, or with the
    // day when the date changed since the job ended).
    assert!(!view.undo[0].time.is_empty(), "{view:?}");

    // The row's button is the key's: it undoes the move, and the move moves to the other list.
    let effects = state.history_run(false, 0);
    assert_eq!(effects, [Effect::Job(JobEffect::Undo)]);
    harness.run(&mut state, effects);
    assert_eq!(read(&left.join("m.txt")), "M");
    let view = rows(&state);
    assert!(view.undo.is_empty(), "{view:?}");
    assert_eq!(view.redo.len(), 1, "{view:?}");
    // What doing it again does is the move it undid.
    assert_eq!(view.redo[0].text, said);
    assert!(view.redo[0].next && view.redo[0].runnable);

    // And its button redoes it, which puts the move back first in the list of what can be
    // undone, worded as it was.
    let effects = state.history_run(true, 0);
    assert_eq!(effects, [Effect::Job(JobEffect::Redo)]);
    harness.run(&mut state, effects);
    assert_eq!(read(&right.join("m.txt")), "M");
    let view = rows(&state);
    assert_eq!(view.undo.len(), 1, "{view:?}");
    assert_eq!(view.undo[0].text, said);
    assert_eq!(view.redo, []);
}

#[test]
fn a_dragged_move_offers_its_undo_for_a_moment() {
    let (_dir, left, right) = folders();
    write(&left.join("m.txt"), "M");
    let mut harness = Harness::new();
    let mut state = harness.open(&left, &right);

    // A drag of `m.txt` dropped on the right pane's list.
    let row = state.panes()[LEFT]
        .active_tab()
        .visible()
        .iter()
        .position(|entry| entry.name == "m.txt")
        .expect("m.txt is listed");
    state.press_row(LEFT, row, false, false);
    let id = state.drag_id();
    let list = DropSpot::Pane {
        side: RIGHT,
        row: None,
    };
    assert!(state.drop_offer(id, list).is_some());
    let effects = state.drop_items(id, list);
    let seen = harness.run(&mut state, effects);
    assert!(!left.join("m.txt").exists());
    assert_eq!(read(&right.join("m.txt")), "M");
    // DND-07: for 5 seconds, a toast says what the drag moved, and its button undoes it.
    let Some(Effect::Toast {
        token,
        text,
        action,
        time,
    }) = seen
        .iter()
        .find(|effect| matches!(effect, Effect::Toast { .. }))
    else {
        panic!("a toast: {seen:?}");
    };
    assert_eq!(
        (text.as_str(), action.as_str(), *time),
        ("항목 1개를 옮겼습니다", "되돌리기", Some(MOVE_TOAST_TIME))
    );
    let effects = state.toast_clicked(*token);
    assert_eq!(effects, [Effect::Job(JobEffect::Undo)]);
    harness.run(&mut state, effects);
    assert_eq!(read(&left.join("m.txt")), "M");
    assert!(!right.join("m.txt").exists());
}

#[test]
fn files_another_app_drops_are_copied_or_moved_by_the_apps_own_job() {
    let (dir, left, right) = folders();
    let elsewhere = dir.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).expect("elsewhere");
    write(&elsewhere.join("a.txt"), "A");
    write(&elsewhere.join("b.txt"), "B");
    let mut harness = Harness::new();
    let mut state = harness.open(&left, &right);
    let dropped = |name: &str| DroppedItems {
        paths: vec![elsewhere.join(name)],
        ..DroppedItems::default()
    };

    // As winit tells a drop (X11): the files alone, into the folder the active pane shows, which
    // the drag allows only to copy.
    let active = DropSpot::Pane {
        side: state.active(),
        row: None,
    };
    let (done, effects) = state.outside_drop(
        Some(active),
        dropped("a.txt"),
        DragMods::default(),
        Effects::COPY,
        false,
    );
    assert_eq!(done, Some(DropEffect::Copy));
    harness.run(&mut state, effects);
    assert_eq!(read(&left.join("a.txt")), "A");
    assert_eq!(read(&elsewhere.join("a.txt")), "A");

    // A move the drag allows (File Explorer's, Finder's): the app's own job moves it, so the
    // original goes only once its copy is made, and the move offers its undo (DND-07).
    let list = DropSpot::Pane {
        side: RIGHT,
        row: None,
    };
    let (done, effects) = state.outside_drop(
        Some(list),
        dropped("b.txt"),
        DragMods::default(),
        Effects::COPY | Effects::MOVE,
        false,
    );
    assert_eq!(done, Some(DropEffect::Move));
    let seen = harness.run(&mut state, effects);
    assert!(!elsewhere.join("b.txt").exists());
    assert_eq!(read(&right.join("b.txt")), "B");
    assert!(
        seen.iter().any(|effect| matches!(
            effect,
            Effect::Toast { text, time, .. }
                if text == "항목 1개를 옮겼습니다" && *time == Some(MOVE_TOAST_TIME)
        )),
        "{seen:?}"
    );
}

#[test]
fn undo_disabled_while_running() {
    let (dir, left, right) = folders();
    write(&left.join("first.txt"), "1");
    write(&left.join("m.txt"), "M");
    let blocker = dir.path().join("blocker");
    std::fs::create_dir_all(&blocker).expect("blocker");
    write(&blocker.join("b.txt"), "new");
    write(&right.join("b.txt"), "old");
    let mut harness = Harness::new();
    let mut state = harness.open(&left, &right);

    // Two moves: after the second is undone, the first is still there to undo.
    let dest = local(&right);
    for name in ["first.txt", "m.txt"] {
        click(&mut state, LEFT, name);
        let effects = state.transfer(LEFT, TransferMode::Move, &dest, TransferOptions::default());
        harness.run(&mut state, effects);
        harness.until(&mut state, "the moved file to leave", |state| {
            state.panes()[LEFT]
                .active_tab()
                .visible()
                .iter()
                .all(|entry| entry.name != name)
        });
    }
    assert!(state.can_undo());

    // A copy that waits for the answer to its conflict holds the lane the undo runs in. Its
    // question is held back from the window for now.
    harness.feed_questions = false;
    let effect = Effect::Job(JobEffect::Submit {
        spec: copy(&blocker.join("b.txt"), &right),
        origin: Some(RIGHT),
    });
    harness.carry_out(&mut state, vec![effect]);
    let question = harness.questions.recv_timeout(WAIT).expect("the copy asks");

    // Undo the move: it waits behind the copy, and while it does, no other undo or redo starts.
    let ctrl = rf_ui::keys::Mods {
        ctrl: true,
        ..rf_ui::keys::Mods::default()
    };
    let undo = rf_ui::keys::Command::Undo;
    let effects = state.key(undo.clone(), ctrl, Paging::rows(10), Instant::now());
    assert_eq!(effects, Some(vec![Effect::Job(JobEffect::Undo)]));
    harness.carry_out(&mut state, effects.unwrap_or_default());
    // The first move is next on the list, but nothing starts while the undo is under way.
    assert!(harness.jobs.history().top.is_some());
    assert!(!state.can_undo());
    assert!(!state.can_redo());
    assert_eq!(state.active_jobs(), 2);
    assert_eq!(harness.jobs.engine().undo(), None, "the engine agrees");
    assert_eq!(
        state.key(undo, ctrl, Paging::rows(10), Instant::now()),
        Some(vec![])
    );
    assert_eq!(
        state.key(
            rf_ui::keys::Command::Redo,
            ctrl,
            Paging::rows(10),
            Instant::now()
        ),
        Some(vec![])
    );
    assert!(!left.join("m.txt").exists() && right.join("m.txt").exists());

    // The question reaches the window now, and the copy skips its conflict.
    state.question(question);
    harness.feed_questions = true;
    assert!(matches!(state.modal(), Some(Modal::Conflict(_))));
    // It ends, the undo runs and puts the file back.
    let effects = state.conflict_answered(ConflictChoice::Skip, false);
    harness.run(&mut state, effects);
    assert_eq!(read(&left.join("m.txt")), "M");
    assert_eq!(read(&right.join("first.txt")), "1");
    assert_eq!(read(&right.join("b.txt")), "old");
    assert!(state.can_undo());
    assert!(state.can_redo());
    assert_eq!(
        state.key(
            rf_ui::keys::Command::Redo,
            ctrl,
            Paging::rows(10),
            Instant::now()
        ),
        Some(vec![Effect::Job(JobEffect::Redo)])
    );
}

#[test]
fn a_question_during_shutdown_waits_for_the_release_and_the_job_is_recovered() {
    let (_dir, left, right) = folders();
    write(&left.join("a.txt"), "new");
    write(&right.join("a.txt"), "old");
    let mut harness = Harness::new();
    let mut state = harness.open(&left, &right);

    // A copy that meets a conflict; its question is on its way to the window.
    harness.feed_questions = false;
    click(&mut state, LEFT, "a.txt");
    let dest = local(&right);
    let effects = state.transfer(LEFT, TransferMode::Copy, &dest, TransferOptions::default());
    harness.carry_out(&mut state, effects);
    let question = harness.questions.recv_timeout(WAIT).expect("the copy asks");
    let job = question.job;

    // The user closes the window meanwhile: a job runs, so the window asks, and the user ends.
    assert_eq!(state.request_close(), []);
    assert_eq!(state.confirm_accepted(), [Effect::Quit]);
    // The question reaches the window during the shutdown: it does not show, and nothing
    // answers it here.
    assert_eq!(state.question(question), []);
    assert_eq!(state.modal(), None);
    assert_eq!(harness.jobs.resolver().open_questions(), 1);

    // What `Effect::Quit` does: the engine shuts down first (the job waits for its answer, so
    // the whole time), then the release answers the question.
    assert!(!harness.jobs.close_down(Duration::from_millis(300)));
    assert_eq!(harness.jobs.resolver().open_questions(), 0);
    assert_eq!(outcome_of(&harness.events, job), Outcome::Cancelled);
    assert_eq!(read(&right.join("a.txt")), "old");
    assert_eq!(std::fs::read_dir(&right).expect("right").count(), 1);

    // The next start offers the job again: it was cut off, not cancelled by the user.
    let (next, events, _questions) = jobs(harness.journal.path());
    let deadline = Instant::now() + WAIT;
    let recovered = loop {
        let left = deadline
            .checked_duration_since(Instant::now())
            .expect("the journal is read in time");
        if let Ok(JobEvent::Recovered { jobs, .. }) = events.recv_timeout(left) {
            break jobs;
        }
    };
    assert_eq!(
        recovered.iter().map(|job| job.id).collect::<Vec<_>>(),
        [job]
    );
    assert!(next.close_down_with_grace(WAIT, WAIT));
}

/// Selects every row of pane `side` (Ctrl+A).
fn select_all(state: &mut AppState, side: usize) {
    state.activate(side);
    state
        .key(
            rf_ui::keys::Command::SelectAll,
            rf_ui::keys::Mods::NONE,
            Paging::rows(10),
            Instant::now(),
        )
        .expect("the window takes it");
}

/// The token of the toast among `seen` that says `text` and offers 자세히.
fn details_toast(seen: &[Effect], text: &str) -> u64 {
    seen.iter()
        .find_map(|effect| match effect {
            Effect::Toast {
                token,
                text: said,
                action,
                ..
            } if said == text && action == "자세히" => Some(*token),
            _ => None,
        })
        .unwrap_or_else(|| panic!("a toast saying {text}: {seen:?}"))
}

/// The paths each record of the undo history says its copy made, the oldest job first.
fn copies_recorded(harness: &Harness) -> Vec<Vec<VPath>> {
    harness
        .jobs
        .history()
        .undo
        .iter()
        .map(|record| match record {
            UndoRecord::Copied { created, .. } => {
                created.iter().map(|item| item.path.clone()).collect()
            }
            other => panic!("the record of a copy: {other:?}"),
        })
        .collect()
}

#[test]
fn retrying_the_failures_redoes_only_what_failed() {
    let (_dir, left, right) = folders();
    write(&left.join("a.txt"), "a1");
    write(&left.join("b.txt"), "b1");
    write(&left.join("c.txt"), "c1");
    // A folder has the name of `b.txt` at the target: no file replaces a folder.
    std::fs::create_dir(right.join("b.txt")).expect("a folder in the way");
    let mut harness = Harness::new();
    let mut state = harness.open(&left, &right);
    select_all(&mut state, LEFT);
    // `c.txt` goes after it was chosen: it is gone when the job comes to it.
    std::fs::remove_file(left.join("c.txt")).expect("c.txt goes");

    // The policy under which asking for a done item again would do the most harm.
    let options = TransferOptions {
        conflict: ConflictPolicy::Overwrite,
        ..TransferOptions::default()
    };
    let effects = state.transfer(LEFT, TransferMode::Copy, &local(&right), options);
    let seen = harness.run(&mut state, effects);
    assert_eq!(read(&right.join("a.txt")), "a1");
    assert!(right.join("b.txt").is_dir() && !right.join("c.txt").exists());
    let token = details_toast(&seen, "항목 2개를 처리하지 못했습니다");
    assert_eq!(state.toast_clicked(token), []);
    let Some(Modal::Failures(failures)) = state.modal() else {
        panic!("the failed items: {:?}", state.modal());
    };
    assert_eq!(failures.lines.len(), 2, "{failures:?}");
    assert!(failures.retry.is_some(), "다시 시도 is offered");

    // Before the retry, the copy the first run made is edited, and so is its source: a retry
    // that copied `a.txt` again would write "a2" over the edit. The folder in the way goes, so
    // `b.txt` can be copied now; `c.txt` is still gone.
    write(&right.join("a.txt"), "edited");
    write(&left.join("a.txt"), "a2");
    std::fs::remove_dir(right.join("b.txt")).expect("the folder goes");
    let effects = state.failures_retried();
    assert_eq!(state.modal(), None);
    let seen = harness.run(&mut state, effects);
    // The failed item that can go now went; the done one was not touched.
    assert_eq!(read(&right.join("b.txt")), "b1");
    assert_eq!(read(&right.join("a.txt")), "edited");
    assert!(!right.join("c.txt").exists());

    // The item whose source is gone failed again, and stays listed, with a retry of its own.
    let token = details_toast(&seen, "항목 1개를 처리하지 못했습니다");
    state.toast_clicked(token);
    let Some(Modal::Failures(failures)) = state.modal() else {
        panic!("the item that failed again: {:?}", state.modal());
    };
    assert_eq!(
        failures.lines,
        [format!("{}: 찾을 수 없습니다", local(&left.join("c.txt")))]
    );
    let Some(JobSpec::Transfer(next)) = failures.retry.as_ref().map(|retry| &retry.spec) else {
        panic!("the retry of the retry: {failures:?}");
    };
    assert_eq!((next.mode, next.options), (TransferMode::Copy, options));
    assert_eq!(next.items.len(), 1);
    assert_eq!(next.items[0].source, local(&left.join("c.txt")));
    assert_eq!(next.items[0].target, local(&right.join("c.txt")));
    state.dialog_cancelled();

    // The undo history keeps the original job and its retry apart: each took back by itself.
    assert_eq!(
        copies_recorded(&harness),
        [
            vec![local(&right.join("a.txt"))],
            vec![local(&right.join("b.txt"))]
        ]
    );
    let rows = state.history_view(&jiff::tz::TimeZone::UTC, SystemTime::now());
    assert_eq!(rows.undo.len(), 2, "{rows:?}");
}

/// F7 then the picker's button: the copy of the chosen items of the left pane into the right
/// pane's folder, as the window submits it (with the error policy of its settings).
fn copy_by_picker(state: &mut AppState) -> Vec<Effect> {
    key(state, Key::F7, false);
    assert!(
        matches!(state.modal(), Some(Modal::Pick(_))),
        "{:?}",
        state.modal()
    );
    state.pick_confirmed()
}

/// Waits for the question about the item of `harness`'s job that failed, and gives the path
/// of that item.
fn error_asked(harness: &mut Harness, state: &mut AppState) -> VPath {
    harness.until(state, "the question about a failed item", |state| {
        matches!(state.modal(), Some(Modal::Error(_)))
    });
    let Some(Modal::Error(question)) = state.modal() else {
        unreachable!("`until` waited for it")
    };
    question.failure.source.clone().expect("the item's source")
}

#[test]
fn ask_per_file_tries_again_and_remembers_a_skip_for_the_rest() {
    let (_dir, left, right) = folders();
    for name in ["ok.txt", "x.txt", "y.txt", "z.txt"] {
        write(&left.join(name), name);
    }
    let mut harness = Harness::new();
    let mut state = harness.open(&left, &right);
    state.set_on_error(OnError::Ask);
    select_all(&mut state, LEFT);
    // Three of the four go after they were chosen.
    for name in ["x.txt", "y.txt", "z.txt"] {
        std::fs::remove_file(left.join(name)).expect("the source goes");
    }
    let effects = copy_by_picker(&mut state);
    harness.carry_out(&mut state, effects);

    // The job stops at the first one and asks. The file comes back, and 다시 시도 takes it.
    assert_eq!(
        error_asked(&mut harness, &mut state),
        local(&left.join("x.txt"))
    );
    assert_eq!(harness.jobs.resolver().open_questions(), 1);
    write(&left.join("x.txt"), "back");
    let effects = state.error_answered(ErrorChoice::Retry, false);
    assert_eq!(state.modal(), None);
    harness.carry_out(&mut state, effects);

    // It asks about the next one: 건너뛰기 with 남은 오류에도 같은 선택. The third one fails
    // too, and nothing asks about it: the job ends by itself.
    assert_eq!(
        error_asked(&mut harness, &mut state),
        local(&left.join("y.txt"))
    );
    let effects = state.error_answered(ErrorChoice::Skip, true);
    let mut seen = harness.carry_out(&mut state, effects);
    seen.extend(harness.until(&mut state, "the job to end", |state| {
        state.active_jobs() == 0
    }));
    assert_eq!(state.modal(), None);
    assert_eq!(harness.jobs.resolver().open_questions(), 0);
    assert_eq!(read(&right.join("ok.txt")), "ok.txt");
    assert_eq!(read(&right.join("x.txt")), "back");
    assert!(!right.join("y.txt").exists() && !right.join("z.txt").exists());
    // The two that were left out are listed at the end, as without the question, and can be
    // tried again from there.
    let token = details_toast(&seen, "항목 2개를 처리하지 못했습니다");
    state.toast_clicked(token);
    let Some(Modal::Failures(failures)) = state.modal() else {
        panic!("the failed items: {:?}", state.modal());
    };
    assert_eq!(
        failures.lines,
        ["y.txt", "z.txt"].map(|name| format!("{}: 찾을 수 없습니다", local(&left.join(name))))
    );
    // Its retry asks about a failure too: it keeps the policy of the job it comes from.
    let Some(JobSpec::Transfer(retry)) = failures.retry.as_ref().map(|retry| &retry.spec) else {
        panic!("a retry: {failures:?}");
    };
    assert_eq!(retry.options.errors, ErrorPolicy::Ask);
}

#[test]
fn closing_the_error_window_skips_that_item_and_stopping_ends_the_job() {
    let (_dir, left, right) = folders();
    for name in ["a.txt", "b.txt", "c.txt", "d.txt"] {
        write(&left.join(name), name);
    }
    let mut harness = Harness::new();
    let mut state = harness.open(&left, &right);
    state.set_on_error(OnError::Ask);
    select_all(&mut state, LEFT);
    for name in ["a.txt", "b.txt", "c.txt"] {
        std::fs::remove_file(left.join(name)).expect("the source goes");
    }
    let effects = copy_by_picker(&mut state);
    harness.carry_out(&mut state, effects);

    // Esc on the first question leaves that item out, this once: the job goes on, and asks
    // about the next one again.
    assert_eq!(
        error_asked(&mut harness, &mut state),
        local(&left.join("a.txt"))
    );
    let effects = state.dialog_cancelled();
    assert_eq!(state.modal(), None);
    harness.carry_out(&mut state, effects);
    assert_eq!(
        error_asked(&mut harness, &mut state),
        local(&left.join("b.txt"))
    );
    // 중단 stops the job there: nothing asks about `c.txt`, and `d.txt`, which would have
    // copied, is not copied.
    let effects = state.error_answered(ErrorChoice::Abort, false);
    harness.carry_out(&mut state, effects);
    harness.until(&mut state, "the job to end", |state| {
        state.active_jobs() == 0
    });
    assert_eq!(state.modal(), None);
    assert_eq!(harness.jobs.resolver().open_questions(), 0);
    assert_eq!(std::fs::read_dir(&right).expect("right").count(), 0);
    assert_eq!(read(&left.join("d.txt")), "d.txt");
}

#[test]
fn stopping_in_mid_run_keeps_what_was_done_and_says_what_was_not() {
    let (_dir, left, right) = folders();
    for name in ["a.txt", "b.txt", "c.txt", "d.txt"] {
        write(&left.join(name), name);
    }
    // A folder has the name of `b.txt` at the target: under 덮어쓰기 that item fails when the
    // job comes to it, after `a.txt` was written (on every system: no rights are needed).
    std::fs::create_dir(right.join("b.txt")).expect("a folder in the way");
    let mut harness = Harness::new();
    let mut state = harness.open(&left, &right);
    state.set_on_error(OnError::Ask);
    select_all(&mut state, LEFT);
    key(&mut state, Key::F7, false);
    state.pick_policy(ConflictPolicy::Overwrite);
    let effects = state.pick_confirmed();
    harness.carry_out(&mut state, effects);

    // The job asks about `b.txt`, with `a.txt` already in place. 중단.
    assert_eq!(
        error_asked(&mut harness, &mut state),
        local(&left.join("b.txt"))
    );
    assert_eq!(read(&right.join("a.txt")), "a.txt");
    let effects = state.error_answered(ErrorChoice::Abort, false);
    let mut seen = harness.carry_out(&mut state, effects);
    seen.extend(harness.until(&mut state, "the job to end", |state| {
        state.active_jobs() == 0
    }));
    assert_eq!(state.modal(), None);

    // On disk: what was done stays done, nothing after the stop was started, the folder in
    // the way is as it was, and every source is still there (a copy).
    assert_eq!(read(&right.join("a.txt")), "a.txt");
    assert!(right.join("b.txt").is_dir());
    assert!(!right.join("c.txt").exists() && !right.join("d.txt").exists());
    for name in ["a.txt", "b.txt", "c.txt", "d.txt"] {
        assert_eq!(read(&left.join(name)), name);
    }
    // The copy that was made has its undo record: stopping took nothing back by itself.
    assert_eq!(
        copies_recorded(&harness),
        [vec![local(&right.join("a.txt"))]]
    );

    // The notice says that the job was stopped and that two items were never processed.
    let token = details_toast(
        &seen,
        "복사를 중단했습니다 · 실패 1개 · 남은 항목 2개는 처리하지 않았습니다",
    );
    state.toast_clicked(token);
    let Some(Modal::Failures(failures)) = state.modal() else {
        panic!("the failed items: {:?}", state.modal());
    };
    // The window says it first, then lists the item the job stopped at. No 다시 시도: it
    // would copy `b.txt` alone and leave `c.txt` and `d.txt` out without a word.
    assert_eq!(failures.lines.len(), 2, "{failures:?}");
    assert_eq!(
        failures.lines[0],
        "복사를 중단했습니다. 아래 항목에서 멈췄고 그 뒤의 항목 2개는 처리하지 않았습니다. \
         마저 하려면 복사를 다시 시작하세요."
    );
    assert!(
        failures.lines[1].starts_with(&local(&left.join("b.txt")).to_string()),
        "{failures:?}"
    );
    assert_eq!(failures.retry, None);
    assert_eq!(state.failures_retried(), []);
}

#[test]
fn without_the_setting_a_failed_item_asks_nothing() {
    let (_dir, left, right) = folders();
    write(&left.join("a.txt"), "a");
    write(&left.join("b.txt"), "b");
    let mut harness = Harness::new();
    let mut state = harness.open(&left, &right);
    assert_eq!(state.on_error(), OnError::Continue);
    select_all(&mut state, LEFT);
    std::fs::remove_file(left.join("a.txt")).expect("the source goes");
    let effects = copy_by_picker(&mut state);
    // The job runs to its end with no question: the other item is copied, and the failed one
    // is told of at the end.
    let seen = harness.run(&mut state, effects);
    assert_eq!(state.modal(), None);
    assert_eq!(read(&right.join("b.txt")), "b");
    details_toast(&seen, "항목 1개를 처리하지 못했습니다");
}

#[test]
fn a_conditional_answer_for_the_rest_overwrites_only_what_meets_it() {
    let (_dir, left, right) = folders();
    let at = |secs: u64| SystemTime::UNIX_EPOCH + Duration::from_secs(secs);
    let set_modified = |path: &Path, secs: u64| {
        rf_platform::set_times(&local(path), Some(at(secs)), None, None).expect("the time is set");
    };
    let modified = |path: &Path| {
        let meta = std::fs::metadata(path).expect("the file is there");
        meta.modified().expect("its time")
    };
    // `a.txt` and `c.txt` are newer in the left pane; `b.txt` is newer at the target.
    for (name, source_secs, target_secs) in [
        ("a.txt", 1_700_000_600, 1_700_000_000),
        ("b.txt", 1_700_000_000, 1_700_000_600),
        ("c.txt", 1_700_000_600, 1_700_000_000),
    ] {
        write(&left.join(name), "new");
        write(&right.join(name), "old");
        set_modified(&left.join(name), source_secs);
        set_modified(&right.join(name), target_secs);
    }
    let mut harness = Harness::new();
    let mut state = harness.open(&left, &right);
    select_all(&mut state, LEFT);
    // A copy that asks about a name that is taken.
    let dest = local(&right);
    let effects = state.transfer(LEFT, TransferMode::Copy, &dest, TransferOptions::default());
    harness.carry_out(&mut state, effects);
    harness.until(&mut state, "the first conflict", |state| {
        matches!(state.modal(), Some(Modal::Conflict(_)))
    });
    let Some(Modal::Conflict(question)) = state.modal() else {
        unreachable!("`until` waited for it")
    };
    // The window can say what the choice does to this file: `a.txt` would be replaced.
    assert_eq!(question.conflict.target, local(&right.join("a.txt")));
    assert!(question.would_overwrite(ConflictChoice::OverwriteIfNewer));
    assert!(!question.would_overwrite(ConflictChoice::OverwriteIfSizeDiffers));

    // 더 새 파일만 덮어쓰기 with 남은 충돌에도 같은 선택 적용: asked once, and each of the conflicts
    // that follow is decided by the same condition.
    let effects = state.conflict_answered(ConflictChoice::OverwriteIfNewer, true);
    let mut seen = harness.carry_out(&mut state, effects);
    seen.extend(harness.until(&mut state, "the job to end", |state| {
        state.active_jobs() == 0
    }));
    assert_eq!(state.modal(), None);
    assert_eq!(harness.jobs.resolver().open_questions(), 0);
    assert_eq!(read(&right.join("a.txt")), "new");
    assert_eq!(read(&right.join("c.txt")), "new");
    // The file that is newer at the target is as it was: its content and its time.
    assert_eq!(read(&right.join("b.txt")), "old");
    assert_eq!(modified(&right.join("b.txt")), at(1_700_000_600));
    assert!(
        seen.iter().any(|effect| matches!(
            effect,
            Effect::Toast { text, .. } if text == "항목 3개 중 2개를 복사했습니다 · 1개 건너뜀"
        )),
        "{seen:?}"
    );
}

/// 링크는 가리키는 것을 복사 (XFER-11): with the box on, the copy of a link is what it points
/// at; without, it is a link. A symbolic link needs no rights on Unix; on Windows it does, so
/// this runs there by hand only.
#[cfg(unix)]
#[test]
fn a_copy_follows_a_link_only_with_its_box_on() {
    for follow in [false, true] {
        let (dir, left, right) = folders();
        let outside = dir.path().join("outside.txt");
        write(&outside, "pointed at");
        std::os::unix::fs::symlink(&outside, left.join("link.txt")).expect("a link");
        let mut harness = Harness::new();
        let mut state = harness.open(&left, &right);
        click(&mut state, LEFT, "link.txt");
        key(&mut state, Key::F7, false);
        if follow {
            state.pick_follow_links_toggled();
        }
        let effects = state.pick_confirmed();
        harness.run(&mut state, effects);
        let copied = right.join("link.txt");
        let is_link = std::fs::symlink_metadata(&copied)
            .expect("the copy is there")
            .file_type()
            .is_symlink();
        assert_eq!(is_link, !follow, "follow links: {follow}");
        assert_eq!(read(&copied), "pointed at");
    }
}

/// Where there is no trash (Linux), the undo of a copy trashes nothing: the copies stay until the
/// user has them deleted for good. These tests run only there: elsewhere the undo would send the
/// copies to the user's own trash.
#[cfg(target_os = "linux")]
mod without_a_trash {
    use rf_jobs::{Compared, CopyFound, CreatedItem};
    use rf_vfs::CancelToken;

    use super::*;

    /// Ctrl+Z, as the window takes it.
    fn undo_key(state: &mut AppState) -> Vec<Effect> {
        let ctrl = rf_ui::keys::Mods {
            ctrl: true,
            ..rf_ui::keys::Mods::default()
        };
        state
            .key(
                rf_ui::keys::Command::Undo,
                ctrl,
                Paging::rows(10),
                Instant::now(),
            )
            .expect("the window takes it")
    }

    /// A check of copies a worker is to make: its token, each copy as the copy left it with its
    /// original, and the copy's time.
    type Check = (u64, Vec<(CreatedItem, VPath)>, Option<SystemTime>);

    /// The one check of copies among `effects`.
    fn the_check(effects: &[Effect]) -> Check {
        let checks: Vec<Check> = effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::CheckCopies { token, copies, at } => Some((*token, copies.clone(), *at)),
                _ => None,
            })
            .collect();
        let [check] = checks.as_slice() else {
            panic!("one check of the copies: {effects:?}");
        };
        check.clone()
    }

    /// The copies of `check` with their originals, in path order.
    fn pairs((_, copies, _): &Check) -> Vec<(VPath, VPath)> {
        let mut pairs: Vec<(VPath, VPath)> = copies
            .iter()
            .map(|(made, original)| (made.path.clone(), original.clone()))
            .collect();
        pairs.sort_by_key(|(copy, _)| copy.to_string());
        pairs
    }

    /// What the worker finds for `check`, as the controller has it look.
    fn look(harness: &Harness, (_, copies, at): &Check) -> Vec<CopyFound> {
        copies
            .iter()
            .map(|(made, original)| {
                harness
                    .loader
                    .check_copy(made, *at, original, &CancelToken::new())
            })
            .collect()
    }

    /// The user is offered the copies for a permanent delete once their originals are found as
    /// they were, and the copy is undone once they are gone.
    #[test]
    fn undo_of_a_copy_without_a_trash_offers_the_copies_for_good() {
        let (_dir, left, right) = folders();
        write(&left.join("a.txt"), "A");
        std::fs::create_dir_all(left.join("docs")).expect("docs");
        write(&left.join("docs").join("x.txt"), "X");
        write(&left.join("older.txt"), "O");
        let mut harness = Harness::new();
        let mut state = harness.open(&left, &right);

        // An older job, to undo once the copy is undone.
        click(&mut state, LEFT, "older.txt");
        key(&mut state, Key::F2, false);
        let effects = state.name_confirmed("renamed.txt");
        harness.run(&mut state, effects);
        let older = harness.jobs.history().top.expect("the rename's record");

        click(&mut state, LEFT, "a.txt");
        let docs = state.panes()[LEFT]
            .active_tab()
            .visible()
            .iter()
            .position(|entry| entry.name == "docs")
            .expect("docs is listed");
        state.click_row(LEFT, docs, true, false);
        let dest = local(&right);
        let effects = state.transfer(LEFT, TransferMode::Copy, &dest, TransferOptions::default());
        harness.run(&mut state, effects);
        assert_eq!(read(&right.join("docs").join("x.txt")), "X");
        let copied = harness.jobs.history().top.expect("the copy's record");

        // The undo trashes nothing, keeps its record for another try, and asks a worker about the
        // copies and their originals before anything is offered.
        let effects = undo_key(&mut state);
        let seen = harness.run(&mut state, effects);
        assert!(right.join("a.txt").exists() && right.join("docs").exists());
        assert_eq!(harness.jobs.history().top.as_ref(), Some(&copied));
        assert_eq!(state.modal(), None);
        let check = the_check(&seen);
        assert_eq!(
            pairs(&check),
            [
                (local(&right.join("a.txt")), local(&left.join("a.txt"))),
                (local(&right.join("docs")), local(&left.join("docs"))),
            ]
        );
        let found = look(&harness, &check);
        assert_eq!(found, [CopyFound::SAME, CopyFound::SAME]);

        // The copies are offered, each by its whole path, as a danger confirmation.
        state.copies_checked(check.0, &found);
        let Some(Modal::Confirm(confirm)) = state.modal() else {
            panic!("the copies are offered: {:?}", state.modal());
        };
        assert!(confirm.danger);
        let mut lines = confirm.lines.clone();
        lines.sort();
        assert_eq!(
            lines,
            [
                local(&right.join("a.txt")).to_string(),
                local(&right.join("docs")).to_string()
            ]
        );

        // Yes: the delete of the copies looks at each one and its original once more, then
        // the copies go for good, the originals stay, and the copy is undone: the next undo is
        // the older job's.
        let effects = state.confirm_accepted();
        assert!(
            right.join("a.txt").exists(),
            "nothing is deleted before the job runs"
        );
        let seen = harness.run(&mut state, effects);
        assert!(!right.join("a.txt").exists() && !right.join("docs").exists());
        assert_eq!(read(&left.join("a.txt")), "A");
        assert_eq!(read(&left.join("docs").join("x.txt")), "X");
        assert!(
            seen.iter().any(|effect| matches!(
                effect,
                Effect::Toast { text, .. } if text == "복사본 2개를 영구 삭제해 복사를 되돌렸습니다"
            )),
            "{seen:?}"
        );
        assert_eq!(harness.jobs.history().top, Some(older));
    }

    /// An original removed after the copy: the copy is the only one left, and is never offered.
    #[test]
    fn undo_of_a_copy_whose_original_is_gone_keeps_the_copy() {
        let (_dir, left, right) = folders();
        write(&left.join("a.txt"), "A");
        let mut harness = Harness::new();
        let mut state = harness.open(&left, &right);
        click(&mut state, LEFT, "a.txt");
        let dest = local(&right);
        let effects = state.transfer(LEFT, TransferMode::Copy, &dest, TransferOptions::default());
        harness.run(&mut state, effects);
        let copied = harness.jobs.history().top.expect("the copy's record");
        std::fs::remove_file(left.join("a.txt")).expect("the original goes");

        let effects = undo_key(&mut state);
        let seen = harness.run(&mut state, effects);
        let check = the_check(&seen);
        let found = look(&harness, &check);
        assert_eq!(
            found,
            [CopyFound {
                copy: Compared::Same,
                original: Compared::Missing
            }]
        );
        let effects = state.copies_checked(check.0, &found);
        assert_eq!(state.modal(), None, "nothing is offered");
        let Some((token, text)) = effects.iter().find_map(|effect| match effect {
            Effect::Toast { token, text, .. } => Some((*token, text.clone())),
            _ => None,
        }) else {
            panic!("a toast: {effects:?}");
        };
        assert_eq!(text, "항목 1개를 처리하지 못했습니다");
        state.toast_clicked(token);
        let Some(Modal::Failures(failures)) = state.modal() else {
            panic!("the copy and why: {:?}", state.modal());
        };
        assert_eq!(
            failures.lines,
            [format!(
                "{}: 휴지통으로 보낼 수 없습니다. 원본이 없어 복사본을 지우지 않았습니다",
                local(&right.join("a.txt"))
            )]
        );
        assert_eq!(read(&right.join("a.txt")), "A");
        // The record stays: the undo can be tried again.
        assert_eq!(harness.jobs.history().top, Some(copied));
    }

    /// The copies offered, and something changed before the user said yes: an original removed,
    /// or a copy written to. The delete of the copies keeps that copy.
    #[test]
    fn a_change_after_the_offer_keeps_that_copy() {
        for change in ["original removed", "copy written"] {
            let (_dir, left, right) = folders();
            write(&left.join("a.txt"), "A");
            write(&left.join("b.txt"), "B");
            let mut harness = Harness::new();
            let mut state = harness.open(&left, &right);
            click(&mut state, LEFT, "a.txt");
            state.click_row(LEFT, 1, true, false);
            let dest = local(&right);
            let effects =
                state.transfer(LEFT, TransferMode::Copy, &dest, TransferOptions::default());
            harness.run(&mut state, effects);
            let copied = harness.jobs.history().top.expect("the copy's record");
            let effects = undo_key(&mut state);
            let seen = harness.run(&mut state, effects);
            let check = the_check(&seen);
            let found = look(&harness, &check);
            state.copies_checked(check.0, &found);
            assert!(
                matches!(state.modal(), Some(Modal::Confirm(_))),
                "{change}: the copies are offered"
            );

            if change == "original removed" {
                std::fs::remove_file(left.join("b.txt")).expect("the original goes");
            } else {
                write(&right.join("b.txt"), "written since");
            }
            let effects = state.confirm_accepted();
            let seen = harness.run(&mut state, effects);
            assert!(
                seen.iter().any(|effect| matches!(
                    effect,
                    Effect::Toast { text, .. } if text == "항목 1개를 처리하지 못했습니다"
                )),
                "{change}: {seen:?}"
            );
            assert!(!right.join("a.txt").exists(), "{change}");
            assert!(right.join("b.txt").exists(), "{change}");
            // The record stays: the undo can be tried again.
            assert_eq!(harness.jobs.history().top, Some(copied), "{change}");
        }
    }
}

#[test]
fn a_waiting_job_moved_along_the_queue_runs_in_its_new_place() {
    let (_dir, left, right) = folders();
    let names = ["a.txt", "b.txt", "c.txt", "d.txt"];
    for name in names {
        write(&left.join(name), name);
    }
    // The first copy asks about a name that is taken, and holds its lane until it is answered:
    // the three behind it wait meanwhile.
    write(&right.join("a.txt"), "there");
    let mut harness = Harness::new();
    harness.feed_questions = false;
    let mut state = harness.open(&left, &right);
    for name in names {
        let submit = Effect::Job(JobEffect::Submit {
            spec: copy(&left.join(name), &right),
            origin: None,
        });
        harness.carry_out(&mut state, vec![submit]);
    }
    // What each row of the panel says its job works on, in the rows' order.
    let details = |state: &AppState| -> Vec<String> {
        state
            .job_rows()
            .iter()
            .map(|row| row.detail.clone())
            .collect()
    };
    let shown = |order: [&str; 4]| -> Vec<String> {
        let [running, rest @ ..] = order;
        std::iter::once(format!("{running}.txt → right"))
            .chain(rest.iter().map(|name| format!("복사 · {name}.txt → right")))
            .collect()
    };
    // The first one asks; the others wait in the order they were asked for, which the engine
    // has told (the last one can go up).
    harness.until(&mut state, "the queue behind the job that asks", |state| {
        let rows = state.job_rows();
        rows.len() == 4 && rows[0].waiting && rows[3].queued.is_some_and(|moves| moves.up)
    });
    assert_eq!(details(&state), shown(["a", "b", "c", "d"]));
    // The job a worker has taken up does not move, and the first that waits goes no further
    // up, nor the last further down.
    assert_eq!(state.job_move(0, false), []);
    assert_eq!(state.job_move(0, true), []);
    assert_eq!(state.job_move(1, true), []);
    assert_eq!(state.job_move(3, false), []);

    // 위로 of `d` twice, then 아래로 of `b`: the engine's queue is d, c, b.
    for (row, up, order) in [
        (3, true, ["a", "b", "d", "c"]),
        (2, true, ["a", "d", "b", "c"]),
        (2, false, ["a", "d", "c", "b"]),
    ] {
        let effects = state.job_move(row, up);
        assert!(
            matches!(effects.as_slice(), [Effect::Job(JobEffect::MoveTo { .. })]),
            "{effects:?}"
        );
        harness.carry_out(&mut state, effects);
        let wanted = shown(order);
        harness.until(&mut state, "the queue's new order", |state| {
            details(state) == wanted
        });
    }
    // The job that asks is where it was through all this, and nothing has been copied.
    assert!(state.job_rows()[0].waiting);
    assert!(!right.join("d.txt").exists());

    // Its question is answered (the file that is there stays): the jobs that waited then run
    // one after the other, in the order the queue has now.
    harness.feed_questions = true;
    harness.until(&mut state, "the question", |state| {
        matches!(state.modal(), Some(Modal::Conflict(_)))
    });
    let effects = state.conflict_answered(ConflictChoice::Skip, false);
    harness.run(&mut state, effects);
    assert_eq!(read(&right.join("a.txt")), "there");
    for name in ["b.txt", "c.txt", "d.txt"] {
        assert_eq!(read(&right.join(name)), name);
    }
    // 최근 완료 lists them the newest first.
    let ended: Vec<String> = state
        .recent_rows()
        .iter()
        .rev()
        .map(|row| row.detail.clone())
        .collect();
    assert_eq!(
        ended,
        [
            "a.txt → right",
            "d.txt → right",
            "c.txt → right",
            "b.txt → right"
        ]
    );
    assert_eq!(state.job_rows(), []);
}

#[test]
fn a_move_is_one_place_when_a_worker_has_just_taken_the_job_ahead() {
    let (_dir, left, right) = folders();
    let names = ["h.txt", "x.txt", "b.txt", "j.txt", "c.txt"];
    for name in names {
        write(&left.join(name), name);
    }
    // The first two copies each ask about a name that is taken, and each holds the lane until
    // it is answered.
    write(&right.join("h.txt"), "there");
    write(&right.join("x.txt"), "there");
    let mut harness = Harness::new();
    let mut state = harness.open(&left, &right);
    for name in names {
        let submit = Effect::Job(JobEffect::Submit {
            spec: copy(&left.join(name), &right),
            origin: None,
        });
        harness.carry_out(&mut state, vec![submit]);
    }
    // What the rows of the jobs that wait say, in their order.
    let waiting = |state: &AppState| -> Vec<String> {
        state
            .job_rows()
            .iter()
            .filter(|row| row.queued.is_some())
            .map(|row| row.detail.clone())
            .collect()
    };
    let queued = |names: &[&str]| -> Vec<String> {
        names
            .iter()
            .map(|name| format!("복사 · {name}.txt → right"))
            .collect()
    };
    harness.until(
        &mut state,
        "the first copy to ask before its queue",
        |state| {
            matches!(state.modal(), Some(Modal::Conflict(_)))
                && state.job_rows().len() == 5
                && state.job_rows()[4].queued.is_some_and(|moves| moves.up)
        },
    );
    assert_eq!(waiting(&state), queued(&["x", "b", "j", "c"]));

    // The first copy is answered and ends, and a worker takes `x` up, which asks in its turn.
    // The engine tells that `x` has started and then the queue `x` left: the window stops
    // between the two, as it does when a click comes in that moment.
    harness.feed_questions = false;
    let effects = state.conflict_answered(ConflictChoice::Skip, false);
    harness.carry_out(&mut state, effects);
    harness.until(&mut state, "a worker to take the second copy", |state| {
        state
            .job_rows()
            .iter()
            .any(|row| row.detail == "x.txt → right")
    });
    assert_eq!(waiting(&state), queued(&["b", "j", "c"]));

    // 아래로 of `b`: one place down among those that wait, which is behind `j` in the engine's
    // queue b, j, c, and not behind `c`, where the place `j` had in the queue of four would
    // put it.
    let row = state
        .job_rows()
        .iter()
        .position(|row| row.detail == "복사 · b.txt → right")
        .expect("the row of b");
    let effects = state.job_move(row, false);
    assert!(
        matches!(
            effects.as_slice(),
            [Effect::Job(JobEffect::MoveTo { position: 1, .. })]
        ),
        "{effects:?}"
    );
    harness.carry_out(&mut state, effects);
    let wanted = queued(&["j", "b", "c"]);
    harness.until(&mut state, "the queue's new order", |state| {
        waiting(state) == wanted
    });

    // `x` is answered, and the others run in that order.
    harness.feed_questions = true;
    harness.until(&mut state, "the second copy's question", |state| {
        matches!(state.modal(), Some(Modal::Conflict(_)))
    });
    let effects = state.conflict_answered(ConflictChoice::Skip, false);
    harness.run(&mut state, effects);
    let ended: Vec<String> = state
        .recent_rows()
        .iter()
        .rev()
        .map(|row| row.detail.clone())
        .collect();
    let ran = ["h", "x", "j", "b", "c"].map(|name| format!("{name}.txt → right"));
    assert_eq!(ended, ran);
}

#[test]
fn a_running_copy_names_the_file_it_is_at_in_its_row() {
    let (_dir, left, right) = folders();
    write(&left.join("보고서.txt"), "new");
    // The copy asks before it writes: its row holds still at its one file.
    write(&right.join("보고서.txt"), "old");
    let mut harness = Harness::new();
    harness.feed_questions = false;
    let mut state = harness.open(&left, &right);
    click(&mut state, LEFT, "보고서.txt");
    let effects = state.transfer(
        LEFT,
        TransferMode::Copy,
        &local(&right),
        TransferOptions::default(),
    );
    harness.carry_out(&mut state, effects);
    harness.until(&mut state, "the copy to ask", |state| {
        state.job_rows().first().is_some_and(|row| row.waiting)
    });
    // It overwrites: the engine's report names the file while it is copied, and the row shows
    // its name; the job's last report names none, and the row goes with the job.
    harness.feed_questions = true;
    harness.until(&mut state, "the question", |state| {
        matches!(state.modal(), Some(Modal::Conflict(_)))
    });
    let effects = state.conflict_answered(ConflictChoice::Overwrite, false);
    harness.carry_out(&mut state, effects);
    harness.until(&mut state, "the row to name the file", |state| {
        state
            .job_rows()
            .first()
            .is_some_and(|row| row.current == "보고서.txt")
    });
    let row = &state.job_rows()[0];
    assert_eq!((row.title.as_str(), row.queued), ("복사 중", None));
    harness.run(&mut state, Vec::new());
    assert_eq!(state.job_rows(), []);
    assert_eq!(read(&right.join("보고서.txt")), "new");
}

/// 휴지통 in the window with a trash of the test's own (a freedesktop trash in a temporary
/// folder, never the user's): what goes to it is listed there, comes back by 복원, goes there
/// again by the undo, and an emptying asks first.
#[cfg(unix)]
mod a_trash_of_its_own {
    use rf_jobs::testkit::{Fault, FaultyProvider};
    use rf_platform::FreedesktopTrash;
    use rf_vfs::{ShellPlace, ShellProvider, SystemDrives};

    use super::*;

    /// A home folder, another folder and a trash, all in one temporary folder, and the files
    /// reached as the app reaches them, but for the trash.
    struct Bin {
        _dir: TempDir,
        home: PathBuf,
        other: PathBuf,
        trash: FreedesktopTrash,
        vfs: Vfs,
    }

    fn bin() -> Bin {
        let dir = TempDir::new().expect("a temporary folder");
        let base = dir.path().canonicalize().expect("its path");
        let (home, other) = (base.join("home"), base.join("other"));
        std::fs::create_dir_all(&home).expect("home");
        std::fs::create_dir_all(&other).expect("other");
        let root = base.join("data").join("Trash");
        let mut vfs = Vfs::new();
        vfs.register(FaultyProvider::local(vec![Fault::TrashInto {
            root: root.clone(),
        }]));
        vfs.register(Arc::new(ShellProvider::with_sources(
            Arc::new(FreedesktopTrash::new(&root)),
            Arc::new(SystemDrives),
        )));
        Bin {
            _dir: dir,
            home,
            other,
            trash: FreedesktopTrash::new(&root),
            vfs,
        }
    }

    /// The names the rows of pane `side` show.
    fn shown(state: &AppState, side: usize) -> Vec<String> {
        state.panes()[side]
            .active_tab()
            .visible()
            .iter()
            .map(|entry| entry.shown_name().to_string_lossy().into_owned())
            .collect()
    }

    /// Whether pane `side` shows the trash, listed, with the rows called `names`.
    fn lists(state: &AppState, side: usize, names: &[&str]) -> bool {
        let tab = state.panes()[side].active_tab();
        tab.location() == &ShellPlace::Trash.path()
            && tab.status() == LoadStatus::Ready
            && shown(state, side) == names
    }

    /// Sends the files `names` of the home folder to the test's trash through the window: their
    /// rows selected, Delete, the trash found there.
    fn trash_through_the_window(harness: &mut Harness, state: &mut AppState, names: &[&str]) {
        for (i, name) in names.iter().enumerate() {
            let row = shown(state, LEFT)
                .iter()
                .position(|shown| shown == name)
                .unwrap_or_else(|| panic!("{name} is listed"));
            state.click_row(LEFT, row, i > 0, false);
        }
        let effects = key(state, Key::Delete, false);
        let [Effect::CheckTrash { paths, .. }] = effects.as_slice() else {
            panic!("the trash is looked for: {effects:?}");
        };
        let effects = state.trash_checked(paths.clone(), Vec::new());
        harness.run(state, effects);
    }

    #[test]
    fn a_trashed_file_is_listed_restored_put_back_by_the_undo_and_listed_again() {
        let bin = bin();
        write(&bin.home.join("a.txt"), "A");
        let mut harness = Harness::with_vfs(bin.vfs.clone());
        let mut state = harness.open(&bin.home, &bin.other);
        trash_through_the_window(&mut harness, &mut state, &["a.txt"]);
        assert!(!bin.home.join("a.txt").exists());
        assert_eq!(bin.trash.list().expect("the trash").len(), 1);

        // The right pane shows the trash: the item, by the name it had and where it was.
        state.activate(RIGHT);
        let effects = state.go_to(ShellPlace::Trash.path());
        harness.carry_out(&mut state, effects);
        harness.until(&mut state, "the trash's listing", |state| {
            lists(state, RIGHT, &["a.txt"])
        });
        let entry = &state.panes()[RIGHT].active_tab().visible()[0];
        assert_eq!(entry.origin.as_deref(), Some(bin.home.as_path()));

        // 복원 puts it back where it was; the trash's list follows.
        state.click_row(RIGHT, 0, false, false);
        let effects = state
            .trash_command("restore")
            .expect("a command of the trash");
        let seen = harness.run(&mut state, effects);
        assert_eq!(read(&bin.home.join("a.txt")), "A");
        harness.until(&mut state, "the empty trash", |state| {
            lists(state, RIGHT, &[])
        });
        assert!(
            seen.iter().any(|effect| matches!(
                effect,
                Effect::Toast { text, action, .. }
                    if text == "항목 1개를 ‘home’ 폴더로 복원했습니다" && action == "되돌리기"
            )),
            "{seen:?}"
        );

        // Ctrl+Z sends it to the trash again, and the list shows it there again.
        let undo = rf_ui::keys::command_for(
            "z",
            rf_ui::keys::Mods {
                ctrl: true,
                ..rf_ui::keys::Mods::NONE
            },
            Os::Windows,
        )
        .expect("the undo key");
        let effects = state
            .key(
                undo,
                rf_ui::keys::Mods::NONE,
                Paging::rows(10),
                Instant::now(),
            )
            .expect("the window takes it");
        harness.run(&mut state, effects);
        assert!(!bin.home.join("a.txt").exists());
        harness.until(&mut state, "the trash's listing again", |state| {
            lists(state, RIGHT, &["a.txt"])
        });
        assert_eq!(bin.trash.list().expect("the trash").len(), 1);
    }

    #[test]
    fn emptying_the_trash_asks_first_and_then_deletes_what_it_holds() {
        let bin = bin();
        write(&bin.home.join("a.txt"), "A");
        write(&bin.home.join("b.txt"), "B");
        write(&bin.other.join("keep.txt"), "K");
        let mut harness = Harness::with_vfs(bin.vfs.clone());
        let mut state = harness.open(&bin.home, &bin.other);
        trash_through_the_window(&mut harness, &mut state, &["a.txt", "b.txt"]);
        let effects = state.go_to(ShellPlace::Trash.path());
        harness.carry_out(&mut state, effects);
        harness.until(&mut state, "the trash's listing", |state| {
            lists(state, LEFT, &["a.txt", "b.txt"])
        });

        // 휴지통 비우기… reads the trash again and asks; No keeps everything.
        let effects = state.trash_command("empty-trash").expect("a command");
        harness.carry_out(&mut state, effects);
        harness.until(&mut state, "the question", |state| {
            matches!(state.modal(), Some(Modal::Confirm(_)))
        });
        let Some(Modal::Confirm(confirm)) = state.modal() else {
            unreachable!("the question shows");
        };
        // It holds the items it counted, with their records as the trash lists them.
        let ConfirmPurpose::EmptyTrash(mut counted) = confirm.purpose.clone() else {
            panic!("the question of an emptying: {:?}", confirm.purpose);
        };
        let mut listed = bin.trash.list().expect("the trash");
        counted.sort_by(|a, b| a.name.cmp(&b.name));
        listed.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(counted, listed);
        assert_eq!(
            confirm.message,
            "휴지통의 항목 2개(2 바이트)를 모두 영구 삭제할까요?\n되돌릴 수 없습니다."
        );
        assert!(confirm.danger);
        assert_eq!(state.dialog_cancelled(), []);
        assert_eq!(bin.trash.list().expect("the trash").len(), 2);

        // Yes empties it, and nothing outside it.
        let effects = state.trash_command("empty-trash").expect("a command");
        harness.carry_out(&mut state, effects);
        harness.until(&mut state, "the question", |state| {
            matches!(state.modal(), Some(Modal::Confirm(_)))
        });
        let effects = state.confirm_accepted();
        harness.run(&mut state, effects);
        assert_eq!(bin.trash.list().expect("the trash"), []);
        harness.until(&mut state, "the empty list", |state| {
            lists(state, LEFT, &[])
        });
        assert_eq!(read(&bin.other.join("keep.txt")), "K");
        // The emptying leaves no record of its own to undo: the last one is still the trash's.
        assert!(matches!(
            harness.jobs.history().top,
            Some(UndoRecord::Trashed { .. })
        ));
    }

    /// The question of 휴지통 비우기… in pane `side`, which shows the trash: asked, read again,
    /// shown.
    fn ask_to_empty(harness: &mut Harness, state: &mut AppState) {
        let effects = state.trash_command("empty-trash").expect("a command");
        harness.carry_out(state, effects);
        harness.until(state, "the question", |state| {
            matches!(state.modal(), Some(Modal::Confirm(_)))
        });
    }

    /// The names the test's trash holds, sorted.
    fn in_bin(bin: &Bin) -> Vec<String> {
        let mut names: Vec<String> = bin
            .trash
            .list()
            .expect("the trash")
            .into_iter()
            .map(|item| item.name.to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// Whether a toast among `effects` says `text`, with the button `button`.
    fn says(effects: &[Effect], text: &str, button: &str) -> bool {
        effects.iter().any(|effect| {
            matches!(effect, Effect::Toast { text: said, action, .. } if said == text && action == button)
        })
    }

    #[test]
    fn the_trash_is_emptied_from_a_folder_while_no_pane_shows_it() {
        let bin = bin();
        write(&bin.home.join("a.txt"), "A");
        write(&bin.home.join("b.txt"), "B");
        write(&bin.home.join("keep.txt"), "K");
        let mut harness = Harness::with_vfs(bin.vfs.clone());
        let mut state = harness.open(&bin.home, &bin.other);
        trash_through_the_window(&mut harness, &mut state, &["a.txt", "b.txt"]);
        ask_to_empty(&mut harness, &mut state);
        let Some(Modal::Confirm(confirm)) = state.modal() else {
            unreachable!("the question shows");
        };
        assert!(confirm.message.contains("항목 2개"), "{}", confirm.message);
        let effects = state.confirm_accepted();
        let seen = harness.run(&mut state, effects);
        assert_eq!(in_bin(&bin), [] as [String; 0]);
        assert!(says(&seen, "휴지통을 비웠습니다(항목 2개)", ""), "{seen:?}");
        // Both panes show the folders they did.
        for (side, folder) in [(LEFT, &bin.home), (RIGHT, &bin.other)] {
            let tab = state.panes()[side].active_tab();
            assert_eq!(tab.location(), &local(folder));
        }
        assert_eq!(read(&bin.home.join("keep.txt")), "K");
    }

    #[test]
    fn everything_in_the_trash_goes_back_and_one_undo_sends_it_there_again() {
        let bin = bin();
        write(&bin.home.join("a.txt"), "A");
        write(&bin.home.join("b.txt"), "B");
        let mut harness = Harness::with_vfs(bin.vfs.clone());
        let mut state = harness.open(&bin.home, &bin.other);
        trash_through_the_window(&mut harness, &mut state, &["a.txt", "b.txt"]);
        state.activate(RIGHT);
        let effects = state.go_to(ShellPlace::Trash.path());
        harness.carry_out(&mut state, effects);
        harness.until(&mut state, "the trash's listing", |state| {
            lists(state, RIGHT, &["a.txt", "b.txt"])
        });
        let effects = state.trash_command("restore-all").expect("a command");
        let seen = harness.run(&mut state, effects);
        assert_eq!(read(&bin.home.join("a.txt")), "A");
        assert_eq!(read(&bin.home.join("b.txt")), "B");
        assert_eq!(in_bin(&bin), [] as [String; 0]);
        assert!(
            says(&seen, "항목 2개를 ‘home’ 폴더로 복원했습니다", "되돌리기"),
            "{seen:?}"
        );
        let undo = rf_ui::keys::Command::Undo;
        let none = rf_ui::keys::Mods::NONE;
        let effects = state
            .key(undo, none, Paging::rows(10), Instant::now())
            .expect("the window takes it");
        harness.run(&mut state, effects);
        assert_eq!(in_bin(&bin), ["a.txt", "b.txt"]);
        assert!(!bin.home.join("a.txt").exists());
    }

    /// The state with the trash, which holds the files `names` of the home folder, in the right
    /// pane.
    fn with_the_trash_open(harness: &mut Harness, bin: &Bin, names: &[&str]) -> AppState {
        for name in names {
            write(&bin.home.join(name), name);
        }
        let mut state = harness.open(&bin.home, &bin.other);
        trash_through_the_window(harness, &mut state, names);
        state.activate(RIGHT);
        let effects = state.go_to(ShellPlace::Trash.path());
        harness.carry_out(&mut state, effects);
        harness.until(&mut state, "the trash's listing", |state| {
            lists(state, RIGHT, names)
        });
        state
    }

    /// The texts of the toasts among `effects`.
    fn toasts(effects: &[Effect]) -> Vec<&str> {
        effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Toast { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn restoring_everything_twice_at_once_restores_it_once() {
        let bin = bin();
        let mut harness = Harness::with_vfs(bin.vfs.clone());
        let mut state = with_the_trash_open(&mut harness, &bin, &["a.txt", "b.txt"]);
        // A double press: the second one comes while the job of the first runs.
        let mut seen = Vec::new();
        for _ in 0..2 {
            let effects = state.trash_command("restore-all").expect("a command");
            seen.extend(harness.carry_out(&mut state, effects));
        }
        seen.extend(harness.run(&mut state, Vec::new()));
        assert_eq!(toasts(&seen), ["항목 2개를 ‘home’ 폴더로 복원했습니다"]);
        // And once more when it has ended, before the trash is read again.
        let effects = state.trash_command("restore-all").expect("a command");
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, Effect::Job(_))),
            "{effects:?}"
        );
        assert_eq!(read(&bin.home.join("a.txt")), "a.txt");
        assert_eq!(read(&bin.home.join("b.txt")), "b.txt");
    }

    #[test]
    fn an_emptying_counts_the_items_it_deleted_itself() {
        let bin = bin();
        let mut harness = Harness::with_vfs(bin.vfs.clone());
        for (others, told) in [
            (1, "휴지통을 비웠습니다(항목 1개)"),
            (2, "휴지통을 비웠습니다"),
        ] {
            let mut state = with_the_trash_open(&mut harness, &bin, &["a.txt", "b.txt"]);
            ask_to_empty(&mut harness, &mut state);
            // Another app deletes items while the question waits.
            for item in bin.trash.list().expect("the trash").iter().take(others) {
                bin.trash.delete_forever(item).expect("it goes");
            }
            let effects = state.confirm_accepted();
            let seen = harness.run(&mut state, effects);
            assert_eq!(toasts(&seen), [told]);
            assert_eq!(in_bin(&bin), [] as [String; 0]);
        }
    }

    #[test]
    fn an_item_trashed_while_the_question_is_open_stays_in_the_trash() {
        let bin = bin();
        write(&bin.home.join("a.txt"), "A");
        write(&bin.home.join("b.txt"), "B");
        let mut harness = Harness::with_vfs(bin.vfs.clone());
        let mut state = harness.open(&bin.home, &bin.other);
        trash_through_the_window(&mut harness, &mut state, &["a.txt"]);
        state.activate(RIGHT);
        let effects = state.go_to(ShellPlace::Trash.path());
        harness.carry_out(&mut state, effects);
        harness.until(&mut state, "the trash's listing", |state| {
            lists(state, RIGHT, &["a.txt"])
        });
        ask_to_empty(&mut harness, &mut state);
        let Some(Modal::Confirm(confirm)) = state.modal() else {
            unreachable!("the question shows");
        };
        assert!(confirm.message.contains("항목 1개"), "{}", confirm.message);
        // Another app trashes b while the question is open.
        bin.trash
            .move_to_trash(&local(&bin.home.join("b.txt")))
            .expect("b goes to the trash");
        let effects = state.confirm_accepted();
        harness.run(&mut state, effects);
        // What the question counted is gone; what came after it stays.
        assert_eq!(in_bin(&bin), ["b.txt"]);
    }

    #[test]
    fn a_trash_queued_behind_a_copy_is_not_emptied_by_an_earlier_question() {
        let bin = bin();
        write(&bin.home.join("a.txt"), "A");
        write(&bin.home.join("보고서.txt"), "kept");
        write(&bin.home.join("x.txt"), "new");
        write(&bin.other.join("x.txt"), "old");
        let mut harness = Harness::with_vfs(bin.vfs.clone());
        let mut state = harness.open(&bin.home, &bin.other);
        trash_through_the_window(&mut harness, &mut state, &["a.txt"]);
        // A copy that waits on its question holds the main lane.
        harness.feed_questions = false;
        click(&mut state, LEFT, "x.txt");
        let effects = state.transfer(
            LEFT,
            TransferMode::Copy,
            &local(&bin.other),
            TransferOptions::default(),
        );
        harness.carry_out(&mut state, effects);
        harness.until(&mut state, "the copy to ask", |state| {
            state.job_rows().first().is_some_and(|row| row.waiting)
        });
        // The report goes to the trash: its job waits behind the copy.
        click(&mut state, LEFT, "보고서.txt");
        let effects = key(&mut state, Key::Delete, false);
        let [Effect::CheckTrash { paths, .. }] = effects.as_slice() else {
            panic!("the trash is looked for: {effects:?}");
        };
        let effects = state.trash_checked(paths.clone(), Vec::new());
        harness.carry_out(&mut state, effects);
        // The trash shows a.txt alone, and the question counts it alone.
        state.activate(RIGHT);
        let effects = state.go_to(ShellPlace::Trash.path());
        harness.carry_out(&mut state, effects);
        harness.until(&mut state, "the trash's listing", |state| {
            lists(state, RIGHT, &["a.txt"])
        });
        ask_to_empty(&mut harness, &mut state);
        let Some(Modal::Confirm(confirm)) = state.modal() else {
            unreachable!("the question shows");
        };
        assert!(confirm.message.contains("항목 1개"), "{}", confirm.message);
        let effects = state.confirm_accepted();
        harness.carry_out(&mut state, effects);
        // The copy goes on (it keeps both), then the report is trashed, then the emptying runs.
        harness.feed_questions = true;
        harness.until(&mut state, "the copy's question", |state| {
            matches!(state.modal(), Some(Modal::Conflict(_)))
        });
        let effects = state.conflict_answered(ConflictChoice::Skip, false);
        harness.run(&mut state, effects);
        // The report the user sent to the trash to keep it is still there to restore.
        assert_eq!(in_bin(&bin), ["보고서.txt"]);
        assert_eq!(read(&bin.other.join("x.txt")), "old");
    }
}
