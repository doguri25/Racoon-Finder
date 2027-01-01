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
    keeps_ids: bool,
    stands_for: Option<String>,
}

/// What tells a volume from any other, and whether it will still do so once the system starts anew.
struct Identity {
    id: String,
    lasts: bool,
    /// See [`Mount::numbers_last`].
    numbers_last: bool,
    /// See [`Mount::keeps_ids`].
    keeps_ids: bool,
}

impl Mount {
    /// A volume that something else than this module knows by `id`, with its top folder at `root`.
    pub fn new(root: impl Into<PathBuf>, id: impl Into<String>) -> Mount {
        Mount {
            root: root.into(),
            id: id.into(),
            lasts: true,
            numbers_last: true,
            keeps_ids: true,
            stands_for: None,
        }
    }

    /// The same volume, as one whose files are given new numbers.
    #[must_use]
    pub fn of_passing_numbers(self) -> Mount {
        Mount {
            numbers_last: false,
            keeps_ids: false,
            ..self
        }
    }

    /// The same volume, with a root that is a share or a folder of it: see
    /// [`stands_for`](Self::stands_for).
    #[must_use]
    pub fn standing_for(self, what: impl Into<String>) -> Mount {
        Mount {
            stands_for: Some(what.into()),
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
            keeps_ids,
        } = imp::identity(&root)?;
        #[cfg(windows)]
        let stands_for = imp::stands_for(&root);
        // What is mounted is told by where it is mounted from elsewhere, a share by its address.
        #[cfg(not(windows))]
        let stands_for = None;
        Ok(Mount {
            root,
            id,
            lasts,
            numbers_last,
            keeps_ids,
            stands_for,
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

    /// Whether a file keeps the number it is known by from one mounting of the volume to the next: not on
    /// FAT, exFAT, a server or the file system of a program, nor on a volume that does not last, and not
    /// where the system does not say what it is. Another file may get the number once the first is gone.
    /// Another question than [`numbers_last`](Self::numbers_last), which ends with the mounting.
    pub fn keeps_ids(&self) -> bool {
        self.keeps_ids
    }

    /// What the root is when it is not the top folder of the volume itself. Windows gives a share the number
    /// of the volume of the server that it is on, which two shares may have in common, and a letter that
    /// stands for a folder (`subst`) the number of the volume of that folder. So the [`id`](Self::id) alone
    /// does not tell that another share or another folder is there by now.
    pub fn stands_for(&self) -> Option<&str> {
        self.stands_for.as_deref()
    }

    /// Whether the volume is there: its top folder answers, and is of this volume. Where a volume was
    /// mounted on a folder, the folder may stay when it goes, on the volume around it. It takes as
    /// long as the volume takes to answer, which can be a minute for a server that is switched off.
    pub fn is_there(&self) -> bool {
        imp::identity(&self.root).is_ok_and(|found| found.id == self.id)
    }
}

/// What is mounted now, as the system lists it. No volume is asked anything, so that none that hangs
/// can hold this up.
#[derive(Clone, Debug, Default)]
pub struct Mounts {
    /// The folder of each, and what it is mounted from.
    all: Vec<(PathBuf, String)>,
}

impl Mounts {
    pub fn now() -> Mounts {
        #[cfg(target_os = "linux")]
        let all = all_mounted()
            .into_iter()
            .map(|mount| (mount.at, mount.source))
            .collect();
        #[cfg(target_os = "macos")]
        let all = all_mounted();
        // The path says it on Windows, by its letter or its share.
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let all = Vec::new();
        Mounts { all }
    }

    /// What keeps `path`: the top folder of its volume, or its server, which is one for all its shares.
    /// It is of use only to tell whether two paths are kept by the same. The names in the path alone
    /// count: a link among them may lead to another volume.
    pub fn keeper_of(&self, path: &Path) -> PathBuf {
        // The last of those on one folder is the one that shows.
        let held = self
            .all
            .iter()
            .filter(|(at, _)| path.starts_with(at))
            .max_by_key(|(at, _)| at.as_os_str().len());
        let (at, source) = match held {
            Some((at, source)) => (at.clone(), source.clone()),
            None => named_by(path),
        };
        crate::disk::server_of(&source).map_or(at, PathBuf::from)
    }
}

/// What the path itself says of what keeps it, twice: its drive or its share on Windows, however it is
/// written, and its top folder elsewhere.
fn named_by(path: &Path) -> (PathBuf, String) {
    use std::path::{Component, Prefix};

    let named = match path.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                format!("{}:", char::from(letter).to_ascii_uppercase())
            }
            Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => format!(
                r"\\{}\{}",
                server.to_string_lossy(),
                share.to_string_lossy()
            ),
            _ => prefix.as_os_str().to_string_lossy().into_owned(),
        },
        Some(top) => top.as_os_str().to_string_lossy().into_owned(),
        None => String::new(),
    };
    (PathBuf::from(&named), named)
}

