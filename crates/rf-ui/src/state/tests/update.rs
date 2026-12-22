//! The window of a newer version and the steps of 설치하고 다시 시작 (PRD 4.3): the answers it
//! offers for each way a release can be installed or not, the question before the app ends
//! while jobs run, the download's note, and what the window is while the installer starts and
//! once it has started or not.

use std::path::PathBuf;
use std::time::Instant;

use super::*;
use crate::DialogKind;
use crate::dialogs::{Confirm, ConfirmPurpose, Modal, UpdateStep};
use crate::jobs::Started;
use crate::keys::Command;
use crate::resolver::{Asked, Question};
use crate::ui_bridge::dialog_kind;
use crate::update::{NewVersion, NoInstall};
use crate::words::{self, JobWork};
use rf_jobs::{DeleteMethod, DeleteSpec, ErrorPolicy, JobEvent, JobSpec, JobState};
use rf_update::{Asset, Entry, Release, UpdateError, Version};

const CURRENT: Version = Version::new(0, 6, 0);
const NEWER: Version = Version::new(0, 7, 1);
const PAGE: &str = "https://github.com/owner/app/releases/tag/v0.7.1";

/// A version above the running one, which can be installed (`Ok`) or not, and why.
fn new_version(install: Result<(), NoInstall>) -> NewVersion {
    let entry = Entry {
        name: "setup.exe".to_owned(),
        sha256: [7; 32],
        size: 10,
    };
    NewVersion {
        release: Release {
            version: NEWER,
            tag: format!("v{NEWER}"),
            page: PAGE.to_owned(),
            prerelease: false,
            assets: vec![Asset {
                name: entry.name.clone(),
                url: "https://example.invalid/setup.exe".to_owned(),
                size: entry.size,
            }],
        },
        current: CURRENT,
        install: install.map(|()| entry),
    }
}

fn the_confirm(state: &AppState) -> &Confirm {
    match state.modal() {
        Some(Modal::Confirm(confirm)) => confirm,
        other => panic!("a confirmation, not {other:?}"),
    }
}

/// A job `id` that runs.
fn running(state: &mut AppState, id: u64) {
    let spec = JobSpec::Delete(DeleteSpec {
        paths: vec![folder("a").join("x").expect("a name")],
        method: DeleteMethod::Trash,
        errors: ErrorPolicy::Continue,
        retried: false,
    });
    state.track(Started {
        id: JobId(id),
        spec: Some(Arc::new(spec)),
        work: JobWork::Trash,
        origin: None,
        via_history: false,
    });
    state.job_event(JobEvent::State {
        id: JobId(id),
        state: JobState::Running,
    });
}

/// The window of `new` shows over a window with nothing else open.
fn found(new: NewVersion) -> AppState {
    let mut state = ready(vec![], vec![]);
    assert_eq!(state.new_version_found(new), []);
    state
}

fn installer() -> PathBuf {
    PathBuf::from("temp")
        .join("update-0.7.1-abc")
        .join("setup.exe")
}

#[test]
fn the_window_offers_the_install_only_where_the_version_can_be_installed() {
    let message = words::update_message(&NEWER, &CURRENT);
    assert!(
        message.contains("0.7.1") && message.contains("0.6.0"),
        "{message}"
    );
    let installable = found(new_version(Ok(())));
    let confirm = the_confirm(&installable);
    assert_eq!(confirm.title, words::update_title());
    assert_eq!(confirm.message, message);
    assert_eq!(confirm.detail, "");
    assert_eq!(confirm.ok, words::update_page_button());
    assert_eq!(confirm.alt, words::update_install_button());
    assert_eq!(confirm.cancel, words::update_later_button());
    // It may show while the user types: Enter alone answers nothing.
    assert!(confirm.danger);

    for why in [NoInstall::Unsigned, NoInstall::Invalid, NoInstall::PageOnly] {
        let state = found(new_version(Err(why)));
        let confirm = the_confirm(&state);
        assert_eq!(confirm.message, message);
        assert_eq!(confirm.detail, words::update_why(why), "{why:?}");
        assert_eq!(confirm.ok, words::update_page_button());
        assert_eq!(confirm.alt, "", "no install for {why:?}");
        assert_eq!(confirm.cancel, words::update_later_button());
    }
    // Each reason has its own line.
    let lines: Vec<&str> = [NoInstall::Unsigned, NoInstall::Invalid, NoInstall::PageOnly]
        .into_iter()
        .map(words::update_why)
        .collect();
    assert!(lines[0] != lines[1] && lines[1] != lines[2] && lines[0] != lines[2]);
}

