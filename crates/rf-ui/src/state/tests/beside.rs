//! What a window's state gives and takes beside other windows (LAY-07): what another window
//! changed of the settings they share, which leaves this window's sidebar as it is; the job
//! questions a window that closes hands on; and the job panel a new window starts with.

use rf_jobs::{DeleteMethod, DeleteSpec, ErrorPolicy};

use super::jobs::finish;
use super::nav::{drive, temp, the_tree_load};
use super::panel::running;
use super::*;
use crate::dialogs::PreflightQuestion;
use crate::keys::TreeKey;
use crate::resolver::{Asked, Question};
use crate::settings::Settings;
use crate::words::JobWork;

/// The labels of the rows of the sidebar's tree.
fn tree_labels(state: &AppState) -> Vec<String> {
    state
        .tree()
        .rows()
        .into_iter()
        .map(|row| row.label)
        .collect()
}

/// A window whose panes show a and b of the place 임시, whose recent folders are a, b and
/// `gone` (found missing), and whose tree is open at a and at b.
fn window_with_a_sidebar() -> AppState {
    let mut state = ready(vec![], vec![]);
    let mut effects = state.set_recent_folders(vec![folder("gone")]);
    state.note_visits();
    effects.extend(state.set_places(&[drive("임시", &temp())]));
    effects.extend(state.follow_active());
    let request = the_tree_load(&effects);
    let _ = state.loaded(LoadEvent::Listed {
        generation: request.generation,
        entries: vec![dir("a"), dir("b"), dir("c")],
    });
    let _ = state.folders_checked(&[(folder("gone"), false)]);
    // b opens in the tree too, and the keyboard's cursor is on it.
    let effects = state.toggle_tree_row(LEFT, 2);
    let request = the_tree_load(&effects);
    let _ = state.loaded(LoadEvent::Listed {
        generation: request.generation,
        entries: vec![dir("b1")],
    });
    let _ = state.tree_has_keys(LEFT);
    let _ = state.tree_key(TreeKey::Down);
    assert_eq!(tree_labels(&state), ["임시", "a", "b", "b1", "c"]);
    assert_eq!(state.tree_cursor_row(), Some(2));
    assert!(state.is_missing(&folder("gone")));
    state
}

#[test]
fn another_window_s_new_recent_folder_leaves_this_one_s_tree_and_marks_as_they_are() {
    let mut b = window_with_a_sidebar();
    // Window A, with the same sidebar, goes to c: c is a recent folder now.
    let mut a = ready(vec![], vec![]);
    let _ = a.set_recent_folders(vec![folder("gone")]);
    a.note_visits();
    let _ = a.go_to(folder("c"));
    a.note_visits();
    let mut settings = Settings::default();
    a.save_sidebar(&mut settings);

    let effects = b.take_shared(&settings);
    assert_eq!(
        b.recent_folders(),
        [folder("c"), folder("a"), folder("b"), folder("gone")]
    );
    // B's tree stays open where it was, its cursor where it was, and the folder found missing
    // stays marked; only the new folder is looked at.
    assert_eq!(tree_labels(&b), ["임시", "a", "b", "b1", "c"]);
    assert_eq!(b.tree_cursor_row(), Some(2));
    assert!(b.is_missing(&folder("gone")));
    assert_eq!(effects, [Effect::CheckFolders(vec![folder("c")])]);
}

#[test]
fn a_folder_another_window_just_visited_loses_its_missing_mark_here_too() {
    let mut b = window_with_a_sidebar();
    // Window A, with the same sidebar, goes to `gone`, which is there for A: it comes first.
    let mut a = ready(vec![], vec![]);
    let _ = a.set_recent_folders(vec![folder("gone")]);
    a.note_visits();
    let _ = a.go_to(folder("gone"));
    a.note_visits();
    let mut settings = Settings::default();
    a.save_sidebar(&mut settings);

    let effects = b.take_shared(&settings);
    assert_eq!(
        b.recent_folders(),
        [folder("gone"), folder("a"), folder("b")]
    );
    // B marks it no more, as A's own visit unmarked it there; B's tree stays open where it was,
    // its cursor too, and nothing new is looked at.
    assert!(!b.is_missing(&folder("gone")));
    assert_eq!(tree_labels(&b), ["임시", "a", "b", "b1", "c"]);
    assert_eq!(b.tree_cursor_row(), Some(2));
    assert!(effects.is_empty(), "{effects:?}");
}

