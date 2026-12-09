//! The language changes at once, in every window (I18N-01's P1 part).
//!
//! The only tests that change the language of their run ([`i18n::switch`]): a binary of their
//! own, so a process of its own, while every other test speaks Korean (a test in `i18n.rs`
//! checks that no other test switches). The language is the process's, so the tests here take
//! turns ([`turn`]), and each starts in Korean.

use std::sync::{Mutex, MutexGuard, PoisonError};

use rf_ui::i18n::{self, Lang, Localizer};

/// Each test holds this while it runs: the language of the run is the process's, and the
/// harness runs the tests side by side.
static TURN: Mutex<()> = Mutex::new(());

/// The turn of the test that calls it, in Korean.
fn turn() -> MutexGuard<'static, ()> {
    let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    i18n::switch(Lang::Ko);
    turn
}

/// [`i18n::t`] and [`i18n::t_static`] speak the language the run switched to, and the number of
/// the switches goes up with each change; a word made before a switch stays as it was made, and
/// the same word in the first language is the same text again.
#[test]
fn the_words_follow_the_language_of_the_run() {
    let _turn = turn();
    let english = Localizer::new(Lang::En);
    let korean = Localizer::new(Lang::Ko);
    let start = i18n::generation();
    let ok = i18n::t_static("common-ok");
    assert_eq!(ok, korean.text("common-ok", &[]));

    assert!(i18n::switch(Lang::En));
    assert_eq!(i18n::lang(), Lang::En);
    assert_eq!(i18n::generation(), start + 1);
    assert_eq!(
        i18n::t("place-trash", &[]),
        english.text("place-trash", &[])
    );
    assert_eq!(i18n::t_static("common-ok"), "OK");
    assert_eq!(ok, korean.text("common-ok", &[]), "made before, kept");
    // The same language again changes nothing.
    assert!(!i18n::switch(Lang::En));
    assert_eq!(i18n::generation(), start + 1);
    // `init` is for the start: after a switch it changes nothing.
    i18n::init(Lang::Ko);
    assert_eq!(i18n::lang(), Lang::En);

    assert!(i18n::switch(Lang::Ko));
    assert_eq!(i18n::generation(), start + 2);
    assert_eq!(i18n::t("place-trash", &[]), "휴지통");
    assert!(std::ptr::eq(i18n::t_static("common-ok"), ok));
}
