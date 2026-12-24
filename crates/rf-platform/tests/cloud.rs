//! The state of a cloud drive's files, in a folder that Windows takes for such a drive's: this test
//! registers one, and takes it back at its end. No server is behind it, so that a look that fetched a
//! file would fail. Windows hides from any program but a drive's own which files are its, so another
//! program looks too.

#![cfg(windows)]
#![allow(unsafe_code, reason = "the Cloud Files API is FFI")]

use std::fs::{self, OpenOptions};
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::Command;

use rf_core::{Cloud, VPath};
use rf_platform::{CloudFolder, CloudSight, cloud_state, volume_info};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::CloudFilters::{
    CF_CONVERT_FLAG_MARK_IN_SYNC, CF_CREATE_FLAG_STOP_ON_ERROR, CF_FS_METADATA,
    CF_HYDRATION_POLICY, CF_HYDRATION_POLICY_FULL, CF_PIN_STATE_PINNED,
    CF_PLACEHOLDER_CREATE_FLAG_DISABLE_ON_DEMAND_POPULATION,
    CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC, CF_PLACEHOLDER_CREATE_FLAGS,
    CF_PLACEHOLDER_CREATE_INFO, CF_POPULATION_POLICY, CF_POPULATION_POLICY_ALWAYS_FULL,
    CF_REGISTER_FLAG_DISABLE_ON_DEMAND_POPULATION_ON_ROOT, CF_SET_PIN_FLAG_NONE, CF_SYNC_POLICIES,
    CF_SYNC_REGISTRATION, CfConvertToPlaceholder, CfCreatePlaceholders, CfRegisterSyncRoot,
    CfSetPinState, CfUnregisterSyncRoot,
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_BASIC_INFO,
};
use windows::core::{GUID, HSTRING, PCWSTR, w};

/// A folder of a cloud drive, until it is dropped.
struct Drive {
    root: PathBuf,
    _dir: tempfile::TempDir,
}

fn size_of_u32<T>() -> u32 {
    u32::try_from(size_of::<T>()).unwrap()
}

