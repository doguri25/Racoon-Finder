//! Whether what is in a folder is on this computer, where a cloud drive looks after the folder
//! (`OneDrive`, iCloud Drive, Dropbox): such a drive shows every item, and fetches what is in one
//! only when it is read.
//!
//! The folder is asked about once ([`CloudFolder::of`]), and what a listing told of its items says the
//! rest ([`CloudFolder::state`]): no item is opened for it, which could fetch what is in it.
//!
//! - Windows: a folder of a drive made with the Cloud Files API is a reparse point with one of its
//!   tags, and so is each item that the drive knows. The attributes tell where its content is.
//! - macOS: the folders of iCloud and of the File Provider extensions are at known places, and a file
//!   whose content is not there is flagged (`SF_DATALESS`). No public call tells which items the
//!   user has asked to keep.

use std::fs::Metadata;
use std::path::Path;

use rf_core::Cloud;

/// A folder that a cloud drive looks after.
#[derive(Clone, Copy, Debug)]
pub struct CloudFolder(());

impl CloudFolder {
    /// `dir`, when a cloud drive looks after it. Asks the system, so it can block.
    pub fn of(dir: &Path) -> Option<CloudFolder> {
        imp::is_cloud_folder(dir).then_some(CloudFolder(()))
    }

    /// Where the content of an item of the folder is, by its metadata, taken without following
    /// links; `None` for an item that the drive does not look after (yet).
    #[allow(
        clippy::unused_self,
        reason = "only an item of such a folder has a state: the bits mean other things elsewhere"
    )]
    pub fn state(self, meta: &Metadata) -> Option<Cloud> {
        imp::state(meta)
    }
}

/// Where the content of the item at `path` is, whose metadata is `meta` (taken without following
/// links), when a cloud drive looks after it: for a look at one item, which has no folder's answer at
/// hand. Asks no more of the system than one question about an item that may be a drive's.
pub fn cloud_state(path: &Path, meta: &Metadata) -> Option<Cloud> {
    imp::state_at(path, meta)
}

/// Whether the reparse tag `tag` is one of the Cloud Files API: `IO_REPARSE_TAG_CLOUD`, or one of
/// `IO_REPARSE_TAG_CLOUD_1` to `_F`, which differ in one digit.
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "used by Windows code; tested on every OS")
)]
fn is_cloud_tag(tag: u32) -> bool {
    tag & 0xFFFF_0FFF == 0x9000_001A
}

/// The state of an item of a cloud drive's folder by its `FILE_ATTRIBUTE_*` bits.
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "used by Windows code; tested on every OS")
)]
fn state_from_windows(bits: u32) -> Option<Cloud> {
    const REPARSE_POINT: u32 = 0x400;
    const PINNED: u32 = 0x8_0000;
    /// `OFFLINE`, `RECALL_ON_OPEN` and `RECALL_ON_DATA_ACCESS`.
    const NOT_HERE: u32 = 0x1000 | 0x4_0000 | 0x40_0000;

    if bits & REPARSE_POINT == 0 {
        // A plain file: the drive has not taken it up yet.
        None
    } else if bits & NOT_HERE != 0 {
        // Also one that is to be kept, until it has been fetched.
        Some(Cloud::Online)
    } else if bits & PINNED != 0 {
        Some(Cloud::Kept)
    } else {
        Some(Cloud::Local)
    }
}

/// Whether `dir` is within the folder of a cloud drive on a Mac whose home folder is `home`: in
/// iCloud Drive, or in the folder of a File Provider extension. The folders that those are in
/// belong to no drive themselves.
#[cfg_attr(
    not(target_os = "macos"),
    allow(dead_code, reason = "used by macOS code; tested on every OS")
)]
fn is_in_a_drive_of(home: &Path, dir: &Path) -> bool {
    ["Library/Mobile Documents", "Library/CloudStorage"]
        .iter()
        .any(|drives| {
            dir.strip_prefix(home.join(drives))
                .is_ok_and(|below| below.components().next().is_some())
        })
}

#[cfg(windows)]
mod imp {
    #![allow(unsafe_code, reason = "GetFileInformationByHandleEx FFI")]

    use std::ffi::c_void;
    use std::fs::{Metadata, OpenOptions};
    use std::io;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;