#[test]
fn the_page_answer_opens_the_page_and_later_does_nothing() {
    let mut state = found(new_version(Err(NoInstall::PageOnly)));
    assert_eq!(
        state.confirm_accepted(),
        [Effect::Update(UpdateWork::OpenPage(PAGE.to_owned()))]
    );
    assert_eq!(state.modal(), None);

    let mut state = found(new_version(Ok(())));
    assert_eq!(state.dialog_cancelled(), []);
    assert_eq!(state.modal(), None);
    assert!(!state.quitting());

    // No third answer where it cannot be installed.
    let mut state = found(new_version(Err(NoInstall::Unsigned)));
    assert_eq!(state.confirm_alternative(), []);
    assert!(matches!(
        the_confirm(&state).purpose,
        ConfirmPurpose::NewVersion(_)
    ));
}

#[test]
fn install_with_no_job_running_downloads_under_a_note_then_starts_the_installer() {
    let new = new_version(Ok(()));
    let mut state = found(new.clone());
    assert_eq!(
        state.confirm_alternative(),
        [Effect::Update(UpdateWork::Download(Box::new(new)))]
    );
    assert_eq!(state.modal(), None);
    assert!(!state.quitting());

    let note = state.update_downloading();
    let [Effect::Busy { token, text }] = note.as_slice() else {
        panic!("the note of the download");
    };
    let token = *token;
    assert_eq!(text, words::update_downloading());
    // A change of the language has the note say itself again.
    assert!(state.reword().contains(&Effect::Busy {
        token,
        text: words::update_downloading().to_owned()
    }));

    let file = installer();
    assert_eq!(
        state.update_downloaded(Ok(file.clone()), false),
        [
            Effect::NotBusy(token),
            Effect::Update(UpdateWork::Install(file))
        ]
    );
    // The window is the closing note while the installer starts.
    assert!(state.installing() && state.quitting());
    assert_eq!(
        dialog_kind(state.modal(), state.quitting()),
        DialogKind::Closing
    );
    assert!(
        !state
            .reword()
            .iter()
            .any(|effect| matches!(effect, Effect::Busy { .. }))
    );

    // Started: the app ends the way it always does.
    assert!(state.install_started().contains(&Effect::Quit));
    assert!(!state.installing() && state.quitting());
    assert_eq!(state.install_started(), []);
}

#[test]
fn install_with_jobs_running_asks_first_and_cancel_does_nothing() {
    let new = new_version(Ok(()));
    let mut state = found(new.clone());
    running(&mut state, 1);
    running(&mut state, 2);

    // The question before the app ends, as at its close button.
    assert_eq!(state.confirm_alternative(), []);
    let confirm = the_confirm(&state);
    assert_eq!(
        confirm.purpose,
        ConfirmPurpose::QuitToUpdate(UpdateStep::Download(Box::new(new.clone())))
    );
    assert_eq!(confirm.title, words::quit_title());
    assert_eq!(confirm.message, words::quit_with_jobs(2));
    assert_eq!(confirm.ok, words::quit_button());

    // 취소: nothing downloads, nothing ends, the jobs run on.
    assert_eq!(state.dialog_cancelled(), []);
    assert_eq!(state.modal(), None);
    assert!(!state.quitting());
    assert_eq!(state.active_jobs(), 2);

    // Asked again and answered yes: the download.
    assert_eq!(state.new_version_found(new.clone()), []);
    assert_eq!(state.confirm_alternative(), []);
    assert_eq!(
        state.confirm_accepted(),
        [Effect::Update(UpdateWork::Download(Box::new(new)))]
    );
    assert_eq!(state.modal(), None);

    // The jobs still run once it is there: asked again before the installer starts.
    let file = installer();
    assert_eq!(state.update_downloaded(Ok(file.clone()), false), []);
    let confirm = the_confirm(&state);
    assert_eq!(
        confirm.purpose,
        ConfirmPurpose::QuitToUpdate(UpdateStep::Install(file))
    );
    assert!(!state.quitting());
    assert_eq!(state.dialog_cancelled(), []);
    assert!(!state.quitting() && !state.installing());
    assert_eq!(state.active_jobs(), 2);
}

