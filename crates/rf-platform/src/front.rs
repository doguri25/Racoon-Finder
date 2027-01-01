//! The program that the user was in before a small window of this app came up, to go back to it.

use std::fmt;
use std::marker::PhantomData;

/// The program in front, and whether a window of this app was in sight: taken before the small window
/// shows. Both of its functions are for the window loop's thread.
///
/// On Linux it knows nothing and does nothing: which window is in front is the desktop's own matter.
pub struct Front {
    front: imp::Front,
    /// The windows of this app are those of one thread.
    _here: PhantomData<*const ()>,
}

impl Front {
    pub fn now() -> Front {
        Front {
            front: imp::now(),
            _here: PhantomData,
        }
    }

    /// Puts that program back in front, while this app is there still: the system lets no other do it.
    /// Nothing happens when it is gone.
    ///
    /// macOS brings a whole app to the front: where no other window of this one was in sight, this one
    /// hides, which puts the one before it in front.
    pub fn give_back(self) {
        imp::give_back(&self.front);
    }
}

impl fmt::Debug for Front {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Front").finish_non_exhaustive()
    }
}

/// How the program that was in front is put there again on macOS.
#[cfg(any(test, target_os = "macos"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    /// It is there, or is gone.
    Nothing,
    /// This app goes out of sight.
    Hide,
    /// It is called, and the windows of this app stay where they are.
    Call,
}

/// The way back to an app that is `gone` or not, and is this one (`own`) or not, where a window of this one
/// was `in_sight` before or not.
#[cfg(any(test, target_os = "macos"))]
fn way(own: bool, gone: bool, in_sight: bool) -> Way {
    match (own, in_sight, gone) {
        (true, _, _) | (false, true, true) => Way::Nothing,
        (false, false, _) => Way::Hide,
        (false, true, false) => Way::Call,
    }
}

#[cfg(windows)]
mod imp {
    #![allow(unsafe_code, reason = "the window in front needs FFI")]

    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
        SetForegroundWindow,
    };

    /// The window, of whatever program, and whose it is: once it is gone, another one may get its handle.
    pub(super) struct Front(Option<(HWND, Owner)>);

    /// Of the thread and the process of a window.
    type Owner = (u32, u32);

    pub(super) fn now() -> Front {
        // SAFETY: it only asks. There is none for a moment while another one comes to the front.
        let window = unsafe { GetForegroundWindow() };
        Front((!window.is_invalid()).then(|| (window, owner_of(window))))
    }

    /// Of a window that is gone: nobody.
    fn owner_of(window: HWND) -> Owner {
        let mut process = 0_u32;
        // SAFETY: it only reads whose window it is, into a live variable; one that is gone gives 0.
        let thread = unsafe { GetWindowThreadProcessId(window, Some(&raw mut process)) };
        (thread, process)
    }

    /// The program in front may put another one there, which this one is as it is asked to.
    pub(super) fn give_back(front: &Front) {
        let Some((window, owner)) = front.0 else {
            return;
        };
        // SAFETY: they only look at a window, which may be gone, or another program's.
        let is_in_sight = unsafe {
            IsWindow(Some(window)).as_bool()
                && IsWindowVisible(window).as_bool()
                && !IsIconic(window).as_bool()
        };
        if is_in_sight && owner_of(window) == owner {
            // SAFETY: as above. One that goes in between makes the call fail, which leaves all as it is.
            let _ = unsafe { SetForegroundWindow(window) };
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use objc2::rc::Retained;
    use objc2::runtime::NSObjectProtocol;
    use objc2::{MainThreadMarker, sel};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationOptions, NSRunningApplication, NSWorkspace,
    };

    use super::{Way, way};

    pub(super) struct Front {
        app: Option<Retained<NSRunningApplication>>,
        in_sight: bool,
    }

    pub(super) fn now() -> Front {
        Front {
            app: NSWorkspace::sharedWorkspace().frontmostApplication(),
            in_sight: crate::desktop::any_window_in_sight(),
        }
    }

    pub(super) fn give_back(front: &Front) {
        let Some(main) = MainThreadMarker::new() else {
            return;
        };
        let this = NSRunningApplication::currentApplication();
        let app = front.app.as_ref().filter(|app| !app.isTerminated());
        let own = app == Some(&this);
        let here = NSApplication::sharedApplication(main);
        match (way(own, app.is_none(), front.in_sight), app) {
            (Way::Hide, _) => here.hide(None),
            (Way::Call, Some(app)) => call(app, &here, &this),
            (Way::Nothing | Way::Call, _) => {}
        }
    }

    /// Brings `app` to the front, where this one is, which is `here` and `this`.
    fn call(app: &NSRunningApplication, here: &NSApplication, this: &NSRunningApplication) {
        let options = NSApplicationActivationOptions::empty();
        // Since macOS 14 an app comes to the front only where the one in front lets it. Both messages came
        // with that, and this app starts on macOS 13 too, where they would end it.
        if here.respondsToSelector(sel!(yieldActivationToApplication:))
            && app.respondsToSelector(sel!(activateFromApplication:options:))
        {
            here.yieldActivationToApplication(app);
            app.activateFromApplication_options(this, options);
        } else {
            app.activateWithOptions(options);
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    pub(super) struct Front;

    pub(super) fn now() -> Front {
        Front
    }

    pub(super) fn give_back(_front: &Front) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_way_back_leaves_the_windows_as_they_were() {
        for (own, gone, in_sight, back) in [
            // The user was in a window of this app already.
            (true, false, true, Way::Nothing),
            (true, false, false, Way::Nothing),
            // The app was out of sight, and goes there again, whatever was in front.
            (false, false, false, Way::Hide),
            (false, true, false, Way::Hide),
            // Its windows stay, behind the program that was in front.
            (false, false, true, Way::Call),
            (false, true, true, Way::Nothing),
        ] {
            assert_eq!(way(own, gone, in_sight), back, "{own} {gone} {in_sight}");
        }
    }

    /// It looks and changes nothing: whoever runs the tests keeps their window.
    #[test]
    fn who_is_in_front_can_be_asked_at_any_time() {
        let front = Front::now();
        assert_eq!(format!("{front:?}"), "Front { .. }");
    }
}
