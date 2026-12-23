//! A bound to the memory of a program that reads what nobody vouches for.
//!
//! What a file unpacks to is only known once it is unpacked, and a program that asks for memory
//! there is none of ends: Rust has no other way out. So such a file is read by a program of its
//! own, which counts what it takes ([`Counted`]) and ends ([`SPENT`]) when it would take more than
//! it may ([`bind`]). The one that started it goes on.

#![allow(
    unsafe_code,
    reason = "an allocator is made of nothing else, and ending at once asks the system"
)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

/// What a program ends with that would have taken more memory than it may.
pub const SPENT: i32 = 71;

static BOUND: AtomicBool = AtomicBool::new(false);
/// How many bytes may still be taken, once there is a bound.
static LEFT: AtomicI64 = AtomicI64::new(0);

/// The allocator of the system, which counts once [`bind`] was called. A program makes it its
/// `#[global_allocator]`.
#[derive(Debug)]
pub struct Counted;

/// Lets this program take `most` bytes more than it has: it ends when it asks for more. Has no
/// effect unless its allocator is [`Counted`].
///
/// Whatever else ends it, the system shows no dialog for it.
pub fn bind(most: u64) {
    #[cfg(windows)]
    {
        use windows::Win32::System::Diagnostics::Debug::{
            SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode,
        };
        // SAFETY: it takes a number, and changes nothing but how errors are shown.
        unsafe { SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX) };
    }
    LEFT.store(i64::try_from(most).unwrap_or(i64::MAX), Ordering::Relaxed);
    BOUND.store(true, Ordering::Relaxed);
}

/// Ends this program at once, with `code`: nothing more of it runs, and nothing is allocated, which
/// makes it fit for an allocator.
pub fn end(code: i32) -> ! {
    #[cfg(unix)]
    // SAFETY: it ends the process, and may be called at any time.
    unsafe {
        libc::_exit(code)
    }
    #[cfg(windows)]
    {
        use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
        // SAFETY: the handle is this process's own, which is always valid.
        let _ = unsafe { TerminateProcess(GetCurrentProcess(), code.cast_unsigned()) };
        std::process::abort()
    }
}

/// Counts `size` bytes as taken.
fn take(size: usize) {
    if BOUND.load(Ordering::Relaxed) {
        let size = i64::try_from(size).unwrap_or(i64::MAX);
        if LEFT.fetch_sub(size, Ordering::Relaxed) < size {
            end(SPENT);
        }
    }
}

/// Counts `size` bytes as given back.
fn give(size: usize) {
    if BOUND.load(Ordering::Relaxed) {
        let size = i64::try_from(size).unwrap_or(i64::MAX);
        LEFT.fetch_add(size, Ordering::Relaxed);
    }
}

// SAFETY: everything is the system's allocator, asked with what this was asked with; the counting
// neither allocates nor unwinds.
unsafe impl GlobalAlloc for Counted {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        take(layout.size());
        // SAFETY: the caller keeps to the contract, which is the same.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        take(layout.size());
        // SAFETY: as above.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        give(layout.size());
        // SAFETY: as above.
        unsafe { System.dealloc(at, layout) }
    }

    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // The old and the new are there together while one is copied to the other.
        take(size);
        give(layout.size());
        // SAFETY: as above.
        unsafe { System.realloc(at, layout, size) }
    }
}
