//! 바꾸기 ▸ (CONV), from the state's side.

use std::sync::Arc;

use rf_core::ErrorKind;
use rf_jobs::{
    ConvertSpec, CopiedBy, ErrorPolicy, FailureReason, IncompleteJob, ItemFailure, JobEvent, JobId,
    JobSpec, Outcome, PasswordAsk, Stage, TransferItem, UndoRecord,
};
use rf_vfs::convert::{NotMade, PictureFormat, What};
use rf_vfs::{Lock, Password};

use super::deep::{choose, notices};
use super::drag::the_submit;
use super::jobs::{finish, the_toast};
use super::*;
use crate::convert::{ConvertDraft, ConvertField};
use crate::dialogs::PasswordFor;
use crate::jobs::{JobEffect, Started};
use crate::resolver::{Asked, Question};
use crate::words::JobWork;

fn at(name: &str) -> VPath {
    folder("a").join(name).expect("a name")
}

fn window() -> AppState {
    let names = [
        "가.png",
        "나.jpg",
        "문서.pdf",
        "부록.pdf",
        "노래.mp3",
        "메모.txt",
    ];
    let mut entries = vec![dir("그림")];
    entries.extend(names.map(file));
    ready(entries, vec![dir("백업")])
}

fn draft(state: &AppState) -> &ConvertDraft {
    match state.modal() {
        Some(Modal::Convert(draft)) => draft,
        other => panic!("the window of 바꾸기, got {other:?}"),
    }
}

/// The job that `effects` ask for, and the pane that has what it makes.
fn the_job(effects: &[Effect]) -> (ConvertSpec, Option<usize>) {
    match the_submit(effects) {
        (JobSpec::Convert(spec), origin) => (spec, origin),
        other => panic!("files to convert, got {other:?}"),
    }
}

#[test]
fn a_way_that_needs_nothing_starts_at_once() {
    let mut state = window();
    choose(&mut state, &["가.png", "나.jpg"]);
    let (spec, origin) = the_job(&state.convert_chosen("convert:webp", false));
    assert_eq!(
        spec,
        ConvertSpec {
            sources: vec![at("가.png"), at("나.jpg")],
            what: What::Pictures {
                format: PictureFormat::WebP,
                long_side: None,
            },
            together: false,
            tail: String::new(),
            lock: Lock::None,
            errors: ErrorPolicy::Continue,
        }
    );
    assert_eq!((origin, state.modal()), (Some(LEFT), None));
    // Of pictures there is one PDF file, and of PDF files one when they are joined.
    let (spec, _) = the_job(&state.convert_chosen("convert:pdf", false));
    assert_eq!((spec.together, spec.tail.as_str()), (true, " 외 1개"));
    choose(&mut state, &["문서.pdf", "부록.pdf"]);
    let (spec, _) = the_job(&state.convert_chosen("convert:merge", false));
    assert_eq!((spec.what, spec.together), (What::Merged, true));
    let (spec, _) = the_job(&state.convert_chosen("convert:unlock", false));
    assert!(!spec.together);
}

#[test]
fn only_what_all_of_the_files_have_is_offered() {
    let mut state = window();
    let mut offer = |names: &[&str]| {
        choose(&mut state, names);
        state.convert_offer(LEFT, false)
    };
    assert!(offer(&["가.png"]).is_some_and(|offer| offer.ways.contains(&What::Pdf)));
    // A picture and a PDF file both get smaller, and that is all.
    assert!(offer(&["가.png", "문서.pdf"]).is_some_and(|offer| {
        !offer.ways.is_empty() && (offer.ways.iter()).all(|way| matches!(way, What::Smaller { .. }))
    }));
    assert_eq!(offer(&["가.png", "노래.mp3"]), None);
    assert_eq!(offer(&["가.png", "그림"]), None);
    assert_eq!(offer(&["그림"]), None);
    assert_eq!(offer(&["메모.txt"]), None);
    assert_eq!(offer(&[]), None);
    assert!(offer(&["노래.mp3"]).is_some_and(|offer| offer.ways.is_empty()));
    assert!(
        state
            .convert_offer(LEFT, true)
            .is_some_and(|offer| !offer.ways.is_empty())
    );
    // Nothing is there that the command is for.
    let effects = state.convert_chosen("convert:png", false);
    assert_eq!(notices(&effects), ["바꿀 수 있는 파일을 선택해 주세요"]);
}

