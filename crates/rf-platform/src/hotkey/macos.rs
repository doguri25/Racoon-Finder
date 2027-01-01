#![allow(unsafe_code, reason = "the hot keys of Carbon need FFI")]

//! A key for every program on macOS: the hot keys of Carbon, which are the one way that asks the user for no
//! permission. The system sends them as events to the app, and the event loop of `AppKit` hands those on.
//!
//! All of this is the main thread's.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::ffi::{c_ulong, c_void};
use std::io;
use std::ptr::{self, NonNull};
use std::rc::Rc;

use objc2::MainThreadMarker;

use super::{Code, HotKey, HotKeyError, Keys, Taken, code_of_macos, error_of_macos};

/// Something of Carbon's that only it can look into.
type Ref = NonNull<c_void>;

/// `EventTypeSpec`.
#[repr(C)]
struct EventTypeSpec {
    class: u32,
    kind: u32,
}

/// `EventHotKeyID`: whose key it is, and which.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct EventHotKeyId {
    signature: u32,
    id: u32,
}

type Handler = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> *mut c_void;
    fn InstallEventHandler(
        target: *mut c_void,
        handler: Handler,
        types: c_ulong,
        list: *const EventTypeSpec,
        data: *mut c_void,
        installed: *mut Option<Ref>,
    ) -> i32;
    fn RegisterEventHotKey(
        code: u32,
        modifiers: u32,
        id: EventHotKeyId,
        target: *mut c_void,
        options: u32,
        registered: *mut Option<Ref>,
    ) -> i32;
    fn UnregisterEventHotKey(key: Ref) -> i32;
    fn GetEventParameter(
        event: *mut c_void,
        name: u32,
        kind: u32,
        actual_kind: *mut u32,
        size: c_ulong,
        actual_size: *mut c_ulong,
        data: *mut c_void,
    ) -> i32;
}

/// `kEventClassKeyboard`, and of that `kEventHotKeyPressed`.
static PRESSED_EVENT: EventTypeSpec = EventTypeSpec {
    class: u32::from_be_bytes(*b"keyb"),
    kind: 5,
};
/// `kEventParamDirectObject`, and the type of it that a hot key has (`typeEventHotKeyID`).
const DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");
const HOT_KEY_ID: u32 = u32::from_be_bytes(*b"hkid");

/// The mark of the keys of this app.
const SIGNATURE: u32 = u32::from_be_bytes(*b"RfHk");

/// `noErr`, and `eventNotHandledErr`: whoever else listens is asked then.
const DONE: i32 = 0;
const NOT_MINE: i32 = -9874;

thread_local! {
    /// What each claim calls, by the number of its key.
    static PRESSED: RefCell<BTreeMap<u32, Rc<dyn Fn()>>> = const { RefCell::new(BTreeMap::new()) };
    /// The number of the last claim.
    static LAST: Cell<u32> = const { Cell::new(0) };
    /// Whether the system tells this app of its keys.
    static HEARS: Cell<bool> = const { Cell::new(false) };
}

pub(super) struct Claim {
    _taken: Taken<OfApp>,
    _pressed: Pressed,
}

pub(super) fn claim(keys: HotKey, pressed: Box<dyn Fn()>) -> Result<Claim, HotKeyError> {
    let main = MainThreadMarker::new().ok_or(HotKeyError::Unsupported)?;
    hear(main)?;
    let pressed = Pressed::new(pressed);
    let key = OfApp {
        id: pressed.0,
        key: None,
    };
    Ok(Claim {
        _taken: Taken::new(key, code_of_macos(keys))?,
        _pressed: pressed,
    })
}

/// The key of the app that has this number.
struct OfApp {
    id: u32,
    key: Option<Ref>,
}

impl Keys for OfApp {
    /// Not for this app alone: that would take the key from one that has it.
    fn take(&mut self, code: Code) -> Result<(), HotKeyError> {
        const SHARED: u32 = 0;

        let id = EventHotKeyId {
            signature: SIGNATURE,
            id: self.id,
        };
        // SAFETY: numbers, the target of this app, which is there as long as it, and a live variable for
        // the key. It is the main thread: what has an `OfApp` was made on it, and is not `Send`.
        let status = unsafe {
            RegisterEventHotKey(
                code.key,
                code.held,
                id,
                GetApplicationEventTarget(),
                SHARED,
                &raw mut self.key,
            )
        };
        if status == DONE {
            Ok(())
        } else {
            Err(error_of_macos(status))
        }
    }

