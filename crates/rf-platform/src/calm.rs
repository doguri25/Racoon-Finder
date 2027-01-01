//! A thread that stays out of the way: for what reads much of a disk while the user does something else.

use std::marker::PhantomData;

/// The thread yields to all others until this is dropped: the disk and the processor on Windows, the disk
/// on macOS. Linux has no such thing that needs no rights and holds for every disk: nothing changes there.
///
/// Nobody may wait for what a calm thread does, or it holds a lock for.
#[derive(Debug)]
pub struct Calm {
    /// What to go back to; `None` when the thread has not changed.
    before: Option<imp::Before>,
    /// It is this thread's.
    _here: PhantomData<*const ()>,
}

/// Makes the thread that calls it a calm one. Another one while there is one already changes nothing.
pub fn calm_this_thread() -> Calm {
    Calm {
        before: imp::calm(),
        _here: PhantomData,
    }
}

impl Drop for Calm {
    fn drop(&mut self) {
        if let Some(before) = self.before.take() {
            imp::back(before);
        }
    }
}

#[cfg(windows)]
mod imp {
    #![allow(unsafe_code, reason = "the priority of a thread needs FFI")]

    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
        THREAD_MODE_BACKGROUND_END,
    };

    /// The system keeps what the thread had.
    #[derive(Debug)]
    pub(super) struct Before;

    /// Lowers what the thread gets of the processor, the disk and the memory. `None` when it was in this
    /// way already, which the system refuses, or cannot be.
    pub(super) fn calm() -> Option<Before> {
        // SAFETY: changes the thread that calls, whose handle stands for it and needs no closing.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) }
            .is_ok()
            .then_some(Before)
    }

    pub(super) fn back(_before: Before) {
        // SAFETY: as above. The thread is the one that `calm` changed: a `Calm` is not `Send`.
        let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END) };
    }
}

#[cfg(target_os = "macos")]
mod imp {
    #![allow(unsafe_code, reason = "the disk policy of a thread needs FFI")]

    use std::ffi::c_int;

    /// `sys/resource.h`: what is set, for whom, and how low. Another reads or writes first, and the thread
    /// waits for it.
    const IOPOL_TYPE_DISK: c_int = 0;
    const IOPOL_SCOPE_THREAD: c_int = 1;
    const IOPOL_THROTTLE: c_int = 3;

    unsafe extern "C" {
        fn getiopolicy_np(kind: c_int, scope: c_int) -> c_int;
        fn setiopolicy_np(kind: c_int, scope: c_int, policy: c_int) -> c_int;
    }

    /// The policy that the thread had.
    #[derive(Debug)]
    pub(super) struct Before(c_int);

    /// `None` when the thread is in this way already, or cannot be.
    pub(super) fn calm() -> Option<Before> {
        // SAFETY: it takes and gives numbers, and is about the thread that calls.
        let before = unsafe { getiopolicy_np(IOPOL_TYPE_DISK, IOPOL_SCOPE_THREAD) };
        (before >= 0 && before != IOPOL_THROTTLE && set(IOPOL_THROTTLE)).then_some(Before(before))
    }

    pub(super) fn back(Before(policy): Before) {
        set(policy);
    }

    fn set(policy: c_int) -> bool {
        // SAFETY: as above.
        unsafe { setiopolicy_np(IOPOL_TYPE_DISK, IOPOL_SCOPE_THREAD, policy) == 0 }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    /// Nothing changes.
    #[derive(Clone, Copy, Debug)]
    pub(super) enum Before {}

    pub(super) fn calm() -> Option<Before> {
        None
    }

    pub(super) fn back(before: Before) {
        match before {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether the system can make a thread a calm one.
    const CAN: bool = cfg!(any(windows, target_os = "macos"));

    #[test]
    fn calm_can_be_taken_twice_in_turn() {
        for _ in 0..2 {
            let calm = calm_this_thread();
            assert_eq!(calm.before.is_some(), CAN);
            // A thread has one way at a time: the second one leaves it, and the first one ends it.
            let second = calm_this_thread();
            drop(second);
            drop(calm);
        }
    }
}