#[cfg(target_os = "macos")]
pub(crate) use imp::all_mounted;
#[cfg(all(unix, not(target_os = "macos")))]
pub(crate) use imp::kind_of;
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
            keeps_ids: false,
        })
    }

    #[cfg(not(target_os = "macos"))]
    pub(super) fn identity(root: &Path) -> io::Result<Identity> {
        let Some((kind, source)) = mounted_as(fs::metadata(root)?.dev()) else {
            return numbered(root);
        };
        // The name of a device is given anew each time it is put in; what it was formatted with stays.
        let given = uuid_of(Path::new(&source));
        let lasts = given.is_some() || !source.starts_with("/dev/");
        Ok(Identity {
            lasts,
            numbers_last: super::numbers_last_on(&kind),
            keeps_ids: lasts && super::keeps_ids_on(&kind, &source),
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

    /// The kind of the file system `path` is on, and what it is mounted from; `None` for one that the
    /// kernel lists under another number.
    #[cfg(not(target_os = "macos"))]
    pub(crate) fn kind_of(path: &Path) -> io::Result<Option<(String, String)>> {
        Ok(mounted_as(fs::metadata(path)?.dev()))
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
        let kind = bytes_of(&rustix::fs::statfs(root)?.f_fstypename);
        let kind = String::from_utf8_lossy(&kind);
        let named = |id| Identity {
            id,
            lasts: true,
            numbers_last: true,
            keeps_ids: super::keeps_ids_as(&kind, || crate::medium::is_local(root)),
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
        let from = bytes_of(&rustix::fs::statfs(root)?.f_mntfromname);
        Ok(String::from_utf8_lossy(&from).into_owned())
    }

    #[cfg(target_os = "macos")]
    fn bytes_of(text: &[libc::c_char]) -> Vec<u8> {
        text.iter()
            .take_while(|&&c| c != 0)
            .map(|&c| u8::from_ne_bytes(c.to_ne_bytes()))
            .collect()
    }

    /// All that is mounted now, and what from, as the kernel knows it. No volume is asked anything, so
    /// that none that hangs can hold this up.
    #[cfg(target_os = "macos")]
    pub(crate) fn all_mounted() -> Vec<(PathBuf, String)> {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;

        // SAFETY: without a buffer the call only says how many there are.
        let count = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
        // Some more, for what is mounted meanwhile.
        let room = usize::try_from(count).unwrap_or_default() + 8;
        let mut mounts: Vec<libc::statfs> = Vec::with_capacity(room);
        let Ok(size) = libc::c_int::try_from(room * size_of::<libc::statfs>()) else {
            return Vec::new();
        };
        // SAFETY: the buffer has room for `size` bytes, and the call says how many of its structures it
        // has filled, never more than that is room for.
        unsafe {
            let filled = libc::getfsstat(mounts.as_mut_ptr(), size, libc::MNT_NOWAIT);
            mounts.set_len(usize::try_from(filled).unwrap_or_default().min(room));
        }
        let named = mounts.iter().map(|mount| {
            let at = OsString::from_vec(bytes_of(&mount.f_mntonname));
            let from = bytes_of(&mount.f_mntfromname);
            (at.into(), String::from_utf8_lossy(&from).into_owned())
        });
        named.collect()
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
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};

    use rf_core::winpath::strip_extended_length;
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

    /// [`Mount::stands_for`](super::Mount::stands_for) of the root `root`.
    pub(super) fn stands_for(root: &Path) -> Option<String> {
        let _quiet = Quiet::new();
        let share = crate::clipboard::universal_path(root);
        let share = share.as_deref().map(Path::to_string_lossy);
        super::stands_for(&root.to_string_lossy(), share.as_deref(), || {
            let real = std::fs::canonicalize(root).ok()?;
            let real: Vec<u16> = real.as_os_str().encode_wide().collect();
            Some(String::from_utf16_lossy(&strip_extended_length(&real)))
        })
    }

    /// The number the volume at `root` got when it was formatted, and its file system.
    pub(super) fn identity(root: &Path) -> io::Result<Identity> {
        let _quiet = Quiet::new();
        // The system wants the separator at the end, which the path of a share or of a folder that a
        // volume is mounted on loses when it is kept elsewhere.
        let top = root.join("");
        let root = wide(top.as_os_str());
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
            // A server tells of its volume as if it were one of this machine.
            keeps_ids: super::keeps_ids_as(&name, || crate::medium::is_local(&top)),
        })
    }
}

/// [`Mount::numbers_last`] of a file system of this `kind` on Linux.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn numbers_last_on(kind: &str) -> bool {
    !(["vfat", "msdos", "exfat"].contains(&kind) || kind.starts_with("fuse."))
}

