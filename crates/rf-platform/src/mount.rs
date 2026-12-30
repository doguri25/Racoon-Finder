//! Which volume something is on, and whether that volume is still there: a drive can be pulled out
//! and a network folder can go out of reach while a job works on it (XFER-10).

use std::io;
use std::path::{Path, PathBuf};

/// A volume that is mounted: where its top folder is, and what tells it from any other volume that
/// may come to be there.
///
/// It knows the volume, not the slot: a drive that is put back is the same one, also when the system
/// numbers its device anew. One that comes back under another letter or folder is not found.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Mount {
    root: PathBuf,
    id: String,
    lasts: bool,
    numbers_last: bool,
}

/// What tells a volume from any other, and whether it will still do so once the system starts anew.
struct Identity {
    id: String,
    lasts: bool,
    /// See [`Mount::numbers_last`].
    numbers_last: bool,
}

impl Mount {
    /// A volume that something else than this module knows by `id`, with its top folder at `root`.
    pub fn new(root: impl Into<PathBuf>, id: impl Into<String>) -> Mount {
        Mount {
            root: root.into(),
            id: id.into(),
            lasts: true,
            numbers_last: true,
        }
    }

    /// The same volume, as one whose files are given new numbers.
    #[must_use]
    pub fn of_passing_numbers(self) -> Mount {
        Mount {
            numbers_last: false,
            ..self
        }
    }

    /// The volume `path` is on. When there is nothing at `path`, that is the volume of the nearest
    /// folder above it that is there. `path` is the native path (on Windows the extended-length
    /// form).
    ///
    /// It asks the volume, so it takes as long as that takes to answer.
    pub fn of(path: &Path) -> io::Result<Mount> {
        let root = imp::root_of(path)?;
        let Identity {
            id,
            lasts,
            numbers_last,
        } = imp::identity(&root)?;
        Ok(Mount {
            root,
            id,
            lasts,
            numbers_last,
        })
    }

    /// The top folder of the volume.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// What tells the volume from any other: [`new`](Self::new) makes this `Mount` again of it and of
    /// its [`root`](Self::root).
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Whether the volume will have the same [`id`](Self::id) once the system starts anew. One that
    /// was given none when it was made is told by the number of its device, which may be another then.
    pub fn lasts(&self) -> bool {
        self.lasts
    }

    /// Whether a file of the volume that nobody touches keeps the number it is known by (`FileId`) for as
    /// long as the volume is mounted. Linux makes the numbers up for a FAT or exFAT disk and for the
    /// file system of a program (`sshfs`), and gives a file another one once it has forgotten it.
    pub fn numbers_last(&self) -> bool {
        self.numbers_last
    }

    /// Whether the volume is there: its top folder answers, and is of this volume. Where a volume was
    /// mounted on a folder, the folder may stay when it goes, on the volume around it. It takes as
    /// long as the volume takes to answer, which can be a minute for a server that is switched off.
    pub fn is_there(&self) -> bool {
        imp::identity(&self.root).is_ok_and(|found| found.id == self.id)
    }
}

#[cfg(unix)]
pub(crate) use imp::source_of;

