//! A key that the app hears of whatever program is in front.
//!
//! The system gives such a key to one program, or to the first that asks: it is asked for only when the
//! user wants that, and a key that another program has is left to it ([`HotKeyError::Taken`]).
//!
//! Windows has `RegisterHotKey`, whose messages go to a window of the claim's own; macOS the hot keys of
//! Carbon, which need no permission of the user's. Linux has nothing that every desktop knows.

use std::fmt;
use std::io;
use std::marker::PhantomData;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(any(windows, target_os = "macos")))]
mod other;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
use self::macos as imp;
#[cfg(not(any(windows, target_os = "macos")))]
use self::other as imp;
#[cfg(windows)]
use self::windows as imp;

/// A key with what is held down with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "the modifiers, each held or not, as the system tells them"
)]
pub struct HotKey {
    pub control: bool,
    pub shift: bool,
    /// Option on a Mac.
    pub alt: bool,
    /// The Windows key elsewhere.
    pub command: bool,
    pub key: HotKeyKey,
}

/// The keys that can be claimed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotKeyKey {
    Space,
}

/// Why a key was not claimed.
#[derive(Debug)]
pub enum HotKeyError {
    /// Another program has it.
    Taken,
    /// This system has no such keys, or has them only on the thread of its windows.
    Unsupported,
    Os(io::Error),
}

impl fmt::Display for HotKeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HotKeyError::Taken => f.write_str("another program has the key"),
            HotKeyError::Unsupported => f.write_str("the system has no keys for every program"),
            HotKeyError::Os(error) => write!(f, "the system refused the key: {error}"),
        }
    }
}

impl std::error::Error for HotKeyError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            HotKeyError::Os(error) => Some(error),
            HotKeyError::Taken | HotKeyError::Unsupported => None,
        }
    }
}

/// A key that is this app's until this is dropped, on the thread that claimed it.
pub struct HotKeyClaim {
    _claim: imp::Claim,
    /// The system takes a key back only from the thread that has it.
    _here: PhantomData<*const ()>,
}

impl fmt::Debug for HotKeyClaim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HotKeyClaim").finish_non_exhaustive()
    }
}

/// Calls `pressed` on this thread, the one of the window loop, each time the keys go down. Until dropped.
///
/// Held down they count once. The program in front does not get them any more. `pressed` may drop the
/// claim. On macOS a key that another program has is given to both, unless that one has it for itself
/// alone: only then is it told as taken.
pub fn claim(keys: HotKey, pressed: Box<dyn Fn()>) -> Result<HotKeyClaim, HotKeyError> {
    Ok(HotKeyClaim {
        _claim: imp::claim(keys, pressed)?,
        _here: PhantomData,
    })
}

/// A key and its modifiers in the numbers of a system.
#[cfg(any(test, windows, target_os = "macos"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Code {
    held: u32,
    key: u32,
}

/// Those of Windows: `MOD_*`, and a virtual key. It is told once however long it is held.
#[cfg(any(test, windows))]
fn code_of_windows(keys: HotKey) -> Code {
    const MOD_ALT: u32 = 1;
    const MOD_CONTROL: u32 = 2;
    const MOD_SHIFT: u32 = 4;
    const MOD_WIN: u32 = 8;
    const MOD_NOREPEAT: u32 = 0x4000;
    const VK_SPACE: u32 = 0x20;

    let held = [
        (keys.alt, MOD_ALT),
        (keys.control, MOD_CONTROL),
        (keys.shift, MOD_SHIFT),
        (keys.command, MOD_WIN),
    ];
    Code {
        held: MOD_NOREPEAT | sum(held),
        key: match keys.key {
            HotKeyKey::Space => VK_SPACE,
        },
    }
}

/// Those of macOS: the modifiers of Carbon, and the place of the key on the keyboard (`kVK_*`).
#[cfg(any(test, target_os = "macos"))]
fn code_of_macos(keys: HotKey) -> Code {
    const CMD_KEY: u32 = 0x100;
    const SHIFT_KEY: u32 = 0x200;
    const OPTION_KEY: u32 = 0x800;
    const CONTROL_KEY: u32 = 0x1000;
    const SPACE: u32 = 0x31;

    let held = [
        (keys.alt, OPTION_KEY),
        (keys.control, CONTROL_KEY),
        (keys.shift, SHIFT_KEY),
        (keys.command, CMD_KEY),
    ];
    Code {
        held: sum(held),
        key: match keys.key {
            HotKeyKey::Space => SPACE,
        },
    }
}

/// The bits of those that are held.
#[cfg(any(test, windows, target_os = "macos"))]
fn sum(held: [(bool, u32); 4]) -> u32 {
    held.iter()
        .filter(|(held, _)| *held)
        .map(|(_, bit)| bit)
        .sum()
}

/// What an error of `RegisterHotKey` says.
#[cfg(any(test, windows))]
fn error_of_windows(error: io::Error) -> HotKeyError {
    const ERROR_HOTKEY_ALREADY_REGISTERED: i32 = 1409;

    if error.raw_os_error() == Some(ERROR_HOTKEY_ALREADY_REGISTERED) {
        HotKeyError::Taken
    } else {
        HotKeyError::Os(error)
    }
}