    fn give_back(&mut self) {
        if let Some(key) = self.key.take() {
            // SAFETY: the key that was registered, once, on this thread.
            unsafe { UnregisterEventHotKey(key) };
        }
    }
}

/// Has the system tell this app of its keys, from the first one on. That is never taken back: without a key
/// nothing comes, and who drops a claim as it is pressed is in the middle of it.
fn hear(_main: MainThreadMarker) -> Result<(), HotKeyError> {
    if HEARS.get() {
        return Ok(());
    }
    // SAFETY: the list is a static with the one type that it says it has. `heard` has the form of a
    // handler, and stays as long as the app. No data goes with it, and nobody asks for its reference.
    let status = unsafe {
        InstallEventHandler(
            GetApplicationEventTarget(),
            heard,
            1,
            &raw const PRESSED_EVENT,
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    if status != DONE {
        return Err(HotKeyError::Os(io::Error::other(format!(
            "OSStatus {status}"
        ))));
    }
    HEARS.set(true);
    Ok(())
}

/// What is called for the key with this number, until it is dropped.
struct Pressed(u32);

impl Pressed {
    fn new(pressed: Box<dyn Fn()>) -> Pressed {
        let id = LAST.get().wrapping_add(1);
        LAST.set(id);
        PRESSED.with_borrow_mut(|all| all.insert(id, Rc::from(pressed)));
        Pressed(id)
    }
}

impl Drop for Pressed {
    fn drop(&mut self) {
        // None as the thread ends. What was called goes once the list is not borrowed: it may hold
        // anything.
        let pressed = PRESSED.try_with(|all| all.borrow_mut().remove(&self.0));
        drop(pressed);
    }
}

/// Calls what the key of the event belongs to.
unsafe extern "C" fn heard(_next: *mut c_void, event: *mut c_void, _data: *mut c_void) -> i32 {
    let mut id = EventHotKeyId::default();
    // SAFETY: the event that the system just gave, and a live variable of the type and the size that are
    // asked for; what it is not told is not written.
    let status = unsafe {
        GetEventParameter(
            event,
            DIRECT_OBJECT,
            HOT_KEY_ID,
            ptr::null_mut(),
            size_of::<EventHotKeyId>() as c_ulong,
            ptr::null_mut(),
            (&raw mut id).cast(),
        )
    };
    if status == DONE && press(id) {
        DONE
    } else {
        NOT_MINE
    }
}

/// Calls what belongs to the key; `false` when there is no such.
fn press(key: EventHotKeyId) -> bool {
    // Nothing is borrowed while it is called: it may drop the claim, or make another one.
    let pressed = PRESSED.try_with(|all| all.borrow().get(&key.id).cloned());
    match pressed {
        Ok(Some(pressed)) if key.signature == SIGNATURE => {
            pressed();
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without the system: no key is taken, and no handler installed.
    #[test]
    fn a_press_calls_what_belongs_to_its_key() {
        let pressed = Rc::new(Cell::new(0));
        let count = Rc::clone(&pressed);
        let claimed = Pressed::new(Box::new(move || count.set(count.get() + 1)));
        let other = Pressed::new(Box::new(|| panic!("not its key")));
        let key = |signature, id| EventHotKeyId { signature, id };
        assert!(press(key(SIGNATURE, claimed.0)));
        assert!(!press(key(SIGNATURE, other.0 + 1)));
        assert!(!press(key(0, claimed.0)));
        assert_eq!(pressed.get(), 1);
        let gone = claimed.0;
        drop(claimed);
        assert!(!press(key(SIGNATURE, gone)));
        assert_eq!(Rc::strong_count(&pressed), 1);
    }

    #[test]
    fn a_press_may_drop_the_claim() {
        let held: Rc<RefCell<Option<Pressed>>> = Rc::default();
        let known = Rc::clone(&held);
        let pressed = Pressed::new(Box::new(move || drop(known.take())));
        let id = pressed.0;
        held.replace(Some(pressed));
        let signature = SIGNATURE;
        assert!(press(EventHotKeyId { signature, id }));
        assert!(held.borrow().is_none());
        assert!(PRESSED.with_borrow(BTreeMap::is_empty));
    }

    /// The tests run beside the main thread.
    #[test]
    fn it_is_the_main_thread_s_alone() {
        let keys = HotKey {
            control: true,
            shift: true,
            alt: false,
            command: false,
            key: super::super::HotKeyKey::Space,
        };
        let claimed = claim(keys, Box::new(|| {}));
        assert!(matches!(claimed, Err(HotKeyError::Unsupported)));
    }
}
