#![allow(
    unsafe_code,
    reason = "an object that the system calls, defined with `define_class!`, and Apple's constants"
)]

//! The Apple events and the service of the app on macOS (see the module above).
//!
//! `AppKit` has handlers of its own for the events that open files, which ask the application's
//! delegate; winit's delegate knows none of them. So one object ([`Ear`]) takes the events itself:
//! it registers with the Apple event manager as the app is about to finish launching, after `AppKit`
//! has put its own there and before the first event is handed out.

use std::fmt;
use std::io;
use std::path::PathBuf;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSApplication, NSApplicationWillFinishLaunchingNotification, NSPasteboard};
use objc2_foundation::{
    NSAppleEventDescriptor, NSAppleEventManager, NSNotification, NSNotificationCenter, NSString,
};

use super::{Asked, LONGEST, parse_url};
use crate::clipboard::{file_paths, on_board, path_of};

/// A name of four letters, as Apple events have for their kinds and parts.
const fn code(name: [u8; 4]) -> u32 {
    u32::from_be_bytes(name)
}

/// What an event is about (`keyDirectObject`).
const DIRECT_OBJECT: u32 = code(*b"----");
/// A list of descriptors (`typeAEList`).
const LIST: u32 = code(*b"list");

/// The events the app takes: their class, their kind and the method that takes them.
fn events() -> [(u32, u32, Sel); 4] {
    [
        // `kAEOpenDocuments`: dropped on the Dock icon, `open -a`, "Open With".
        (code(*b"aevt"), code(*b"odoc"), sel!(rfOpen:reply:)),
        // `kAEMakeObjectsVisible`: `NSWorkspace` shows files in the file viewer.
        (code(*b"misc"), code(*b"mvis"), sel!(rfReveal:reply:)),
        // `kAEGetURL`: a URL of the app's own scheme.
        (code(*b"GURL"), code(*b"GURL"), sel!(rfGetUrl:reply:)),
        // `kAEReopenApplication`: the Dock icon clicked, or the app opened again.
        (code(*b"aevt"), code(*b"rapp"), sel!(rfReopen:reply:)),
    ]
}

/// What an [`Ear`] holds.
struct EarIvars {
    on_asked: Box<dyn Fn(Asked)>,
}

define_class!(
    // SAFETY: `NSObject` asks nothing of a subclass that this one breaks: it adds methods that
    // only read what they are given, and has no `Drop` of its own.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "RFAskedEar"]
    #[ivars = EarIvars]
    struct Ear;

    // SAFETY: `NSObjectProtocol` asks nothing of a subclass of `NSObject`.
    unsafe impl NSObjectProtocol for Ear {}

    /// The methods the system calls.
    impl Ear {
        #[unsafe(method(rfWillFinishLaunching:))]
        fn will_finish_launching(&self, _notification: &NSNotification) {
            self.take_events();
        }

        #[unsafe(method(rfOpen:reply:))]
        fn open(&self, event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
            self.ask(Asked::Open(paths_in(event)));
        }

        #[unsafe(method(rfReveal:reply:))]
        fn reveal(&self, event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
            self.ask(Asked::Reveal(paths_in(event)));
        }

        #[unsafe(method(rfGetUrl:reply:))]
        fn get_url(&self, event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
            let url = event
                .paramDescriptorForKeyword(DIRECT_OBJECT)
                .and_then(|object| object.stringValue());
            if let Some(asked) = url.and_then(|url| parse_url(&url.to_string())) {
                self.ask(asked);
            }
        }

        #[unsafe(method(rfReopen:reply:))]
        fn reopen(&self, _event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
            self.ask(Asked::Show);
        }

        // The item of the Services menu: `NSMessage` of installer/macos/Info.plist.
        #[unsafe(method(openInApp:userData:error:))]
        fn open_in_app(
            &self,
            board: &NSPasteboard,
            _user_data: Option<&NSString>,
            _error: *mut *mut NSString,
        ) {
            let (paths, _) = on_board(|| file_paths(board));
            self.ask(Asked::Open(paths));
        }
    }
);

