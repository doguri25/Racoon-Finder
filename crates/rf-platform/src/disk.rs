//! Which physical disk something is on, so that jobs that would share one can take turns (XFER-02).

use std::fmt;
use std::io;
use std::path::Path;

/// What stands between the names of disks that go together, in the name of them all.
pub(crate) const GO_TOGETHER: &str = "+";

/// A physical disk, or a server, by what the system calls it now. It is of use only to tell whether
/// two paths share one, and only until the system starts anew.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DiskId(String);

impl DiskId {
    /// A disk that something else than this module knows by `id`.
    pub fn new(id: impl Into<String>) -> DiskId {
        DiskId(id.into())
    }

    /// What the volume with the top folder `root` is on when that is no disk of this machine, as with the
    /// share of a server on macOS: the user lets it go alone, and it may go by itself.
    pub fn alone(root: &Path) -> DiskId {
        DiskId(root.to_string_lossy().into_owned())
    }

    /// Whether a volume that was on `before` has stayed where it was, as far as the names tell: they have a
    /// disk in common. On Windows those in one box have one name, as they go together, and one of them may
    /// come later than the others, or be taken out of the box.
    pub fn is_still(&self, before: &DiskId) -> bool {
        let has = |one: &str| {
            let mut disks = before.0.split(GO_TOGETHER);
            !one.is_empty() && disks.any(|other| other == one)
        };
        self == before || self.0.split(GO_TOGETHER).any(has)
    }
}

impl fmt::Debug for DiskId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("DiskId").field(&self.0).finish()
    }
}

/// The disk `path` is on; when there is nothing at `path`, that of the nearest folder above it that is
/// there. `path` is the native path (on Windows the extended-length form).
///
/// Two partitions of a disk are on one, and so are the volumes of the APFS containers on it. A network
/// folder is on its server, whatever its share. A volume over several disks has no one disk: it is
/// an error on Windows, and on the first of them elsewhere.
///
/// It asks the volume, so it takes as long as that takes to answer.
pub fn disk_of(path: &Path) -> io::Result<DiskId> {
    imp::disk_of(path).map(DiskId)
}

/// The server in what a network folder is mounted from: `//user@server/share` or `\\server\share`, or
/// `server:/folder` (NFS), as `//server`. `None` for anything else. Windows puts the port of a `WebDAV`
/// server, or that it is safe, behind its name: `\\server@SSL@8443\share`.
pub(crate) fn server_of(source: &str) -> Option<String> {
    let slash = |c: char| c == '/' || c == '\\';
    let host = if let Some(address) = source.strip_prefix("//") {
        address.split(slash).next()?.rsplit('@').next()?
    } else if let Some(address) = source.strip_prefix(r"\\") {
        address.split(slash).next()?.split('@').next()?
    } else {
        // `C:\` has a letter there, and `/dev/disk1` no colon.
        source.split_once(":/")?.0
    };
    if host.len() < 2 || host.contains(slash) {
        return None;
    }
    Some(format!("//{}", host.to_lowercase()))
}

#[cfg(target_os = "macos")]
mod imp {
    use std::io;
    use std::path::Path;

    use crate::devices::Device;

    pub(super) fn disk_of(path: &Path) -> io::Result<String> {
        let source = crate::mount::source_of(path)?;
        let disk = Device::of(&source).and_then(Device::disk);
        Ok(disk
            .map(|number| format!("device {number:x}"))
            .or_else(|| super::whole_disk(&source))
            .or_else(|| super::server_of(&source))
            .unwrap_or(source))
    }
}

