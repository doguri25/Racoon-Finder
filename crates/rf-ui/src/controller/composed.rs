//! The letters that an input method still composes as the user clicks somewhere else.
//!
//! With the Korean input method the last syllable of a word is always being composed: it may get another
//! consonant. Slint shows it at the cursor of the text input and drops it when the text input loses the
//! keys, so a click on a button beside the text would lose the last letter. Other apps keep it, and so
//! does [`Composed`]: just before Slint takes a press, or the window loses the keys to another one, what
//! is composed goes into the text where it shows, and the input method starts anew.

use i_slint_core::input::{InternalKeyEvent, KeyEventType};
use slint::platform::WindowEvent;
use slint::winit_030::WinitWindowAccessor;
use slint::winit_030::winit::event::{ElementState, Ime, TouchPhase, WindowEvent as WinitEvent};

/// What the input method composes in one window.
#[derive(Debug, Default)]
pub(super) struct Composed {
    /// The letters that show at the cursor, and are not in the text yet.
    letters: String,
    /// What was put into the text here, until something else is composed: an input method that finishes
    /// a composition where it should forget it sends the same letters once more.
    taken: Option<String>,
}

impl Composed {
    /// Looks at `event` of `window` before Slint takes it. Answers `true` when Slint must not have it.
    pub(super) fn before(&mut self, window: &slint::Window, event: &WinitEvent) -> bool {
        let leaves = match event {
            WinitEvent::Ime(ime) => return self.told(ime),
            WinitEvent::MouseInput { state, .. } => *state == ElementState::Pressed,
            WinitEvent::Touch(touch) => touch.phase == TouchPhase::Started,
            WinitEvent::Focused(focused) => !*focused,
            _ => false,
        };
        if leaves && let Some(letters) = self.take() {
            put(window, &letters);
            window.with_winit_window(|winit| {
                rf_platform::composing::forget(winit);
                // On Linux that is how an input method starts anew; on macOS winit forgets its own copy
                // of the letters.
                if !cfg!(windows) {
                    winit.set_ime_allowed(false);
                    winit.set_ime_allowed(true);
                }
            });
        }
        false
    }

    /// The input method said `ime`; `true` when it only says once more what was taken.
    fn told(&mut self, ime: &Ime) -> bool {
        match ime {
            Ime::Preedit(letters, _) => {
                if !letters.is_empty() {
                    self.taken = None;
                }
                self.letters.clone_from(letters);
                false
            }
            Ime::Commit(letters) => {
                self.letters.clear();
                self.taken.take_if(|taken| taken == letters).is_some()
            }
            Ime::Enabled => false,
            Ime::Disabled => {
                self.letters.clear();
                false
            }
        }
    }

    /// The letters that go into the text now, if there are any.
    fn take(&mut self) -> Option<String> {
        if self.letters.is_empty() {
            return None;
        }
        let letters = std::mem::take(&mut self.letters);
        self.taken = Some(letters.clone());
        Some(letters)
    }
}

/// Puts `letters` into the text of `window` that has the keys, in the place of what it shows as being
/// composed: as the input method does when it is done with them.
pub(super) fn put(window: &slint::Window, letters: &str) {
    let mut event = InternalKeyEvent {
        event_type: KeyEventType::CommitComposition,
        ..InternalKeyEvent::default()
    };
    event.key_event.text = letters.into();
    window.dispatch_event(WindowEvent::internal(event));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn composes(composed: &mut Composed, letters: &str) {
        assert!(!composed.told(&Ime::Preedit(letters.to_owned(), None)));
    }

    #[test]
    fn what_is_composed_is_taken_once() {
        let mut composed = Composed::default();
        assert_eq!(composed.take(), None);
        composes(&mut composed, "ㅇ");
        composes(&mut composed, "여");
        assert_eq!(composed.take().as_deref(), Some("여"));
        assert_eq!(composed.take(), None);
        // The end of a composition: winit says that nothing shows, and then what goes into the text.
        composes(&mut composed, "러");
        composes(&mut composed, "");
        assert!(!composed.told(&Ime::Commit("러".to_owned())));
        assert_eq!(composed.take(), None);
        // Given up.
        composes(&mut composed, "러");
        assert!(!composed.told(&Ime::Disabled));
        assert_eq!(composed.take(), None);
    }

    #[test]
    fn letters_that_come_once_more_are_left_out() {
        let mut composed = Composed::default();
        composes(&mut composed, "러");
        assert!(composed.take().is_some());
        composes(&mut composed, "");
        assert!(composed.told(&Ime::Commit("러".to_owned())));
        // Only once, and only the same.
        assert!(!composed.told(&Ime::Commit("러".to_owned())));
        composes(&mut composed, "러");
        assert!(composed.take().is_some());
        assert!(!composed.told(&Ime::Commit("나".to_owned())));
        // The user composes the same syllable again.
        composes(&mut composed, "러");
        assert!(composed.take().is_some());
        composes(&mut composed, "ㄹ");
        composes(&mut composed, "러");
        composes(&mut composed, "");
        assert!(!composed.told(&Ime::Commit("러".to_owned())));
    }
}
