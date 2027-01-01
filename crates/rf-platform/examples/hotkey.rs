#![allow(clippy::print_stdout, reason = "command-line example")]
#![cfg_attr(
    windows,
    allow(
        unsafe_code,
        reason = "the loop that hands on the messages of the system"
    )
)]
//! Claims the key that opens the small search window, and prints a line for each press: to try what it does
//! in the programs that people work with, before and after it is claimed. Alt+Shift+Space on Windows, and
//! Control+Shift+Space on macOS. It runs until it is stopped (Ctrl+C).

use std::cell::Cell;

use rf_platform::hotkey::claim;
use rf_platform::{HotKey, HotKeyError, HotKeyKey};

fn main() {
    let keys = HotKey {
        control: cfg!(target_os = "macos"),
        shift: true,
        alt: cfg!(not(target_os = "macos")),
        command: false,
        key: HotKeyKey::Space,
    };
    let times = Cell::new(0_u32);
    let pressed = move || {
        times.set(times.get() + 1);
        println!("pressed {} times", times.get());
    };
    match claim(keys, Box::new(pressed)) {
        // It is there until the loop is over.
        Ok(_claimed) => {
            println!("claimed: {keys:?}");
            run();
        }
        Err(HotKeyError::Taken) => println!("another program has it: {keys:?}"),
        Err(error) => println!("not claimed: {error}"),
    }
}

/// The loop of an app without windows.
#[cfg(windows)]
fn run() {
    use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetMessageW, MSG};

    let mut message = MSG::default();
    // SAFETY: a live message for the system to write to, of any window of this thread. It gives 0 at the
    // end and -1 for an error.
    while unsafe { GetMessageW(&raw mut message, None, 0, 0) }.0 > 0 {
        // SAFETY: the message that was just written.
        unsafe { DispatchMessageW(&raw const message) };
    }
}

#[cfg(target_os = "macos")]
fn run() {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;

    if let Some(main) = MainThreadMarker::new() {
        NSApplication::sharedApplication(main).run();
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn run() {}
