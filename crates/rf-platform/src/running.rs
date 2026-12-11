//! A mark that this process runs, which another program finds by its name: on Windows, a named
//! mutex the process holds until it ends. An installer that replaces the app's files waits for
//! it to go (`rf_core::identity::RUNNING_MUTEX`).

use std::io;

/// Holds the mutex called `name` until the process ends, when the system lets it go; another
/// process that holds it too (a second start, which mostly hands its request over and ends) keeps
/// it until that one ends.
/// Nothing to do on other systems, which have no named mutex.
///
/// # Errors
/// When the system refuses the mutex: the name is taken by another kind of object, or the
/// process may not make one.
pub fn hold_named_mutex(name: &str) -> io::Result<()> {
    #[cfg(windows)]
    {
        imp::hold(name)
    }
    #[cfg(not(windows))]
    {
        let _ = name;
        Ok(())
    }
}

#[cfg(windows)]
mod imp {
    #![allow(unsafe_code, reason = "named mutex FFI")]

    use std::ffi::OsStr;
    use std::io;

    use windows::Win32::System::Threading::CreateMutexW;
    use windows::core::PCWSTR;

    use crate::win_util::{to_io, wide};

    pub fn hold(name: &str) -> io::Result<()> {
        let name = wide(OsStr::new(name));
        // SAFETY: `name` is NUL-terminated UTF-16 that lives for the call; no security
        // attributes (the default) and no initial owner.
        let held = unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())) };
        // The handle is never closed: the system closes it as the process ends, and lets the
        // mutex go then.
        held.map(|_handle| ()).map_err(|e| to_io(&e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(windows))]
    #[test]
    fn there_is_nothing_to_hold_elsewhere() {
        assert!(hold_named_mutex("a.name.of.a.test").is_ok());
    }

    /// Once held, the mutex opens by its name, as the installer's check opens it; before, it
    /// does not.
    #[cfg(windows)]
    #[test]
    #[allow(unsafe_code, reason = "OpenMutexW and CloseHandle FFI")]
    fn a_held_mutex_opens_by_its_name() {
        use std::ffi::OsStr;

        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
        use windows::core::PCWSTR;

        use crate::win_util::wide;

        let name = format!("io.example.rf-platform.test.{}", std::process::id());
        let wide_name = wide(OsStr::new(&name));
        let open = || {
            // SAFETY: `wide_name` is NUL-terminated UTF-16 that lives for the call.
            let opened = unsafe {
                OpenMutexW(
                    SYNCHRONIZATION_SYNCHRONIZE,
                    false,
                    PCWSTR(wide_name.as_ptr()),
                )
            };
            opened.map(|handle| {
                // SAFETY: the handle was just opened here and is closed once.
                let _ = unsafe { CloseHandle(handle) };
            })
        };
        assert!(open().is_err(), "nobody holds {name} yet");
        hold_named_mutex(&name).expect("held");
        assert!(open().is_ok(), "{name} opens once held");
    }
}
