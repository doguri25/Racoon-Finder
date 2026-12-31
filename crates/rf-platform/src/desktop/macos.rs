#![allow(
    unsafe_code,
    reason = "a delegate class for the notification center, defined with `define_class!`"
)]

//! Notifications through the User Notifications framework (see the module above).
//!
//! The system shows nothing of an app's notification while that app is in front, unless the
//! notification center's delegate says how to present it: another window of the app may be in
//! front, so a delegate of its own ([`Presenter`]) has every notification shown as a banner and
//! kept in the list, wherever the app is.

use std::fmt;
use std::io;
use std::ptr::NonNull;
use std::sync::Once;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;

use block2::{DynBlock, RcBlock};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{Bool, ProtocolObject};
use objc2::{AllocAnyThread, MainThreadMarker, define_class, msg_send};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSColor, NSColorSpace,
    NSWindowDidExitFullScreenNotification, NSWorkspace,
};
use objc2_foundation::{
    NSBundle, NSError, NSNotification, NSNotificationCenter, NSObject, NSObjectProtocol,
    NSProcessInfo, NSString,
};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotification,
    UNNotificationPresentationOptions, UNNotificationRequest, UNUserNotificationCenter,
    UNUserNotificationCenterDelegate,
};

use super::ASK_WAIT;
use super::signals::color_of;

/// An icon of the menu bar.
pub const TRAY: bool = true;

/// The number of the next notification, for its identifier: the system replaces a
/// notification that has the identifier of one it shows.
static NEXT: AtomicU64 = AtomicU64::new(1);

/// The notification center's delegate is set once, for the app's life.
static PRESENTER: Once = Once::new();

define_class!(
    // SAFETY: `NSObject` has no requirement that a subclass could break; this one adds no
    // instance variables and has no `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "RFJobNoticePresenter"]
    struct Presenter;

    // SAFETY: `NSObjectProtocol` asks nothing of a subclass of `NSObject`.
    unsafe impl NSObjectProtocol for Presenter {}

    // SAFETY: the method has the selector and the signature the protocol declares, and calls
    // the completion handler once, as the protocol requires.
    unsafe impl UNUserNotificationCenterDelegate for Presenter {
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            completion_handler: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            completion_handler
                .call((UNNotificationPresentationOptions::Banner
                    | UNNotificationPresentationOptions::List,));
        }
    }
);

impl Presenter {
    fn new() -> Retained<Presenter> {
        let this = Presenter::alloc().set_ivars(());
        // SAFETY: `NSObject`'s `init`, on an object just allocated, once.
        unsafe { msg_send![super(this), init] }
    }
}

/// Makes the notification center show the app's notifications while the app is in front too.
/// The center holds its delegate weakly, so the delegate is kept for the app's life.
fn present_in_front(center: &UNUserNotificationCenter) {
    PRESENTER.call_once(|| {
        let presenter = Presenter::new();
        center.setDelegate(Some(ProtocolObject::from_ref(&*presenter)));
        std::mem::forget(presenter);
    });
}

pub fn notify(_app_id: Option<&str>, title: &str, body: &str) -> io::Result<()> {
    autoreleasepool(|_| {
        if !in_app_bundle() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "notifications need an app bundle",
            ));
        }
        let center = UNUserNotificationCenter::currentNotificationCenter();
        present_in_front(&center);
        // The first time, the system asks the user; later it answers at once.
        let (sender, answer) = mpsc::channel();
        let granted = RcBlock::new(move |granted: Bool, _error: *mut NSError| {
            let _ = sender.send(granted.as_bool());
        });
        center.requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
            &granted,
        );
        match answer.recv_timeout(ASK_WAIT) {
            Ok(true) => {}
            Ok(false) => {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "the user does not allow notifications",
                ));
            }
            Err(_) => return Err(io::Error::from(io::ErrorKind::TimedOut)),
        }
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(title));
        content.setBody(&NSString::from_str(body));
        let id = format!(
            "job-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &NSString::from_str(&id),
            &content,
            None,
        );
        let (sender, added) = mpsc::channel();
        let done = RcBlock::new(move |error: *mut NSError| {
            let _ = sender.send(error.is_null());
        });
        center.addNotificationRequest_withCompletionHandler(&request, Some(&done));
        match added.recv_timeout(ASK_WAIT) {
            Ok(true) => Ok(()),
            Ok(false) => Err(io::Error::other("the system did not take the notification")),
            Err(_) => Err(io::Error::from(io::ErrorKind::TimedOut)),
        }
    })
}

