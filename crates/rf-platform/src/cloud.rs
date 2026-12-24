//! Whether what is in a folder is on this computer, where a cloud drive looks after the folder
//! (`OneDrive`, iCloud Drive, Dropbox): such a drive shows every item, and fetches what is in one
//! only when it is read.
//!
//! The folder is asked about once ([`CloudFolder::of`]), and what a listing told of its items says the
//! rest ([`CloudFolder::state`]): no item is opened for it, which could fetch what is in it.
//!
//! - Windows: a folder of a drive made with the Cloud Files API is a reparse point with one of its
//!   tags, and so is each item that the drive knows. The attributes tell where its content is. Windows
//!   hides all of that from any program but the drives' own and its own, until the program asks to see
//!   it ([`CloudSight`]).
//! - macOS: the folders of iCloud and of the File Provider extensions are at known places, and a file
//!   whose content is not there is flagged (`SF_DATALESS`). No public call tells which items the
//!   user has asked to keep.
//!
//! What is known of a folder is only whether the drive has yet to tell what is in it, and whether it is
//! to be kept: what is in it can be in either state, so any other folder has none.

use std::fs::Metadata;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};

use rf_core::Cloud;

/// While it lives, what the thread that made it is told of the items of a disk says which of them are a
/// cloud drive's. It has to be there when a folder is listed, or the metadata of an item is taken, for
/// the states to be known from it. Only for looks: what copies, moves and deletes goes on seeing the
/// plain files that Windows shows to every program.
#[must_use = "the drives are in sight as long as it lives"]
#[derive(Debug)]
pub struct CloudSight {
    _sight: imp::Sight,
    /// It is the thread's: it stays there.
    _thread: PhantomData<*const ()>,
}

impl CloudSight {
    #[allow(clippy::new_without_default, reason = "it does something")]
    pub fn new() -> CloudSight {
        CloudSight {
            _sight: imp::Sight::new(),
            _thread: PhantomData,
        }
    }
}

/// A folder, and whether a cloud drive looks after it.
#[derive(Clone, Copy, Debug)]
pub struct CloudFolder {
    is_drives: bool,
}

impl CloudFolder {
    /// Looks at `dir`, or where it leads to when it is a link. Asks the system, so it can block.
    pub fn of(dir: &Path) -> CloudFolder {
        let _sight = CloudSight::new();
        CloudFolder {
            is_drives: imp::is_cloud_folder(dir),
        }
    }

    /// Whether a cloud drive looks after it.
    pub fn is_drives(self) -> bool {
        self.is_drives
    }

    /// Where the content of an item of the folder is, by its metadata, taken in a [`CloudSight`] and
    /// without following links; `None` for an item that no drive looks after (yet).
    pub fn state(self, meta: &Metadata) -> Option<Cloud> {
        let state = imp::state(meta)?;
        let told = self.is_drives || imp::tells_by_itself(state);
        (told && !meta.is_symlink()).then_some(state)
    }
}

/// Where the content of the item at `path` is, whose metadata is `meta` (taken in a [`CloudSight`] and
/// without following links), when a cloud drive looks after it: for a look at one item, which has no
/// folder's answer at hand. It says what the listing of the item's folder does, and asks the system
/// about nothing but an item that may be a drive's.
pub fn cloud_state(path: &Path, meta: &Metadata) -> Option<Cloud> {
    let state = imp::state(meta).filter(|_| !meta.is_symlink())?;
    let told = imp::tells_by_itself(state) || imp::is_drives(path, meta);
    told.then_some(state)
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

/// Whether an item with the reparse tag `tag` leads to another one: a link or a junction.
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "used by Windows code; tested on every OS")
)]
fn is_link_tag(tag: u32) -> bool {
    tag & 0x2000_0000 != 0
}