    use rf_core::Cloud;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        FileAttributeTagInfo, GetFileInformationByHandleEx,
    };

    use crate::win_util::to_io;

    pub(super) fn is_cloud_folder(dir: &Path) -> bool {
        tag_of(dir).is_ok_and(super::is_cloud_tag)
    }

    pub(super) fn state(meta: &Metadata) -> Option<Cloud> {
        super::state_from_windows(meta.file_attributes())
    }

    pub(super) fn state_at(path: &Path, meta: &Metadata) -> Option<Cloud> {
        let state = state(meta)?;
        tag_of(path).is_ok_and(super::is_cloud_tag).then_some(state)
    }

    /// The reparse tag of the item at `path` itself; 0 when it is no reparse point. Nothing of its
    /// content is read, which would have a cloud drive fetch it.
    fn tag_of(path: &Path) -> io::Result<u32> {
        let item = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES.0)
            .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0)
            .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
            .open(path)?;
        let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
        let size = u32::try_from(size_of::<FILE_ATTRIBUTE_TAG_INFO>()).expect("8 bytes");
        // SAFETY: the handle is open for the duration of the call, and `info` is a writable
        // `FILE_ATTRIBUTE_TAG_INFO` of exactly `size` bytes, which is what this class fills in.
        unsafe {
            GetFileInformationByHandleEx(
                HANDLE(item.as_raw_handle()),
                FileAttributeTagInfo,
                std::ptr::from_mut(&mut info).cast::<c_void>(),
                size,
            )
        }
        .map_err(|e| to_io(&e))?;
        Ok(info.ReparseTag)
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::fs::Metadata;
    use std::os::macos::fs::MetadataExt;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use objc2_foundation::{NSNumber, NSString, NSURL, NSURLIsUbiquitousItemKey};
    use rf_core::Cloud;

    /// `SF_DATALESS`: the content of the item is not on the disk.
    const DATALESS: u32 = 0x4000_0000;
    /// How long what iCloud said of a folder holds for looks at single items of it.
    const FRESH: Duration = Duration::from_secs(5);
    /// The folder of the last item looked at, when, and what iCloud said of it: a job looks at one item
    /// of a folder after another.
    static LAST: Mutex<Option<(PathBuf, Instant, bool)>> = Mutex::new(None);

    pub(super) fn is_cloud_folder(dir: &Path) -> bool {
        is_a_drives(dir, is_in_icloud)
    }

    /// Whether `dir` is in a drive's folder, where `asked` asks iCloud about a folder that it may have
    /// taken over.
    fn is_a_drives(dir: &Path, asked: impl FnOnce(&Path) -> bool) -> bool {
        let Some(home) = dirs::home_dir() else {
            return false;
        };
        super::is_in_a_drive_of(&home, dir)
            // iCloud takes these two over when the user has it do so, where they are.
            || ["Desktop", "Documents"]
                .iter()
                .any(|name| dir.starts_with(home.join(name)))
                && asked(dir)
    }

    /// [`is_in_icloud`], asked once for the items of one folder.
    fn was_in_icloud(dir: &Path) -> bool {
        let last = LAST.lock().map(|last| last.clone()).unwrap_or_default();
        if let Some((folder, when, is)) = last
            && folder == dir
            && when.elapsed() < FRESH
        {
            return is;
        }
        let is = is_in_icloud(dir);
        if let Ok(mut last) = LAST.lock() {
            *last = Some((dir.to_owned(), Instant::now(), is));
        }
        is
    }

    #[allow(clippy::unnecessary_wraps, reason = "an item of Windows may have none")]
    pub(super) fn state(meta: &Metadata) -> Option<Cloud> {
        Some(if meta.st_flags() & DATALESS == 0 {
            Cloud::Local
        } else {
            Cloud::Online
        })
    }

    pub(super) fn state_at(path: &Path, meta: &Metadata) -> Option<Cloud> {
        let state = state(meta)?;
        // Whatever is not on the disk is some drive's.
        let is = state == Cloud::Online
            || path
                .parent()
                .is_some_and(|dir| is_a_drives(dir, was_in_icloud));
        is.then_some(state)
    }

    /// Whether iCloud says that `dir` is one of its items.
    #[allow(unsafe_code, reason = "a resource value of NSURL needs FFI")]
    fn is_in_icloud(dir: &Path) -> bool {
        let Some(dir) = dir.to_str() else {
            return false;
        };
        objc2::rc::autoreleasepool(|_| {
            let url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(dir), true);
            let mut value = None;
            // SAFETY: the key is a constant of Foundation, whose value is an `NSNumber`, and `value`
            // takes it.
            let told =
                unsafe { url.getResourceValue_forKey_error(&mut value, NSURLIsUbiquitousItemKey) };
            told.is_ok()
                && value
                    .and_then(|value| value.downcast::<NSNumber>().ok())
                    .is_some_and(|value| value.boolValue())
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn icloud_is_asked_and_its_answer_holds() {
            let dir = tempfile::tempdir().unwrap();
            assert!(!is_in_icloud(dir.path()));
            assert!(!is_in_icloud(&dir.path().join("none")));
            assert!(!was_in_icloud(dir.path()));
            // From now on it is not asked again for a while: what is kept says it is iCloud's.
            *LAST.lock().unwrap() = Some((dir.path().to_owned(), Instant::now(), true));
            assert!(was_in_icloud(dir.path()));
            assert!(!was_in_icloud(&dir.path().join("other")));
            assert!(!was_in_icloud(dir.path()));
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    use std::fs::Metadata;
    use std::path::Path;

    use rf_core::Cloud;

    pub(super) fn is_cloud_folder(_dir: &Path) -> bool {
        false
    }

    pub(super) fn state(_meta: &Metadata) -> Option<Cloud> {
        None
    }

    pub(super) fn state_at(_path: &Path, _meta: &Metadata) -> Option<Cloud> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bits_tell_the_state() {
        const PLACEHOLDER: u32 = 0x400 | 0x20;
        let cases = [
            (PLACEHOLDER, Some(Cloud::Local)),
            (PLACEHOLDER | 0x8_0000, Some(Cloud::Kept)),
            // `UNPINNED`: it may go, and is still here.
            (PLACEHOLDER | 0x10_0000, Some(Cloud::Local)),
            (PLACEHOLDER | 0x40_0000, Some(Cloud::Online)),
            (PLACEHOLDER | 0x4_0000, Some(Cloud::Online)),
            (PLACEHOLDER | 0x1000, Some(Cloud::Online)),
            // To be kept, and not fetched yet.
            (PLACEHOLDER | 0x8_0000 | 0x40_0000, Some(Cloud::Online)),
            // Just made: the drive does not know it yet.
            (0x20, None),
        ];
        for (bits, state) in cases {
            assert_eq!(state_from_windows(bits), state, "{bits:#x}");
        }
    }

    #[test]
    fn other_reparse_points_are_no_cloud() {
        for tag in [0x9000_001A, 0x9000_101A, 0x9000_601A, 0x9000_F01A] {
            assert!(is_cloud_tag(tag), "{tag:#x}");
        }
        // None, a deduplicated file, `ProjFS`, a link, a junction, an app's alias.
        for tag in [
            0,
            0x8000_0013,
            0x9000_001C,
            0xA000_000C,
            0xA000_0003,
            0x8000_001B,
        ] {
            assert!(!is_cloud_tag(tag), "{tag:#x}");
        }
    }

    #[test]
    fn a_folder_of_a_cloud_is_known_by_its_place() {
        let home = Path::new("/Users/me");
        for (dir, is) in [
            (
                "/Users/me/Library/Mobile Documents/com~apple~CloudDocs",
                true,
            ),
            (
                "/Users/me/Library/CloudStorage/OneDrive-Personal/사진",
                true,
            ),
            // The folders that the drives are in.
            ("/Users/me/Library/CloudStorage", false),
            ("/Users/me/Library/Mobile Documents", false),
            ("/Users/me/Library", false),
            ("/Users/me/Library/CloudStorage2/a", false),
            ("/Users/you/Library/CloudStorage/a", false),
        ] {
            assert_eq!(is_in_a_drive_of(home, Path::new(dir)), is, "{dir}");
        }
    }

    #[test]
    fn a_plain_folder_is_in_no_cloud() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "a").unwrap();
        assert!(CloudFolder::of(dir.path()).is_none());
        assert!(CloudFolder::of(&dir.path().join("none")).is_none());
        assert_eq!(cloud_state(&file, &file.symlink_metadata().unwrap()), None);
    }
}