#[test]
fn pages_are_asked_for() {
    let mut state = window();
    choose(&mut state, &["문서.pdf"]);
    assert_eq!(state.convert_chosen("convert:pick", false), []);
    assert_eq!(draft(&state).sources, [at("문서.pdf")]);
    assert_eq!(state.convert_confirmed(), []);
    state.convert_edited(ConvertField::First, "3-");
    assert_eq!(state.convert_confirmed(), []);
    state.convert_edited(ConvertField::First, "3-5");
    let (spec, origin) = the_job(&state.convert_confirmed());
    assert_eq!(spec.what, What::Pick("3-5".to_owned()));
    assert_eq!(spec.tail, "_쪽 3-5");
    assert_eq!((origin, state.modal()), (Some(LEFT), None));
    // Another one is empty again.
    state.convert_chosen("convert:pick", false);
    assert_eq!(draft(&state).text(ConvertField::First), "");
    state.dialog_cancelled();
    assert_eq!(state.modal(), None);
}

#[test]
fn a_password_is_asked_for_twice() {
    let mut state = window();
    choose(&mut state, &["문서.pdf", "부록.pdf"]);
    state.convert_chosen("convert:lock", false);
    state.convert_edited(ConvertField::First, "비밀");
    assert_eq!(state.convert_confirmed(), []);
    state.convert_shown(true);
    state.convert_edited(ConvertField::Again, "비밀");
    let (spec, _) = the_job(&state.convert_confirmed());
    assert_eq!((spec.what, spec.together), (What::Locked, false));
    let password = Password::new("비밀");
    let lock = Lock::With {
        password,
        names: false,
    };
    assert_eq!(spec.lock, lock);
}

/// A locked document has its password asked for once: it is not kept for the archives, and 기억 of the
/// next archive stays as it was.
#[test]
fn a_locked_document_is_asked_about() {
    let mut state = window();
    let spec = JobSpec::Convert(ConvertSpec {
        sources: vec![at("문서.pdf")],
        what: What::Text,
        together: false,
        tail: String::new(),
        lock: Lock::None,
        errors: ErrorPolicy::Continue,
    });
    state.track(Started {
        id: JobId(3),
        spec: Some(Arc::new(spec)),
        work: JobWork::Convert,
        origin: Some(LEFT),
        via_history: false,
    });
    let ask = PasswordAsk {
        archive: at("문서.pdf"),
        wrong: false,
    };
    state.question(Question {
        id: 8,
        job: JobId(3),
        asked: Asked::Password(ask),
    });
    let Some(Modal::Password(dialog)) = state.modal() else {
        panic!("the window for a password, got {:?}", state.modal());
    };
    assert_eq!(dialog.asks, PasswordFor::Document(8));
    let view = crate::ui_bridge::password_view(dialog);
    assert_eq!(view.message, "문서 ‘문서.pdf’의 암호를 입력하세요.");
    assert!(view.once);
    let answer = JobEffect::AnswerPassword(8, Some(Password::new("비밀")));
    assert_eq!(state.password_given("비밀", false), [Effect::Job(answer)]);
    assert_eq!(state.modal(), None);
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

fn failure(name: &str, why: NotMade) -> ItemFailure {
    ItemFailure {
        source: Some(at(name)),
        target: None,
        stage: Stage::Read,
        kind: ErrorKind::Other,
        message: String::new(),
        reason: Some(FailureReason::NotConverted(why)),
    }
}

#[test]
fn what_was_made_is_told_and_chosen() {
    let mut state = window();
    let spec = JobSpec::Convert(ConvertSpec {
        sources: vec![at("가.png"), at("나.jpg")],
        what: What::Pictures {
            format: PictureFormat::WebP,
            long_side: None,
        },
        together: false,
        tail: String::new(),
        lock: Lock::None,
        errors: ErrorPolicy::Continue,
    });
    let mut done = |made: &[VPath], failures: Vec<ItemFailure>| {
        let effects = finish(&mut state, 1, &spec, JobWork::Convert, |report| {
            report.outcome = if failures.is_empty() {
                Outcome::Completed
            } else {
                Outcome::CompletedWithErrors
            };
            report.outputs = made.to_vec();
            report.failures = failures;
            report.undo = (!made.is_empty()).then(|| UndoRecord::Copied {
                created: Vec::new(),
                overwritten: 0,
                at: None,
                by: CopiedBy::Convert,
            });
        });
        let (text, action) = toast(&effects);
        (text.to_owned(), action.to_owned())
    };
    let below = at("그림").join("새.webp").expect("a name");
    let told = [
        done(&[at("가.webp")], Vec::new()),
        // One that no pane shows, chosen from a list of what is below, has its place too.
        done(std::slice::from_ref(&below), Vec::new()),
        done(&[at("가.webp"), at("나.webp")], Vec::new()),
        done(&[at("가.webp")], vec![failure("나.jpg", NotMade::Broken)]),
        done(&[], vec![failure("나.jpg", NotMade::Broken)]),
    ];
    let broken = "파일이 손상되었거나 이름과 다른 형식이라 읽을 수 없습니다";
    let wanted = [
        ("만들었습니다: 가.webp".to_owned(), "되돌리기"),
        (format!("만들었습니다: {below}"), "되돌리기"),
        ("항목 2개를 만들었습니다".to_owned(), "되돌리기"),
        (
            "항목 1개를 만들었지만 1개는 바꾸지 못했습니다".to_owned(),
            "자세히",
        ),
        (format!("바꾸지 못했습니다: 나.jpg: {broken}"), "자세히"),
    ];
    assert_eq!(told, wanted.map(|(text, action)| (text, action.to_owned())));
}

/// The file is there, and only its maker knows that a chart is not: so that is what its toast tells.
#[test]
fn what_is_not_whole_is_told() {
    let mut state = window();
    let spec = JobSpec::Convert(ConvertSpec {
        sources: vec![at("통계.xlsx"), at("발표.pptx")],
        what: What::Pdf,
        together: false,
        tail: String::new(),
        lock: Lock::None,
        errors: ErrorPolicy::Continue,
    });
    let partly = |name: &str| ItemFailure {
        reason: Some(FailureReason::PartlyConverted),
        ..failure(name, NotMade::Broken)
    };
    let mut done = |made: &[&str], warnings: &[&str], failures: Vec<ItemFailure>| {
        let effects = finish(&mut state, 1, &spec, JobWork::Convert, |report| {
            report.outcome = if failures.is_empty() {
                Outcome::Completed
            } else {
                Outcome::CompletedWithErrors
            };
            report.outputs = made.iter().map(|name| at(name)).collect();
            report.warnings = warnings.iter().map(|name| partly(name)).collect();
            report.failures = failures;
        });
        let (token, text, action) = the_toast(&effects);
        assert_eq!(action, "자세히", "{text}");
        assert_eq!(state.toast_clicked(token), []);
        let Some(Modal::Failures(listed)) = state.modal() else {
            panic!("the list");
        };
        let listed = (text, listed.title.clone(), listed.lines.clone());
        state.dialog_cancelled();
        listed
    };
    let missing = "만들었지만 차트, 숨긴 시트, 자막, 전자 서명처럼 옮기지 못한 내용이 있습니다";
    let line = |name: &str, why: &str| format!("{}: {why}", at(name));
    let (text, title, lines) = done(&["통계.pdf"], &["통계.xlsx"], Vec::new());
    assert_eq!(text, "만들었지만 빠진 내용이 있습니다: 통계.pdf");
    assert_eq!(title, "빠진 내용이 있는 항목");
    assert_eq!(lines, [line("통계.xlsx", missing)]);
    let (text, ..) = done(&["통계.pdf", "발표.pdf"], &["통계.xlsx"], Vec::new());
    assert_eq!(text, "항목 2개를 만들었지만 1개에 빠진 내용이 있습니다");
    // Of what failed is told first.
    let broken = vec![failure("발표.pptx", NotMade::Broken)];
    let (text, title, lines) = done(&["통계.pdf"], &["통계.xlsx"], broken);
    assert_eq!(text, "항목 1개를 만들었지만 1개는 바꾸지 못했습니다");
    assert_eq!(title, "처리하지 못한 항목");
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[1], line("통계.xlsx", missing));
}