impl Ear {
    fn new(mtm: MainThreadMarker, on_asked: Box<dyn Fn(Asked)>) -> Retained<Ear> {
        let this = Ear::alloc(mtm).set_ivars(EarIvars { on_asked });
        // SAFETY: `NSObject`'s `init`, on an object just allocated, once.
        unsafe { msg_send![super(this), init] }
    }

    /// Hands `asked` on, unless it names nothing: a script may ask for things that are no files, or
    /// for paths that are longer than any ([`LONGEST`]).
    fn ask(&self, mut asked: Asked) {
        let names_none = match &mut asked {
            Asked::Open(paths) | Asked::Reveal(paths) => {
                paths.retain(|path| path.as_os_str().len() <= LONGEST);
                paths.is_empty()
            }
            Asked::Show => false,
        };
        if !names_none {
            (self.ivars().on_asked)(asked);
        }
    }

    /// Takes the events from now on, and offers the service.
    fn take_events(&self) {
        let manager = NSAppleEventManager::sharedAppleEventManager();
        let this: &AnyObject = self;
        for (class, kind, method) in events() {
            // SAFETY: `method` is one of this class's, which take an event and its reply, as the
            // manager calls them; the object lives until `Listening` has taken it out again.
            unsafe {
                manager.setEventHandler_andSelector_forEventClass_andEventID(
                    this, method, class, kind,
                );
            }
        }
        // SAFETY: the object has the method that the service's `NSMessage` names, with the types
        // that services have; it is taken out before it goes.
        unsafe {
            NSApplication::sharedApplication(self.mtm()).setServicesProvider(Some(this));
        }
    }
}

/// The files `event` is about, in its order. One the system finds no file for is left out: an
/// alias whose file is gone, or a part of another program's.
fn paths_in(event: &NSAppleEventDescriptor) -> Vec<PathBuf> {
    let Some(object) = event.paramDescriptorForKeyword(DIRECT_OBJECT) else {
        return Vec::new();
    };
    if object.descriptorType() != LIST {
        return path_in(&object).into_iter().collect();
    }
    // Counted from 1.
    (1..=object.numberOfItems())
        .filter_map(|index| path_in(&*object.descriptorAtIndex(index)?))
        .collect()
}

/// The file that `object` names: a file URL, or an alias or another kind the system turns into one.
fn path_in(object: &NSAppleEventDescriptor) -> Option<PathBuf> {
    path_of(&*object.fileURLValue()?.absoluteString()?)
}

/// Takes what other programs ask until it goes.
pub struct Listening {
    ear: Retained<Ear>,
}

impl fmt::Debug for Listening {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Listening").finish_non_exhaustive()
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        let manager = NSAppleEventManager::sharedAppleEventManager();
        for (class, kind, _) in events() {
            manager.removeEventHandlerForEventClass_andEventID(class, kind);
        }
        // SAFETY: no provider is always one.
        unsafe { NSApplication::sharedApplication(self.ear.mtm()).setServicesProvider(None) };
        // SAFETY: the observer is the object `listen` added.
        unsafe { NSNotificationCenter::defaultCenter().removeObserver(&self.ear) };
    }
}

pub fn listen(on_asked: Box<dyn Fn(Asked)>) -> io::Result<Listening> {
    let mtm = MainThreadMarker::new()
        .ok_or_else(|| io::Error::other("Apple events come on the main thread"))?;
    let ear = Ear::new(mtm, on_asked);
    // SAFETY: the observer has the method, which takes the notification; it is taken out before it
    // goes. The name is AppKit's own constant.
    unsafe {
        NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
            &ear,
            sel!(rfWillFinishLaunching:),
            Some(NSApplicationWillFinishLaunchingNotification),
            None,
        );
    }
    Ok(Listening { ear })
}
