//! What kind of disk something is on: how many files can be written to it at the same time without
//! getting in each other's way depends on it (XFER-04).

use std::path::Path;

/// What keeps the files of a volume.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Medium {
    /// Nothing in it moves: a solid-state disk, or the memory of the machine.
    Solid,
    /// A disk that turns, and has to move its head from one place to the next.
    Spinning,
    /// A folder of another machine, whatever that keeps it on.
    Network,
    /// Something else, or the system does not say: a memory card and a stick among them, which are
    /// solid, but slow with more than one thing at a time.
    Unknown,
}

/// What keeps `path`, or when there is nothing at `path`, the nearest folder above it that is there.
/// `path` is the native path (on Windows the extended-length form).
///
/// - Windows: whether the disk says that a seek costs it something
///   (`StorageDeviceSeekPenaltyProperty`).
/// - macOS: the `Medium Type` of the device in the registry of I/O Kit.
/// - Linux: what the kernel took the disk for (`queue/rotational`), which in a virtual machine is not
///   always what it is.
///
/// It asks the volume, so it takes as long as that takes to answer.
pub fn medium_of(path: &Path) -> Medium {
    imp::medium_of(path)
}

/// Whether `path`, the native path, is on a disk of this machine: not on a server, nor on the file
/// system of a program, which may have what it shows from anywhere. `false` too when the system does
/// not say. It asks the system, which may take as long as the volume takes to answer.
pub fn is_local(path: &Path) -> bool {
    imp::is_local(path)
}

/// Whether a file system of this `kind`, mounted from `source`, is on a disk of this machine, or in its
/// memory: by what Linux calls them (`/proc/self/mountinfo`).
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
pub(crate) fn is_of_this_machine(kind: &str, source: &str) -> bool {
    /// Of a server, of the machine this one runs in, or of a program.
    const OTHERS: [&str; 11] = [
        "9p", "afs", "autofs", "ceph", "cifs", "fuse", "nfs", "nfs4", "smb3", "vboxsf", "virtiofs",
    ];
    /// Made up by the kernel: nothing in there takes any room, whatever its size is said to be.
    const MADE_UP: [&str; 18] = [
        "binfmt_misc",
        "bpf",
        "cgroup",
        "cgroup2",
        "configfs",
        "debugfs",
        "devpts",
        "efivarfs",
        "fusectl",
        "mqueue",
        "nsfs",
        "proc",
        "pstore",
        "rpc_pipefs",
        "securityfs",
        "selinuxfs",
        "sysfs",
        "tracefs",
    ];
    !(OTHERS.contains(&kind) || MADE_UP.contains(&kind) || kind.starts_with("fuse."))
        && crate::disk::server_of(source).is_none()
}

#[cfg(target_os = "macos")]
mod imp {
    #![allow(unsafe_code, reason = "the kinds of what a dictionary holds")]

    use std::path::Path;

    use objc2_core_foundation::{CFDictionary, CFString, CFType};

    use super::Medium;
    use crate::devices::Device;

    pub(super) fn medium_of(path: &Path) -> Medium {
        let Ok(source) = crate::mount::source_of(path) else {
            return Medium::Unknown;
        };
        if crate::disk::server_of(&source).is_some() {
            return Medium::Network;
        }
        let said = Device::of(&source).and_then(|device| medium_type(&device));
        match said.as_deref() {
            Some("Solid State") => Medium::Solid,
            Some("Rotational") => Medium::Spinning,
            _ => Medium::Unknown,
        }
    }

    /// The kernel keeps the flag for a file system that has what it holds from this machine.
    pub(super) fn is_local(path: &Path) -> bool {
        let local = libc::MNT_LOCAL.cast_unsigned();
        rustix::fs::statfs(path).is_ok_and(|found| found.f_flags & local != 0)
    }

    /// The `Medium Type` of the disk that `device` is on.
    fn medium_type(device: &Device) -> Option<String> {
        let found = device.says("Device Characteristics")?;
        let device = found.downcast::<CFDictionary>().ok()?;
        // SAFETY: the properties of a device have strings for keys, and objects for values.
        let device = unsafe { device.cast_unchecked::<CFString, CFType>() };
        let kind = device.get(&CFString::from_static_str("Medium Type"))?;
        Some(kind.downcast::<CFString>().ok()?.to_string())
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use std::path::Path;

    use super::Medium;

    pub(super) fn medium_of(path: &Path) -> Medium {
        let Ok((device, source)) = crate::mount::source_of(path) else {
            return Medium::Unknown;
        };
        if let Some(disk) = crate::disk::disk_folder(device, source.as_deref()) {
            return super::medium_in(&disk);
        }
        match source.as_deref() {
            Some("tmpfs" | "ramfs" | "shm") => Medium::Solid,
            Some(source) if crate::disk::server_of(source).is_some() => Medium::Network,
            _ => Medium::Unknown,
        }
    }

    pub(super) fn is_local(path: &Path) -> bool {
        crate::mount::kind_of(path).is_ok_and(|kind| {
            // A part of a disk that has a number of its own (a subvolume of Btrfs) is in no line.
            kind.is_none_or(|(kind, source)| super::is_of_this_machine(&kind, &source))
        })
    }
}

/// What the kernel says of the disk with the folder `disk` in `/sys/block`.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn medium_in(disk: &Path) -> Medium {
    let says = |name: &str| {
        std::fs::read_to_string(disk.join(name))
            .ok()
            .and_then(|text| text.trim().parse::<u8>().ok())
    };
    match (says("removable"), says("queue/rotational")) {
        (Some(0), Some(0)) => Medium::Solid,
        (Some(0), Some(1)) => Medium::Spinning,
        _ => Medium::Unknown,
    }
}