#[cfg(unix)]
mod imp {
    #![cfg_attr(
        target_os = "macos",
        allow(
            unsafe_code,
            reason = "the identity of a volume needs a call to the system"
        )
    )]

    use std::fs;
    use std::io;
    use std::os::unix::fs::MetadataExt;
    use std::path::{Path, PathBuf};

    use super::Identity;

    /// The highest folder above `path` that is on the same volume, by way of the names in `path`: a
    /// link in it that leads to another volume is that volume's top.
    pub(super) fn root_of(path: &Path) -> io::Result<PathBuf> {
        let mut root = path.to_path_buf();
        let device = loop {
            match fs::metadata(&root) {
                Ok(found) => break found.dev(),
                Err(error) if error.kind() == io::ErrorKind::NotFound && root.pop() => {}
                Err(error) => return Err(error),
            }
        };
        while root
            .parent()
            .and_then(|above| fs::metadata(above).ok())
            .is_some_and(|above| above.dev() == device)
        {
            root.pop();
        }
        Ok(root)
    }

    /// The number the file system of `root` gives itself, for one with no better name. It may be made
    /// from the device's, which changes when a drive is put back.
    fn numbered(root: &Path) -> io::Result<Identity> {
        Ok(Identity {
            id: format!("{:x}", rustix::fs::statvfs(root)?.f_fsid),
            lasts: false,
            numbers_last: true,
        })
    }

    #[cfg(not(target_os = "macos"))]
    pub(super) fn identity(root: &Path) -> io::Result<Identity> {
        let Some((kind, source)) = mounted_as(fs::metadata(root)?.dev()) else {
            return numbered(root);
        };
        // The name of a device is given anew each time it is put in; what it was formatted with stays.
        let given = uuid_of(Path::new(&source));
        Ok(Identity {
            lasts: given.is_some() || !source.starts_with("/dev/"),
            numbers_last: super::numbers_last_on(&kind),
            id: format!("{kind} {}", given.unwrap_or(source)),
        })
    }

    /// The kind of the file system with the number `device`, and what it is mounted from.
    #[cfg(not(target_os = "macos"))]
    fn mounted_as(device: u64) -> Option<(String, String)> {
        let device = (rustix::fs::major(device), rustix::fs::minor(device));
        let mounts = fs::read_to_string("/proc/self/mountinfo").ok()?;
        let (kind, source) = super::mounted_from(&mounts, device)?;
        Some((kind.to_owned(), source.to_owned()))
    }

    /// The number of the file system `path` is on, and what that is mounted from.
    #[cfg(not(target_os = "macos"))]
    pub(crate) fn source_of(path: &Path) -> io::Result<(u64, Option<String>)> {
        let device = fs::metadata(root_of(path)?)?.dev();
        Ok((device, mounted_as(device).map(|(_, source)| source)))
    }

    /// What the file system on `device`, a file below `/dev`, was given when it was made.
    #[cfg(not(target_os = "macos"))]
    fn uuid_of(device: &Path) -> Option<String> {
        if !device.starts_with("/dev") {
            return None;
        }
        let device = fs::canonicalize(device).ok()?;
        let named = fs::read_dir("/dev/disk/by-uuid").ok()?;
        named
            .filter_map(Result::ok)
            .find(|link| fs::canonicalize(link.path()).is_ok_and(|to| to == device))
            .map(|link| link.file_name().to_string_lossy().into_owned())
    }

    #[cfg(target_os = "macos")]
    pub(super) fn identity(root: &Path) -> io::Result<Identity> {
        fs::metadata(root)?;
        let named = |id| Identity {
            id,
            lasts: true,
            numbers_last: true,
        };
        if let Some(id) = uuid_of(root) {
            return Ok(named(id));
        }
        // A network folder has none, and is known by its address (`//user@server/share`).
        let from = source(root)?;
        if from.starts_with("/dev/") {
            return numbered(root);
        }
        Ok(named(from))
    }

    /// What the volume `path` is on is mounted from.
    #[cfg(target_os = "macos")]
    pub(crate) fn source_of(path: &Path) -> io::Result<String> {
        source(&root_of(path)?)
    }

    #[cfg(target_os = "macos")]
    fn source(root: &Path) -> io::Result<String> {
        let stat = rustix::fs::statfs(root)?;
        let bytes: Vec<u8> = stat
            .f_mntfromname
            .iter()
            .take_while(|&&c| c != 0)
            .map(|&c| u8::from_ne_bytes(c.to_ne_bytes()))
            .collect();
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// What the volume at `root` was given when it was made; `None` for one that has none.
    #[cfg(target_os = "macos")]
    fn uuid_of(root: &Path) -> Option<String> {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        /// What the call writes: how long it is, and what was asked for.
        #[repr(C)]
        struct Answer {
            length: u32,
            uuid: [u8; 16],
        }

        let root = CString::new(root.as_os_str().as_bytes()).ok()?;
        let mut asked = libc::attrlist {
            bitmapcount: libc::ATTR_BIT_MAP_COUNT,
            reserved: 0,
            commonattr: 0,
            volattr: libc::ATTR_VOL_INFO | libc::ATTR_VOL_UUID,
            dirattr: 0,
            fileattr: 0,
            forkattr: 0,
        };
        let mut answer = Answer {
            length: 0,
            uuid: [0; 16],
        };
        // SAFETY: `root` ends in NUL, `asked` and `answer` are live for the call and laid out as it
        // wants them, and it writes no more than the size it is given.
        let failed = unsafe {
            libc::getattrlist(
                root.as_ptr(),
                (&raw mut asked).cast(),
                (&raw mut answer).cast(),
                size_of::<Answer>(),
                0,
            )
        };
        let whole = u32::try_from(size_of::<Answer>()).is_ok_and(|whole| answer.length == whole);
        if failed != 0 || !whole || answer.uuid == [0; 16] {
            return None;
        }
        Some(format!("{:032x}", u128::from_be_bytes(answer.uuid)))
    }
}

#[cfg(windows)]
mod imp {
    #![allow(unsafe_code, reason = "volume query FFI")]

    use std::ffi::OsString;
    use std::io;
    use std::os::windows::ffi::OsStringExt;
    use std::path::{Path, PathBuf};

    use windows::Win32::Storage::FileSystem::GetVolumeInformationW;
    use windows::core::PCWSTR;

    use super::Identity;
    use crate::volume::volume_root;
    use crate::win_util::{Quiet, to_io, wide};

    /// Length of the buffer for the file-system name (`MAX_PATH + 1`).
    const FS_NAME_LEN: usize = 261;

