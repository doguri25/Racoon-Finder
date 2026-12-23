//! Copies that a server makes of its own files (XFER-05): what is in them does not go to this computer and
//! back.

use std::ops::ControlFlow;

use rf_core::{Result, VPath};

use crate::clones::Shortcut;

/// Has the server that keeps both `from` and the folder of `to` make `to`, with the content of `from`.
/// `passed` hears from time to time how many bytes of it are done, and says whether to go on.
///
/// - Windows: `CopyFile2`, which leaves the work to a server that can do it (SMB 2 and later). One that
///   cannot has this computer do it, and `to` is made all the same.
/// - macOS and Linux: never.
///
/// Where it cannot be, and also when `from` cannot be read or has holes, there is something at `to`, or it
/// went wrong on the way, nothing is left at `to`, and `from` is to be copied in the usual way, which tells what is wrong.
/// After an error, what is at `to` was made by this. That it was told not to go on is
/// [`Error::Cancelled`](rf_core::Error::Cancelled).
///
/// What else `to` has is not to be relied on, but it can be written to.
pub fn copy_on_server(
    from: &VPath,
    to: &VPath,
    passed: &mut dyn FnMut(u64) -> ControlFlow<()>,
) -> Result<Shortcut> {
    imp::copy_on_server(from, to, passed)
}

#[cfg(not(windows))]
mod imp {
    use std::ops::ControlFlow;

    use rf_core::{Result, VPath};

    use crate::clones::Shortcut;

    #[expect(
        clippy::unnecessary_wraps,
        reason = "it has the signature of the one that can fail"
    )]
    pub fn copy_on_server(
        _from: &VPath,
        _to: &VPath,
        _passed: &mut dyn FnMut(u64) -> ControlFlow<()>,
    ) -> Result<Shortcut> {
        Ok(Shortcut::NotHere)
    }
}

#[cfg(windows)]
mod imp {
    #![allow(unsafe_code, reason = "CopyFile2 FFI")]

    use std::any::Any;
    use std::ffi::c_void;
    use std::fs;
    use std::io;
    use std::mem::size_of;
    use std::ops::ControlFlow;
    use std::os::windows::fs::MetadataExt;
    use std::panic::{self, AssertUnwindSafe};
    use std::path::Path;
    use std::sync::{Mutex, PoisonError};

    use rf_core::{Attributes, Error, Result, VPath};
    use windows::Win32::Storage::FileSystem::{
        COPY_FILE_FAIL_IF_EXISTS, COPYFILE2_CALLBACK_CHUNK_FINISHED, COPYFILE2_EXTENDED_PARAMETERS,
        COPYFILE2_MESSAGE, COPYFILE2_MESSAGE_ACTION, COPYFILE2_PROGRESS_CANCEL,
        COPYFILE2_PROGRESS_CONTINUE, CopyFile2, FILE_ATTRIBUTE_SPARSE_FILE,
    };
    use windows::core::PCWSTR;

    use crate::clones::Shortcut;
    use crate::disk::{Keeper, keeper_of};
    use crate::win_util::{Quiet, to_io, wide};

