#![cfg_attr(
    any(windows, target_os = "macos"),
    allow(
        unsafe_code,
        reason = "the input context of a live window: Win32's IMM calls, and the `NSView` its handle names"
    )
)]

//! The letters that the system's input method still composes in a window (a Korean syllable that may
//! get another consonant): [`forget`] makes it start anew. An app that has put them into its text by
//! itself, because the user clicked somewhere else, tells the input method so: it would send them once
//! more otherwise, with the next key.
//!
//! - **Windows:** `ImmNotifyIME(NI_COMPOSITIONSTR, CPS_CANCEL)`, on the window's input context.
//! - **macOS:** `discardMarkedText` of the text input context of the window's view.
//! - **Elsewhere** nothing: the window system's own way is to turn the input method of the window off
//!   and on, which winit does.
//!
//! On the UI thread, as every call on a window.

use raw_window_handle::HasWindowHandle;

/// Makes the input method of `window` forget what it composes. Nothing happens for a window without a
/// handle, or without an input method.
pub fn forget(window: &impl HasWindowHandle) {
    #[cfg(any(windows, target_os = "macos"))]
    if let Ok(handle) = window.window_handle() {
        discard(handle);
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = window;
}

#[cfg(windows)]
fn discard(handle: raw_window_handle::WindowHandle<'_>) {
    use std::ffi::c_void;

    use raw_window_handle::RawWindowHandle;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Input::Ime::{
        CPS_CANCEL, ImmGetContext, ImmNotifyIME, ImmReleaseContext, NI_COMPOSITIONSTR,
    };

    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return;
    };
    // A handle is a number that names a window, not memory to read.
    let window = HWND(std::ptr::without_provenance_mut::<c_void>(
        win32.hwnd.get().cast_unsigned(),
    ));
    // SAFETY: `window` is alive: the caller borrowed its handle. A window without an input context
    // answers a null one, which is not used; the other is released once, after its only use.
    unsafe {
        let context = ImmGetContext(window);
        if !context.is_invalid() {
            let _ = ImmNotifyIME(context, NI_COMPOSITIONSTR, CPS_CANCEL, 0);
            let _ = ImmReleaseContext(window, context);
        }
    }
}

#[cfg(target_os = "macos")]
fn discard(handle: raw_window_handle::WindowHandle<'_>) {
    use objc2::MainThreadMarker;
    use objc2::rc::Retained;
    use objc2_app_kit::NSView;
    use raw_window_handle::RawWindowHandle;

    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return;
    };
    // Off the main thread nothing of a window is touched.
    if MainThreadMarker::new().is_none() {
        return;
    }
    // SAFETY: `ns_view` is the view of a live window, whose handle the caller borrowed, and this is the
    // main thread, where it lives; it is retained for as long as it is used here.
    let view = unsafe { Retained::retain(appkit.ns_view.as_ptr().cast::<NSView>()) };
    if let Some(context) = view.and_then(|view| view.inputContext()) {
        context.discardMarkedText();
    }
}
