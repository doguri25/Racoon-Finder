//! Many folders made in one job (EDU-02): what is selected and told of when it ends, what its undo says
//! of the folders that it kept, and its row in the history.

use std::time::SystemTime;

use jiff::tz::TimeZone;
use rf_core::ErrorKind;
use rf_jobs::{ItemFailure, JobSpec, Outcome, Stage};

use super::drag::{in_a, the_submit, toasts};
use super::jobs::finish;
use super::*;
use crate::dialogs::Modal;
use crate::jobs::History;
use crate::words::JobWork;

fn folders(names: &[&str]) -> JobSpec {
    JobSpec::MakeFolders {
        parent: folder("a"),
        names: names.iter().map(Into::into).collect(),
    }
}

/// The record of the folders `names`.
fn made(names: &[&str]) -> UndoRecord {
    UndoRecord::FoldersMade {
        at: names.iter().map(|name| in_a(name)).collect(),
    }
}

fn failed(source: Option<VPath>, target: Option<VPath>, kind: ErrorKind) -> ItemFailure {
    ItemFailure {
        stage: if source.is_some() {
            Stage::Undo
        } else {
            Stage::Create
        },
        source,
        target,
        kind,
        message: String::new(),
        reason: None,
    }
}

/// The text of the one toast of `effects` and its button.
fn said(effects: &[Effect]) -> (String, String) {
    let mut shown = toasts(effects);
    assert_eq!(shown.len(), 1, "{effects:?}");
    let (_, text, button, _) = shown.remove(0);
    (text, button)
}

fn is_said(effects: &[Effect], text: &str, button: &str) {
    assert_eq!(said(effects), (text.to_owned(), button.to_owned()));
}

#[test]
fn the_new_folders_are_selected_and_told_of_with_the_undo() {
    let mut state = ready(vec![dir("1"), dir("2"), dir("3"), file("x")], vec![]);
    let spec = folders(&["1", "2", "3"]);
    let effects = finish(&mut state, 1, &spec, JobWork::Create, |report| {
        report.outputs = vec![in_a("1"), in_a("3")];
        report.undo = Some(made(&["1", "3"]));
        report.done.dirs = 2;
        report.skipped = 1;
    });
    // The one that was there is not among the new ones.
    assert_eq!(selected(&state, LEFT), [0, 2]);
    is_said(
        &effects,
        "항목 3개 중 2개를 만들었습니다 · 1개 건너뜀",
        "되돌리기",
    );
    // A list of many is no name that shows by itself: it has its row among the jobs that ended.
    let rows = state.recent_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].detail, "폴더 3개 만들기 → a");

    // All of them were there: nothing was made, and there is nothing to undo.
    let effects = finish(&mut state, 2, &spec, JobWork::Create, |report| {
        report.skipped = 3;
    });
    is_said(&effects, "항목 3개를 건너뛰었습니다", "");
}

#[test]
fn the_names_that_gave_no_folder_can_be_tried_again() {
    let mut state = ready(vec![dir("1")], vec![]);
    let spec = folders(&["1", "2"]);
    let effects = finish(&mut state, 1, &spec, JobWork::Create, |report| {
        report.outcome = Outcome::CompletedWithErrors;
        report.outputs = vec![in_a("1")];
        report.undo = Some(made(&["1"]));
        let denied = ErrorKind::PermissionDenied;
        report.failures = vec![failed(None, Some(in_a("2")), denied)];
    });
    assert_eq!(selected(&state, LEFT), [0]);
    is_said(&effects, "항목 1개를 처리하지 못했습니다", "자세히");
    let token = toasts(&effects)[0].0;
    state.toast_clicked(token);
    assert!(matches!(state.modal(), Some(Modal::Failures(_))));
    let (again, _) = the_submit(&state.failures_retried());
    assert_eq!(again, folders(&["2"]));
}

#[test]
fn an_undo_says_how_many_folders_it_kept() {
    let mut state = ready(vec![dir("1"), dir("2")], vec![]);
    let spec = JobSpec::Undo(made(&["1", "2", "3"]));
    let full = |name| failed(Some(in_a(name)), None, ErrorKind::DirectoryNotEmpty);
    let effects = finish(&mut state, 1, &spec, JobWork::Undo, |report| {
        report.outcome = Outcome::CompletedWithErrors;
        report.failures = vec![full("1"), full("2")];
    });
    is_said(
        &effects,
        "비어 있지 않은 폴더 2개는 남겨 두었습니다",
        "자세히",
    );
    // Which ones, without another try: they are as full as before.
    let token = toasts(&effects)[0].0;
    state.toast_clicked(token);
    let Some(Modal::Failures(failures)) = state.modal() else {
        panic!("the folders that were kept");
    };
    assert_eq!((failures.lines.len(), &failures.retry), (2, &None));
    state.dialog_cancelled();

    // One that could not be taken away for another reason is a failure, and is told of as one.
    let effects = finish(&mut state, 2, &spec, JobWork::Undo, |report| {
        report.outcome = Outcome::CompletedWithErrors;
        let denied = failed(Some(in_a("2")), None, ErrorKind::PermissionDenied);
        report.failures = vec![full("1"), denied];
    });
    is_said(&effects, "항목 2개를 처리하지 못했습니다", "자세히");

    // With all of them gone it says what it undid.
    let effects = finish(&mut state, 3, &spec, JobWork::Undo, |_| {});
    is_said(&effects, "폴더 만들기를 되돌렸습니다", "");
}

#[test]
fn what_an_undo_of_folders_took_away_is_looked_at_again() {
    for record in [
        made(&["1", "2"]),
        UndoRecord::FoldersRemoved {
            at: vec![in_a("1"), in_a("2")],
        },
    ] {
        let report = JobReport::new(JobId(1), &JobSpec::Undo(record));
        let touched = crate::state::jobs::touched_folders(&report);
        assert_eq!(touched, [folder("a")]);
    }
}

#[test]
fn the_history_dims_folders_of_which_one_is_gone() {
    let mut state = ready(vec![dir("1")], vec![]);
    for (names, dimmed) in [(&["1"][..], false), (&["1", "2"][..], true)] {
        state.set_history(History {
            undo: vec![made(names)],
            ..History::default()
        });
        let view = state.history_view(&TimeZone::UTC, SystemTime::UNIX_EPOCH);
        assert_eq!(view.undo[0].dimmed, dimmed, "{names:?}");
    }
}