#[test]
fn an_installer_that_does_not_start_gives_the_window_back_with_what_it_showed() {
    let mut state = found(new_version(Ok(())));
    running(&mut state, 1);
    let question = |id| Question {
        id,
        job: JobId(1),
        asked: Asked::Preflight(Vec::new()),
    };
    let shown = |state: &AppState| match state.modal() {
        Some(Modal::Preflight(q)) => Some(q.id),
        _ => None,
    };
    assert_eq!(state.confirm_alternative(), []);
    assert_eq!(state.confirm_accepted().len(), 1, "the download");
    assert_eq!(state.update_downloaded(Ok(installer()), false), []);
    // A question of the job comes while the question before the installer shows: it waits.
    state.question(question(7));
    assert!(matches!(
        the_confirm(&state).purpose,
        ConfirmPurpose::QuitToUpdate(UpdateStep::Install(_))
    ));
    assert_eq!(
        state.confirm_accepted(),
        [Effect::Update(UpdateWork::Install(installer()))]
    );
    // While the installer starts nothing shows, and a question that comes is kept, not lost.
    assert_eq!(state.modal(), None);
    state.question(question(8));
    assert_eq!(state.modal(), None);

    assert_eq!(
        state.install_failed("refused"),
        [Effect::Notice(words::update_installer_failed("refused"))]
    );
    // The window is live again, with the questions in their order.
    assert!(!state.quitting() && !state.installing());
    assert_eq!(shown(&state), Some(7));
    state.dialog_cancelled();
    assert_eq!(shown(&state), Some(8));
    state.dialog_cancelled();
    assert_eq!(state.modal(), None);
    // Nothing more comes of it.
    assert_eq!(state.install_started(), []);
    assert_eq!(state.install_failed("again"), []);
}

#[test]
fn a_download_that_fails_says_why_and_one_stopped_as_the_app_ends_says_nothing() {
    let mut state = found(new_version(Ok(())));
    state.confirm_alternative();
    let note = state.update_downloading();
    let [Effect::Busy { token, .. }] = note.as_slice() else {
        panic!("the note of the download");
    };
    let token = *token;
    let error = UpdateError::Mismatch("the size differs".to_owned());
    assert_eq!(
        state.update_downloaded(Err(error.clone()), false),
        [
            Effect::NotBusy(token),
            Effect::Notice(words::update_download_failed(&error))
        ]
    );
    assert!(!state.quitting());

    state.update_downloading();
    assert!(
        !state
            .update_downloaded(Err(UpdateError::Stopped), false)
            .iter()
            .any(|effect| matches!(effect, Effect::Notice(_)))
    );

    // The app ends while it downloads: the file that comes starts nothing.
    state.update_downloading();
    assert!(state.begin_quit().contains(&Effect::Quit));
    let after = state.update_downloaded(Ok(installer()), false);
    assert!(
        after
            .iter()
            .all(|effect| matches!(effect, Effect::NotBusy(_)))
    );
    assert!(!state.installing());
}

#[test]
fn the_note_that_another_notice_replaced_does_not_say_itself_again() {
    let mut state = found(new_version(Ok(())));
    state.confirm_alternative();
    let note = state.update_downloading();
    let [Effect::Busy { token, .. }] = note.as_slice() else {
        panic!("the note of the download");
    };
    let token = *token;
    state.toast_closed(token);
    assert!(
        !state
            .reword()
            .iter()
            .any(|effect| matches!(effect, Effect::Busy { .. }))
    );
    assert_eq!(
        state.update_downloaded(Err(UpdateError::Stopped), false),
        []
    );
}

#[test]
fn every_error_of_a_check_has_its_own_words() {
    let errors = [
        UpdateError::NoCurl,
        UpdateError::Network("x".to_owned()),
        UpdateError::Format("x".to_owned()),
        UpdateError::Signature("x".to_owned()),
        UpdateError::Version("x".to_owned()),
        UpdateError::Mismatch("x".to_owned()),
        UpdateError::Io("x".to_owned()),
        UpdateError::Stopped,
    ];
    let said: Vec<String> = errors.iter().map(words::update_check_failed).collect();
    for (i, one) in said.iter().enumerate() {
        for other in &said[i + 1..] {
            assert_ne!(one, other);
        }
    }
    assert_eq!(
        words::update_latest(&CURRENT),
        "최신 버전입니다 (0.6.0)",
        "the running version, with no particle after it"
    );
}