/// See [`super::show_in_dock`]. Nothing off the main thread, where `AppKit` cannot be asked.
pub fn show_in_dock(shown: bool) {
    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(main);
    let policy = if shown {
        NSApplicationActivationPolicy::Regular
    } else {
        NSApplicationActivationPolicy::Accessory
    };
    if app.activationPolicy() == policy {
        return;
    }
    // An app in front without a window has the keyboard to itself, and its menu bar does not answer
    // when it comes back: hidden, it gives way to the app used before.
    if !shown && app.isActive() {
        app.hide(None);
    }
    app.setActivationPolicy(policy);
}

/// See [`super::come_forward`].
pub fn come_forward() {
    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(main);
    if app.isHidden() {
        app.unhide(None);
    }
    #[expect(
        deprecated,
        reason = "`activate` came with macOS 14, and it only asks: the user chose the app's own icon"
    )]
    app.activateIgnoringOtherApps(true);
}

/// See [`super::any_window_in_sight`].
pub fn any_window_in_sight() -> bool {
    MainThreadMarker::new().is_some_and(|main| {
        // The icon in the menu bar is a window too, which can never be the main one.
        let windows = NSApplication::sharedApplication(main).windows();
        windows.iter().any(|window| {
            window.isVisible() && !window.isMiniaturized() && window.canBecomeMainWindow()
        })
    })
}

/// See [`super::may_start_again_at_login`].
pub fn may_start_again_at_login(may: bool) {
    /// Whether the app has told the system not to: the calls are counted.
    static REFUSED: AtomicBool = AtomicBool::new(false);
    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    if REFUSED.swap(!may, Ordering::Relaxed) != may {
        return;
    }
    let app = NSApplication::sharedApplication(main);
    if may {
        app.enableRelaunchOnLogin();
    } else {
        app.disableRelaunchOnLogin();
    }
}

/// See [`super::after_full_screen`].
pub struct FullScreenEnd {
    observer: Retained<ProtocolObject<dyn NSObjectProtocol>>,
}

impl FullScreenEnd {
    pub fn new(on_left: impl Fn() + 'static) -> FullScreenEnd {
        let block = RcBlock::new(move |_: NonNull<NSNotification>| on_left());
        // SAFETY: the notification is of any window. Without a queue the block runs where the
        // notification is posted, for a window on the main thread, and is not sent to another.
        let observer = unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(NSWindowDidExitFullScreenNotification),
                None,
                None,
                &block,
            )
        };
        FullScreenEnd { observer }
    }
}

impl fmt::Debug for FullScreenEnd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FullScreenEnd").finish_non_exhaustive()
    }
}

impl Drop for FullScreenEnd {
    fn drop(&mut self) {
        // SAFETY: the observer is the one that `new` got from this center.
        unsafe {
            NSNotificationCenter::defaultCenter().removeObserver((*self.observer).as_ref());
        }
    }
}

/// Whether 손쉬운 사용 ▸ 디스플레이 ▸ 대비 증가 is on.
pub fn high_contrast() -> bool {
    // In a pool of its own, as `notify`: it may be asked from a thread without one.
    autoreleasepool(|_| NSWorkspace::sharedWorkspace().accessibilityDisplayShouldIncreaseContrast())
}

/// Whether 손쉬운 사용 ▸ 동작 ▸ 동작 줄이기 is on.
pub fn reduced_motion() -> bool {
    autoreleasepool(|_| NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion())
}

/// Whether 배터리 ▸ 저전력 모드 is on.
pub fn saves_power() -> bool {
    autoreleasepool(|_| NSProcessInfo::processInfo().isLowPowerModeEnabled())
}

/// The accent color of 화면 모드, in sRGB: the system may give it in another space.
pub fn accent_color() -> Option<[u8; 3]> {
    autoreleasepool(|_| {
        let accent =
            NSColor::controlAccentColor().colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())?;
        // A color of a wider space may come out a little past the ends of this one.
        let channels = [
            accent.redComponent(),
            accent.greenComponent(),
            accent.blueComponent(),
        ];
        color_of(channels.map(|channel| channel.clamp(0.0, 1.0)))
    })
}

/// Whether the app runs from an app bundle, which alone may use the notification center: a
/// main bundle with an identifier, whose folder is an `.app`.
fn in_app_bundle() -> bool {
    let bundle = NSBundle::mainBundle();
    bundle.bundleIdentifier().is_some()
        && std::path::Path::new(&bundle.bundlePath().to_string())
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("app"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outside_an_app_bundle_nothing_is_asked() {
        // A test runs from a plain program, which is no app bundle: the framework is not
        // touched (it would raise), and the call says why nothing showed.
        assert!(!in_app_bundle());
        let error = notify(None, "제목", "본문").expect_err("no bundle");
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    }
}