#[cfg(windows)]
mod imp {
    #![allow(unsafe_code, reason = "disk query FFI")]

    use std::io;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;

    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::IO::DeviceIoControl;
    use windows::Win32::System::Ioctl::{
        IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_PROPERTY_QUERY,
        StorageDeviceSeekPenaltyProperty,
    };

    use super::Medium;
    use crate::disk::{Keeper, keeper_of};
    use crate::win_util::{Quiet, to_io};

    /// `DEVICE_SEEK_PENALTY_DESCRIPTOR`, with a number where that has a `bool`: a device may answer
    /// with one that is neither 0 nor 1.
    #[repr(C)]
    #[derive(Default)]
    struct SeekPenalty {
        version: u32,
        size: u32,
        seeks: u8,
    }

    pub(super) fn medium_of(path: &Path) -> Medium {
        let _quiet = Quiet::new();
        match keeper_of(path) {
            Ok(Keeper::Server(_)) => Medium::Network,
            Ok(Keeper::Volume {
                device,
                removable: false,
            }) => match seeks(&device) {
                Ok(true) => Medium::Spinning,
                Ok(false) => Medium::Solid,
                Err(_) => Medium::Unknown,
            },
            Ok(Keeper::Volume { .. }) | Err(_) => Medium::Unknown,
        }
    }

    pub(super) fn is_local(path: &Path) -> bool {
        let _quiet = Quiet::new();
        matches!(keeper_of(path), Ok(Keeper::Volume { .. }))
    }

    /// Whether the disk of `volume` says that a seek costs it something. Many a disk behind a USB
    /// bridge does not say.
    fn seeks(volume: &Path) -> io::Result<bool> {
        let volume = crate::disk::open_volume(volume)?;
        let asked = STORAGE_PROPERTY_QUERY {
            PropertyId: StorageDeviceSeekPenaltyProperty,
            QueryType: PropertyStandardQuery,
            AdditionalParameters: [0],
        };
        let mut answer = SeekPenalty::default();
        let size = |size| u32::try_from(size).map_err(io::Error::other);
        let mut returned = 0_u32;
        // SAFETY: the handle belongs to `volume`, which stays open for the call. `asked` is a query of
        // the size given and `answer` a writable structure of its size, and `returned` a writable
        // count, which a call without an `OVERLAPPED` needs.
        unsafe {
            DeviceIoControl(
                HANDLE(volume.as_raw_handle()),
                IOCTL_STORAGE_QUERY_PROPERTY,
                Some((&raw const asked).cast()),
                size(size_of::<STORAGE_PROPERTY_QUERY>())?,
                Some((&raw mut answer).cast()),
                size(size_of::<SeekPenalty>())?,
                Some(&raw mut returned),
                None,
            )
        }
        .map_err(|e| to_io(&e))?;
        // Less than the answer is none.
        if (returned as usize) <= std::mem::offset_of!(SeekPenalty, seeks) {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(answer.seeks != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_medium_of_a_folder_is_told() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap();
        let medium = medium_of(&path);
        // What is not there yet is on what keeps the folder it would be in.
        assert_eq!(medium_of(&path.join("a/b/c.txt")), medium);
        // No test runs on a folder of another machine.
        assert_ne!(medium, Medium::Network);
        assert!(is_local(&path));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn memory_is_solid() {
        assert_eq!(medium_of(Path::new("/dev/shm")), Medium::Solid);
        assert_eq!(medium_of(Path::new("/proc")), Medium::Unknown);
    }

    #[test]
    fn a_server_and_the_file_system_of_a_program_are_not_of_this_machine() {
        for (kind, source, local) in [
            ("ext4", "/dev/nvme0n1p2", true),
            ("btrfs", "/dev/sda1", true),
            ("zfs", "tank/home", true),
            ("tmpfs", "tmpfs", true),
            ("overlay", "overlay", true),
            // A disk of Windows that a program reads, in the kernel's place.
            ("fuseblk", "/dev/sdb1", true),
            ("fuse.sshfs", "me@server:/home", false),
            ("fuse.rclone", "cloud:", false),
            ("fuse", "anything", false),
            ("cifs", "//server/share", false),
            ("nfs4", "server:/export", false),
            ("9p", "shared", false),
            ("ceph", "a,b:/", false),
            // What the kernel makes up is on no disk, whatever size it has there.
            ("proc", "proc", false),
            ("sysfs", "sysfs", false),
            ("cgroup2", "cgroup2", false),
            // A volume of another machine may come there once it is looked at.
            ("autofs", "systemd-1", false),
        ] {
            assert_eq!(is_of_this_machine(kind, source), local, "{kind} {source}");
        }
    }

    #[test]
    fn what_the_kernel_says_of_a_disk_is_understood() {
        let dir = tempfile::tempdir().unwrap();
        let disk = dir.path();
        assert_eq!(medium_in(disk), Medium::Unknown);
        std::fs::create_dir(disk.join("queue")).unwrap();
        for (removable, rotational, medium) in [
            ("0\n", "0\n", Medium::Solid),
            ("0\n", "1\n", Medium::Spinning),
            ("1\n", "0\n", Medium::Unknown),
            ("1\n", "1\n", Medium::Unknown),
            ("0\n", "?\n", Medium::Unknown),
        ] {
            std::fs::write(disk.join("removable"), removable).unwrap();
            std::fs::write(disk.join("queue/rotational"), rotational).unwrap();
            assert_eq!(medium_in(disk), medium, "{removable}{rotational}");
        }
    }
}