    pub(super) fn root_of(path: &Path) -> io::Result<PathBuf> {
        let root = volume_root(path)?;
        let end = root.iter().position(|&unit| unit == 0);
        Ok(PathBuf::from(OsString::from_wide(
            &root[..end.unwrap_or(root.len())],
        )))
    }

    /// The number the volume at `root` got when it was formatted, and its file system.
    pub(super) fn identity(root: &Path) -> io::Result<Identity> {
        let _quiet = Quiet::new();
        // The system wants the separator at the end, which the path of a share or of a folder that a
        // volume is mounted on loses when it is kept elsewhere.
        let root = wide(root.join("").as_os_str());
        let mut serial = 0_u32;
        let mut name = [0_u16; FS_NAME_LEN];
        // SAFETY: `root` is NUL-terminated and outlives the call, `serial` is a live, writable
        // `u32`, and `name` is a writable buffer whose length the binding passes along.
        unsafe {
            GetVolumeInformationW(
                PCWSTR(root.as_ptr()),
                None,
                Some(&raw mut serial),
                None,
                None,
                Some(&mut name[..]),
            )
        }
        .map_err(|e| to_io(&e))?;
        let end = name.iter().position(|&unit| unit == 0);
        let name = String::from_utf16_lossy(&name[..end.unwrap_or(name.len())]);
        Ok(Identity {
            id: format!("{name} {serial:08x}"),
            lasts: true,
            numbers_last: true,
        })
    }
}

/// [`Mount::numbers_last`] of a file system of this `kind` on Linux.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn numbers_last_on(kind: &str) -> bool {
    !(["vfat", "msdos", "exfat"].contains(&kind) || kind.starts_with("fuse."))
}

/// The kind of file system the device `major:minor` is mounted as, and from what, in the lines of
/// `/proc/self/mountinfo`.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn mounted_from(mounts: &str, (major, minor): (u32, u32)) -> Option<(&str, &str)> {
    let device = format!("{major}:{minor}");
    mounts.lines().find_map(|line| {
        // `36 35 98:0 /in/it /mnt rw,noatime master:1 - ext4 /dev/sdb1 rw`: how many fields there are
        // before the dash is not fixed.
        let (mount, from) = line.split_once(" - ")?;
        if mount.split(' ').nth(2)? != device {
            return None;
        }
        let mut from = from.split(' ');
        Some((from.next()?, from.next()?))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_volume_is_there_until_another_is_in_its_place() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap();
        let mount = Mount::of(&path).unwrap();
        assert!(mount.is_there());
        assert!(mount.root().is_dir());
        // The volume of what is not there yet is that of the folder it would be in.
        assert_eq!(Mount::of(&path.join("a/b/c.txt")).unwrap(), mount);
        // As something else keeps it: without a separator at its end.
        let bare = mount.root().to_str().unwrap().trim_end_matches('\\');
        assert!(Mount::new(bare, mount.id()).is_there());
        // Another volume in the same place, and none at all.
        assert!(!Mount::new(mount.root(), "another").is_there());
        assert!(!Mount::new(path.join("gone"), mount.id.clone()).is_there());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_link_to_another_volume_is_its_top() {
        // `/dev/shm` and `/proc` are volumes of their own on every Linux.
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink("/proc", &link).unwrap();
        let through = Mount::of(&link.join("self")).unwrap();
        assert_eq!(through.root(), link);
        assert_eq!(Mount::of(Path::new("/proc/self")).unwrap().id, through.id);
        assert!(through.is_there());
        std::fs::remove_file(&link).unwrap();
        assert!(!through.is_there());
        std::fs::create_dir(&link).unwrap();
        assert!(!through.is_there());
    }

    #[test]
    fn the_source_of_a_mount_is_read() {
        let mounts = "\
22 1 254:0 / / rw,relatime shared:1 - ext4 /dev/vda rw
36 22 8:17 / /media/me/My\\040USB rw,nosuid,nodev shared:2 master:3 - vfat /dev/sdb1 rw,uid=1000
40 22 0:51 / /mnt/share rw,relatime - cifs //server/share rw
bad line
41 22 0:52 / /mnt/half rw - ext4
";
        assert_eq!(mounted_from(mounts, (254, 0)), Some(("ext4", "/dev/vda")));
        assert_eq!(mounted_from(mounts, (8, 17)), Some(("vfat", "/dev/sdb1")));
        assert_eq!(
            mounted_from(mounts, (0, 51)),
            Some(("cifs", "//server/share"))
        );
        assert_eq!(mounted_from(mounts, (0, 52)), None);
        assert_eq!(mounted_from(mounts, (8, 1)), None);
        for (kind, last) in [
            ("ext4", true),
            ("ntfs3", true),
            ("fuseblk", true),
            ("cifs", true),
            ("vfat", false),
            ("exfat", false),
            ("fuse.sshfs", false),
        ] {
            assert_eq!(numbers_last_on(kind), last, "{kind}");
        }
    }
}
