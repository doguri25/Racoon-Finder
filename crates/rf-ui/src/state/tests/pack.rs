//! Making archives, from the state's side.

use rf_core::ErrorKind;
use rf_jobs::{
    ConflictPolicy, CopiedBy, ErrorPolicy, FailureReason, ItemFailure, JobSpec, Outcome, PackSpec,
    Stage, UndoRecord,
};
use rf_vfs::PackHow;

use super::jobs::finish;
use super::*;
use crate::words::JobWork;

/// The file `name` in the left folder.
fn at(name: &str) -> VPath {
    folder("a").join(name).expect("a name")
}

fn window() -> AppState {
    ready(vec![dir("문서"), file("메모.txt")], vec![dir("백업")])
}

/// 문서 and 메모.txt into the archive `name` beside them.
fn spec(name: &str) -> JobSpec {
    JobSpec::Pack(PackSpec {
        sources: vec![at("문서"), at("메모.txt")],
        target: at(name),
        how: PackHow::default(),
        piece: None,
        conflict: ConflictPolicy::Ask,
        errors: ErrorPolicy::Continue,
    })
}

/// The text of the one toast of `effects`, and what its button says.
fn toast(effects: &[Effect]) -> (&str, &str) {
    let mut toasts = effects.iter().filter_map(|effect| match effect {
        Effect::Toast { text, action, .. } => Some((text.as_str(), action.as_str())),
        _ => None,
    });
    let toast = toasts.next().expect("a toast");
    assert_eq!(toasts.next(), None);
    toast
}

fn failure(source: Option<&str>, target: Option<&str>, kind: ErrorKind) -> ItemFailure {
    ItemFailure {
        source: source.map(at),
        target: target.map(at),
        stage: Stage::Write,
        kind,
        message: String::new(),
        reason: None,
    }
}

#[test]
fn a_finished_pack_names_the_archive() {
    let mut state = window();
    let spec = spec("문서.zip");
    let mut pack = |outputs: &[&str], left_out: usize| {
        let effects = finish(&mut state, 1, &spec, JobWork::Pack, |report| {
            report.outcome = if left_out == 0 {
                Outcome::Completed
            } else {
                Outcome::CompletedWithErrors
            };
            report.outputs = outputs.iter().map(|name| at(name)).collect();
            let failed = failure(Some("문서"), None, ErrorKind::PermissionDenied);
            report.failures = vec![failed; left_out];
            report.undo = Some(UndoRecord::Copied {
                created: Vec::new(),
                overwritten: 0,
                at: None,
                by: CopiedBy::Pack,
            });
        });
        let (text, action) = toast(&effects);
        (text.to_owned(), action.to_owned())
    };
    let made = |text: &str, action: &str| (text.to_owned(), action.to_owned());
    assert_eq!(
        pack(&["문서.zip"], 0),
        made("압축 파일을 만들었습니다: 문서.zip", "되돌리기")
    );
    assert_eq!(
        pack(&["문서.zip.001", "문서.zip.002"], 0),
        made(
            "압축 파일을 2개로 나누어 만들었습니다: 문서.zip.001",
            "되돌리기"
        )
    );
    assert_eq!(
        pack(&["문서.zip"], 2),
        made(
            "압축 파일을 만들었지만 항목 2개는 넣지 못했습니다: 문서.zip",
            "자세히"
        )
    );
}

#[test]
fn an_archive_that_was_not_made_says_why() {
    let mut state = window();
    let effects = finish(&mut state, 1, &spec("문서.zip"), JobWork::Pack, |report| {
        report.outcome = Outcome::Aborted;
        report.failures = vec![
            failure(Some("문서"), None, ErrorKind::PermissionDenied),
            failure(None, Some("문서.zip"), ErrorKind::StorageFull),
        ];
    });
    let why = "압축 파일을 만들지 못했습니다: 디스크 공간이 부족합니다";
    assert_eq!(toast(&effects), (why, "자세히"));

    // None of the items could be read: they are what failed.
    let effects = finish(&mut state, 2, &spec("문서.zip"), JobWork::Pack, |report| {
        report.outcome = Outcome::CompletedWithErrors;
        report.failures = vec![failure(Some("문서"), None, ErrorKind::PermissionDenied)];
    });
    let why = "항목 1개를 처리하지 못했습니다";
    assert_eq!(toast(&effects), (why, "자세히"));
}

/// There is no original to compare it with, as there is of a copy: it is not deleted for good.
#[test]
fn an_archive_the_trash_refused_stays() {
    let mut state = window();
    let undo = JobSpec::Undo(UndoRecord::Copied {
        created: Vec::new(),
        overwritten: 0,
        at: None,
        by: CopiedBy::Pack,
    });
    let effects = finish(&mut state, 1, &undo, JobWork::Undo, |report| {
        report.outcome = Outcome::CompletedWithErrors;
        let mut refused = failure(Some("문서.zip"), None, ErrorKind::Unsupported);
        refused.reason = Some(FailureReason::TrashRefused);
        report.failures = vec![refused];
    });
    assert_eq!(toast(&effects).0, "항목 1개를 처리하지 못했습니다");
    assert_eq!(state.modal(), None);
}
