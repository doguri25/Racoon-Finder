//! Making archives, from the state's side.

use rf_core::ErrorKind;
use rf_jobs::{
    ConflictPolicy, CopiedBy, ErrorPolicy, FailureReason, ItemFailure, JobEvent, JobSpec, Outcome,
    PackSpec, Stage, UndoRecord,
};
use rf_vfs::{Lock, PackFormat, PackHow, Password, Strength};

use super::deep::{choose, notices, run};
use super::drag::{ask_menu, in_b, the_submit, two_panes};
use super::jobs::finish;
use super::outside::{both, items, plain};
use super::pick::folder_facts;
use super::*;
use crate::pack::{PackDraft, PackField, Split};
use crate::pick::PickPurpose;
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

/// The window that makes an archive, which shows.
fn draft(state: &AppState) -> &PackDraft {
    match state.modal() {
        Some(Modal::Pack(draft)) => draft,
        other => panic!("the window that makes an archive, got {other:?}"),
    }
}

/// The one archive `effects` ask for.
fn the_pack(effects: &[Effect]) -> PackSpec {
    match the_submit(effects) {
        (JobSpec::Pack(spec), _) => spec,
        other => panic!("an archive to make, got {other:?}"),
    }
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

#[test]
fn the_window_packs_what_is_chosen() {
    let mut state = window();
    choose(&mut state, &["문서", "메모.txt"]);
    assert_eq!(state.pack_title(LEFT).as_deref(), Some("‘a.zip’으로 압축"));
    assert_eq!(run(&mut state, Command::Pack), []);
    let asked = draft(&state);
    assert_eq!(asked.sources, [at("문서"), at("메모.txt")]);
    assert_eq!(
        (asked.text(PackField::Name), &asked.folder),
        ("a", &folder("a"))
    );

    state.pack_edited(PackField::Name, "보고서");
    state.pack_changed(|form| form.format = PackFormat::SevenZ);
    state.pack_edited(PackField::Password, "secret");
    // While something is missing the window stays, and says what.
    assert_eq!(state.pack_confirmed(), []);
    assert!(draft(&state).problem().is_some());
    state.pack_edited(PackField::Again, "secret");
    state.pack_changed(|form| {
        form.names = true;
        form.split = Split::Mb10;
    });
    let effects = state.pack_confirmed();
    assert_eq!(state.modal(), None);
    assert_eq!(the_submit(&effects).1, Some(LEFT));
    assert_eq!(
        the_pack(&effects),
        PackSpec {
            sources: vec![at("문서"), at("메모.txt")],
            target: at("보고서.7z"),
            how: PackHow {
                format: PackFormat::SevenZ,
                strength: Strength::Normal,
                lock: Lock::With {
                    password: Password::new("secret"),
                    names: true,
                },
            },
            piece: Some(10 << 20),
            conflict: ConflictPolicy::Ask,
            errors: ErrorPolicy::Continue,
        }
    );
}

#[test]
fn the_format_and_the_strength_are_kept_and_the_password_is_not() {
    let mut state = window();
    choose(&mut state, &["문서"]);
    run(&mut state, Command::Pack);
    state.pack_changed(|form| {
        form.format = PackFormat::SevenZ;
        form.strength = Strength::Best;
        form.shown = true;
        form.split = Split::Mb25;
    });
    for field in [PackField::Password, PackField::Again] {
        state.pack_edited(field, "secret");
    }
    the_pack(&state.pack_confirmed());
    let kept = state.archive_settings();
    assert_eq!(
        (kept.pack_format, kept.pack_strength),
        (PackFormat::SevenZ, Strength::Best)
    );

    choose(&mut state, &["메모.txt"]);
    run(&mut state, Command::Pack);
    let form = &draft(&state).form;
    assert_eq!(
        (form.format, form.strength),
        (PackFormat::SevenZ, Strength::Best)
    );
    assert_eq!(form.password.text(), "");
    assert!(!form.shown);
    assert_eq!(form.split, Split::Whole);

    // A window that is given up changes nothing.
    state.pack_changed(|form| form.format = PackFormat::Tar);
    state.dialog_cancelled();
    assert_eq!(state.archive_settings(), kept);
}

/// TAR packs nothing smaller: what was chosen for the others stays.
#[test]
fn a_format_without_a_strength_leaves_the_kept_one() {
    let mut state = window();
    choose(&mut state, &["문서"]);
    run(&mut state, Command::Pack);
    state.pack_changed(|form| form.strength = Strength::Fast);
    state.pack_changed(|form| form.format = PackFormat::Tar);
    the_pack(&state.pack_confirmed());
    let kept = state.archive_settings();
    assert_eq!(
        (kept.pack_format, kept.pack_strength),
        (PackFormat::Tar, Strength::Fast)
    );
}

#[test]
fn packing_at_once_uses_the_last_format() {
    let mut state = window();
    choose(&mut state, &["메모.txt"]);
    assert_eq!(
        state.pack_title(LEFT).as_deref(),
        Some("‘메모.zip’으로 압축")
    );
    let made = the_pack(&state.pack_here());
    assert_eq!(made.target, at("메모.zip"));
    assert_eq!(made.conflict, ConflictPolicy::AutoRename);

    run(&mut state, Command::Pack);
    state.pack_changed(|form| form.format = PackFormat::TarGz);
    state.pack_confirmed();
    assert_eq!(
        state.pack_title(LEFT).as_deref(),
        Some("‘메모.tar.gz’로 압축")
    );
    let made = the_pack(&state.pack_here());
    assert_eq!(made.target, at("메모.tar.gz"));
    assert_eq!((made.how.lock, made.piece), (Lock::None, None));
    assert_eq!(state.modal(), None);
}

#[test]
fn the_drop_menu_packs_into_the_folder() {
    let mut state = two_panes();
    state.set_drag_default(DragDefault::Ask);
    let spot = DropSpot::Pane {
        side: RIGHT,
        row: None,
    };
    state.press_row(LEFT, 2, false, false);
    let id = state.drag_id();
    assert_eq!(state.drop_items(id, spot), [ask_menu(true, true, true)]);
    let effects = state.drop_menu_pack();
    let made = the_pack(&effects);
    assert_eq!(made.sources, [at("x.txt")]);
    assert_eq!(made.target, in_b("x.zip"));
    assert_eq!(made.conflict, ConflictPolicy::AutoRename);
    // The menu answers once.
    assert_eq!(state.drop_menu_pack(), []);
    assert_eq!(state.drop_menu_chosen(Some(TransferMode::Move)), []);
}

/// Another app tells the paths alone: a name that ends in a kind of file is a file's.
#[test]
fn a_drop_of_another_app_packs_too() {
    let mut state = two_panes();
    let spot = DropSpot::Pane {
        side: RIGHT,
        row: None,
    };
    let from = folder("a")
        .parent()
        .expect("a parent")
        .join("밖")
        .expect("a name");
    let path = |name: &str| from.join(name).expect("a name");
    let mut pack = |names: &[&str]| {
        let dragged = items(&names.iter().map(|name| path(name)).collect::<Vec<_>>());
        state.outside_over(Some(spot), &dragged, plain(), both());
        state.outside_drop(Some(spot), dragged, plain(), both(), true);
        the_pack(&state.drop_menu_pack()).target
    };
    assert_eq!(pack(&["보고서.docx"]), in_b("보고서.zip"));
    assert_eq!(pack(&["2026.12"]), in_b("2026.12.zip"));
    assert_eq!(pack(&["여행"]), in_b("여행.zip"));
    assert_eq!(pack(&["a.txt", "b.txt"]), in_b("밖.zip"));
}

#[test]
fn a_folder_that_cannot_be_written_to_refuses() {
    let refused = |state: &mut AppState, why: &str| {
        assert_eq!(state.pack_title(LEFT), None);
        assert_eq!(notices(&run(state, Command::Pack)), [why]);
        assert_eq!(state.modal(), None);
        assert_eq!(state.pack_here().len(), 1, "a notice, and no job");
    };
    let mut state = unpack::in_archive();
    choose(&mut state, &["a.jpg"]);
    refused(
        &mut state,
        "이 압축 파일 안에서는 압축할 수 없습니다. 먼저 폴더로 복사하세요.",
    );
    let mut state = trash::in_trash(&[]);
    refused(
        &mut state,
        "휴지통에서는 압축할 수 없습니다. 항목은 복원하거나 영구 삭제할 수 있습니다.",
    );
    // Nothing is chosen.
    let mut state = window();
    choose(&mut state, &[]);
    assert_eq!(state.pack_title(LEFT), None);
    let nothing = "압축할 항목을 선택해 주세요";
    assert_eq!(notices(&run(&mut state, Command::Pack)), [nothing]);
}

#[test]
fn the_folder_is_found_in_the_picker() {
    let mut state = window();
    choose(&mut state, &["메모.txt"]);
    run(&mut state, Command::Pack);
    state.pack_edited(PackField::Name, "다른 이름");
    state.pack_edited(PackField::Password, "secret");

    // Esc in the picker leaves the window as it was.
    state.pack_elsewhere();
    assert!(
        matches!(state.modal(), Some(Modal::Pick(picker)) if picker.purpose == PickPurpose::Pack)
    );
    state.dialog_cancelled();
    assert_eq!(draft(&state).folder, folder("a"));

    // The folder of the other pane is the one it offers first.
    let effects = state.pack_elsewhere();
    let look = effects.iter().find_map(|effect| match effect {
        Effect::InspectTarget { generation, .. } => Some(*generation),
        _ => None,
    });
    let look = look.expect("a look at the folder");
    state.target_inspected(look, &folder("b"), folder_facts());
    assert_eq!(state.pick_confirmed(), []);
    let asked = draft(&state);
    assert_eq!(asked.folder, folder("b"));
    assert_eq!(asked.text(PackField::Name), "다른 이름");
    assert_eq!(asked.text(PackField::Password), "secret");
}

#[test]
fn the_new_archive_is_selected_at_the_end() {
    let mut state = window();
    choose(&mut state, &["메모.txt"]);
    let spec = JobSpec::Pack(the_pack(&state.pack_here()));
    finish(&mut state, 5, &spec, JobWork::Pack, |report| {
        report.outputs = vec![at("메모.zip")];
    });
    // It is chosen once the folder tells of it.
    let generation = state.panes()[LEFT].active_tab().generation();
    state.loaded(LoadEvent::Changes {
        generation,
        changes: vec![rf_vfs::Change::Upsert(file("메모.zip"))],
    });
    let chosen: Vec<_> = state.target_entries(LEFT);
    let chosen: Vec<&VPath> = chosen.iter().map(|(path, _)| path).collect();
    assert_eq!(chosen, [&at("메모.zip")]);
}

/// The password is written nowhere, so a job of the last run that had one asks for it.
#[test]
fn a_locked_archive_of_the_last_run_asks_for_its_password() {
    let mut state = window();
    let JobSpec::Pack(mut spec) = spec("문서.7z") else {
        unreachable!("an archive to make");
    };
    spec.how.format = PackFormat::SevenZ;
    spec.how.lock = Lock::Forgotten;
    let job = |id: u64, spec: &PackSpec| rf_jobs::IncompleteJob {
        id: JobId(id),
        spec: JobSpec::Pack(spec.clone()),
        submitted: SystemTime::now(),
        started: true,
        temp_dirs: Vec::new(),
        named: Vec::new(),
        partials: Vec::new(),
        places: Vec::new(),
        given: Vec::new(),
        rings: Vec::new(),
        gone: Vec::new(),
        unswept: Vec::new(),
    };
    let mut open = spec.clone();
    open.how.lock = Lock::None;
    state.job_event(JobEvent::Recovered {
        jobs: vec![job(1, &spec), job(2, &open)],
        temp_files_removed: 0,
    });
    assert_eq!(state.recovery_chosen(0, true), []);
    let asked = draft(&state);
    assert_eq!(asked.text(PackField::Name), "문서");
    assert!(asked.problem().is_some());

    // 취소 goes back to the jobs, and this one is still there.
    state.dialog_cancelled();
    assert!(matches!(state.modal(), Some(Modal::Recovery(r)) if r.jobs.len() == 2));

    state.recovery_chosen(0, true);
    for field in [PackField::Password, PackField::Again] {
        state.pack_edited(field, "secret");
    }
    let effects = state.pack_confirmed();
    assert_eq!(effects[0], Effect::Job(JobEffect::Dismiss(JobId(1))));
    let made = the_pack(&effects);
    assert_eq!(made.target, at("문서.7z"));
    assert!(matches!(made.how.lock, Lock::With { .. }));
    // The open one runs again as it is.
    assert!(matches!(state.modal(), Some(Modal::Recovery(r)) if r.jobs.len() == 1));
    assert!(matches!(
        state.recovery_chosen(0, true).as_slice(),
        [Effect::Job(JobEffect::Resubmit { .. })]
    ));
    assert_eq!(state.modal(), None);
}