impl Drive {
    /// `None` where no folder can be a cloud drive's: on a disk that is not NTFS (a Dev Drive).
    #[expect(clippy::print_stderr, reason = "says why the test is skipped")]
    fn new() -> Option<Drive> {
        let dir = tempfile::tempdir().unwrap();
        let disk = volume_info(&VPath::local(dir.path()).unwrap()).unwrap();
        if disk.fs_name.as_deref() != Some("NTFS") {
            eprintln!("skipped: {:?} takes no cloud drive", disk.fs_name);
            return None;
        }
        let root = dir.path().join("drive");
        fs::create_dir(&root).unwrap();
        let registration = CF_SYNC_REGISTRATION {
            StructSize: size_of_u32::<CF_SYNC_REGISTRATION>(),
            ProviderName: w!("Test drive"),
            ProviderVersion: w!("1"),
            ProviderId: GUID::from_u128(0x4c1f_6d3e_90b7_4a55_8f21_0a9d_5b7e_3c64),
            ..Default::default()
        };
        let policies = CF_SYNC_POLICIES {
            StructSize: size_of_u32::<CF_SYNC_POLICIES>(),
            Hydration: CF_HYDRATION_POLICY {
                Primary: CF_HYDRATION_POLICY_FULL,
                ..Default::default()
            },
            Population: CF_POPULATION_POLICY {
                Primary: CF_POPULATION_POLICY_ALWAYS_FULL,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: the strings and the two structures live through the call, and tell their sizes.
        unsafe {
            CfRegisterSyncRoot(
                &HSTRING::from(root.as_os_str()),
                &raw const registration,
                &raw const policies,
                CF_REGISTER_FLAG_DISABLE_ON_DEMAND_POPULATION_ON_ROOT,
            )
        }
        .expect("the folder becomes a drive's");
        Some(Drive { root, _dir: dir })
    }

    /// An item that only the server has.
    fn with_the_server(&self, name: &str, dir: bool) -> PathBuf {
        let relative = HSTRING::from(name);
        let id = *b"id";
        let flags = if dir {
            CF_PLACEHOLDER_CREATE_FLAG_DISABLE_ON_DEMAND_POPULATION.0
        } else {
            0
        };
        let mut made = [CF_PLACEHOLDER_CREATE_INFO {
            RelativeFileName: PCWSTR(relative.as_ptr()),
            FsMetadata: CF_FS_METADATA {
                BasicInfo: FILE_BASIC_INFO {
                    FileAttributes: if dir {
                        FILE_ATTRIBUTE_DIRECTORY.0
                    } else {
                        FILE_ATTRIBUTE_NORMAL.0
                    },
                    ..Default::default()
                },
                FileSize: if dir { 0 } else { 12_345 },
            },
            FileIdentity: id.as_ptr().cast(),
            FileIdentityLength: 2,
            Flags: CF_PLACEHOLDER_CREATE_FLAGS(CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC.0 | flags),
            ..Default::default()
        }];
        // SAFETY: the array and what it points to live through the call.
        unsafe {
            CfCreatePlaceholders(
                &HSTRING::from(self.root.as_os_str()),
                &mut made,
                CF_CREATE_FLAG_STOP_ON_ERROR,
                None,
            )
        }
        .expect("a placeholder");
        self.root.join(name)
    }

    /// A file that is here, and that the drive has taken up; to be kept, if `kept`.
    fn here_too(&self, name: &str, kept: bool) -> PathBuf {
        let path = self.just_made(name);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        let handle = HANDLE(file.as_raw_handle());
        let id = *b"id";
        // SAFETY: the file is open through both calls, and so are the two bytes of its name there.
        unsafe {
            CfConvertToPlaceholder(
                handle,
                Some(id.as_ptr().cast()),
                2,
                CF_CONVERT_FLAG_MARK_IN_SYNC,
                None,
                None,
            )
        }
        .expect("the drive takes the file up");
        if kept {
            // SAFETY: as above.
            unsafe { CfSetPinState(handle, CF_PIN_STATE_PINNED, CF_SET_PIN_FLAG_NONE, None) }
                .expect("the file is to be kept");
        }
        path
    }

    fn just_made(&self, name: &str) -> PathBuf {
        let path = self.root.join(name);
        fs::write(&path, "content").unwrap();
        path
    }
}

impl Drop for Drive {
    fn drop(&mut self) {
        // SAFETY: the string lives through the call.
        let _ = unsafe { CfUnregisterSyncRoot(&HSTRING::from(self.root.as_os_str())) };
    }
}

/// The state of the item at `path` as the listing of its folder tells it, and by itself.
fn states(path: &Path) -> (Option<Cloud>, Option<Cloud>) {
    let folder = path.parent().unwrap();
    let cloud = CloudFolder::of(folder);
    let _sight = CloudSight::new();
    let item = fs::read_dir(folder)
        .unwrap()
        .map(Result::unwrap)
        .find(|item| item.path() == path)
        .expect("it is listed");
    let alone = cloud_state(path, &path.symlink_metadata().unwrap());
    (cloud.state(&item.metadata().unwrap()), alone)
}

/// What this program sees of the drive at `root`, with the items that the test puts into it.
fn look(root: &Path) {
    assert!(CloudFolder::of(root).is_drives());
    for (name, state) in [
        ("온라인.bin", Some(Cloud::Online)),
        ("여기.txt", Some(Cloud::Local)),
        ("유지.txt", Some(Cloud::Kept)),
        ("방금.txt", None),
        // Its list is here, and what is in it may be anywhere.
        ("폴더", None),
    ] {
        let path = root.join(name);
        let bits = || path.symlink_metadata().unwrap().file_attributes();
        let hidden = bits();
        let sight = CloudSight::new();
        let seen = bits();
        drop(sight);
        assert_eq!(
            states(&path),
            (state, state),
            "{name}: {seen:#x}, and {hidden:#x} to a program that does not ask"
        );
    }
    // Its folders are the drive's too.
    assert!(CloudFolder::of(&root.join("폴더")).is_drives());
    // None of the looks has fetched anything.
    assert_eq!(states(&root.join("온라인.bin")).0, Some(Cloud::Online));
    // The folder that the drive is in is none of it, and the drive's own no item of a drive.
    assert!(!CloudFolder::of(root.parent().unwrap()).is_drives());
    assert_eq!(states(root), (None, None));
}

/// Where the drive is, for the program that [`a_drive_tells_where_its_files_are`] starts.
const DRIVE: &str = "RF_TEST_CLOUD_DRIVE";

#[test]
fn a_drive_tells_where_its_files_are() {
    let Some(drive) = Drive::new() else {
        return;
    };
    drive.with_the_server("온라인.bin", false);
    drive.with_the_server("폴더", true);
    drive.here_too("여기.txt", false);
    drive.here_too("유지.txt", true);
    drive.just_made("방금.txt");
    look(&drive.root);

    let other = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "another_program_sees_it_too", "--ignored"])
        .env(DRIVE, &drive.root)
        .output()
        .unwrap();
    let told = String::from_utf8_lossy(&other.stdout);
    assert!(other.status.success(), "{told}");
    assert!(told.contains("1 passed"), "{told}");

    // A link to the drive leads into it. Not every account may make one.
    let link = drive.root.parent().unwrap().join("link");
    if std::os::windows::fs::symlink_dir(&drive.root, &link).is_ok() {
        assert!(CloudFolder::of(&link).is_drives());
        assert_eq!(states(&link), (None, None));
    }
}

#[test]
#[ignore = "the test above starts it, in a program of its own"]
fn another_program_sees_it_too() {
    if let Some(root) = std::env::var_os(DRIVE) {
        look(Path::new(&root));
    }
}