/// [`Mount::keeps_ids`] of a file system of this `kind`, mounted from `source`, on Linux.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn keeps_ids_on(kind: &str, source: &str) -> bool {
    /// Made anew each time they are mounted, or put together of others. What they are mounted from is one
    /// name for all of a kind.
    const PASSING: [&str; 4] = ["tmpfs", "ramfs", "devtmpfs", "overlay"];
    // `fuseblk` may be a program's exFAT as well as its NTFS.
    numbers_last_on(kind)
        && kind != "fuseblk"
        && !PASSING.contains(&kind)
        && crate::medium::is_of_this_machine(kind, source)
}

/// [`Mount::keeps_ids`] of a file system of this `kind`, as Windows and macOS call it, when it is on a disk
/// of this machine (`local`).
#[cfg(any(test, windows, target_os = "macos"))]
fn keeps_ids_as(kind: &str, local: impl FnOnce() -> bool) -> bool {
    ["NTFS", "ReFS", "apfs", "hfs"].contains(&kind) && local()
}

/// [`Mount::stands_for`] of the root `root` of Windows, which is the top of the share `share` when that is
/// given. `real` asks the disk which folder a letter leads to.
#[cfg(any(test, windows))]
fn stands_for(
    root: &str,
    share: Option<&str>,
    real: impl FnOnce() -> Option<String>,
) -> Option<String> {
    // Windows takes two cases of a name for one.
    let named = |path: &str| path.trim_end_matches('\\').to_lowercase();
    if let Some(share) = share {
        return Some(named(share));
    }
    if crate::disk::server_of(root).is_some() {
        return Some(named(root));
    }
    // A folder that a volume is mounted on has the whole volume.
    if !matches!(root.as_bytes(), [_, b':'] | [_, b':', b'\\']) {
        return None;
    }
    let real = named(&real()?);
    (real != named(root)).then_some(real)
}

/// The kind of file system the device `major:minor` is mounted as, and from what, in the lines of
/// `/proc/self/mountinfo`.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn mounted_from(mounts: &str, (major, minor): (u32, u32)) -> Option<(&str, &str)> {
    let mut mounts = mounts.lines().filter_map(mounted_in);
    let found = mounts.find(|mount| mount.device == (major, minor))?;
    Some((found.kind, found.source))
}

/// What a line of `/proc/self/mountinfo` says.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
struct Line<'a> {
    device: (u32, u32),
    /// The folder it is mounted on, with the marks that stand for spaces.
    at: &'a str,
    kind: &'a str,
    source: &'a str,
}

#[cfg(any(test, all(unix, not(target_os = "macos"))))]
fn mounted_in(line: &str) -> Option<Line<'_>> {
    // `36 35 98:0 /in/it /mnt rw,noatime master:1 - ext4 /dev/sdb1 rw`: how many fields there are
    // before the dash is not fixed.
    let (mount, from) = line.split_once(" - ")?;
    let mut mount = mount.split(' ');
    let (major, minor) = mount.nth(2)?.split_once(':')?;
    let mut from = from.split(' ');
    Some(Line {
        device: (major.parse().ok()?, minor.parse().ok()?),
        at: mount.nth(1)?,
        kind: from.next()?,
        source: from.next()?,
    })
}