/// The disk of a volume that macOS mounts from `source`: `disk3` of `/dev/disk3s1s1`.
#[cfg(any(test, target_os = "macos"))]
fn whole_disk(source: &str) -> Option<String> {
    let number = source.strip_prefix("/dev/disk")?;
    let end = number
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(number.len());
    (end > 0).then(|| format!("disk{}", &number[..end]))
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(crate) use imp::disk_folder;

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use std::fs;
    use std::io;
    use std::os::unix::fs::MetadataExt;
    use std::path::{Path, PathBuf};

    pub(super) fn disk_of(path: &Path) -> io::Result<String> {
        let (device, source) = crate::mount::source_of(path)?;
        let disk = disk_folder(device, source.as_deref());
        Ok(disk
            .and_then(|disk| Some(disk.file_name()?.to_string_lossy().into_owned()))
            .or_else(|| super::server_of(source.as_deref()?))
            .unwrap_or_else(|| format!("device {device:x}")))
    }

    /// What the kernel has on the disk of the file system `device`, which is mounted from `source`:
    /// its folder below `/sys`. `None` for one that is on no disk of this machine.
    pub(crate) fn disk_folder(device: u64, source: Option<&str>) -> Option<PathBuf> {
        // A file system over several devices, or over none, has a number of its own.
        whole_disk(device).or_else(|| {
            let source = source.filter(|source| source.starts_with("/dev/"))?;
            whole_disk(fs::metadata(source).ok()?.rdev())
        })
    }

    /// The folder of the disk the block device `device` is, or is a part of.
    fn whole_disk(device: u64) -> Option<PathBuf> {
        let (major, minor) = (rustix::fs::major(device), rustix::fs::minor(device));
        let known = fs::canonicalize(format!("/sys/dev/block/{major}:{minor}")).ok()?;
        if known.join("partition").exists() {
            known.parent().map(Path::to_path_buf)
        } else {
            Some(known)
        }
    }
}

#[cfg(windows)]
pub(crate) use imp::{Keeper, device_number, keeper_of, open_volume};

#[cfg(windows)]
mod imp {
    #![allow(unsafe_code, reason = "disk query FFI")]

