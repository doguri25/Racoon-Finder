//! What the systems' stores have in them that is no call to the system: the names of the entries, what
//! their errors mean, and the switch that keeps the keychain from asking.

#![cfg_attr(
    not(test),
    allow(
        dead_code,
        reason = "each system uses its part of it; all of it is tested on every system"
    )
)]

use std::sync::{Mutex, PoisonError};

use rf_core::Secret;

use super::NoSecret;
use crate::win_util::win32_code_from_hresult;

/// The name of an entry in a store that all programs share.
pub(super) fn full_name(prefix: &str, name: &str) -> String {
    format!("{prefix}{name}")
}

/// Whether the entry called `full` is one of those whose names begin with `prefix`. Credential Manager
/// takes names that differ in their capitals alone for the same.
pub(super) fn is_named_after(prefix: &str, full: &str) -> bool {
    full.get(..prefix.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
}

/// Forgets all of them: one that stays does not keep those behind it. The first error is told.
pub(super) fn forget_each<T>(
    all: impl IntoIterator<Item = T>,
    mut forget: impl FnMut(T) -> Result<(), NoSecret>,
) -> Result<(), NoSecret> {
    let mut done = Ok(());
    for one in all {
        let forgotten = forget(one);
        done = done.and(forgotten);
    }
    done
}

/// The bytes of an entry as the secret they are. `None` when they are no text, and so none of the app's.
/// The one copy that it makes is the secret itself.
pub(super) fn readable(bytes: &[u8]) -> Option<Secret> {
    let text = str::from_utf8(bytes).ok()?;
    Some(Secret::new(text.to_owned()))
}

/// What an error of Credential Manager means.
pub(super) fn from_win32(hresult: u32) -> NoSecret {
    const ERROR_NOT_FOUND: u16 = 1168;

    match win32_code_from_hresult(hresult) {
        Some(ERROR_NOT_FOUND) => NoSecret::Missing,
        Some(code) => NoSecret::Failed(i32::from(code)),
        None => NoSecret::Failed(hresult.cast_signed()),
    }
}

/// The statuses of the keychain that tell more than that it failed (`SecBase.h`).
pub(super) mod status {
    /// `errSecItemNotFound`
    pub const NOT_FOUND: i32 = -25_300;
    /// `errSecInteractionNotAllowed`
    pub const MAY_NOT_ASK: i32 = -25_308;
    /// `errSecInteractionRequired`
    pub const HAS_TO_ASK: i32 = -25_315;
    /// `errSecAuthFailed`
    pub const NOT_AUTHORIZED: i32 = -25_293;
    /// `errSecUserCanceled`
    pub const CANCELLED: i32 = -128;
}

/// What a status of the keychain means, for a call that the system could ask about (`may_ask`) or not.
///
/// When it could not, nobody has refused anything: whichever of the four it says then, it is that it
/// would have to ask. When it could, the person said no, or there is nobody in front of this session.
pub(super) fn from_keychain(status: i32, may_ask: bool) -> NoSecret {
    match status {
        status::NOT_FOUND => NoSecret::Missing,
        status::MAY_NOT_ASK | status::HAS_TO_ASK | status::NOT_AUTHORIZED | status::CANCELLED => {
            if may_ask {
                NoSecret::Refused
            } else {
                NoSecret::MustAsk
            }
        }
        _ => NoSecret::Failed(status),
    }
}

/// A switch that says whether the system may ask the person. There is one for the whole process.
pub(super) trait Asking {
    fn is_on(&self) -> bool;
    fn turn(&self, on: bool) -> Result<(), NoSecret>;
}

/// Does `work` while the system may ask, or may not. The switch is as it was afterwards, also when
/// `work` gives up or panics, and only one thread at a time has it: another that turned it on would have
/// the system ask about the reads of this one.
///
/// When the switch cannot be turned, `work` is not done.
pub(super) fn with_asking<T>(
    one_at_a_time: &Mutex<()>,
    switch: &impl Asking,
    may_ask: bool,
    work: impl FnOnce() -> Result<T, NoSecret>,
) -> Result<T, NoSecret> {
    struct PutBack<'a, S: Asking>(&'a S, bool);

    impl<S: Asking> Drop for PutBack<'_, S> {
        fn drop(&mut self) {
            let _ = self.0.turn(self.1);
        }
    }

    // A panic under the lock left nothing half done: the switch was put back.
    let _turn = one_at_a_time.lock().unwrap_or_else(PoisonError::into_inner);
    let was_on = switch.is_on();
    if was_on == may_ask {
        return work();
    }
    switch.turn(may_ask)?;
    // Dropped before the lock.
    let _put_back = PutBack(switch, was_on);
    work()
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::thread;

    use rf_core::identity::SECRET_PREFIX;

    use super::*;

    #[test]
    fn names_begin_with_the_prefix() {
        for name in ["ai.claude", "gemini-billed", "server.1", ""] {
            let full = full_name(SECRET_PREFIX, name);
            assert_eq!(full.strip_prefix(SECRET_PREFIX), Some(name));
            assert!(is_named_after(SECRET_PREFIX, &full));
        }
    }

    /// Another id that begins as the app's does is another program's.
    #[test]
    fn the_entries_of_other_programs_are_not_the_apps() {
        let id = SECRET_PREFIX.strip_suffix('.').unwrap();
        for other in [
            id.to_owned(),
            format!("{id}2.ai.claude"),
            format!("{id}-ai.claude"),
            format!("x{SECRET_PREFIX}ai.claude"),
            "git:https://example.com".to_owned(),
            // A character of more than one byte where the prefix ends.
            format!("{id}\u{e9}"),
            String::new(),
        ] {
            assert!(!is_named_after(SECRET_PREFIX, &other), "{other}");
        }
        // The system takes names that differ in their capitals for one.
        assert!(is_named_after(SECRET_PREFIX, &SECRET_PREFIX.to_uppercase()));
    }

    /// The clean removal takes the keys of AI services and the passwords of servers alike, and nothing
    /// of another program.
    #[test]
    fn forget_all_takes_every_kind() {
        let of_the_app = ["ai.claude", "ai.gemini", "remote.0123456789abcdef"]
            .map(|name| full_name(SECRET_PREFIX, name));
        let all = of_the_app.iter().cloned().chain([
            "remote.0123456789abcdef".to_owned(),
            "git:https://example.com".to_owned(),
        ]);
        let mut gone = Vec::new();
        let done = forget_each(
            all.filter(|full| is_named_after(SECRET_PREFIX, full)),
            |full| {
                gone.push(full);
                Ok(())
            },
        );
        assert_eq!(done, Ok(()));
        assert_eq!(gone, of_the_app);
    }

    /// One entry that stays keeps no other, and is told.
    #[test]
    fn what_cannot_be_forgotten_does_not_keep_the_rest() {
        let mut tried = Vec::new();
        let done = forget_each(["a", "b", "c", "d"], |name| {
            tried.push(name);
            match name {
                "b" => Err(NoSecret::Failed(5)),
                "c" => Err(NoSecret::Refused),
                _ => Ok(()),
            }
        });
        assert_eq!(tried, ["a", "b", "c", "d"]);
        assert_eq!(done, Err(NoSecret::Failed(5)), "the first is told");
        assert_eq!(forget_each(["a"], |_| Ok(())), Ok(()));
        assert_eq!(forget_each([""; 0], |_| Err(NoSecret::Refused)), Ok(()));
    }

    /// The system gives bytes and how many they are: no zero ends them, and one within is theirs.
    #[test]
    fn bytes_are_a_secret_when_they_are_a_text() {
        let text = |bytes: &[u8]| readable(bytes).map(|secret| secret.expose().to_owned());
        assert_eq!(text(b"sk-1").as_deref(), Some("sk-1"));
        assert_eq!(text(&b"sk-12345"[..4]).as_deref(), Some("sk-1"));
        assert_eq!(text(b"a\0b\0").as_deref(), Some("a\0b\0"));
        assert_eq!(text(b"").as_deref(), Some(""));
        assert_eq!(text(b"sk-\xff"), None);
    }

    #[test]
    fn errors_of_credential_manager_are_told_apart() {
        // `HRESULT_FROM_WIN32` of `ERROR_NOT_FOUND`, `ERROR_ACCESS_DENIED` and
        // `ERROR_NO_SUCH_LOGON_SESSION`; `E_FAIL` comes from no Win32 error.
        assert_eq!(from_win32(0x8007_0490), NoSecret::Missing);
        assert_eq!(from_win32(0x8007_0005), NoSecret::Failed(5));
        assert_eq!(from_win32(0x8007_0520), NoSecret::Failed(1312));
        assert_eq!(
            from_win32(0x8000_4005),
            NoSecret::Failed(0x8000_4005_u32.cast_signed())
        );
    }

    #[test]
    fn statuses_of_the_keychain_are_told_apart() {
        for may_ask in [true, false] {
            assert_eq!(from_keychain(-25300, may_ask), NoSecret::Missing);
            // No keychain, a damaged one, no entitlement.
            for status in [-25307, -25295, -34018] {
                assert_eq!(from_keychain(status, may_ask), NoSecret::Failed(status));
            }
        }
        // Interaction not allowed, interaction required, not authorized, cancelled.
        for status in [-25308, -25315, -25293, -128] {
            assert_eq!(from_keychain(status, true), NoSecret::Refused, "{status}");
            assert_eq!(from_keychain(status, false), NoSecret::MustAsk, "{status}");
        }
    }

    /// The switch of a process: on, as the system has it, until it is turned.
    struct Switch {
        on: AtomicBool,
        turned: AtomicUsize,
        /// It does not turn.
        is_stuck: bool,
    }

    impl Switch {
        fn new(on: bool) -> Self {
            Self {
                on: AtomicBool::new(on),
                turned: AtomicUsize::new(0),
                is_stuck: false,
            }
        }
    }

    impl Asking for Switch {
        fn is_on(&self) -> bool {
            self.on.load(Ordering::SeqCst)
        }

        fn turn(&self, on: bool) -> Result<(), NoSecret> {
            if self.is_stuck {
                return Err(NoSecret::Failed(-50));
            }
            self.turned.fetch_add(1, Ordering::SeqCst);
            self.on.store(on, Ordering::SeqCst);
            Ok(())
        }
    }

    #[test]
    fn the_system_asks_only_when_it_may() {
        let (turn, switch) = (Mutex::new(()), Switch::new(true));
        let seen = |may_ask| with_asking(&turn, &switch, may_ask, || Ok(switch.is_on()));
        assert_eq!(seen(false), Ok(false));
        assert!(switch.is_on());
        let turned = switch.turned.load(Ordering::SeqCst);
        assert_eq!(seen(true), Ok(true));
        assert!(switch.is_on());
        assert_eq!(
            switch.turned.load(Ordering::SeqCst),
            turned,
            "nothing to turn"
        );
    }

    #[test]
    fn the_switch_is_put_back_after_an_error_and_a_panic() {
        let (turn, switch) = (Mutex::new(()), Switch::new(true));
        let failed = with_asking(&turn, &switch, false, || Err::<(), _>(NoSecret::MustAsk));
        assert_eq!(failed, Err(NoSecret::MustAsk));
        assert!(switch.is_on());

        let panicked = catch_unwind(AssertUnwindSafe(|| {
            with_asking(&turn, &switch, false, || -> Result<(), _> {
                panic!("in the middle of a read")
            })
        }));
        assert!(panicked.is_err());
        assert!(switch.is_on());
        // And the next one gets its turn.
        assert_eq!(
            with_asking(&turn, &switch, false, || Ok(switch.is_on())),
            Ok(false)
        );
        assert!(switch.is_on());
    }

    /// Whoever turned it off has it off again; a question that may be asked is asked nevertheless.
    #[test]
    fn a_switch_that_was_off_is_off_again() {
        let (turn, switch) = (Mutex::new(()), Switch::new(false));
        for may_ask in [true, false] {
            let seen = with_asking(&turn, &switch, may_ask, || Ok(switch.is_on()));
            assert_eq!(seen, Ok(may_ask));
            assert!(!switch.is_on());
        }
    }

    #[test]
    fn nothing_is_read_when_the_system_may_ask_after_all() {
        let (turn, mut switch) = (Mutex::new(()), Switch::new(true));
        switch.is_stuck = true;
        let mut reads = 0;
        let read = with_asking(&turn, &switch, false, || {
            reads += 1;
            Ok(())
        });
        assert_eq!((read, reads), (Err(NoSecret::Failed(-50)), 0));
        let asked = with_asking(&turn, &switch, true, || {
            reads += 1;
            Ok(())
        });
        assert_eq!((asked, reads), (Ok(()), 1), "it is on as it is");
    }

    /// The switch is one for all threads: while one reads in silence, no other turns it on.
    #[test]
    fn two_threads_do_not_turn_the_switch_under_each_other() {
        let (turn, switch) = (Mutex::new(()), Switch::new(true));
        let (turn, switch) = (&turn, &switch);
        thread::scope(|scope| {
            for thread in 0..4 {
                scope.spawn(move || {
                    for round in 0..500 {
                        let may_ask = (thread + round) % 2 == 0;
                        let stayed = with_asking(turn, switch, may_ask, || {
                            let mut stayed = switch.is_on() == may_ask;
                            for _ in 0..3 {
                                thread::yield_now();
                                stayed &= switch.is_on() == may_ask;
                            }
                            Ok(stayed)
                        });
                        assert_eq!(stayed, Ok(true));
                    }
                });
            }
        });
        assert!(switch.is_on());
    }
}