/// A file system of this machine, and a folder it is mounted on.
#[cfg(any(test, target_os = "linux"))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Mounted {
    /// The numbers of its device: the major one and the minor one.
    pub(crate) device: (u32, u32),
    pub(crate) at: PathBuf,
    /// What it is mounted from: a file below `/dev`, or something else.
    pub(crate) source: String,
}

/// All that is mounted now, as the kernel lists it. No volume is asked anything, so that none that
/// hangs can hold this up.
#[cfg(target_os = "linux")]
pub(crate) fn all_mounted() -> Vec<Mounted> {
    let mounts = std::fs::read("/proc/self/mountinfo").unwrap_or_default();
    listed_in(&String::from_utf8_lossy(&mounts))
}

#[cfg(any(test, target_os = "linux"))]
fn listed_in(mounts: &str) -> Vec<Mounted> {
    let mounts = mounts.lines().filter_map(mounted_in);
    let mounts = mounts.map(|mount| Mounted {
        device: mount.device,
        at: unmarked(mount.at).into(),
        source: unmarked(mount.source),
    });
    mounts.collect()
}

/// `text` with the characters that the kernel writes as `\040`: spaces, tabs, line ends and
/// backslashes.
#[cfg(any(test, target_os = "linux"))]
fn unmarked(text: &str) -> String {
    let mut parts = text.split('\\');
    let mut whole = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let code = part
            .get(..3)
            .and_then(|code| u8::from_str_radix(code, 8).ok());
        if let (Some(code), Some(rest)) = (code, part.get(3..)) {
            whole.push(char::from(code));
            whole.push_str(rest);
        } else {
            whole.push('\\');
            whole.push_str(part);
        }
    }
    whole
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
    fn what_keeps_a_path_is_told_without_a_look_at_it() {
        let mount = |at: &str, source: &str| (PathBuf::from(at), source.to_owned());
        let mounts = Mounts {
            all: vec![
                mount("/", "/dev/sda1"),
                mount("/media/me/stick", "/dev/sdb1"),
                mount("/srv/a", "Server:/a"),
                mount("/srv/b", "//me@server/b"),
            ],
        };
        let keeper = |path: &str| mounts.keeper_of(Path::new(path));
        assert_eq!(keeper("/home/me"), Path::new("/"));
        assert_eq!(keeper("/media/me"), Path::new("/"));
        assert_eq!(keeper("/media/me/stick"), Path::new("/media/me/stick"));
        assert_eq!(keeper("/media/me/stick/a/b"), Path::new("/media/me/stick"));
        assert_eq!(keeper("/media/me/stick2"), Path::new("/"));
        // Two shares of one server are kept by it.
        assert_eq!(keeper("/srv/a/x"), keeper("/srv/b"));
        assert_ne!(keeper("/srv/a/x"), keeper("/srv"));

        let dir = tempfile::tempdir().unwrap();
        let here = Mounts::now();
        let folder = dir.path();
        assert_eq!(here.keeper_of(&folder.join("a")), here.keeper_of(folder));
        assert_ne!(here.keeper_of(folder), PathBuf::new());
    }

    #[cfg(windows)]
    #[test]
    fn a_drive_and_a_server_keep_what_is_on_them() {
        let keeper = |path: &str| Mounts::now().keeper_of(Path::new(path));
        assert_eq!(keeper(r"C:\a"), keeper(r"\\?\c:\b"));
        assert_ne!(keeper(r"C:\a"), keeper(r"D:\a"));
        assert_eq!(keeper(r"\\server\a\x"), keeper(r"\\?\UNC\SERVER\b"));
        assert_ne!(keeper(r"\\server\a"), keeper(r"\\other\a"));
    }

    #[test]
    fn the_file_systems_that_keep_their_numbers() {
        // As Windows and macOS call them, on a disk of this machine.
        for (kind, keeps) in [
            ("NTFS", true),
            ("ReFS", true),
            ("apfs", true),
            ("hfs", true),
            ("FAT32", false),
            ("exFAT", false),
            ("msdos", false),
            ("UDF", false),
            ("smbfs", false),
            // One that is not known.
            ("Dokan", false),
            ("", false),
        ] {
            assert_eq!(keeps_ids_as(kind, || true), keeps, "{kind}");
        }
        // As Linux does, by what they are mounted from too.
        for (kind, source, keeps) in [
            ("ext4", "/dev/sda1", true),
            ("btrfs", "/dev/sda1", true),
            ("zfs", "tank/home", true),
            ("ntfs3", "/dev/sdb1", true),
            ("vfat", "/dev/sdb1", false),
            ("exfat", "/dev/sdb1", false),
            // The file system of a program, whether it reads a disk or something else.
            ("fuseblk", "/dev/sdb1", false),
            ("fuse", "anything", false),
            ("fuse.sshfs", "me@server:/home", false),
            // Made anew each time, and more than one goes by the same name.
            ("tmpfs", "tmpfs", false),
            ("overlay", "overlay", false),
        ] {
            assert_eq!(keeps_ids_on(kind, source), keeps, "{kind} {source}");
        }
        assert!(!Mount::new("/x", "x").of_passing_numbers().keeps_ids());

        let dir = tempfile::tempdir().unwrap();
        let mount = Mount::of(&dir.path().canonicalize().unwrap()).unwrap();
        // Every other system has its temporary files on a disk of the kind it is made for.
        #[cfg(any(windows, target_os = "macos"))]
        assert!(mount.keeps_ids());
        assert!(!mount.keeps_ids() || mount.lasts());
    }

    /// Two shares of a server may be on one volume of it, whose number each of them has, and a letter may
    /// stand for a folder.
    #[test]
    fn what_a_root_of_windows_stands_for() {
        let real = |path: &'static str| move || Some(path.to_owned());
        let not_asked = || -> Option<String> { panic!("the disk is not asked") };
        for (root, share) in [
            (r"Z:\", Some(r"\\Server\A")),
            (r"Z:\", Some(r"\\server\a\")),
            (r"\\SERVER\a\", None),
            (r"\\server\a", None),
        ] {
            let found = stands_for(root, share, not_asked);
            assert_eq!(found.as_deref(), Some(r"\\server\a"), "{root} {share:?}");
        }
        let found = stands_for(r"S:\", None, real(r"C:\Work\A"));
        assert_eq!(found.as_deref(), Some(r"c:\work\a"));
        let found = stands_for(r"S:\", None, real(r"\\server\a\docs"));
        assert_eq!(found.as_deref(), Some(r"\\server\a\docs"));
        // A volume of this machine, one that only its driver knows, and one that is mounted on a folder.
        assert_eq!(stands_for(r"c:\", None, real(r"C:\")), None);
        assert_eq!(stands_for(r"R:\", None, || None), None);
        assert_eq!(stands_for(r"C:\mnt\disk\", None, not_asked), None);
        let volume = r"\\?\Volume{0a1b}\";
        assert_eq!(stands_for(volume, None, not_asked), None);

        let mount = Mount::new("/x", "x");
        assert_eq!(mount.stands_for(), None);
        let share = mount.standing_for(r"\\server\a");
        assert_eq!((share.id(), share.stands_for()), ("x", Some(r"\\server\a")));
        // The temporary files are on a volume of their machine.
        let dir = tempfile::tempdir().unwrap();
        let mount = Mount::of(&dir.path().canonicalize().unwrap()).unwrap();
        assert_eq!(mount.stands_for(), None);
    }

    #[test]
    fn a_server_that_says_ntfs_goes_by_the_path() {
        for kind in ["NTFS", "ReFS", "apfs"] {
            assert!(!keeps_ids_as(kind, || false), "{kind}");
        }
        for (kind, source) in [
            ("cifs", "//server/share"),
            ("nfs4", "server:/export"),
            // A kind of a disk, from a server.
            ("ntfs3", "//server/share"),
        ] {
            assert!(!keeps_ids_on(kind, source), "{kind} {source}");
        }
        // What the kind rules out is not asked about.
        assert!(!keeps_ids_as("FAT32", || panic!("not asked")));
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
        let all = listed_in(mounts);
        assert_eq!(all.len(), 3, "{all:?}");
        let stick = Mounted {
            device: (8, 17),
            at: "/media/me/My USB".into(),
            source: "/dev/sdb1".to_owned(),
        };
        assert_eq!(all[1], stick);
        assert_eq!(unmarked(r"a\134b\011c\"), "a\\b\tc\\");
        assert_eq!(unmarked(r"\x"), r"\x");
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