/// Locking two files was cut off after the first: asked for its password, the job is about the other.
#[test]
fn a_job_of_the_last_run_asks_again_for_what_is_left_of_it() {
    let mut state = window();
    let spec = ConvertSpec {
        sources: vec![at("문서.pdf"), at("부록.pdf")],
        what: What::Locked,
        together: false,
        tail: "_암호".into(),
        lock: Lock::Forgotten,
        errors: ErrorPolicy::Continue,
    };
    let job = IncompleteJob {
        id: JobId(1),
        spec: JobSpec::Convert(spec),
        submitted: SystemTime::now(),
        started: true,
        temp_dirs: Vec::new(),
        named: vec![TransferItem {
            source: at("문서.pdf"),
            target: at("문서_암호.pdf"),
        }],
        partials: Vec::new(),
        places: Vec::new(),
        given: Vec::new(),
        rings: Vec::new(),
        gone: Vec::new(),
        unswept: Vec::new(),
    };
    state.job_event(JobEvent::Recovered {
        jobs: vec![job],
        temp_files_removed: 0,
    });
    assert_eq!(state.recovery_chosen(0, true), []);
    assert_eq!(draft(&state).sources, [at("부록.pdf")]);
    for field in [ConvertField::First, ConvertField::Again] {
        state.convert_edited(field, "비밀");
    }
    let effects = state.convert_confirmed();
    assert_eq!(effects[0], Effect::Job(JobEffect::Dismiss(JobId(1))));
    let (spec, _) = the_job(&effects[1..]);
    assert_eq!(spec.sources, [at("부록.pdf")]);
    assert!(matches!(spec.lock, Lock::With { .. }));
    assert_eq!(state.modal(), None);
}