    use std::fs::File;
    use std::io;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::{Path, PathBuf};

    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumeNameForVolumeMountPointW};
    use windows::Win32::System::IO::DeviceIoControl;
    use windows::Win32::System::Ioctl::{IOCTL_STORAGE_GET_DEVICE_NUMBER, STORAGE_DEVICE_NUMBER};
    use windows::core::PCWSTR;

    use crate::volume::volume_root;
    use crate::win_util::{Quiet, to_io};

    /// The length of `\\?\Volume{GUID}\` with its NUL.
    const VOLUME_NAME_LEN: usize = 50;

    /// `DRIVE_REMOVABLE` from `GetDriveTypeW`; kept here so the feature module that defines it is not
    /// needed.
    const DRIVE_REMOVABLE: u32 = 2;

    /// What keeps a path: a server, by its name, or a volume of this machine.
    pub(crate) enum Keeper {
        Server(String),
        /// Its device, and whether it is one that is made to be taken out.
        Volume {
            device: PathBuf,
            removable: bool,
        },
    }

    pub(super) fn disk_of(path: &Path) -> io::Result<String> {
        let _quiet = Quiet::new();
        match keeper_of(path)? {
            Keeper::Server(name) => Ok(name),
            Keeper::Volume { device, .. } => {
                let number = device_number(&device)?;
                Ok(format!("{}:{}", number.DeviceType, number.DeviceNumber))
            }
        }
    }

    /// What keeps `path`, or the nearest folder above it that is there.
    pub(crate) fn keeper_of(path: &Path) -> io::Result<Keeper> {
        let root = volume_root(path)?;
        let shown = String::from_utf16_lossy(&root[..root.len().saturating_sub(1)]);
        let share = crate::clipboard::universal_path(Path::new(&shown));
        let server = share.map_or_else(
            || super::server_of(&shown),
            |share| super::server_of(&share.to_string_lossy()),
        );
        if let Some(server) = server {
            return Ok(Keeper::Server(server));
        }
        Ok(Keeper::Volume {
            device: volume_of(&root)?,
            // SAFETY: `root` ends in NUL and outlives the call.
            removable: unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } == DRIVE_REMOVABLE,
        })
    }

    /// The device of the volume with the top folder `root`, which ends in NUL.
    fn volume_of(root: &[u16]) -> io::Result<PathBuf> {
        let mut name = [0_u16; VOLUME_NAME_LEN];
        // SAFETY: `root` ends in NUL and outlives the call, and `name` is a writable buffer whose
        // length the binding passes along.
        unsafe { GetVolumeNameForVolumeMountPointW(PCWSTR(root.as_ptr()), &mut name) }
            .map_err(|e| to_io(&e))?;
        let end = name.iter().position(|&unit| unit == 0);
        let name = String::from_utf16_lossy(&name[..end.unwrap_or(name.len())]);
        // With the backslash at its end it is the top folder, without it the device.
        Ok(PathBuf::from(name.trim_end_matches('\\')))
    }

    /// Opens the device `volume` to be asked what it is. No access is asked for, which needs no rights.
    pub(crate) fn open_volume(volume: &Path) -> io::Result<File> {
        File::options().access_mode(0).open(volume)
    }

    /// The kind and the number of the disk `volume` is on, or of a disk that is opened by its own path.
    /// Each slot of a card reader is a disk with a number of its own.
    pub(crate) fn device_number(volume: &Path) -> io::Result<STORAGE_DEVICE_NUMBER> {
        let volume = open_volume(volume)?;
        let mut number = STORAGE_DEVICE_NUMBER::default();
        let size = u32::try_from(size_of::<STORAGE_DEVICE_NUMBER>()).map_err(io::Error::other)?;
        let mut returned = 0_u32;
        // SAFETY: the handle belongs to `volume`, which stays open for the call. `number` is a
        // writable `STORAGE_DEVICE_NUMBER` of `size` bytes, and `returned` a writable count, which a
        // call without an `OVERLAPPED` needs.
        unsafe {
            DeviceIoControl(
                HANDLE(volume.as_raw_handle()),
                IOCTL_STORAGE_GET_DEVICE_NUMBER,
                None,
                0,
                Some((&raw mut number).cast()),
                size,
                Some(&raw mut returned),
                None,
            )
        }
        .map_err(|e| to_io(&e))?;
        Ok(number)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_disk_of_this_machine_is_known() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap();
        let disk = disk_of(&path).unwrap();
        // What is not there yet is on the disk of the folder it would be in.
        assert_eq!(disk_of(&path.join("a/b/c.txt")).unwrap(), disk);
        assert_eq!(disk_of(&path).unwrap(), disk);
        assert_ne!(disk, DiskId::new("another"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn what_is_on_no_disk_is_on_one_of_its_own() {
        let disks = ["/", "/proc", "/dev/shm"].map(|path| disk_of(Path::new(path)).unwrap());
        assert_ne!(disks[0], disks[1]);
        assert_ne!(disks[0], disks[2]);
        assert_ne!(disks[1], disks[2]);
    }

    #[test]
    fn a_disk_in_a_box_is_still_itself_when_another_comes_into_the_box() {
        let disk = |name: &str| DiskId::new(name);
        for (before, now, still) in [
            ("7:2", "7:2", true),
            ("7:2", "7:2+7:3", true),
            ("7:2+7:3", "7:3", true),
            ("7:2+7:3", "7:3+7:4", true),
            ("7:2", "7:3", false),
            ("7:2", "7:21", false),
            ("7:2+7:3", "7:4+7:5", false),
            ("", "+", false),
        ] {
            assert_eq!(disk(now).is_still(&disk(before)), still, "{before} {now}");
            assert_eq!(disk(before).is_still(&disk(now)), still, "{now} {before}");
        }
    }

    #[test]
    fn the_server_of_a_share_is_its_disk() {
        for (source, server) in [
            ("//me@NAS.local/films", Some("//nas.local")),
            ("//nas.local/other", Some("//nas.local")),
            (r"\\NAS.local\films\", Some("//nas.local")),
            (r"\\cloud.org@SSL\DavWWWRoot", Some("//cloud.org")),
            (r"\\cloud.org@SSL@8443\DavWWWRoot", Some("//cloud.org")),
            ("nas.local:/volume1/films", Some("//nas.local")),
            (r"C:\", None),
            ("C:/", None),
            ("/dev/sda1", None),
            ("map auto_home", None),
            ("//", None),
        ] {
            assert_eq!(server_of(source).as_deref(), server, "{source}");
        }
    }

    #[test]
    fn the_parts_of_a_disk_are_on_it() {
        assert_eq!(whole_disk("/dev/disk3s1s1").as_deref(), Some("disk3"));
        assert_eq!(whole_disk("/dev/disk3s5").as_deref(), Some("disk3"));
        assert_eq!(whole_disk("/dev/disk12").as_deref(), Some("disk12"));
        assert_eq!(whole_disk("/dev/disk"), None);
        assert_eq!(whole_disk("//me@nas/films"), None);
    }
}