/// What an error (`OSStatus`) of Carbon's `RegisterEventHotKey` says.
#[cfg(any(test, target_os = "macos"))]
fn error_of_macos(status: i32) -> HotKeyError {
    /// `eventHotKeyExistsErr`.
    const EXISTS: i32 = -9878;

    if status == EXISTS {
        return HotKeyError::Taken;
    }
    HotKeyError::Os(io::Error::other(format!("OSStatus {status}")))
}

/// What takes a key from the system and gives it back: the tests have one of their own.
#[cfg(any(test, windows, target_os = "macos"))]
trait Keys {
    fn take(&mut self, code: Code) -> Result<(), HotKeyError>;
    /// Only what was taken is given back.
    fn give_back(&mut self);
}

/// A key that was taken, given back when this is dropped.
#[cfg(any(test, windows, target_os = "macos"))]
struct Taken<K: Keys>(K);

#[cfg(any(test, windows, target_os = "macos"))]
impl<K: Keys> Taken<K> {
    fn new(mut keys: K, code: Code) -> Result<Taken<K>, HotKeyError> {
        keys.take(code)?;
        Ok(Taken(keys))
    }
}

#[cfg(any(test, windows, target_os = "macos"))]
impl<K: Keys> Drop for Taken<K> {
    fn drop(&mut self) {
        self.0.give_back();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    const NONE: HotKey = HotKey {
        control: false,
        shift: false,
        alt: false,
        command: false,
        key: HotKeyKey::Space,
    };

    #[test]
    fn the_modifiers_become_those_of_the_system() {
        const NO_REPEAT: u32 = 0x4000;

        let keys = [
            NONE,
            HotKey { alt: true, ..NONE },
            HotKey {
                control: true,
                ..NONE
            },
            HotKey {
                shift: true,
                ..NONE
            },
            HotKey {
                command: true,
                ..NONE
            },
        ];
        let windows = keys.map(code_of_windows);
        assert_eq!(windows.map(|code| code.held & !NO_REPEAT), [0, 1, 2, 4, 8]);
        assert!(windows.iter().all(|code| code.held & NO_REPEAT != 0));
        assert!(windows.iter().all(|code| code.key == 0x20));
        let macos = keys.map(code_of_macos);
        assert_eq!(
            macos.map(|code| code.held),
            [0, 0x800, 0x1000, 0x200, 0x100]
        );
        assert!(macos.iter().all(|code| code.key == 0x31));

        let both = HotKey {
            alt: true,
            shift: true,
            ..NONE
        };
        assert_eq!(code_of_windows(both).held, NO_REPEAT | 1 | 4);
        assert_eq!(code_of_macos(both).held, 0x800 | 0x200);
    }

    /// The keys of a system that others have `held` already, and what was done with them.
    struct Fake {
        held: bool,
        done: Rc<RefCell<Vec<&'static str>>>,
    }

    impl Keys for Fake {
        fn take(&mut self, _code: Code) -> Result<(), HotKeyError> {
            self.done.borrow_mut().push("asked");
            if self.held {
                return Err(HotKeyError::Taken);
            }
            Ok(())
        }

        fn give_back(&mut self) {
            self.done.borrow_mut().push("given back");
        }
    }

    fn fake(held: bool) -> (Fake, Rc<RefCell<Vec<&'static str>>>) {
        let done = Rc::default();
        let fake = Fake {
            held,
            done: Rc::clone(&done),
        };
        (fake, done)
    }

    #[test]
    fn a_key_in_use_is_told_as_taken() {
        // ERROR_HOTKEY_ALREADY_REGISTERED, and the same of Carbon's.
        let windows = error_of_windows(io::Error::from_raw_os_error(1409));
        assert!(matches!(windows, HotKeyError::Taken));
        assert!(matches!(error_of_macos(-9878), HotKeyError::Taken));
        let other = error_of_windows(io::Error::from_raw_os_error(5));
        assert!(matches!(other, HotKeyError::Os(error) if error.raw_os_error() == Some(5)));
        assert!(matches!(error_of_macos(-9868), HotKeyError::Os(_)));

        // It stays with the one who has it.
        let (keys, done) = fake(true);
        let taken = Taken::new(keys, code_of_windows(NONE));
        assert!(matches!(taken, Err(HotKeyError::Taken)));
        drop(taken);
        assert_eq!(*done.borrow(), ["asked"]);
    }

    #[test]
    fn dropping_the_claim_gives_the_key_back() {
        let (keys, done) = fake(false);
        let taken = Taken::new(keys, code_of_windows(NONE)).ok().unwrap();
        assert_eq!(*done.borrow(), ["asked"]);
        drop(taken);
        assert_eq!(*done.borrow(), ["asked", "given back"]);
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn there_is_none_on_linux() {
        let claimed = claim(NONE, Box::new(|| {}));
        assert!(matches!(claimed, Err(HotKeyError::Unsupported)));
    }
}
