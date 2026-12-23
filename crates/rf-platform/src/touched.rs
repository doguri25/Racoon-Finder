//! When the system last saw a file change, which no program sets: unlike the time a file was modified,
//! which a copy takes over from its source, it tells what was there before a job from what the job made.

use std::io;
use std::path::Path;
use std::time::SystemTime;

/// When the item at `path` was last written to, renamed or given other times or attributes. A final
/// link is not followed. `path` is the native path (on Windows the extended-length form).
///
/// `None` where the file system keeps no such time (FAT on Windows). Where it keeps one time for this
/// and for the content (FAT on Linux), it is that one, which may have been set.
pub fn changed_at(path: &Path) -> io::Result<Option<SystemTime>> {
    imp::changed_at(path)
}

#[cfg(unix)]
mod imp {
    use std::io;
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;
    use std::time::{Duration, SystemTime};

    pub(super) fn changed_at(path: &Path) -> io::Result<Option<SystemTime>> {
        let found = std::fs::symlink_metadata(path)?;
        let seconds = u64::try_from(found.ctime()).ok();
        let nanos = u32::try_from(found.ctime_nsec()).ok();
        let since = seconds
            .zip(nanos)
            .map(|(seconds, nanos)| Duration::new(seconds, nanos));
        Ok(since.and_then(|since| SystemTime::UNIX_EPOCH.checked_add(since)))
    }
}

#[cfg(windows)]
mod imp {
    #![allow(unsafe_code, reason = "GetFileInformationByHandleEx FFI")]

    use std::ffi::c_void;
    use std::fs::OpenOptions;
    use std::io;
    use std::mem::size_of;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;
    use std::time::SystemTime;

    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        FILE_BASIC_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileBasicInfo,
        GetFileInformationByHandleEx,
    };

    use crate::trash::filetime_to_system;
    use crate::win_util::to_io;

    pub(super) fn changed_at(path: &Path) -> io::Result<Option<SystemTime>> {
        // As for the identity of a file: also one that is in use, a folder, and a link itself.
        let file = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES.0)
            .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0)
            .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
            .open(path)?;
        let mut info = FILE_BASIC_INFO::default();
        let size = u32::try_from(size_of::<FILE_BASIC_INFO>()).expect("FILE_BASIC_INFO is small");
        // SAFETY: the handle belongs to `file`, which is open for the duration of the call, and `info`
        // is a writable `FILE_BASIC_INFO` of exactly `size` bytes, which is what `FileBasicInfo` fills
        // in.
        unsafe {
            GetFileInformationByHandleEx(
                HANDLE(file.as_raw_handle()),
                FileBasicInfo,
                std::ptr::from_mut(&mut info).cast::<c_void>(),
                size,
            )
        }
        .map_err(|e| to_io(&e))?;
        // 0 where the file system keeps none.
        Ok(u64::try_from(info.ChangeTime)
            .ok()
            .and_then(filetime_to_system))
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use super::*;

    #[test]
    fn a_copy_with_an_old_time_was_changed_just_now() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file.txt");
        let before = SystemTime::now() - Duration::from_secs(5);
        std::fs::write(&path, "content").unwrap();
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(old).unwrap();
        drop(file);
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), old);
        assert!(changed_at(&path).unwrap().unwrap() > before);
        assert!(changed_at(dir.path()).unwrap().is_some());
        let missing = changed_at(&dir.path().join("none")).unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
    }
}