/// The state of an item of a cloud drive's folder by its `FILE_ATTRIBUTE_*` bits.
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "used by Windows code; tested on every OS")
)]
fn state_from_windows(bits: u32) -> Option<Cloud> {
    const DIRECTORY: u32 = 0x10;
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
    } else if bits & DIRECTORY != 0 {
        // Its list is here. What is in it need not be.
        None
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

/// Whether `is` holds for `dir` on a Mac whose home folder is `home`, or for where `dir` leads to: the
/// drives leave links to their folders in the home folder.
#[cfg_attr(
    not(target_os = "macos"),
    allow(
        dead_code,
        reason = "used by macOS code; tested where links are made alike"
    )
)]
fn there_or_where_it_leads(home: &Path, dir: &Path, is: impl Fn(&Path, &Path) -> bool) -> bool {
    let real = |path: &Path| -> Option<PathBuf> { std::fs::canonicalize(path).ok() };
    is(home, dir)
        || real(dir).is_some_and(|there| {
            there != dir && is(&real(home).unwrap_or_else(|| home.to_owned()), &there)
        })
}

#[cfg(windows)]
mod imp {
    #![allow(
        unsafe_code,
        reason = "GetFileInformationByHandleEx and RtlSetThreadPlaceholderCompatibilityMode FFI"
    )]

    use std::ffi::c_void;
    use std::fs::{Metadata, OpenOptions};
    use std::io;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;

    use rf_core::Cloud;
    use windows::Wdk::Storage::FileSystem::RtlSetThreadPlaceholderCompatibilityMode;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        FileAttributeTagInfo, GetFileInformationByHandleEx,
    };

    use crate::win_util::to_io;

    /// `PHCM_EXPOSE_PLACEHOLDERS`: the thread sees the items of the Cloud Files API as what they are.
    const EXPOSE: i8 = 2;

    /// How the thread saw them before. A process that never said has the mode 0, in which they look
    /// like plain files (`Build a Cloud Sync Engine that Supports Placeholder Files`: "Compatibility
    /// with applications that use reparse points").
    #[derive(Debug)]
    pub(super) struct Sight {
        before: i8,
    }

    impl Sight {
        pub(super) fn new() -> Sight {
            // SAFETY: the call sets a value of the calling thread's own.
            let before = unsafe { RtlSetThreadPlaceholderCompatibilityMode(EXPOSE) };
            Sight { before }
        }
    }

    impl Drop for Sight {
        fn drop(&mut self) {
            // An error has nothing to be put back.
            if self.before >= 0 {
                // SAFETY: as above; `CloudSight` stays on the thread that made it.
                unsafe { RtlSetThreadPlaceholderCompatibilityMode(self.before) };
            }
        }
    }

    pub(super) fn is_cloud_folder(dir: &Path) -> bool {
        match tag_of(dir) {
            Ok(tag) if super::is_link_tag(tag) => std::fs::canonicalize(dir)
                .and_then(|there| tag_of(&there))
                .is_ok_and(super::is_cloud_tag),
            tag => tag.is_ok_and(super::is_cloud_tag),
        }
    }

    pub(super) fn state(meta: &Metadata) -> Option<Cloud> {
        super::state_from_windows(meta.file_attributes())
    }

    /// The bits mean other things where no drive is.
    pub(super) fn tells_by_itself(_state: Cloud) -> bool {
        false
    }

    pub(super) fn is_drives(path: &Path, meta: &Metadata) -> bool {
        tag_of(path).is_ok_and(super::is_cloud_tag)
            // The folder of the whole drive is one of its own, and an item of a folder that is not.
            && (!meta.is_dir() || path.parent().is_some_and(is_cloud_folder))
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
    /// How long the answer about a folder holds for looks at single items of it.
    const FRESH: Duration = Duration::from_secs(5);
    /// How many folders' answers are kept: a job looks at the items of one after another, here and
    /// where it takes them.
    const KEPT: usize = 8;
    /// The folders of the last items looked at, when each was asked about, and the answer; the one
    /// asked about last at the end.
    static LAST: Mutex<Vec<(PathBuf, Instant, bool)>> = Mutex::new(Vec::new());

    /// Nothing is hidden here.
    #[derive(Debug)]
    pub(super) struct Sight;

    impl Sight {
        pub(super) fn new() -> Sight {
            Sight
        }
    }

    pub(super) fn is_cloud_folder(dir: &Path) -> bool {
        let Some(home) = dirs::home_dir() else {
            return false;
        };
        super::there_or_where_it_leads(&home, dir, |home, dir| {
            super::is_in_a_drive_of(home, dir)
                // iCloud takes these two over when the user has it do so, where they are.
                || ["Desktop", "Documents"]
                    .iter()
                    .any(|name| dir.starts_with(home.join(name)))
                    && is_in_icloud(dir)
        })
    }

    /// [`is_cloud_folder`], asked once for the items of one folder.
    fn was_cloud_folder(dir: &Path) -> bool {
        let known = LAST.lock().ok().and_then(|last| {
            last.iter()
                .find(|(folder, when, _)| folder == dir && when.elapsed() < FRESH)
                .map(|&(_, _, is)| is)
        });
        if let Some(is) = known {
            return is;
        }
        let is = is_cloud_folder(dir);
        if let Ok(mut last) = LAST.lock() {
            last.retain(|(folder, ..)| folder != dir);
            if last.len() == KEPT {
                last.remove(0);
            }
            last.push((dir.to_owned(), Instant::now(), is));
        }
        is
    }

    pub(super) fn state(meta: &Metadata) -> Option<Cloud> {
        if meta.st_flags() & DATALESS != 0 {
            Some(Cloud::Online)
        } else if meta.is_dir() {
            // Its list is here. What is in it need not be.
            None
        } else {
            Some(Cloud::Local)
        }
    }

    /// Whatever is not on the disk is some drive's.
    pub(super) fn tells_by_itself(state: Cloud) -> bool {
        state == Cloud::Online
    }

    pub(super) fn is_drives(path: &Path, _meta: &Metadata) -> bool {
        path.parent().is_some_and(was_cloud_folder)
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
            assert!(!was_cloud_folder(dir.path()));
            // From now on it is not asked again for a while: what is kept says it is a drive's.
            *LAST.lock().unwrap() = vec![(dir.path().to_owned(), Instant::now(), true)];
            assert!(was_cloud_folder(dir.path()));
            assert!(!was_cloud_folder(&dir.path().join("other")));
            assert!(was_cloud_folder(dir.path()));
            // Until as many others were asked about.
            for i in 0..KEPT {
                assert!(!was_cloud_folder(&dir.path().join(i.to_string())));
            }
            assert_eq!(LAST.lock().unwrap().len(), KEPT);
            assert!(!was_cloud_folder(dir.path()));
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    use std::fs::Metadata;
    use std::path::Path;

    use rf_core::Cloud;

    #[derive(Debug)]
    pub(super) struct Sight;

    impl Sight {
        pub(super) fn new() -> Sight {
            Sight
        }
    }

    pub(super) fn is_cloud_folder(_dir: &Path) -> bool {
        false
    }

    pub(super) fn state(_meta: &Metadata) -> Option<Cloud> {
        None
    }

    pub(super) fn tells_by_itself(_state: Cloud) -> bool {
        false
    }

    pub(super) fn is_drives(_path: &Path, _meta: &Metadata) -> bool {
        false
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
            // A folder whose list is here says nothing of what is in it.
            (0x410, None),
            (0x410 | 0x10_0000, None),
            (0x410 | 0x8_0000, Some(Cloud::Kept)),
            (0x410 | 0x40_0000, Some(Cloud::Online)),
            (0x10, None),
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
            assert_eq!(
                is_link_tag(tag),
                [0xA000_000C, 0xA000_0003].contains(&tag),
                "{tag:#x}"
            );
        }
        assert!(!is_link_tag(0x9000_601A));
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

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_drive_leads_into_it() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("me");
        let drive = home.join("Library/CloudStorage/Dropbox");
        std::fs::create_dir_all(drive.join("사진")).unwrap();
        std::fs::create_dir(home.join("다른")).unwrap();
        std::os::unix::fs::symlink(&drive, home.join("Dropbox")).unwrap();
        let is = |dir: &str| there_or_where_it_leads(&home, &home.join(dir), is_in_a_drive_of);
        assert!(is("Library/CloudStorage/Dropbox/사진"));
        assert!(is("Dropbox"));
        assert!(is("Dropbox/사진"));
        assert!(!is("다른"));
        assert!(!is("none"));
        assert!(!is("Library/CloudStorage"));
    }

    #[test]
    fn a_plain_folder_is_in_no_cloud() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "a").unwrap();
        assert!(!CloudFolder::of(dir.path()).is_drives());
        assert!(!CloudFolder::of(&dir.path().join("none")).is_drives());
        assert_eq!(cloud_state(&file, &file.symlink_metadata().unwrap()), None);
    }
}