    /// Who is told how far it is. It is behind a lock, for nothing says that the system tells it from one
    /// thread alone.
    struct Watch<'a> {
        passed: &'a mut dyn FnMut(u64) -> ControlFlow<()>,
        stopped: bool,
        panicked: Option<Box<dyn Any + Send>>,
    }

    pub fn copy_on_server(
        from: &VPath,
        to: &VPath,
        passed: &mut dyn FnMut(u64) -> ControlFlow<()>,
    ) -> Result<Shortcut> {
        let (Some(source), Some(target)) = (from.to_extended_length(), to.to_extended_length())
        else {
            return Ok(Shortcut::NotHere);
        };
        let _quiet = Quiet::new();
        // A server may not say what the root of a path is that is not there yet.
        let folder = target.parent().unwrap_or(&target);
        if !on_one_server(&source, folder) {
            return Ok(Shortcut::NotHere);
        }
        // The copy of a file with holes would have none.
        let has_holes = fs::symlink_metadata(&source)
            .is_ok_and(|meta| meta.file_attributes() & FILE_ATTRIBUTE_SPARSE_FILE.0 != 0);
        // What is there already is not ours to remove.
        if has_holes || !is_gone(&fs::symlink_metadata(&target)) {
            return Ok(Shortcut::NotThis);
        }
        let watch = Mutex::new(Watch {
            passed,
            stopped: false,
            panicked: None,
        });
        let copied = copy(&source, &target, &watch);
        let watch = watch.into_inner().unwrap_or_else(PoisonError::into_inner);
        let failed = |e| Error::io("copy_on_server", to.clone(), e);
        if let Err(error) = copied {
            // It came in between.
            if error.kind() == io::ErrorKind::AlreadyExists {
                return Ok(Shortcut::NotThis);
            }
            // The system removes what it has made, if it still can.
            let removed = fs::remove_file(&target);
            if let Some(panicked) = watch.panicked {
                panic::resume_unwind(panicked);
            }
            if watch.stopped {
                return Err(Error::Cancelled);
            }
            return if removed.is_ok() || is_gone(&removed) {
                Ok(Shortcut::NotThis)
            } else {
                Err(failed(error))
            };
        }
        crate::meta::set_attributes(to, Attributes::empty())?;
        let length = fs::symlink_metadata(&target).map_err(failed)?.len();
        Ok(Shortcut::Taken(length))
    }

    fn is_gone<T>(answer: &io::Result<T>) -> bool {
        matches!(answer, Err(e) if e.kind() == io::ErrorKind::NotFound)
    }

    fn on_one_server(from: &Path, to: &Path) -> bool {
        match (keeper_of(from), keeper_of(to)) {
            (Ok(Keeper::Server(from)), Ok(Keeper::Server(to))) => from == to,
            _ => false,
        }
    }

    fn copy(from: &Path, to: &Path, watch: &Mutex<Watch<'_>>) -> io::Result<()> {
        let (from, to) = (wide(from.as_os_str()), wide(to.as_os_str()));
        let how = COPYFILE2_EXTENDED_PARAMETERS {
            dwSize: u32::try_from(size_of::<COPYFILE2_EXTENDED_PARAMETERS>())
                .map_err(io::Error::other)?,
            dwCopyFlags: COPY_FILE_FAIL_IF_EXISTS,
            pfCancel: std::ptr::null_mut(),
            pProgressRoutine: Some(hear),
            pvCallbackContext: std::ptr::from_ref(watch).cast_mut().cast::<c_void>(),
        };
        // SAFETY: both paths end in NUL, and they and `how` outlive the call. `hear` is only called while
        // it runs, with the pointer to `watch`.
        unsafe {
            CopyFile2(
                PCWSTR(from.as_ptr()),
                PCWSTR(to.as_ptr()),
                Some(&raw const how),
            )
        }
        .map_err(|e| to_io(&e))
    }

    /// The first stream of a file is its content.
    const CONTENT: u32 = 1;

    /// Hears from the system how far a copy is.
    ///
    /// # Safety
    ///
    /// `message` points to a message of `CopyFile2`, and `watch` to the `Mutex<Watch>` it was given.
    unsafe extern "system" fn hear(
        message: *const COPYFILE2_MESSAGE,
        watch: *const c_void,
    ) -> COPYFILE2_MESSAGE_ACTION {
        // SAFETY: the caller gives a message that lives for the call.
        let message = unsafe { &*message };
        if message.Type != COPYFILE2_CALLBACK_CHUNK_FINISHED {
            return COPYFILE2_PROGRESS_CONTINUE;
        }
        // SAFETY: a message of this type has this part.
        let chunk = unsafe { message.Info.ChunkFinished };
        if chunk.dwStreamNumber != CONTENT {
            return COPYFILE2_PROGRESS_CONTINUE;
        }
        // SAFETY: it is the pointer that `copy` gave, to what outlives the call of the system.
        let watch = unsafe { &*watch.cast::<Mutex<Watch<'_>>>() };
        let mut watch = watch.lock().unwrap_or_else(PoisonError::into_inner);
        if watch.stopped || watch.panicked.is_some() {
            return COPYFILE2_PROGRESS_CANCEL;
        }
        let done = chunk.uliStreamBytesTransferred;
        // A panic must not go through the system.
        match panic::catch_unwind(AssertUnwindSafe(|| (watch.passed)(done))) {
            Ok(ControlFlow::Continue(())) => return COPYFILE2_PROGRESS_CONTINUE,
            Ok(ControlFlow::Break(())) => watch.stopped = true,
            Err(panicked) => watch.panicked = Some(panicked),
        }
        COPYFILE2_PROGRESS_CANCEL
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::ops::ControlFlow;
    use std::path::Path;

    use rf_core::VPath;

    use super::copy_on_server;
    use crate::clones::Shortcut;

    fn v(path: &Path) -> VPath {
        VPath::local(path).unwrap()
    }

    /// A folder on the server that `RF_TEST_SERVER` says, as CI does on Windows.
    fn served() -> Option<tempfile::TempDir> {
        let folder = std::env::var_os("RF_TEST_SERVER")?;
        Some(tempfile::tempdir_in(folder).unwrap())
    }

    #[test]
    fn a_file_that_is_on_no_server_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("a"), dir.path().join("b"));
        fs::write(&from, "content").unwrap();
        let mut heard = |_| -> ControlFlow<()> { panic!("nothing is copied") };
        assert_eq!(
            copy_on_server(&v(&from), &v(&to), &mut heard).unwrap(),
            Shortcut::NotHere
        );
        assert!(!to.exists());
    }

    #[test]
    fn a_server_copies_its_own_file() {
        let Some(dir) = served() else {
            return;
        };
        let (from, to) = (dir.path().join("a"), dir.path().join("b"));
        let content: Vec<u8> = (0..9_000_001_u32)
            .map(|i| (i % 251).to_le_bytes()[0])
            .collect();
        fs::write(&from, &content).unwrap();
        let mut last = 0;
        let mut heard = |done| {
            assert!(done >= last);
            last = done;
            ControlFlow::Continue(())
        };
        assert_eq!(
            copy_on_server(&v(&from), &v(&to), &mut heard).unwrap(),
            Shortcut::Taken(9_000_001)
        );
        assert_eq!(last, 9_000_001);
        assert!(fs::read(&to).unwrap() == content);
        // What is there is not replaced.
        fs::write(&to, "old").unwrap();
        let mut heard = |_| ControlFlow::Continue(());
        assert_eq!(
            copy_on_server(&v(&from), &v(&to), &mut heard).unwrap(),
            Shortcut::NotThis
        );
        assert_eq!(fs::read(&to).unwrap(), b"old");
    }

    #[test]
    fn a_server_that_is_told_to_stop_leaves_nothing() {
        let Some(dir) = served() else {
            return;
        };
        let (from, to) = (dir.path().join("a"), dir.path().join("b"));
        fs::write(&from, vec![7; 9_000_000]).unwrap();
        let mut heard = |_| ControlFlow::Break(());
        let stopped = copy_on_server(&v(&from), &v(&to), &mut heard).unwrap_err();
        assert_eq!(stopped.kind(), rf_core::ErrorKind::Cancelled);
        assert!(!to.exists());
    }
}
