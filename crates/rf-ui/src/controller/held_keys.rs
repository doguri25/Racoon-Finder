//! The modifier keys of macOS that no key event tells of.
//!
//! Slint knows that ⌘ is held from the event of the key itself. A combination that another program
//! sends (a clipboard manager that pastes, a tool that types for the user) has no such event: its V
//! only says that ⌘ was held with it. The same is so of ⌘C right after ⌘Tab, when ⌘ was pressed in
//! another app and is still held. winit tells what is held just before such a key
//! (`ModifiersChanged`), so [`HeldKeys`] tells Slint of the keys that are missing.

use slint::platform::{Key as SlintKey, WindowEvent};
use slint::winit_030::winit::event::{ElementState, WindowEvent as WinitEvent};
use slint::winit_030::winit::keyboard::{Key, ModifiersState, NamedKey};

/// The modifier keys, by the flag that says one is held, and what Slint calls it on macOS: it takes
/// ⌘ for Control, and ⌃ for the logo key.
const KEYS: [(ModifiersState, NamedKey, SlintKey); 4] = [
    (ModifiersState::SUPER, NamedKey::Super, SlintKey::Control),
    (ModifiersState::CONTROL, NamedKey::Control, SlintKey::Meta),
    (ModifiersState::ALT, NamedKey::Alt, SlintKey::Alt),
    (ModifiersState::SHIFT, NamedKey::Shift, SlintKey::Shift),
];

/// Who told Slint that a modifier key is held.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Told {
    /// Nobody: it is not held.
    #[default]
    No,
    /// The event of the key itself.
    ByKey,
    /// This module.
    Here,
}

/// What Slint has been told of the modifier keys in one window.
#[derive(Debug, Default)]
pub(super) struct HeldKeys([Told; 4]);

impl HeldKeys {
    /// Tells Slint of the modifier keys that `event` of `window` leaves out: with every event, before
    /// Slint takes it. Only macOS needs it; elsewhere a key that is held has always told so itself.
    pub(super) fn before(&mut self, window: &slint::Window, event: &WinitEvent) {
        if !cfg!(target_os = "macos") {
            return;
        }
        match event {
            WinitEvent::KeyboardInput { event, .. } => {
                self.key(&event.logical_key, event.state == ElementState::Pressed);
            }
            WinitEvent::ModifiersChanged(held) => {
                for (key, pressed) in self.held(held.state()) {
                    let text = key.into();
                    window.dispatch_event(if pressed {
                        WindowEvent::KeyPressed { text }
                    } else {
                        WindowEvent::KeyReleased { text }
                    });
                }
            }
            // Slint forgets them by itself then.
            WinitEvent::Focused(false) => self.0 = [Told::No; 4],
            _ => {}
        }
    }

    /// Slint is told next of `key` by its own event.
    fn key(&mut self, key: &Key, pressed: bool) {
        for (told, (_, name, _)) in self.0.iter_mut().zip(KEYS) {
            if *key == Key::Named(name) {
                *told = if pressed { Told::ByKey } else { Told::No };
            }
        }
    }

    /// What Slint has to be told, and whether as pressed, now that the keys of `state` are held.
    fn held(&mut self, state: ModifiersState) -> Vec<(SlintKey, bool)> {
        let mut missing = Vec::new();
        for (told, (flag, _, key)) in self.0.iter_mut().zip(KEYS) {
            match (state.contains(flag), *told) {
                (true, Told::No) => {
                    *told = Told::Here;
                    missing.push((key, true));
                }
                (false, Told::Here) => {
                    *told = Told::No;
                    missing.push((key, false));
                }
                // Its own event told that it was let go, or comes yet.
                (false, Told::ByKey) => *told = Told::No,
                _ => {}
            }
        }
        missing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: ModifiersState = ModifiersState::empty();
    const COMMAND: ModifiersState = ModifiersState::SUPER;

    fn told(keys: &mut HeldKeys, state: ModifiersState) -> Vec<(SlintKey, bool)> {
        keys.held(state)
    }

    #[test]
    fn a_combination_without_the_key_s_own_event_is_made_whole() {
        let mut keys = HeldKeys::default();
        assert_eq!(told(&mut keys, COMMAND), [(SlintKey::Control, true)]);
        // The next one of the same: held still.
        assert_eq!(told(&mut keys, COMMAND), []);
        assert_eq!(
            told(&mut keys, COMMAND | ModifiersState::SHIFT),
            [(SlintKey::Shift, true)]
        );
        assert_eq!(
            told(&mut keys, NONE),
            [(SlintKey::Control, false), (SlintKey::Shift, false)]
        );
        assert_eq!(told(&mut keys, NONE), []);
        assert_eq!(
            told(&mut keys, ModifiersState::CONTROL),
            [(SlintKey::Meta, true)]
        );
    }

    #[test]
    fn a_key_that_tells_of_itself_is_told_once() {
        let mut keys = HeldKeys::default();
        let command = Key::Named(NamedKey::Super);
        keys.key(&command, true);
        assert_eq!(told(&mut keys, COMMAND), []);
        keys.key(&command, false);
        assert_eq!(told(&mut keys, NONE), []);
        // Let go in another app, and held for a key another program sends.
        keys.key(&command, true);
        assert_eq!(told(&mut keys, COMMAND), []);
        assert_eq!(told(&mut keys, NONE), []);
        assert_eq!(told(&mut keys, COMMAND), [(SlintKey::Control, true)]);
        // The user presses it as well: its own event lets it go.
        keys.key(&command, true);
        assert_eq!(told(&mut keys, COMMAND), []);
        keys.key(&command, false);
        assert_eq!(told(&mut keys, NONE), []);
        keys.key(&Key::Character("v".into()), true);
        assert_eq!(told(&mut keys, NONE), []);
    }
}
