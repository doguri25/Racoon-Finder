#![allow(
    unsafe_code,
    reason = "an observer that calls a block, and the names of the notifications, need FFI"
)]

//! macOS: the notifications of `NSWorkspace` for a volume that was mounted, unmounted or renamed, which
//! gives it another folder. They come from a notification center of its own, on the main thread, as the
//! run loop of the app goes round.

use std::io;
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{
    NSWorkspace, NSWorkspaceDidMountNotification, NSWorkspaceDidRenameVolumeNotification,
    NSWorkspaceDidUnmountNotification,
};
use objc2_foundation::{
    NSNotification, NSNotificationCenter, NSNotificationName, NSObjectProtocol,
};

use super::OnChange;

pub(super) struct Listening {
    center: Retained<NSNotificationCenter>,
    observers: [Retained<ProtocolObject<dyn NSObjectProtocol>>; 3],
}

pub(super) fn listen(on_change: OnChange) -> io::Result<Listening> {
    // Who listens from another thread could be called while it ends.
    if MainThreadMarker::new().is_none() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "disks are heard of on the main thread alone",
        ));
    }
    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    Ok(Listening::at(center, on_change))
}

/// What is told of volumes.
fn names() -> [&'static NSNotificationName; 3] {
    // SAFETY: constants of AppKit's.
    unsafe {
        [
            NSWorkspaceDidMountNotification,
            NSWorkspaceDidUnmountNotification,
            NSWorkspaceDidRenameVolumeNotification,
        ]
    }
}

impl Listening {
    fn at(center: Retained<NSNotificationCenter>, on_change: OnChange) -> Listening {
        // The block owns what it calls, and the center keeps the block for as long as it may run it.
        let block = RcBlock::new(move |_: NonNull<NSNotification>| on_change());
        let observers = names().map(|name| {
            // SAFETY: the notification is of any object. Without a queue the block runs where the
            // notification is posted, and what it owns may be sent there.
            unsafe {
                center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &block)
            }
        });
        Listening { center, observers }
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        for observer in &self.observers {
            // SAFETY: the observer is one that this center gave.
            unsafe { self.center.removeObserver((**observer).as_ref()) };
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use objc2_foundation::ns_string;

    use super::*;

    fn post(center: &NSNotificationCenter, name: &NSNotificationName) {
        // SAFETY: a notification of no object.
        unsafe { center.postNotificationName_object(name, None) };
    }

    /// On a center of the test's own: no disk comes or goes.
    #[test]
    fn what_is_told_of_volumes_calls() {
        let center = NSNotificationCenter::new();
        for _ in 0..2 {
            let (told, hears) = mpsc::channel();
            let on_change = move || {
                let _ = told.send(());
            };
            let listening = Listening::at(center.clone(), Box::new(on_change));
            post(&center, ns_string!("RFAnother"));
            assert_eq!(hears.try_recv(), Err(mpsc::TryRecvError::Empty));
            for name in names() {
                post(&center, name);
                assert_eq!(hears.try_recv(), Ok(()));
                assert_eq!(hears.try_recv(), Err(mpsc::TryRecvError::Empty));
            }
            drop(listening);
            post(&center, names()[0]);
            assert!(hears.try_recv().is_err());
        }
    }

    /// The tests run on threads of their own.
    #[test]
    fn another_thread_than_the_main_one_is_refused() {
        let listening = listen(Box::new(|| {}));
        let refused = listening.err().map(|error| error.kind());
        assert_eq!(refused, Some(io::ErrorKind::Unsupported));
    }
}