/// The package is there while the window shows something else, here the name window of a new
/// folder: the installer would end the app over the name being typed, so it does not start;
/// once the name window is answered, the window asks again. 나중에 there does nothing.
#[test]
fn a_download_that_ends_over_a_dialog_asks_again_after_it() {
    let new_folder = |state: &mut AppState| {
        state.key(Command::NewFolder, NONE, Paging::rows(1), Instant::now());
        assert!(matches!(state.modal(), Some(Modal::Name(_))));
    };
    let mut state = found(new_version(Ok(())));
    assert_eq!(state.confirm_alternative().len(), 1, "the download");
    new_folder(&mut state);
    let file = installer();
    assert_eq!(state.update_downloaded(Ok(file.clone()), false), []);
    assert!(!state.quitting() && !state.installing());
    assert!(
        matches!(state.modal(), Some(Modal::Name(_))),
        "the name is not dropped"
    );

    state.dialog_cancelled();
    let confirm = the_confirm(&state);
    assert_eq!(
        confirm.purpose,
        ConfirmPurpose::InstallDownloaded(file.clone())
    );
    assert_eq!(confirm.title, words::update_title());
    assert_eq!(confirm.message, words::update_downloaded());
    assert_eq!(confirm.ok, words::update_install_button());
    assert_eq!(confirm.alt, "");
    assert_eq!(confirm.cancel, words::update_later_button());
    assert!(
        confirm.danger,
        "it shows by itself: the keys start on 나중에"
    );
    assert_eq!(state.dialog_cancelled(), []);
    assert_eq!(state.modal(), None);
    assert!(!state.quitting());

    // Another window shows something: asked at once, and answered yes, the installer starts.
    assert_eq!(state.update_downloaded(Ok(file.clone()), true), []);
    assert_eq!(
        the_confirm(&state).purpose,
        ConfirmPurpose::InstallDownloaded(file.clone())
    );
    assert_eq!(
        state.confirm_accepted(),
        [Effect::Update(UpdateWork::Install(file.clone()))]
    );
    assert!(state.installing() && state.quitting());

    // Jobs that run by the time it is answered are asked about first.
    let mut state = found(new_version(Ok(())));
    state.dialog_cancelled();
    new_folder(&mut state);
    assert_eq!(state.update_downloaded(Ok(file.clone()), false), []);
    state.dialog_cancelled();
    running(&mut state, 1);
    assert_eq!(state.confirm_accepted(), []);
    assert_eq!(
        the_confirm(&state).purpose,
        ConfirmPurpose::QuitToUpdate(UpdateStep::Install(file))
    );
    assert!(!state.quitting());
}

/// Another window starts the installer: this one is the closing note and takes no work, what it
/// shows and what comes to ask is kept aside, and it all comes back once the installer has
/// started or not. Should the app end then, it closes for the end as every window does.
#[test]
fn a_window_waits_while_another_starts_the_installer_and_gets_its_dialogs_back() {
    let mut state = ready(vec![], vec![]);
    running(&mut state, 1);
    state.key(Command::NewFolder, NONE, Paging::rows(1), Instant::now());
    assert_eq!(state.install_elsewhere(), []);
    assert!(state.installing() && state.quitting());
    assert_eq!(state.modal(), None);
    assert_eq!(
        dialog_kind(state.modal(), state.quitting()),
        DialogKind::Closing
    );
    // A question of a job that comes meanwhile waits.
    state.question(Question {
        id: 3,
        job: JobId(1),
        asked: Asked::Preflight(Vec::new()),
    });
    assert_eq!(state.modal(), None);
    // Asked again, it changes nothing.
    assert_eq!(state.install_elsewhere(), []);

    assert_eq!(state.install_released(), []);
    assert!(!state.installing() && !state.quitting());
    assert!(matches!(state.modal(), Some(Modal::Name(_))));
    state.dialog_cancelled();
    assert!(matches!(state.modal(), Some(Modal::Preflight(q)) if q.id == 3));
    assert_eq!(state.install_released(), [], "nothing more comes of it");

    // Held again, then released as the app ends: it closes for the end.
    assert_eq!(state.install_elsewhere(), []);
    assert_eq!(state.install_released(), []);
    assert!(state.app_ends());
    assert!(state.quitting() && state.modal().is_none());
    // A window that ends already is not held.
    assert_eq!(state.install_elsewhere(), []);
    assert!(!state.installing());
}

#[test]
fn a_newer_version_found_behind_a_resident_app_s_icon_waits_for_the_window() {
    let mut state = ready(vec![], vec![]);
    state.set_tray(true);
    state.set_resident(true);
    assert_eq!(state.request_close(), [Effect::ToTray]);
    // A notification tells of it, once, and the window stays where it is.
    let new = new_version(Ok(()));
    let told = state.new_version_found(new.clone());
    assert!(
        matches!(&told[..], [Effect::Notify(notice)] if notice.body.contains(&NEWER.to_string())),
        "{told:?}"
    );
    assert_eq!(state.follow_background(), []);
    assert_eq!(state.new_version_found(new.clone()), []);
    assert!(state.background());
    // Its window shows with the main one, once.
    assert!(state.show_asked().contains(&Effect::FromTray));
    assert_eq!(
        the_confirm(&state).purpose,
        ConfirmPurpose::NewVersion(Box::new(new))
    );
    state.dialog_cancelled();
    assert_eq!(state.modal(), None);
}
