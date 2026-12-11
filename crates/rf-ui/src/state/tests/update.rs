//! The window of a newer version (PRD 4.3): the answers it offers for each way a release can be
//! installed or not, and what they do.

use super::*;
use crate::dialogs::{Confirm, ConfirmPurpose, Modal};
use crate::update::{NewVersion, NoInstall};
use crate::words;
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

/// The window of `new` shows over a window with nothing else open.
fn found(new: NewVersion) -> AppState {
    let mut state = ready(vec![], vec![]);
    assert_eq!(state.new_version_found(new), []);
    state
}

#[test]
fn the_window_offers_the_page_and_says_why_it_does_not_install() {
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
    assert_eq!(confirm.alt, "");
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

    // No third answer.
    let mut state = found(new_version(Ok(())));
    assert_eq!(state.confirm_alternative(), []);
    assert!(matches!(
        the_confirm(&state).purpose,
        ConfirmPurpose::NewVersion(_)
    ));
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