/// A question of the job `job` before it writes anything: the pre-flight check found problems.
fn preflight(id: u64, job: u64) -> Question {
    Question {
        id,
        job: JobId(job),
        asked: Asked::Preflight(Vec::new()),
    }
}

/// The numbers of the questions `modals` hold, in order.
fn question_ids(modals: &[Modal]) -> Vec<u64> {
    modals
        .iter()
        .map(|modal| match modal {
            Modal::Preflight(question) => question.id,
            other => panic!("not a job's question: {other:?}"),
        })
        .collect()
}

/// The number of the job question the window shows, if it shows one.
fn shown_question(state: &AppState) -> Option<u64> {
    match state.modal() {
        Some(Modal::Preflight(question)) => Some(question.id),
        _ => None,
    }
}

#[test]
fn a_closing_window_hands_on_its_jobs_questions_and_keeps_its_own_dialogs() {
    // Two questions wait behind A's own dialog, 새 폴더's name: they go, the dialog stays.
    let mut a = ready(vec![], vec![]);
    let _ = press(&mut a, "N", CTRL_SHIFT);
    let _ = a.question(preflight(5, 1));
    let _ = a.question(preflight(6, 2));
    let taken = a.take_questions();
    assert_eq!(question_ids(&taken), [5, 6]);
    assert!(matches!(a.modal(), Some(Modal::Name(_))));
    assert_eq!(question_ids(&a.take_questions()), [0; 0]);

    // A question that shows goes too, with the one behind it.
    let mut c = ready(vec![], vec![]);
    let _ = c.question(preflight(7, 3));
    let _ = c.question(preflight(8, 3));
    assert_eq!(shown_question(&c), Some(7));
    assert_eq!(question_ids(&c.take_questions()), [7, 8]);
    assert_eq!(c.modal(), None);

    // The window that stays asks them in their order, behind its own dialog.
    let mut b = ready(vec![], vec![]);
    let _ = b.adopt_questions(taken);
    assert_eq!(shown_question(&b), Some(5));
    let _ = b.dialog_cancelled();
    assert_eq!(shown_question(&b), Some(6));
    let mut busy = ready(vec![], vec![]);
    let _ = press(&mut busy, "N", CTRL_SHIFT);
    let _ = busy.adopt_questions(vec![Modal::Preflight(PreflightQuestion {
        id: 9,
        job: JobId(4),
        issues: Vec::new(),
    })]);
    assert!(matches!(busy.modal(), Some(Modal::Name(_))));
    busy.dialog_cancelled();
    assert_eq!(shown_question(&busy), Some(9));
}

#[test]
fn a_new_window_s_job_panel_starts_as_its_opener_s_with_no_job_of_its_own() {
    let mut a = ready(vec![], vec![]);
    running(&mut a, 1, "x");
    let spec = JobSpec::Delete(DeleteSpec {
        paths: vec![folder("a").join("y").expect("a name")],
        method: DeleteMethod::Trash,
        errors: ErrorPolicy::Continue,
        retried: false,
    });
    let _ = finish(&mut a, 2, &spec, JobWork::Trash, |_| {});
    assert_eq!(a.active_jobs(), 1);
    assert_eq!(a.recent_rows().len(), 1);
    assert_eq!(a.own_jobs(), [JobId(1)]);

    let mut b = ready(vec![], vec![]);
    b.seed_jobs(a.job_seed());
    // The job under way and 최근 완료, as A shows them; the job is A's, which tells of its end.
    assert_eq!(b.active_jobs(), 1);
    assert_eq!(b.job_rows(), a.job_rows());
    assert_eq!(b.recent_rows(), a.recent_rows());
    assert_eq!(b.own_jobs(), []);
    // Once A has closed, it is B's.
    b.adopt_jobs(&a.own_jobs());
    assert_eq!(b.own_jobs(), [JobId(1)]);
}
